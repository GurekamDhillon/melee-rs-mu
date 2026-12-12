# melee_rs: melee.rs plugin for Melee Unlocked

A Melee Unlocked plugin (plugin API 2) for the melee.rs ladder and brackets.

| | |
|---|---|
| Plugin API | `MU_PLUGIN_API 2` (`port/runtime/host/mu_plugin.h`, Melee Unlocked branch `plugin-api2`) |
| Install path | `Mods/Plugins/melee_rs/melee_rs.dll` |
| Language | Rust (`cdylib`) |
| Licence | GPL-3.0-or-later |
| Status | Phase 1, local only |

## Build

```
cargo build --release
cargo test
```

The DLL is `target/release/melee_rs.dll`.

## Layout

| File | Contents |
|---|---|
| `src/abi.rs` | `mu_plugin.h` tables, field for field |
| `src/flow.rs` | the in-game ladder flow (pure) |
| `src/site.rs` | the ladder API: queue status, upload signature, loopback HTTP |
| `src/worker.rs` | the site thread |
| `src/strings.rs` | every player-facing string (approved / DRAFT) |
| `tests/load.rs` | the DLL loaded with a test host against a loopback site |
