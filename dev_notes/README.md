# Dev notes (fork JoGasteiger/noita_entangled_worlds)

Working notes from the 2026-12-04 overnight session. Line refs are against upstream v1.6.8 (`99674cda`).

| File | What |
|---|---|
| [OVERNIGHT_REPORT.md](OVERNIGHT_REPORT.md) | What was changed, on which branch, and what to test in game |
| [architecture.md](architecture.md) | Map of the code: proxy ⇄ ewext ⇄ Lua mod, message types, authority, settings flow |
| [performance.md](performance.md) | Why MP is slower than SP, ranked optimisation candidates, dedicated-server verdict |
| [world_sync.md](world_sync.md) | Terrain (pixel) sync design + suspected bugs |
| [world_sync_fix_design.md](world_sync_fix_design.md) | Reviewed design of the terrain fix on `fix/world-sync` |
| [entity_sync.md](entity_sync.md) | Entity/item sync design + suspected bugs (invisible wands etc.) |
| [holy_mountain_spectate_pause.md](holy_mountain_spectate_pause.md) | HM rules, spectator keybinds, pause feasibility, AFK growth |
| [research_bug_reports.md](research_bug_reports.md) | Upstream issues / Steam threads / forks, cross-checked against history |

## Tooling (headless box, no game)

- `dev_notes/dock.sh <subdir> <cmd...>`: runs a command in the `ew-rust` Docker image (Rust + libclang,
  ALSA, JACK, OpenSSL, mingw i686). Set `REPO=<worktree>` to run against another checkout.
  - `dev_notes/dock.sh noita_proxy cargo test -p noita_proxy`
  - `dev_notes/dock.sh noita_proxy cargo clippy -- -D clippy::all`
  - `dev_notes/dock.sh ewext cargo clippy --target=i686-pc-windows-gnu -- -D clippy::all`
- `dev_notes/check_lua.sh [files...]`: LuaJIT syntax check of all of quant.ew (+ luacheck on given files),
  `ew-lua` Docker image.
- The images are built from Dockerfiles in the session scratchpad; recreate with:
  - ew-rust: `FROM rust:1-trixie` + `apt-get install libclang-dev libasound2-dev libjack-dev libssl-dev pkg-config gcc-mingw-w64-i686 g++-mingw-w64-i686 cmake` + `rustup component add clippy rustfmt && rustup target add i686-pc-windows-gnu`
  - ew-lua: `FROM alpine:3.20` + `apk add luajit lua5.1 luarocks5.1 lua5.1-dev build-base && luarocks-5.1 install luacheck`
- **Do not ship an ewext.dll built with stable Rust**: CI pins `nightly-2026-10-02` because newer
  toolchains use native PE TLS on windows-gnu and the DLL crashes when Noita loads it. Use the CI
  artifacts (Actions on the fork) for anything that goes into the game.

## Reference remotes (fetch only, push disabled)

- `upstream` = IntQuant/noita_entangled_worlds
- `localh0st` = localh0st-/noita_entangled_worlds (v1.6.9–1.6.32, many unreviewed changes)
- `stoob` = Stooberton/noita_entangled_worlds, branch `audit-fixes`
