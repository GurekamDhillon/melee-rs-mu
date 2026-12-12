# melee_rs: melee.rs plugin for Melee Unlocked

A Melee Unlocked plugin (plugin API 2) for the melee.rs ladder and brackets.

| | |
|---|---|
| Plugin API | `MU_PLUGIN_API 2` (`port/runtime/host/mu_plugin.h`, Melee Unlocked branch `plugin-api2`) |
| Install path | `Mods/Plugins/melee_rs/melee_rs.dll` |
| Language | Rust (`cdylib`) |
| Licence | GPL-3.0-or-later |
| Status | Phase 1b: the shared `melee_ladder` crate (sign-in, TLS); staging site by default |
| Site | `https://bracket.gsd.sh` (staging) by default; `MELEE_RS_SITE=production` for `melee.rs` (`src/ladder.rs`, `DEFAULT_SITE`) |
| Sign-in | the Ladder row while signed out: PKCE in the system browser, redirect to 127.0.0.1; kept in the game's own `ladder-account.json` / `ladder-key.json` (`%APPDATA%\melee-rs\`, `~/.config/melee-rs/`) |

## Build

```
cargo build --release
cargo build && cargo test
```

`tests/load.rs` loads the built library (`target/<profile>/`), so build it first. Tests reach only a loopback mock
on 127.0.0.1.

The DLL is `target/release/melee_rs.dll`.

## Layout

| File | Contents |
|---|---|
| `src/abi.rs` | `mu_plugin.h` tables, field for field |
| `src/flow.rs` | the in-game ladder flow (pure) |
| `src/ladder.rs` | which site, native app and account file the shared `melee_ladder` crate uses; refusal labels |
| `src/worker.rs` | the site thread: the crate's `Client` lives only there (the game thread never calls the network) |
| `src/strings.rs` | every player-facing string (approved / DRAFT) |
| `tests/load.rs` | the DLL loaded with a test host against a loopback site |
