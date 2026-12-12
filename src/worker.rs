//! The site thread: every network call is here, never on the game thread. The game thread sends commands and reads
//! the last view (never waiting on the site).

use crate::site::{self, Base, InstallKey, Queue};
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::mpsc::{channel, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const POLL_QUEUED: Duration = Duration::from_secs(3);
pub const POLL_MATCHED: Duration = Duration::from_secs(5);
pub const POLL_IDLE: Duration = Duration::from_secs(20);
const UPLOAD_TRIES: u32 = 5;
/// An upload error that a retry cannot fix starts with this.
const FINAL: &str = "final: ";

#[derive(Debug)]
pub enum Cmd {
    Join,
    Leave,
    Upload { set_id: i64, game_no: i64, path: String, opponent_uid: String, opponent_code: String, end: &'static str },
    Stop,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct View {
    pub signed_in: bool,
    pub queue: Queue,
    /// The last refusal or failure as its label; cleared by the next success.
    pub fault: Option<&'static str>,
    /// The last upload: (set, game, taken).
    pub last_upload: Option<(i64, i64, bool)>,
}

impl Default for View {
    fn default() -> Self {
        View { signed_in: false, queue: Queue::Idle, fault: None, last_upload: None }
    }
}

pub struct Worker {
    tx: Mutex<Sender<Cmd>>,
    pub view: Arc<Mutex<View>>,
    /// Set by the game thread: an online session runs that is not the set's (presence says busy).
    pub busy: Arc<AtomicBool>,
    /// Set by the game thread: an online fight runs (no polls at all then).
    pub in_fight: Arc<AtomicBool>,
    pub polls: Arc<AtomicI32>,
}

/// The site and the account: in this pass only a loopback test site and a test bearer (design.md, "Auth").
pub struct Account {
    pub base: Base,
    pub bearer: String,
}

impl Worker {
    pub fn start(account: Option<Account>, log: fn(&str)) -> Worker {
        let (tx, rx) = channel::<Cmd>();
        let view = Arc::new(Mutex::new(View::default()));
        let busy = Arc::new(AtomicBool::new(false));
        let in_fight = Arc::new(AtomicBool::new(false));
        let polls = Arc::new(AtomicI32::new(0));
        let w = Worker { tx: Mutex::new(tx), view: view.clone(), busy: busy.clone(), in_fight: in_fight.clone(), polls: polls.clone() };
        std::thread::Builder::new()
            .name("melee.rs site".into())
            .spawn(move || {
                let Some(acc) = account else {
                    log("melee.rs: no site configured; signed out");
                    while !matches!(rx.recv(), Ok(Cmd::Stop) | Err(_)) {}
                    return;
                };
                let mut key: Option<InstallKey> = None;
                let mut uploads: Vec<(Cmd, u32, Instant)> = Vec::new();
                let set = |f: &dyn Fn(&mut View)| {
                    if let Ok(mut v) = view.lock() {
                        f(&mut v)
                    }
                };
                let mut next_poll = Instant::now();
                loop {
                    let wait = next_poll.saturating_duration_since(Instant::now());
                    match rx.recv_timeout(wait) {
                        Ok(Cmd::Stop) | Err(RecvTimeoutError::Disconnected) => return,
                        Ok(Cmd::Join) => {
                            let r = site::call(&acc.base, "POST", "/ladder/api/queue", &acc.bearer, &[], b"");
                            refusal(&r, &set);
                            next_poll = Instant::now();
                        }
                        Ok(Cmd::Leave) => {
                            let r = site::call(&acc.base, "DELETE", "/ladder/api/queue", &acc.bearer, &[], b"");
                            refusal(&r, &set);
                            next_poll = Instant::now();
                        }
                        Ok(up @ Cmd::Upload { .. }) => uploads.push((up, 0, Instant::now())),
                        Err(RecvTimeoutError::Timeout) => {}
                    }
                    // Uploads first (each at most UPLOAD_TRIES, backing off), then the poll.
                    let now = Instant::now();
                    let mut keep = Vec::new();
                    for (cmd, tries, due) in uploads.drain(..) {
                        if due > now {
                            keep.push((cmd, tries, due));
                            continue;
                        }
                        match upload(&acc, &mut key, &cmd) {
                            Ok(taken) => {
                                if let Cmd::Upload { set_id, game_no, .. } = &cmd {
                                    set(&|v| v.last_upload = Some((*set_id, *game_no, taken)));
                                }
                            }
                            Err(e) => {
                                log(&format!("melee.rs: upload failed ({e})"));
                                if let Cmd::Upload { set_id, game_no, .. } = &cmd {
                                    set(&|v| v.last_upload = Some((*set_id, *game_no, false)));
                                }
                                if !e.starts_with(FINAL) && tries + 1 < UPLOAD_TRIES {
                                    keep.push((cmd, tries + 1, now + Duration::from_secs(5 << tries)));
                                }
                            }
                        }
                    }
                    uploads = keep;
                    if Instant::now() < next_poll {
                        continue;
                    }
                    if in_fight.load(Ordering::Relaxed) {
                        next_poll = Instant::now() + Duration::from_secs(1);
                        continue;
                    }
                    let path = if busy.load(Ordering::Relaxed) { "/ladder/api/presence?busy=1" } else { "/ladder/api/presence" };
                    polls.fetch_add(1, Ordering::Relaxed);
                    let r = site::call(&acc.base, "POST", path, &acc.bearer, &[], b"");
                    let q = match &r {
                        Ok((200, Some(j))) => site::parse_queue(j),
                        _ => None,
                    };
                    match q {
                        Some(q) => {
                            next_poll = Instant::now()
                                + match q {
                                    Queue::Queued { .. } | Queue::Waiting { .. } => POLL_QUEUED,
                                    Queue::Matched(_) => POLL_MATCHED,
                                    _ => POLL_IDLE,
                                };
                            set(&|v| {
                                v.signed_in = true;
                                v.queue = q.clone();
                                v.fault = None;
                            });
                        }
                        None => {
                            next_poll = Instant::now() + POLL_IDLE;
                            let label = match &r {
                                Ok((401, _)) => crate::strings::SIGNED_OUT,
                                Ok((s, j)) if *s != 200 => site::refusal_label(j.as_ref().and_then(|j| j.get("code")).and_then(|c| c.as_str())),
                                Err(_) => crate::strings::OFFLINE,
                                _ => crate::strings::ERROR,
                            };
                            set(&|v| {
                                v.signed_in = label != crate::strings::SIGNED_OUT;
                                v.fault = Some(label);
                            });
                        }
                    }
                }
            })
            .expect("a thread");
        w
    }

    pub fn send(&self, c: Cmd) {
        if let Ok(tx) = self.tx.lock() {
            let _ = tx.send(c);
        }
    }

    pub fn view(&self) -> View {
        self.view.lock().map(|v| v.clone()).unwrap_or_default()
    }
}

fn refusal(r: &Result<(u16, Option<serde_json::Value>), String>, set: &dyn Fn(&dyn Fn(&mut View))) {
    match r {
        Ok((s, _)) if (200..300).contains(s) => set(&|v| v.fault = None),
        Ok((_, j)) => {
            let label = site::refusal_label(j.as_ref().and_then(|j| j.get("code")).and_then(|c| c.as_str()));
            set(&|v| v.fault = Some(label))
        }
        Err(_) => set(&|v| v.fault = Some(crate::strings::OFFLINE)),
    }
}

/// The signed game upload (`POST /ladder/api/games`). Ok(held/counted taken) or the reason to retry.
fn upload(acc: &Account, key: &mut Option<InstallKey>, cmd: &Cmd) -> Result<bool, String> {
    let Cmd::Upload { set_id, game_no, path, opponent_uid, opponent_code, end } = cmd else { return Ok(false) };
    if key.as_ref().is_none_or(|k| k.id.is_none()) {
        let mut k = key.take().map_or_else(InstallKey::generate, Ok)?;
        let body = serde_json::json!({"public_key": k.public_hex(), "label": "Melee Unlocked"}).to_string();
        let (s, j) = site::call(&acc.base, "POST", "/ladder/api/keys", &acc.bearer, &[("Content-Type", "application/json".into())], body.as_bytes())?;
        k.id = j.as_ref().and_then(|j| j.get("id")).and_then(|i| i.as_i64());
        let ok = (200..300).contains(&s) && k.id.is_some();
        *key = Some(k);
        if !ok {
            return Err(format!("key registration: {s}"));
        }
    }
    let k = key.as_ref().expect("registered above");
    let bytes = std::fs::read(path).map_err(|e| format!("replay: {e}"))?;
    let time = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
    let nonce = site::nonce()?;
    let msg = site::upload_message(&site::sha256_hex(&bytes), *set_id, *game_no, time, &nonce, opponent_uid, opponent_code, end);
    let headers = [
        ("Content-Type", "application/octet-stream".to_string()),
        ("X-Ladder-Key", k.id.unwrap_or(0).to_string()),
        ("X-Ladder-Set", set_id.to_string()),
        ("X-Ladder-Game", game_no.to_string()),
        ("X-Ladder-Time", time.to_string()),
        ("X-Ladder-Nonce", nonce),
        ("X-Ladder-Opponent-Uid", opponent_uid.clone()),
        ("X-Ladder-Opponent-Code", opponent_code.clone()),
        ("X-Ladder-End", end.to_string()),
        ("X-Ladder-Signature", k.sign_hex(msg.as_bytes())),
    ];
    let (s, j) = site::call(&acc.base, "POST", "/ladder/api/games", &acc.bearer, &headers, &bytes)?;
    match s {
        200..=299 => Ok(true),
        // A refusal the site will not change its mind on (nonce reused, not in set, wrong game, ...): not retried.
        400..=499 if s != 429 => {
            let code = j.as_ref().and_then(|j| j.get("code")).and_then(|c| c.as_str()).unwrap_or("?").to_string();
            Err(format!("{FINAL}refused {s} {code}"))
        }
        _ => Err(format!("status {s}")),
    }
}
