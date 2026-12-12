//! The built library loaded as Melee Unlocked loads it (LoadLibrary on Windows, dlopen on Linux; `mu_plugin_api`,
//! `mu_plugin_init` with an API 2 host table), against a ladder site mock on 127.0.0.1: queue from the pad chord, the
//! pairing dials Slippi Direct, a Direct game's report and its replay make one signed upload the site's way. Queueing
//! goes through the plugin's row in Melee's Online menu (online_row_add / online_row_chosen), as a player's A on it.
//! The site calls are the shared melee_ladder crate's (`Base::loopback(port)`: plain http to 127.0.0.1 only), signed in
//! with a test account file in a temp folder (never the player's own). Nothing here reaches a real site.

use melee_rs::abi::*;
use std::collections::HashMap;
use std::ffi::{c_char, c_float, c_int, CStr, CString};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::atomic::{AtomicI32, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

static SITE: OnceLock<CString> = OnceLock::new();
static ACCOUNT: OnceLock<CString> = OnceLock::new();
/// The test account's token (JWT-shaped, as the crate wants a bearer): it must never reach the game's log.
const BEARER: &str = "test-header.test-payload-0123456789.test-sig";
static LOG: Mutex<Vec<String>> = Mutex::new(Vec::new());
static PADS: AtomicU32 = AtomicU32::new(0);
static ONLINE: AtomicI32 = AtomicI32::new(-1);
static DIALED: Mutex<Vec<String>> = Mutex::new(Vec::new());
static WITHHELD: AtomicU32 = AtomicU32::new(0);
/// The Online menu rows the plugin added: (label, hint, enabled).
static ROWS: Mutex<Vec<(String, String, bool)>> = Mutex::new(Vec::new());

unsafe extern "C" fn h_log(t: *const c_char) {
    let t = unsafe { CStr::from_ptr(t) }.to_string_lossy().into_owned();
    println!("  game log: {t}");
    LOG.lock().unwrap().push(t);
}
unsafe extern "C" fn h_getenv(n: *const c_char) -> *const c_char {
    match unsafe { CStr::from_ptr(n) }.to_str().unwrap_or("") {
        "MELEE_RS_TEST_SITE" => SITE.get().map_or(std::ptr::null(), |s| s.as_ptr()),
        "MELEE_RS_TEST_ACCOUNT" => ACCOUNT.get().map_or(std::ptr::null(), |s| s.as_ptr()),
        _ => std::ptr::null(),
    }
}
unsafe extern "C" fn h_dir() -> *const c_char {
    c"/nowhere/Mods/Plugins/melee_rs".as_ptr()
}
unsafe extern "C" fn h_scene(ma: *mut u32, mi: *mut u32) {
    unsafe {
        *ma = 0x01; // the main menu
        *mi = 0;
    }
}
unsafe extern "C" fn h_online() -> c_int {
    ONLINE.load(Ordering::Relaxed)
}
unsafe extern "C" fn h_direct(code: *const c_char) -> c_int {
    DIALED.lock().unwrap().push(unsafe { CStr::from_ptr(code) }.to_string_lossy().into_owned());
    MU_DIRECT_SUGGESTED
}
unsafe extern "C" fn h_cancel() {}
unsafe extern "C" fn h_pads(port: c_int) -> u32 {
    if port == 0 { PADS.load(Ordering::Relaxed) } else { 0 }
}
unsafe extern "C" fn h_withhold(b: u32) {
    WITHHELD.store(b, Ordering::Relaxed);
}
fn text(p: *const c_char) -> Option<String> {
    (!p.is_null()).then(|| unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned())
}
unsafe extern "C" fn h_row_add(label: *const c_char, hint: *const c_char, enabled: c_int) -> c_int {
    let mut rows = ROWS.lock().unwrap();
    rows.push((text(label).unwrap_or_default(), text(hint).unwrap_or_default(), enabled != 0));
    rows.len() as c_int - 1
}
unsafe extern "C" fn h_row_set(row: c_int, label: *const c_char, hint: *const c_char, enabled: c_int) {
    let mut rows = ROWS.lock().unwrap();
    let r = &mut rows[row as usize];
    if let Some(l) = text(label) { r.0 = l; }
    if let Some(h) = text(hint) { r.1 = h; }
    if enabled >= 0 { r.2 = enabled != 0; }
}
fn row(i: usize) -> (String, String, bool) {
    ROWS.lock().unwrap()[i].clone()
}
unsafe extern "C" fn h_rect(_: c_float, _: c_float, _: c_float, _: c_float, _: u32, _: c_float) {}
unsafe extern "C" fn h_text(_: c_float, _: c_float, _: u32, _: c_float, _: *const c_char) {}
unsafe extern "C" fn h_width(_: c_float, t: *const c_char) -> c_float {
    unsafe { CStr::from_ptr(t) }.to_bytes().len() as f32 * 8.0
}

#[derive(Default)]
struct Mock {
    queued: bool,
    /// The queue status polls (the presence): their request lines.
    presence: Vec<String>,
    /// The stage pick's deadline once the first game is in (the loser of game 1 picks game 2).
    pick_deadline: i64,
    key_label: String,
    games: Vec<(HashMap<String, String>, Vec<u8>)>,
    public_key: String,
}

fn serve(l: TcpListener, m: Arc<Mutex<Mock>>) {
    for s in l.incoming() {
        let Ok(mut s) = s else { continue };
        let mut buf = Vec::new();
        let mut tmp = [0u8; 65536];
        let (head, body) = loop {
            let n = s.read(&mut tmp).unwrap_or(0);
            if n == 0 { return; }
            buf.extend_from_slice(&tmp[..n]);
            if let Some(e) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                let head = String::from_utf8_lossy(&buf[..e]).into_owned();
                let len: usize = head.lines().find_map(|l| l.strip_prefix("Content-Length: ")).and_then(|v| v.parse().ok()).unwrap_or(0);
                while buf.len() < e + 4 + len {
                    let n = s.read(&mut tmp).unwrap_or(0);
                    if n == 0 { break; }
                    buf.extend_from_slice(&tmp[..n]);
                }
                break (head, buf[e + 4..].to_vec());
            }
        };
        let line = head.lines().next().unwrap_or("").to_string();
        let headers: HashMap<String, String> = head.lines().skip(1).filter_map(|l| l.split_once(": ")).map(|(k, v)| (k.to_string(), v.to_string())).collect();
        assert_eq!(headers.get("Authorization").cloned(), Some(format!("Bearer {BEARER}")));
        let mut mk = m.lock().unwrap();
        const RULESET: &str = r#""ruleset":{"best_of":3,"stocks":4,"timer_secs":480,"legal_stages":[2,3,8,28,31,32]}"#;
        let (status, answer) = if line.starts_with("GET /ladder/api/me ") {
            (200, r#"{"account_id":5,"name":"Me","code":"ME#1","queue":{"state":"idle"}}"#.to_string())
        } else if line.starts_with("GET /ladder/api/queue") {
            mk.presence.push(line.clone());
            if !mk.queued {
                (200, r#"{"state":"idle"}"#.to_string())
            } else if mk.games.is_empty() {
                // game 1: the site drew the stage (the rule's flat fields, site 877ce72)
                (200, format!(r#"{{"state":"matched","set_id":7,"opponent":"Bo","opponent_code":"BO#2","best_of":3,"wins":[0,0],{RULESET},"stage_rule":"random_then_loser_picks","stage_rev":1,"stage_game":1,"chosen_stage":31,"picker":null,"pick_deadline":null,"excluded_stages":[]}}"#))
            } else {
                // game 2: this player won game 1, so the opponent (its loser) picks, on the site's clock
                (200, format!(r#"{{"state":"matched","set_id":7,"opponent":"Bo","opponent_code":"BO#2","best_of":3,"wins":[1,0],{RULESET},"stage_rule":"random_then_loser_picks","stage_rev":3,"stage_game":2,"chosen_stage":null,"picker":"opponent","pick_deadline":{},"excluded_stages":[]}}"#, mk.pick_deadline))
            }
        } else if line.starts_with("POST /ladder/api/queue") {
            mk.queued = true;
            (204, String::new())
        } else if line.starts_with("POST /ladder/api/keys") {
            let j: serde_json::Value = serde_json::from_slice(&body).unwrap();
            mk.public_key = j["public_key"].as_str().unwrap().to_string();
            mk.key_label = j["label"].as_str().unwrap().to_string();
            (200, r#"{"id":1}"#.to_string())
        } else if line.starts_with("POST /ladder/api/games") {
            mk.games.push((headers, body));
            (200, r#"{"set_id":7,"game_id":1,"state":"pending","held":false}"#.to_string())
        } else {
            (404, String::new())
        };
        drop(mk);
        let _ = write!(s, "HTTP/1.0 {status} X\r\nContent-Length: {}\r\n\r\n{answer}", answer.len());
    }
}

fn wait(what: &str, f: impl Fn() -> bool, tick: unsafe extern "C" fn()) {
    let end = Instant::now() + Duration::from_secs(20);
    while !f() {
        assert!(Instant::now() < end, "timed out: {what}");
        unsafe { tick() };
        std::thread::sleep(Duration::from_millis(16));
    }
}

#[test]
fn loads_queues_dials_and_uploads() {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    SITE.set(CString::new(l.local_addr().unwrap().to_string()).unwrap()).unwrap();
    // The signed-in test account, in a temp folder (the install key is kept beside it).
    let dir = std::env::temp_dir().join(format!("melee_rs_load_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let account = dir.join("ladder-account.json");
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as i64;
    std::fs::write(&account, format!(r#"{{"refresh_token":"","access_token":"{BEARER}","id_token":"","expires_at":{}}}"#, now + 3600)).unwrap();
    ACCOUNT.set(CString::new(account.to_string_lossy().into_owned()).unwrap()).unwrap();
    let mock = Arc::new(Mutex::new(Mock { pick_deadline: now + 600, ..Mock::default() }));
    let m2 = mock.clone();
    std::thread::spawn(move || serve(l, m2));

    use std::env::consts::{DLL_PREFIX, DLL_SUFFIX};
    let dll = std::env::current_exe().unwrap().parent().unwrap().parent().unwrap().join(format!("{DLL_PREFIX}melee_rs{DLL_SUFFIX}"));
    // Kept loaded to the end of the test process, as the game keeps it.
    let lib: &'static libloading::Library =
        Box::leak(Box::new(unsafe { libloading::Library::new(&dll) }.unwrap_or_else(|e| panic!("{} loads: {e}", dll.display()))));
    let api: libloading::Symbol<*const u32> = unsafe { lib.get(b"mu_plugin_api\0") }.expect("mu_plugin_api exported");
    assert_eq!(unsafe { **api }, 2);
    let init: MuPluginInitFn = *unsafe { lib.get::<MuPluginInitFn>(b"mu_plugin_init\0") }.expect("init exported");

    let mut host: MuPluginHost = unsafe { std::mem::zeroed() };
    host.api = 2;
    host.size = std::mem::size_of::<MuPluginHost>() as u32;
    host.log = Some(h_log);
    host.test_getenv = Some(h_getenv);
    host.game_dir_utf8 = Some(h_dir);
    host.plugin_dir_utf8 = Some(h_dir);
    host.scene = Some(h_scene);
    host.online_mode = Some(h_online);
    host.direct_connect = Some(h_direct);
    host.direct_cancel = Some(h_cancel);
    host.pad_buttons = Some(h_pads);
    host.withhold_buttons = Some(h_withhold);
    host.draw_rect = Some(h_rect);
    host.draw_text = Some(h_text);
    host.text_width = Some(h_width);
    host.online_row_add = Some(h_row_add);
    host.online_row_set = Some(h_row_set);
    let host = Box::leak(Box::new(host));
    let mut p: MuPlugin = unsafe { std::mem::zeroed() };
    assert_eq!(unsafe { init(host, &mut p) }, 1);
    assert_eq!((p.api, p.size as usize), (2, std::mem::size_of::<MuPlugin>()));
    let tick = p.tick.unwrap();

    // An API 1 game is refused (it has none of the API 2 services).
    let mut old: MuPluginHost = unsafe { std::mem::zeroed() };
    old.api = 1;
    old.size = std::mem::offset_of!(MuPluginHost, game_dir_utf8) as u32;
    let mut q: MuPlugin = unsafe { std::mem::zeroed() };
    assert_eq!(unsafe { init(&old, &mut q) }, 0);

    // Its two rows on the Online menu: Ladder open (Signed out until the site answers), Brackets locked.
    assert_eq!(row(0), ("melee.rs Ladder".into(), "Signed out".into(), true));
    assert_eq!(row(1), ("melee.rs Brackets".into(), "Not open yet".into(), false));
    wait("the first presence", || !mock.lock().unwrap().presence.is_empty(), tick);
    wait("the Ladder row says Idle", || row(0).1 == "Idle - A: Queue", tick);
    // Z held: D-pad Up is the plugin's (Z + Up stays the shortcut).
    PADS.store(pad::Z, Ordering::Relaxed);
    unsafe { tick() };
    assert_eq!(WITHHELD.load(Ordering::Relaxed), pad::DPAD_UP, "Up is the plugin's while Z is held");
    PADS.store(0, Ordering::Relaxed);
    unsafe { tick() };
    // A on the Ladder row: queue.
    unsafe { p.online_row_chosen.unwrap()(0) };
    wait("queued and matched, then dialed", || !DIALED.lock().unwrap().is_empty(), tick);
    wait("the Ladder row shows the set", || row(0).1 == "Matched Bo BO#2 0-0 - Online > Direct", tick);
    assert_eq!(row(1), ("melee.rs Brackets".into(), "Not open yet".into(), false), "a ladder set is not a bracket set");
    assert_eq!(*DIALED.lock().unwrap(), vec!["BO#2".to_string()]);
    assert_eq!(WITHHELD.load(Ordering::Relaxed), 0);

    // The Direct game: online, then its report and its replay.
    ONLINE.store(2, Ordering::Relaxed);
    unsafe { tick() };
    let replay = dir.join("Game_20261211T120000.slp");
    std::fs::write(&replay, b"{U\x03raw[$U#l\0\0\0\0 not a real replay").unwrap();
    let me = CString::new("uidA").unwrap();
    let them = CString::new("uidB").unwrap();
    let my_code = CString::new("ME#1").unwrap();
    let their_code = CString::new("BO#2").unwrap();
    let player = |uid: &CString, code: &CString| MuPlayer { present: 1, character: 2, color: 0, stocks: 0, damage: 0.0, uid: uid.as_ptr(), code: code.as_ptr() };
    let none = MuPlayer { present: 0, character: 0, color: 0, stocks: 0, damage: 0.0, uid: std::ptr::null(), code: std::ptr::null() };
    let r = MuGameResult {
        size: std::mem::size_of::<MuGameResult>() as u32,
        online_mode: 2,
        frames: 3600,
        game_index: 1,
        winner: 0,
        end_method: 2,
        lras: -1,
        stage: 31,
        local_port: 0,
        match_id: c"".as_ptr(),
        players: [player(&me, &my_code), player(&them, &their_code), none, none],
    };
    unsafe { p.game_ended.unwrap()(&r) };
    let path = CString::new(replay.to_string_lossy().into_owned()).unwrap();
    unsafe { p.replay_saved.unwrap()(path.as_ptr()) };
    wait("the upload", || !mock.lock().unwrap().games.is_empty(), tick);

    let mk = mock.lock().unwrap();
    let (h, body) = &mk.games[0];
    let get = |k: &str| h.get(k).cloned().unwrap_or_default();
    assert_eq!((get("X-Ladder-Set").as_str(), get("X-Ladder-Game").as_str(), get("X-Ladder-End").as_str()), ("7", "1", "game"));
    assert_eq!((get("X-Ladder-Opponent-Uid").as_str(), get("X-Ladder-Opponent-Code").as_str()), ("uidB", "BO#2"));
    assert_eq!(body.as_slice(), std::fs::read(&replay).unwrap().as_slice());
    assert_eq!(mk.key_label, "Melee Unlocked");
    // The signature verifies against the registered key, over the site's message (ladder/upload.rs, written out here).
    let sha: String = {
        use sha2::Digest;
        sha2::Sha256::digest(body).iter().map(|b| format!("{b:02x}")).collect()
    };
    let msg = format!("melee-rs ladder upload v1\n{sha}\n7\n1\n{}\n{}\nuidB\nBO#2\ngame", get("X-Ladder-Time"), get("X-Ladder-Nonce"));
    let unhex = |s: &str| (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect::<Vec<u8>>();
    let pk: [u8; 32] = unhex(&mk.public_key).try_into().unwrap();
    let sig: [u8; 64] = unhex(&get("X-Ladder-Signature")).try_into().unwrap();
    use ed25519_dalek::Verifier;
    ed25519_dalek::VerifyingKey::from_bytes(&pk).unwrap().verify(msg.as_bytes(), &ed25519_dalek::Signature::from_bytes(&sig)).expect("the site would verify it");
    assert!(mk.presence.iter().all(|l| !l.contains("busy=1")), "the set's own Direct is never busy");
    drop(mk);
    assert!(dir.join("ladder-key.json").exists(), "the install key is kept beside the account file");

    // The next game's stage: the opponent lost game 1 and picks on the site's set page; the row shows the pick's clock
    // and Direct is still pre-filled for game 2.
    ONLINE.store(-1, Ordering::Relaxed);
    wait("the pick's clock", || row(0).1.starts_with("Matched Bo BO#2 1-0 - ") && row(0).1.ends_with(" - Online > Direct"), tick);
    let hint = row(0).1;
    let clock = hint.trim_start_matches("Matched Bo BO#2 1-0 - ").trim_end_matches(" - Online > Direct");
    let (m, s) = clock.split_once(':').unwrap_or_else(|| panic!("a m:ss clock in {hint:?}"));
    assert!((9..=10).contains(&m.parse::<i64>().unwrap()) && s.len() == 2, "{hint}");
    assert_eq!(*DIALED.lock().unwrap(), vec!["BO#2".to_string(), "BO#2".to_string()], "dialed again for game 2");
    let log = LOG.lock().unwrap();
    assert!(log.iter().any(|l| l.contains("stage rule random_then_loser_picks rev 3 game 2: chosen none, picker the opponent")), "the rule's state is logged");
    assert!(log.iter().all(|l| !l.contains(BEARER) && !l.contains("test-payload")), "no token in the game's log");
    drop(log);
    let _ = std::fs::remove_dir_all(&dir);
}
