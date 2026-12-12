//! melee.rs for Melee Unlocked: the ladder inside the game, as a plugin (MU_PLUGIN_API 2; design.md).
//! Installed as Mods/Plugins/melee_rs/melee_rs.dll (Windows) or melee_rs.so (Linux). Every call from the game is wrapped so a panic never crosses
//! into it; the game thread never waits on the network (worker.rs).
//!
//! Threads: every function here runs on the game's threads (tick, draw_overlay, the online row, game_ended on the
//! game thread; replay_saved possibly on the replay writer's). None of them makes a ladder or network call or reads a
//! ladder file: they read the worker's last view (`try_view`, a `try_lock`; `State::view` keeps the last copy) and
//! send it commands. The ladder client itself (melee_ladder's `Client`, with the tokens) exists only on the worker
//! thread (worker.rs). During a match tick returns at once and the worker neither polls nor uploads.
// SPDX-License-Identifier: GPL-3.0-or-later

pub mod abi;
pub mod flow;
pub mod ladder;
pub mod strings;
pub mod worker;

use abi::*;
use std::ffi::{c_char, c_float, c_int, c_void, CStr, CString};
use std::sync::atomic::Ordering;
use std::sync::{Mutex, OnceLock};

/// The plugin API this DLL is built for.
#[no_mangle]
pub static mu_plugin_api: u32 = MU_PLUGIN_API;

struct Host(*const MuPluginHost);
// The table is the game's, valid for the process's life, and its functions are callable from any thread we use.
unsafe impl Send for Host {}
unsafe impl Sync for Host {}
static HOST: OnceLock<Host> = OnceLock::new();

fn host() -> Option<&'static MuPluginHost> {
    HOST.get().and_then(|h| unsafe { h.0.as_ref() })
}

fn log(text: &str) {
    if let (Some(h), Ok(c)) = (host(), CString::new(text)) {
        if let Some(f) = h.log {
            unsafe { f(c.as_ptr()) }
        }
    }
}

/// A test setting (never under a YouGame session; the game's `test_getenv`).
fn test_env(name: &str) -> Option<String> {
    let h = host()?;
    let c = CString::new(name).ok()?;
    let p = unsafe { (h.test_getenv?)(c.as_ptr()) };
    (!p.is_null()).then(|| unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned()).filter(|s| !s.is_empty())
}

/// A test setting is there at all, even empty (so an empty test site never falls back to the real one).
fn test_env_set(name: &str) -> bool {
    let (Some(h), Ok(c)) = (host(), CString::new(name)) else { return false };
    h.test_getenv.is_some_and(|f| !unsafe { f(c.as_ptr()) }.is_null())
}

struct State {
    flow: flow::Flow,
    worker: worker::Worker,
    /// The worker's last view as this thread last read it (a frame where the worker is writing it keeps this copy).
    view: worker::View,
    /// The pads as of the last tick (for presses).
    pads_was: u32,
    line: CString,
    /// The Online menu rows (games from 1.0.75): their ids and what each shows now (hint, enabled). The Ladder row is
    /// always open (its hint says Signed out); the Brackets row only while the site has a bracket set for this player
    /// (Melee does not draw a locked row, so until then it is not on the menu).
    rows: Rows,
}

#[derive(Default)]
struct Rows {
    ladder: Option<c_int>,
    brackets: Option<c_int>,
    shown: [(String, bool); 2],
}

/// `online_row_set` when a row's hint or lock changed.
fn row_show(h: &MuPluginHost, id: Option<c_int>, shown: &mut (String, bool), hint: String, enabled: bool) {
    let (Some(id), Some(set)) = (id, h.online_row_set) else { return };
    if shown.0 == hint && shown.1 == enabled {
        return;
    }
    if let Ok(c) = CString::new(hint.as_str()) {
        unsafe { set(id, std::ptr::null(), c.as_ptr(), enabled as c_int) };
    }
    *shown = (hint, enabled);
}

static STATE: OnceLock<Mutex<State>> = OnceLock::new();

fn guard<T>(fallback: T, f: impl FnOnce() -> T) -> T {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).unwrap_or(fallback)
}

/// A match is running (Melee's major 0x02 or 0x08, minor 0x02).
fn in_match(major: u32, minor: u32) -> bool {
    (major == 0x02 || major == 0x08) && minor == 0x02
}

unsafe extern "C" fn tick() {
    guard((), || {
        let (Some(h), Some(st)) = (host(), STATE.get()) else { return };
        let Ok(mut st) = st.lock() else { return };
        let (mut major, mut minor) = (0u32, 0u32);
        if let Some(f) = h.scene {
            unsafe { f(&mut major, &mut minor) };
        }
        let online = h.online_mode.map_or(-1, |f| unsafe { f() });
        let fight = in_match(major, minor);
        st.worker.in_fight.store(fight && online >= 0, Ordering::Relaxed);
        st.worker.busy.store(st.flow.busy(online), Ordering::Relaxed);
        if fight {
            return; // nothing during a match: no dial, no input, no work
        }
        if let Some(v) = st.worker.try_view() {
            st.view = v;
        }
        let v = st.view.clone();
        let now = ladder::auth::now_unix();
        // Z held + D-pad Up pressed (any port): queue / leave (DRAFT control, owner to approve). While Z is held the
        // D-pad Up stays the plugin's.
        let pads = (0..4).map(|p| h.pad_buttons.map_or(0, |f| unsafe { f(p) })).fold(0, |a, b| a | b);
        let pressed = pads & !st.pads_was;
        st.pads_was = pads;
        if let Some(f) = h.withhold_buttons {
            unsafe { f(if pads & pad::Z != 0 { pad::DPAD_UP } else { 0 }) };
        }
        if v.signed_in && pads & pad::Z != 0 && pressed & pad::DPAD_UP != 0 {
            match v.queue {
                ladder::Queue::Idle | ladder::Queue::Cooldown { .. } => st.worker.send(worker::Cmd::Join),
                ladder::Queue::Queued { .. } => st.worker.send(worker::Cmd::Leave),
                _ => {}
            }
        }
        for a in st.flow.tick(&v.queue, online) {
            match a {
                flow::Action::Dial(code) => {
                    let answer = CString::new(code.clone()).ok().and_then(|c| h.direct_connect.map(|f| unsafe { f(c.as_ptr()) }));
                    st.flow.dial_answer = answer.unwrap_or(MU_DIRECT_REFUSED);
                    log(&format!("melee.rs: Direct to {code}: {}", st.flow.dial_answer));
                }
                flow::Action::CancelDial => {
                    if let Some(f) = h.direct_cancel {
                        unsafe { f() }
                    }
                }
                flow::Action::Upload { .. } => {}
            }
        }
        let line = flow::status_line(v.signed_in, &v.queue, st.flow.dial_answer, online, v.fault, now);
        st.line = CString::new(line).unwrap_or_default();
        // The Online menu rows follow the same state.
        let (ladder_hint, _) = flow::ladder_row(v.signed_in, &v.queue, st.flow.dial_answer, online, v.fault, now);
        let (brackets_hint, brackets_on) = flow::brackets_row(&v.queue);
        let st = &mut *st;
        row_show(h, st.rows.ladder, &mut st.rows.shown[0], ladder_hint, true);
        row_show(h, st.rows.brackets, &mut st.rows.shown[1], brackets_hint, brackets_on);
    })
}

unsafe extern "C" fn draw_overlay(_x0: c_float, y0: c_float, x1: c_float, _y1: c_float, _accent: u32, _font: *mut c_void) {
    guard((), || {
        let (Some(h), Some(st)) = (host(), STATE.get()) else { return };
        let Ok(st) = st.lock() else { return };
        let (Some(rect), Some(text), Some(width)) = (h.draw_rect, h.draw_text, h.text_width) else { return };
        if st.line.as_bytes().is_empty() {
            return;
        }
        // The strip: top right of the picture, small. No art; the game's overlay font.
        let size = 18.0;
        let w = unsafe { width(size, st.line.as_ptr()) } + 16.0;
        let (rx1, ry0) = (x1 - 12.0, y0 + 12.0);
        unsafe {
            rect(rx1 - w, ry0, rx1, ry0 + size + 10.0, 0x000000B0, 6.0);
            text(rx1 - w + 8.0, ry0 + 5.0, 0xFFFFFFFF, size, st.line.as_ptr());
        }
    })
}

unsafe extern "C" fn game_ended(r: *const MuGameResult) {
    guard((), || {
        let (Some(st), Some(r)) = (STATE.get(), unsafe { r.as_ref() }) else { return };
        if (r.size as usize) < std::mem::size_of::<MuGameResult>() {
            return;
        }
        let Ok(mut st) = st.lock() else { return };
        let s = |p: *const c_char| if p.is_null() { String::new() } else { unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned() };
        let opp = (0..4usize).find(|&i| i as c_int != r.local_port && r.players[i].present != 0);
        let g = flow::Game {
            online_mode: r.online_mode,
            winner: r.winner,
            end_method: r.end_method,
            lras: r.lras,
            local_port: r.local_port,
            opponent_uid: opp.map(|i| s(r.players[i].uid)).unwrap_or_default(),
            opponent_code: opp.map(|i| s(r.players[i].code)).unwrap_or_default(),
        };
        let q = st.view.queue.clone();
        let (mode, code) = (g.online_mode, g.opponent_code.clone());
        st.flow.game_ended(&q, g);
        log(&format!("melee.rs: game ended (online mode {mode}, opponent {}): {}", if code.is_empty() { "unknown" } else { &code },
            if st.flow.has_pending() { "kept for the set" } else { "not a game of this set" }));
    })
}

unsafe extern "C" fn replay_saved(path: *const c_char) {
    guard((), || {
        let Some(st) = STATE.get() else { return };
        if path.is_null() {
            return;
        }
        let p = unsafe { CStr::from_ptr(path) }.to_string_lossy().into_owned();
        let Ok(mut st) = st.lock() else { return };
        let action = st.flow.replay_saved(&p);
        if action.is_none() {
            log("melee.rs: replay saved, no set game waiting for it");
        }
        if let Some(flow::Action::Upload { set_id, game_no, path, opponent_uid, opponent_code, end }) = action {
            log(&format!("melee.rs: uploading set {set_id} game {game_no}"));
            st.worker.send(worker::Cmd::Upload { set_id, game_no, path, opponent_uid, opponent_code, end });
        }
    })
}

/// A row of ours chosen on the Online menu (game thread). Ladder: queue, or leave while queued (as Z + Up). Brackets:
/// dial the bracket set's opponent again.
unsafe extern "C" fn online_row_chosen(row: c_int) {
    guard((), || {
        let Some(st) = STATE.get() else { return };
        let Ok(mut st) = st.lock() else { return };
        let v = st.view.clone();
        if Some(row) == st.rows.ladder {
            let (_, press) = flow::ladder_row(v.signed_in, &v.queue, st.flow.dial_answer, -1, v.fault, ladder::auth::now_unix());
            log(&format!("melee.rs: Ladder row chosen: {press:?}"));
            match press {
                // (the worker opens the browser and waits for the redirect; this thread only asks)
                flow::RowPress::SignIn if !v.signing_in => st.worker.send(worker::Cmd::SignIn),
                flow::RowPress::SignIn => {}
                flow::RowPress::Join => st.worker.send(worker::Cmd::Join),
                flow::RowPress::Leave => st.worker.send(worker::Cmd::Leave),
                flow::RowPress::Nothing => {}
            }
        } else if Some(row) == st.rows.brackets && flow::brackets_row(&v.queue).1 {
            log("melee.rs: Brackets row chosen: dialing the set's opponent again");
            st.flow.redial();
        }
    })
}

unsafe extern "C" fn shutdown() {
    guard((), || {
        if let Some(Ok(st)) = STATE.get().map(|s| s.lock()) {
            st.worker.send(worker::Cmd::Stop);
        }
    })
}

static NAME: &CStr = c"melee.rs";

/// The game's entry: 1 when loaded.
///
/// # Safety
/// `host` and `out` are the game's (mu_plugin.h).
#[no_mangle]
pub unsafe extern "C" fn mu_plugin_init(h: *const MuPluginHost, out: *mut MuPlugin) -> c_int {
    guard(0, || {
        let (Some(hr), false) = (unsafe { h.as_ref() }, out.is_null()) else { return 0 };
        if hr.api < 2 || (hr.size as usize) < HOST_SIZE_BEFORE_ROWS {
            return 0; // a game with no plugin API 2
        }
        // The Online menu rows: games from 1.0.75 (an older API 2 game has the strip and Z + Up only).
        let has_rows = hr.size as usize >= std::mem::size_of::<MuPluginHost>();
        if HOST.set(Host(h)).is_err() {
            return 0;
        }
        // The site (ladder.rs): staging by default, production one switch away, the account in the shared file. Tests
        // (test_getenv, never under a YouGame session): a loopback site and a test account file instead; a bad test
        // setting leaves the plugin signed out rather than reaching a real site. Only data here: the worker reads the
        // account file and makes every call on its own thread.
        let config = if test_env_set("MELEE_RS_TEST_SITE") {
            test_env("MELEE_RS_TEST_SITE").zip(test_env("MELEE_RS_TEST_ACCOUNT")).and_then(|(site, a)| ladder::Config::loopback(&site, a.into()))
        } else {
            ladder::Config::real()
        };
        let worker = worker::Worker::start(config, log);
        let mut rows = Rows::default();
        if let (true, Some(add)) = (has_rows, hr.online_row_add) {
            let add_row = |label: &str, hint: &str, enabled: bool| {
                let (l, t) = (CString::new(label).ok()?, CString::new(hint).ok()?);
                let id = unsafe { add(l.as_ptr(), t.as_ptr(), enabled as c_int) };
                (id >= 0).then_some(id)
            };
            rows.ladder = add_row(strings::DRAFT_LADDER_ROW, strings::SIGNED_OUT, true);
            rows.brackets = add_row(strings::DRAFT_BRACKETS_ROW, strings::DRAFT_BRACKETS_CLOSED, false);
            rows.shown = [(strings::SIGNED_OUT.to_string(), true), (strings::DRAFT_BRACKETS_CLOSED.to_string(), false)];
        }
        let _ = STATE.set(Mutex::new(State { flow: flow::Flow::new(), worker, view: worker::View::default(), pads_was: 0, line: CString::default(), rows }));
        let p = MuPlugin {
            api: MU_PLUGIN_API,
            size: std::mem::size_of::<MuPlugin>() as u32,
            name: NAME.as_ptr(),
            menu_label: std::ptr::null(),
            menu_hint: std::ptr::null(),
            tick: Some(tick),
            panel_open: None,
            panel_toggle: None,
            panel_back: None,
            panel_open_at: None,
            draw_overlay: Some(draw_overlay),
            draw_mini: None,
            take_settings_changed: None,
            settings_section: None,
            media_key: None,
            room_message: None,
            shutdown: Some(shutdown),
            game_ended: Some(game_ended),
            replay_saved: Some(replay_saved),
            online_row_chosen: Some(online_row_chosen),
        };
        unsafe { out.write(p) };
        log("melee.rs: loaded");
        1
    })
}

/// Tests: the worker's poll count and view (tests/load.rs reads them through the DLL).
#[no_mangle]
pub extern "C" fn melee_rs_test_polls() -> c_int {
    STATE.get().and_then(|s| s.lock().ok()).map_or(-1, |s| s.worker.polls.load(Ordering::Relaxed))
}
