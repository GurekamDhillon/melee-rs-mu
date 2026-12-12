//! The melee.rs ladder API as the plugin uses it (the site's docs/ladder.md: `/ladder/api/me`, `queue`, `presence`,
//! `games`).
//!
//! STAND-IN: the queue status parse and the upload signing mirror the Rust client's `ladder_client::parse_queue` and
//! `ladder_auth::{InstallKey, upload_message}` (game repo, rust/melee/src). Those belong in a shared `melee_ladder`
//! crate (see design.md, "What must be split"); once it exists this file becomes a thin use of it. The HTTP client
//! here is plain HTTP to 127.0.0.1 only: this pass never contacts a real site (TLS comes with the shared crate).

use serde_json::Value;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::time::Duration;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ruleset {
    pub best_of: u8,
    pub stocks: u8,
    pub timer_secs: u32,
    pub legal_stages: Vec<u16>,
    /// The ladder's stage rule fields (site change in progress): `stage_rule`, `chosen_stage`, `picker`,
    /// `excluded_stages`, `pick_deadline`. Read when present; the MVP does not act on them (phase 2).
    pub stage_rule: Option<String>,
}

impl Ruleset {
    /// What Slippi Direct plays: 4 stocks, 8 minutes.
    pub fn direct_can_play(&self) -> bool {
        self.stocks == 4 && self.timer_secs == 480 && !self.legal_stages.is_empty()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Matched {
    pub set_id: i64,
    pub opponent: String,
    pub opponent_code: String,
    pub best_of: u8,
    /// `[me, opponent]`
    pub wins: [i64; 2],
    pub ruleset: Option<Ruleset>,
    /// A bracket set's event name; `None` for a ladder set.
    pub event: Option<String>,
    /// The site's between-games wait for a dropped player: (until, it is me who must come back).
    pub rejoin: Option<(i64, bool)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Queue {
    Idle,
    Queued { joined_at: i64 },
    Waiting { set_id: i64, opponent: String, opponent_code: String, until: i64 },
    Matched(Matched),
    Cooldown { until: i64 },
}

/// Shown text from the site: at most `n` characters, no control characters.
pub fn clean(s: &str, n: usize) -> String {
    s.chars().filter(|c| !c.is_control()).take(n).collect()
}

/// A Slippi connect code: 1-4 letters/digits, '#', digits; at most 8 characters.
pub fn code_ok(c: &str) -> bool {
    let Some((tag, num)) = c.split_once('#') else { return false };
    c.len() <= 8
        && (1..=4).contains(&tag.len())
        && tag.bytes().all(|b| b.is_ascii_alphanumeric())
        && !num.is_empty()
        && num.bytes().all(|b| b.is_ascii_digit())
}

/// `{"state": ...}` of the queue status (`GET /ladder/api/queue`, `me.queue`, `POST /ladder/api/presence`).
pub fn parse_queue(j: &Value) -> Option<Queue> {
    let i = |k: &str| j.get(k).and_then(Value::as_i64);
    let s = |k: &str| j.get(k).and_then(Value::as_str).map(|s| clean(s, 24)).unwrap_or_default();
    let code = || j.get("opponent_code").and_then(Value::as_str).filter(|c| code_ok(c)).map(str::to_string);
    Some(match j.get("state")?.as_str()? {
        "idle" => Queue::Idle,
        "queued" => Queue::Queued { joined_at: i("joined_at").unwrap_or(0) },
        "cooldown" => Queue::Cooldown { until: i("until").unwrap_or(0) },
        "waiting" => Queue::Waiting { set_id: i("set_id")?, opponent: s("opponent"), opponent_code: code()?, until: i("until").unwrap_or(0) },
        "matched" => {
            let wins = match j.get("wins").and_then(Value::as_array) {
                Some(a) if a.len() == 2 => [a[0].as_i64().unwrap_or(0), a[1].as_i64().unwrap_or(0)],
                _ => [0, 0],
            };
            let ruleset = j.get("ruleset").filter(|r| r.is_object()).map(|r| Ruleset {
                best_of: r.get("best_of").and_then(Value::as_u64).unwrap_or(3).min(255) as u8,
                stocks: r.get("stocks").and_then(Value::as_u64).unwrap_or(0).min(255) as u8,
                timer_secs: r.get("timer_secs").and_then(Value::as_u64).unwrap_or(0).min(u32::MAX as u64) as u32,
                legal_stages: r
                    .get("legal_stages")
                    .and_then(Value::as_array)
                    .map(|a| a.iter().filter_map(Value::as_u64).filter(|n| *n <= 255).map(|n| n as u16).collect())
                    .unwrap_or_default(),
                stage_rule: r.get("stage_rule").and_then(Value::as_str).map(|s| clean(s, 32)),
            });
            let event = j.get("event").and_then(|e| e.get("name")).and_then(Value::as_str).map(|n| clean(n, 24)).filter(|n| !n.is_empty());
            let rejoin = j.get("rejoin").and_then(|r| Some((r.get("until")?.as_i64()?, r.get("side").and_then(Value::as_str) == Some("me"))));
            Queue::Matched(Matched {
                set_id: i("set_id")?,
                opponent: s("opponent"),
                opponent_code: code()?,
                best_of: j.get("best_of").and_then(Value::as_u64).unwrap_or(3).min(255) as u8,
                wins,
                ruleset,
                event,
                rejoin,
            })
        }
        _ => return None,
    })
}

/// A refusal's code (`{"error", "code"}`) as the strip's label (the approved values).
pub fn refusal_label(code: Option<&str>) -> &'static str {
    use crate::strings::*;
    match code {
        Some("not_member") => MEMBERS_ONLY,
        Some("no_code") | Some("bad_code") => NO_CODE,
        Some("in_set") | Some("in_bracket") => IN_SET,
        Some("cooldown") => COOLDOWN,
        Some("code_in_use") => CODE_IN_USE,
        _ => ERROR,
    }
}

// ---- the upload's signature (the site's ladder::upload::message) ----

pub fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// What an upload's signature covers, field for field.
#[allow(clippy::too_many_arguments)]
pub fn upload_message(sha256_hex: &str, set_id: i64, game_no: i64, time: i64, nonce: &str, opp_uid: &str, opp_code: &str, end: &str) -> String {
    format!("melee-rs ladder upload v1\n{sha256_hex}\n{set_id}\n{game_no}\n{time}\n{nonce}\n{opp_uid}\n{opp_code}\n{end}")
}

/// The install's Ed25519 key (its public half registered with `POST /ladder/api/keys`).
pub struct InstallKey {
    key: ed25519_dalek::SigningKey,
    pub id: Option<i64>,
}

impl std::fmt::Debug for InstallKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "InstallKey {{ id: {:?}, .. }}", self.id)
    }
}

impl InstallKey {
    pub fn generate() -> Result<InstallKey, String> {
        let mut seed = [0u8; 32];
        getrandom::getrandom(&mut seed).map_err(|_| "no system randomness".to_string())?;
        Ok(InstallKey { key: ed25519_dalek::SigningKey::from_bytes(&seed), id: None })
    }
    pub fn public_hex(&self) -> String {
        hex(self.key.verifying_key().as_bytes())
    }
    pub fn sign_hex(&self, msg: &[u8]) -> String {
        use ed25519_dalek::Signer;
        hex(&self.key.sign(msg).to_bytes())
    }
}

/// 24 letters and digits.
pub fn nonce() -> Result<String, String> {
    let mut b = [0u8; 24];
    getrandom::getrandom(&mut b).map_err(|_| "no system randomness".to_string())?;
    const A: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
    Ok(b.iter().map(|x| A[(*x as usize) % A.len()] as char).collect())
}

pub fn sha256_hex(b: &[u8]) -> String {
    use sha2::Digest;
    hex(&sha2::Sha256::digest(b))
}

// ---- HTTP (loopback stand-in) ----

/// Where the site is: only `127.0.0.1:<port>` in this pass.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Base {
    pub addr: SocketAddr,
}

impl Base {
    /// `127.0.0.1:<port>` or `http://127.0.0.1:<port>`; anything else (another host, https) is refused here.
    pub fn loopback(spec: &str) -> Option<Base> {
        let s = spec.trim().trim_start_matches("http://").trim_end_matches('/');
        let addr: SocketAddr = s.parse().ok()?;
        addr.ip().is_loopback().then_some(Base { addr })
    }
}

/// One request: status and the JSON answer (None for an empty or non-JSON body).
pub fn call(base: &Base, method: &str, path: &str, bearer: &str, headers: &[(&str, String)], body: &[u8]) -> Result<(u16, Option<Value>), String> {
    let mut s = TcpStream::connect_timeout(&base.addr, Duration::from_secs(5)).map_err(|e| format!("connect: {e}"))?;
    s.set_read_timeout(Some(Duration::from_secs(30))).ok();
    let mut req = format!("{method} {path} HTTP/1.0\r\nHost: {}\r\nAuthorization: Bearer {bearer}\r\nContent-Length: {}\r\n", base.addr, body.len());
    for (k, v) in headers {
        req.push_str(&format!("{k}: {v}\r\n"));
    }
    req.push_str("\r\n");
    s.write_all(req.as_bytes()).and_then(|_| s.write_all(body)).map_err(|e| format!("send: {e}"))?;
    let mut answer = Vec::new();
    s.take(1 << 20).read_to_end(&mut answer).map_err(|e| format!("read: {e}"))?;
    let head_end = answer.windows(4).position(|w| w == b"\r\n\r\n").ok_or("no header end")?;
    let head = std::str::from_utf8(&answer[..head_end]).map_err(|_| "header not text")?;
    let status: u16 = head.split_whitespace().nth(1).and_then(|c| c.parse().ok()).ok_or("no status")?;
    let json = serde_json::from_slice(&answer[head_end + 4..]).ok();
    Ok((status, json))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn queue_states_parse() {
        assert_eq!(parse_queue(&json!({"state": "idle"})), Some(Queue::Idle));
        assert_eq!(parse_queue(&json!({"state": "queued", "joined_at": 5})), Some(Queue::Queued { joined_at: 5 }));
        let m = parse_queue(&json!({"state": "matched", "set_id": 7, "opponent": "Bo", "opponent_code": "BO#2", "wins": [1, 0],
            "ruleset": {"best_of": 3, "stocks": 4, "timer_secs": 480, "legal_stages": [2, 3, 8, 28, 31, 32], "stage_rule": "random_then_loser"}}));
        let Some(Queue::Matched(m)) = m else { panic!() };
        assert_eq!((m.set_id, m.opponent_code.as_str(), m.wins), (7, "BO#2", [1, 0]));
        let r = m.ruleset.unwrap();
        assert!(r.direct_can_play());
        assert_eq!(r.stage_rule.as_deref(), Some("random_then_loser"));
        // a bad code is no pairing at all
        assert_eq!(parse_queue(&json!({"state": "matched", "set_id": 7, "opponent_code": "nope"})), None);
        assert_eq!(parse_queue(&json!({"state": "?"})), None);
    }

    #[test]
    fn codes() {
        assert!(code_ok("ABCD#123") && code_ok("A#1"));
        assert!(!code_ok("ABCDE#1") && !code_ok("AB#") && !code_ok("AB#123456") && !code_ok("AB-1"));
    }

    #[test]
    fn upload_message_is_the_sites() {
        assert_eq!(upload_message("ab", 7, 2, 1000, "n0nce", "uid", "BBBB#002", "left"), "melee-rs ladder upload v1\nab\n7\n2\n1000\nn0nce\nuid\nBBBB#002\nleft");
        let k = InstallKey::generate().unwrap();
        assert_eq!(k.public_hex().len(), 64);
        assert_eq!(k.sign_hex(b"x").len(), 128);
        assert_eq!(nonce().unwrap().len(), 24);
    }

    #[test]
    fn only_loopback() {
        assert!(Base::loopback("127.0.0.1:8080").is_some());
        assert!(Base::loopback("http://127.0.0.1:8080/").is_some());
        assert!(Base::loopback("10.0.0.1:80").is_none());
        assert!(Base::loopback("https://melee.rs").is_none());
    }
}
