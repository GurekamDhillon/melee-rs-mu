//! Melee Unlocked's plugin ABI (`port/runtime/host/mu_plugin.h`, MU_PLUGIN_API 2), field for field. Plain C types
//! only; the layout tests at the bottom pin the offsets the header gives on 64-bit targets (the same on x64 Windows
//! and x86-64 Linux: every field is a u32 pair or a pointer).
#![allow(non_camel_case_types)]

use std::ffi::{c_char, c_float, c_int, c_uint, c_void};

pub const MU_PLUGIN_API: u32 = 2;
pub const MU_DIRECT_REFUSED: c_int = 0;
pub const MU_DIRECT_SEARCHING: c_int = 1;
pub const MU_DIRECT_SUGGESTED: c_int = 2;

/// C's `wchar_t`: UTF-16 on Windows, UTF-32 elsewhere. Only API 1's `game_dir`/`plugin_dir` use it; API 2 plugins
/// read the UTF-8 folders.
#[cfg(windows)]
pub type WChar = u16;
#[cfg(not(windows))]
pub type WChar = u32;

/// GameCube PAD bits (as `pad_buttons` gives them).
pub mod pad {
    pub const DPAD_LEFT: u32 = 0x0001;
    pub const DPAD_RIGHT: u32 = 0x0002;
    pub const DPAD_DOWN: u32 = 0x0004;
    pub const DPAD_UP: u32 = 0x0008;
    pub const Z: u32 = 0x0010;
    pub const R: u32 = 0x0020;
    pub const L: u32 = 0x0040;
    pub const A: u32 = 0x0100;
    pub const B: u32 = 0x0200;
    pub const X: u32 = 0x0400;
    pub const Y: u32 = 0x0800;
    pub const START: u32 = 0x1000;
}

#[repr(C)]
pub struct MuPluginHost {
    pub api: u32,
    pub size: u32,
    pub game_version: *const c_char,
    pub imgui_version: *const c_char,
    pub log: Option<unsafe extern "C" fn(*const c_char)>,
    pub test_getenv: Option<unsafe extern "C" fn(*const c_char) -> *const c_char>,
    pub game_dir: Option<unsafe extern "C" fn() -> *const WChar>,
    pub plugin_dir: Option<unsafe extern "C" fn() -> *const WChar>,
    pub game_window: Option<unsafe extern "C" fn() -> *mut c_void>,
    pub retrace_count: Option<unsafe extern "C" fn() -> u32>,
    pub now_ms: Option<unsafe extern "C" fn() -> u64>,
    pub hidden_run: Option<unsafe extern "C" fn() -> c_int>,
    pub imgui_context: Option<unsafe extern "C" fn() -> *mut c_void>,
    pub imgui_allocators: Option<unsafe extern "C" fn(*mut *mut c_void, *mut *mut c_void, *mut *mut c_void)>,
    pub game_volume: Option<unsafe extern "C" fn() -> c_int>,
    pub set_game_volume: Option<unsafe extern "C" fn(c_int)>,
    pub music_volume: Option<unsafe extern "C" fn() -> c_int>,
    pub set_music_volume: Option<unsafe extern "C" fn(c_int)>,
    pub set_music_duck: Option<unsafe extern "C" fn(c_float)>,
    pub link_up: Option<unsafe extern "C" fn(c_int, *mut u8) -> c_int>,
    pub link_send: Option<unsafe extern "C" fn(c_int, *const u8, usize)>,
    pub link_name: Option<unsafe extern "C" fn(c_int, u8, *mut c_char, usize) -> c_int>,
    pub ui_button: Option<unsafe extern "C" fn(*const c_char) -> c_int>,
    pub ui_slider: Option<unsafe extern "C" fn(*const c_char, *mut c_int, c_int, c_int, *const c_char) -> c_int>,
    pub ui_toggle: Option<unsafe extern "C" fn(*const c_char, *mut c_int) -> c_int>,
    pub pad_buttons: Option<unsafe extern "C" fn(c_int) -> u32>,
    pub set_pad_action: Option<unsafe extern "C" fn(c_int, u32)>,
    // ---- API 2 ----
    /// The game's folder and this plugin's folder, UTF-8 (every platform).
    pub game_dir_utf8: Option<unsafe extern "C" fn() -> *const c_char>,
    pub plugin_dir_utf8: Option<unsafe extern "C" fn() -> *const c_char>,
    pub scene: Option<unsafe extern "C" fn(*mut u32, *mut u32)>,
    pub online_mode: Option<unsafe extern "C" fn() -> c_int>,
    pub direct_connect: Option<unsafe extern "C" fn(*const c_char) -> c_int>,
    pub direct_cancel: Option<unsafe extern "C" fn()>,
    pub withhold_buttons: Option<unsafe extern "C" fn(u32)>,
    pub draw_rect: Option<unsafe extern "C" fn(c_float, c_float, c_float, c_float, u32, c_float)>,
    pub draw_text: Option<unsafe extern "C" fn(c_float, c_float, u32, c_float, *const c_char)>,
    pub text_width: Option<unsafe extern "C" fn(c_float, *const c_char) -> c_float>,
    // ---- API 2, games from 1.0.75: rows in Melee's own Online menu (check `size` before using) ----
    /// A row on the Online menu's Slippi page (label, hint or null, enabled): its id, -1 when refused.
    pub online_row_add: Option<unsafe extern "C" fn(*const c_char, *const c_char, c_int) -> c_int>,
    /// Changes a row (null keeps the label / hint, enabled < 0 keeps the lock).
    pub online_row_set: Option<unsafe extern "C" fn(c_int, *const c_char, *const c_char, c_int)>,
}

/// The host table before the Online menu rows (an API 2 game before 1.0.75): the least this plugin needs.
pub const HOST_SIZE_BEFORE_ROWS: usize = std::mem::offset_of!(MuPluginHost, online_row_add);

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct MuPlayer {
    pub present: c_int,
    pub character: c_int,
    pub color: c_int,
    pub stocks: c_int,
    pub damage: c_float,
    pub uid: *const c_char,
    pub code: *const c_char,
}

#[repr(C)]
pub struct MuGameResult {
    pub size: u32,
    pub online_mode: c_int,
    pub frames: u32,
    pub game_index: u32,
    pub winner: c_int,
    pub end_method: c_int,
    pub lras: c_int,
    pub stage: c_int,
    pub local_port: c_int,
    pub match_id: *const c_char,
    pub players: [MuPlayer; 4],
}

#[repr(C)]
pub struct MuPlugin {
    pub api: u32,
    pub size: u32,
    pub name: *const c_char,
    pub menu_label: *const c_char,
    pub menu_hint: *const c_char,
    pub tick: Option<unsafe extern "C" fn()>,
    pub panel_open: Option<unsafe extern "C" fn() -> c_int>,
    pub panel_toggle: Option<unsafe extern "C" fn()>,
    pub panel_back: Option<unsafe extern "C" fn()>,
    pub panel_open_at: Option<unsafe extern "C" fn(c_int)>,
    pub draw_overlay: Option<unsafe extern "C" fn(c_float, c_float, c_float, c_float, u32, *mut c_void)>,
    pub draw_mini: Option<unsafe extern "C" fn(c_float, c_float, c_float, c_float)>,
    pub take_settings_changed: Option<unsafe extern "C" fn() -> c_int>,
    pub settings_section: Option<unsafe extern "C" fn()>,
    pub media_key: Option<unsafe extern "C" fn(c_uint)>,
    pub room_message: Option<unsafe extern "C" fn(c_int, u8, *const u8, usize)>,
    pub shutdown: Option<unsafe extern "C" fn()>,
    // ---- API 2 ----
    pub game_ended: Option<unsafe extern "C" fn(*const MuGameResult)>,
    pub replay_saved: Option<unsafe extern "C" fn(*const c_char)>,
    /// A row this plugin added was chosen on the Online menu (game thread).
    pub online_row_chosen: Option<unsafe extern "C" fn(c_int)>,
}

pub type MuPluginInitFn = unsafe extern "C" fn(*const MuPluginHost, *mut MuPlugin) -> c_int;

#[cfg(all(test, target_pointer_width = "64"))]
mod layout {
    use super::*;
    use std::mem::{offset_of, size_of};
    #[test]
    fn host_table_matches_the_header() {
        // API 1 ends at set_pad_action: 4+4 + 2 strings + 23 function pointers = 8 + 25*8 = 208.
        assert_eq!(offset_of!(MuPluginHost, game_dir_utf8), 208);
        // API 2: the two UTF-8 folders, then scene .. text_width (8 services).
        assert_eq!(offset_of!(MuPluginHost, scene), 224);
        // The Online menu rows (games from 1.0.75): two more services.
        assert_eq!(HOST_SIZE_BEFORE_ROWS, 288);
        assert_eq!(size_of::<MuPluginHost>(), 304);
    }
    #[test]
    fn plugin_table_matches_the_header() {
        // API 1 ends at shutdown: 4+4 + 3 strings + 12 callbacks = 8 + 15*8 = 128.
        assert_eq!(offset_of!(MuPlugin, game_ended), 128);
        assert_eq!(offset_of!(MuPlugin, online_row_chosen), 144);
        assert_eq!(size_of::<MuPlugin>(), 152);
    }
    #[test]
    fn game_result_matches_the_header() {
        assert_eq!(offset_of!(MuGameResult, match_id), 40);
        assert_eq!(size_of::<MuPlayer>(), 40);
        assert_eq!(size_of::<MuGameResult>(), 48 + 4 * 40);
    }
}
