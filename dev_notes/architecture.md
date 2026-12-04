# Entangled Worlds: architecture map

A map for finding your way around the code. Line numbers are from `dev-notes` @ `99674cda` (v1.6.8) and will drift, so grep for the function name if a ref is off.
Related notes cover world/terrain sync, entity/item sync and holy mountain/spectate in more detail. This file is the overview.

## 1. The pieces

```
 ┌──────────── Player PC (every player, host included) ─────────────┐
 │  noita.exe (32-bit)                                               │
 │   ├─ quant.ew (Lua mod; mod init context, LuaJIT)                 │
 │   │    init.lua → ctx / net / systems (files/system/*)            │
 │   └─ ewext.dll (Rust, loaded through Lua `require("ewext")`)      │
 │        net socket, entity sync (DES client), world encode/decode  │
 │             │  TCP 127.0.0.1:21251 (length-prefixed bitcode)      │
 │  noita_proxy (Rust/egui app, separate process)                    │
 │        NetManager thread: world authority model, DES (host),      │
 │        flags (host), VoIP, minimap                                │
 └─────────────┼─────────────────────────────────────────────────────┘
               │ Steam Networking Sockets (or `tangled` UDP), lz4(bitcode(NetMsg))
          other players' proxies (star topology: everything goes to peers directly;
          "host" is the authority for some things, it is not a relay)
```

- **`quant.ew/`**: the Noita mod. Game logic, hooks, RPCs and most sync behaviour live here.
- **`ewext/`**: Rust cdylib (`luaopen_ewext`, `ewext/src/lib.rs:625`). It owns the proxy socket and does the hot native work: entity sync (`ewext/src/modules/entity_sync.rs` plus `entity_sync/diff_model.rs`), pixel encode (`ewext/src/noita.rs:91`) and the native pixel decode (`ewext/src/noita/decode.rs`). It calls the Noita API through `noita_api/` (a generated binding crate at the repo root) and raw addresses (`addr_grabber.rs`).
- **`noita_proxy/`**: GUI app (lobby, settings, launcher, self-update) plus `NetManager` (`noita_proxy/src/net.rs:209`), which runs on its own thread (`start`, `net.rs:1292` → `start_inner`, `net.rs:366`).
- **`shared/`**: types used by both ewext and the proxy: `NoitaInbound`/`NoitaOutbound`, `RemoteMessage` (`shared/src/lib.rs`), DES types (`shared/src/des.rs`), `MessageSocket` (`shared/src/message_socket.rs`).
- **`noita_proxy/tangled/`**: fallback UDP transport for non-Steam/LAN play (`PeerVariant::Tangled`, `net/omni.rs:100`).
- **NoitaPatcher** (`quant.ew/NoitaPatcher`, Lua `np.*`): engine patches. Projectile-fired callbacks, `np.UseItem`, `MagicNumbersSetValue`, world FFI (`noitapatcher.nsew.world_ffi`).

## 2. Noita ↔ proxy (local socket)

- Transport: `shared/src/message_socket.rs`. 4-byte LE length plus a `bitcode` body. A background reader thread pushes decoded messages into an mpsc channel, and `try_read` (`:91`) is non-blocking. `write` (`:102`) goes into a 256 KB `BufWriter` (`:70`) and is flushed once per frame. Write timeout is 10 s (`:43`), and NODELAY is set on both ends.
- ewext side: `NetManager` in `ewext/src/net.rs` connects to `NP_NOITA_ADDR` or `127.0.0.1:21251`. Lua entry points are in `ewext/src/lib.rs`: `netmanager_connect` `:294` (blocks only at startup until `Ready`), `netmanager_recv` `:320`, `netmanager_send` `:363`, `netmanager_flush` `:372`.
- Proxy side: listener in `start_inner` (`net.rs:382-416`), accepted at `net.rs:487-500`. On connect it pushes seed, ids and all settings (`on_ms_connection`, `net.rs:1002`).

### Message envelopes

| Direction | Type (shared/src/lib.rs) | Variants |
|---|---|---|
| Noita → proxy | `NoitaOutbound` | `Raw(Vec<u8>)` (from Lua), `DesToProxy` (ewext → host DES), `RemoteMessage{reliable,destination,message}` (ewext → peer ewext) |
| proxy → Noita | `NoitaInbound` | `RawMessage` (to Lua), `Ready`, `ProxyToDes`, `RemoteMessage{source,message}` |

**Lua `Raw` first-byte routing** (Lua `net.lua:188-195`, proxy `handle_mod_message_2`, `net.rs:1202`). Bit `0b100` means reliable.
- `0` flags request → `NetMsg::Flags` to host (`net.lua:202`)
- `1` text command to the local proxy, `"key args..."` → `handle_message_to_proxy` (`net.rs:1319`). Keys: `game_over`, `cam_pos`, `reset_world`, `material_list`, `cut_through_world*`, `flush_exp`, `flush`.
- `2` broadcast to all peers' Lua (an RPC) → `NetMsg::ModRaw`
- `3` binary to the local proxy → `handle_bin_message_to_proxy` (`net.rs:1518`). Key 0 is a world chunk (encoded pixel runs) and key 1 is end-of-world-frame + priority + position.

**`RawMessage` first-byte routing into Lua** (`handle_message`, `net.lua:110`):
- `1` + 8-byte peer id + bitser payload → `net_handling.mod[key]`, i.e. RPCs from other players
- `2` + `"key v1 v2"` text → `net_handling.proxy[key]` (seed, peer_id, host_id, proxy_opt*, dc, leave, flags, end_run …)
- `3` + key byte + binary → `net_handling.proxy[key]`. Key 0 is a world chunk → `world_sync.handle_world_data` (`world_sync.lua:295`, which calls `ewext.decode_area`).
- Encoders on the proxy side: `ws_encode_proxy` / `ws_encode_proxy_bin` / `ws_encode_mod` (`net.rs:52-73`).

ewext-only traffic (`DesToProxy` / `RemoteMessage`) never reaches Lua. It is dispatched in `netmanager_recv` (`lib.rs:320`) to `EntitySync::handle_proxytodes` / `handle_remotedes` (`entity_sync.rs:350/378`).

## 3. Proxy ↔ proxy (Steam)

- `NetMsg` enum: `noita_proxy/src/net/messages.rs:16`. It is encoded with bitcode and lz4 per send (`NetManager::send`/`broadcast`, `net.rs:306/326`; sending to yourself goes through `loopback_channel`).
- Handling: `handle_net_msg` (`net.rs:770`), with network events handled in `handle_network_event` (`net.rs:674`, PeerConnected/Disconnected/Message).
- Steam transport: `net/steam_networking.rs`. `send_message` (`:394`) sends unreliable messages directly. Reliable messages go through a per-peer backlog when Steam answers `LimitExceeded` (`:409`). `flush` (`:237`) runs each frame when Lua sends `flush` (`init.lua:669`). No SendRate/buffer config is set, so Steam defaults apply.

| NetMsg | Purpose | Handled at |
|---|---|---|
| `StartGame{settings,init}` | host → peer game settings | `net.rs:836`; sent at `:684` (on connect) and `resend_game_settings` `:1304` |
| `ModRaw` / `ModCompressed` | Lua RPC payloads | `net.rs:847-854` → Lua as `RawMessage` type 1 |
| `WorldMessage(WorldNetMessage)` | chunk authority protocol + deltas | `world.rs:737` (`handle_msg`); enum at `world.rs:40` |
| `RemoteMsg(RemoteMessage)` | ewext ↔ ewext entity sync (`RemoteDes`) | `handle_remote_msg` `net.rs:972` |
| `ForwardDesToProxy` / `ForwardProxyToDes` | client ewext ↔ host DesManager | `net.rs:889-894`, `net/des.rs` |
| `Flags` / `RespondFlag*` | host-authoritative "only once" flags (uniq items, moon, stevari…) | `net.rs:902-970` |
| `PlayerPosition` | for proxy UI/audio/map | `net.rs:801`, sent from `cam_pos` (`net.rs:1335`) |
| `PlayerColor`, `Mods`, `RequestMods`, `Kick`, `EndRun`, `PeerDisconnected`, `NoitaDisconnected` | lobby/session | `net.rs:818-900` |
| `AudioData` | VoIP | `net.rs:780` |
| `MapData` / `MatData` | proxy minimap | `net.rs:809/814` |

## 4. Proxy main loop (one thread, `start_inner`, `net.rs:473-670`)

Each iteration, at least 8 ms apart (`net.rs:665`):
1. end-run handling, accept Noita connection, flush socket to Noita
2. kick/ban handling
3. `peer.recv()` → `handle_network_event` → `handle_net_msg` (forward to Noita / world / DES)
4. drain everything from Noita (`try_read` loop) → `handle_mod_message_2`
5. `world.get_emitted_msgs()` → send; `world.update()` (chunk state machine, `world.rs:509`); `world.get_noita_updates()` → write type-3 key-0 messages to Noita (`net.rs:583-586`)
6. DES pending messages (host), VoIP capture → `AudioData`, minimap chunks

Other proxy threads: the socket reader (MessageSocket), the minimap image thread (`world.rs:236`, wakes every 16 ms), audio threads (`net/audio.rs`), Steam callbacks, and the egui UI (`app.rs`).

## 5. Lua mod lifecycle

`quant.ew/init.lua`:
- **File load** (`:1-60`): loads NoitaPatcher, installs projectile callbacks, `np.EnableGameSimulatePausing(false)` (the game keeps simulating while paused/inventory), `require("ewext")`, and the globals `constants`, `ctx`, `util`, `net`, `inventory_helper`, `player_fns`. Appends `gun.lua`/`gun_actions.lua`. It also loads magic numbers: `magic_numbers.xml` when the setting `enable_log` is on (the default), which turns on the game log with instant flush, otherwise `magic.xml` (`:38-42`).
- **`OnModPreInit`** (`:706`): `ctx.init()`, then `net.init()` → `ewext.netmanager_connect` (blocks until the proxy sends `Ready`). The proxy's initial key/values (seed, ids, `proxy_opt*`) are applied through `net_handling.proxy.*`, then `load_modules()` (`:62`).
- **`load_modules`**: `ctx.load_system(name)` → `dofile_once("files/system/<name>/<name>.lua")`. Every `on_*` function in the returned table is registered as a hook (`ctx.dofile_and_add_hooks`, `ctx.lua:75`). Some systems load only under a condition: game mode `shared_health` → damage, heart_pickups, …; `local_health` → local_health, notplayer_ai, end_fight, …; `pvp`, `randomize_perks`, `same_loadout`, `debug`.
- **`OnModInit`**: extra modules from the API (`files/api/extra_modules.lua` appends).
- **`OnModPostInit`**: `on_late_init`.
- **`OnWorldInitialized`** (`:402`): sets the host flag, then `on_world_initialized` (world_sync hands the FFI pointers to ewext; ewext_init calls `ewext.on_world_initialized` → `grab_addrs`, then `EntitySync::default`).
- **`OnPlayerSpawned`** (`:415`): builds `ctx.my_player`, `ctx.ready = true`, sends `welcome`, applies cosmetics, `on_local_player_spawn`, `on_should_send_updates`. It also sets `GRID_FLEXIBLE_MAX_UPDATES` from the `flex` setting (`:481`).
- **Every frame**:
  - `OnWorldPreUpdate` (`:612`) → `on_world_pre_update_inner` (`:498`):
    - `net.update()` drains all inbound messages and dispatches RPCs, proxy messages and world chunks (`net.lua:166`)
    - inventory change checks and send; perks every 120 frames; host-only `STREAMING_CHUNK_TARGET=24` every 16 frames (`:521`)
    - new-entity scan `last_n+1 .. EntitiesGetMaxID()` → `on_new_entity(arr)` (`:557-586`)
    - `on_world_update_host` or `on_world_update_client`, then `on_world_update`
  - `OnWorldPostUpdate` (`:663`): `on_world_update_post`, detects a local wand fire and sends the `fire` RPC, then `net.proxy_send("flush")` (Steam flush) and `ctx.finish()`
- **Projectile callbacks** `OnProjectileFired`/`Post` (`:193`, `:341`): seed-chain RNG bookkeeping so replayed shots are deterministic, `on_projectile_fired` hooks (ewext and polymorph), projectile position sync for the listed heavy projectiles, and fps-ratio lifetime and velocity scaling for remote shooters.

Hook list: `docs/hooks.md`. Hooks run through `util.tpcall` (xpcall plus a printed traceback). With `log_performance`, `ctx.add_hook` wraps each hook with timing (`ctx.lua:45`). **Note:** Lua checks `ctx.proxy_opt.log_performance`, which the proxy never sends, so per-hook Lua timing is effectively dead; only ewext's timing (ModSetting) works. See performance.md.

### ctx (`files/core/ctx.lua`)
`ctx.my_id`, `ctx.host_id`, `ctx.is_host`, `ctx.players[peer_id]` (playerdata), `ctx.player_data_by_local_entity`, `ctx.my_player`, `ctx.proxy_opt` (settings from the proxy), `ctx.events` (cleared every frame), `ctx.rpc_peer_id` / `ctx.rpc_player_data` (set during an RPC), `ctx.hook`, `ctx.cap`.

### Capabilities (`docs/capabilities.md`)
`ctx.cap.health` is the only capability. It is provided by `damage` (shared health) or `local_health`, and consumed by heart_pickups, perk_patches, polymorph, … Exactly one provider is active, chosen by game mode.

### RPC system (`files/core/net.lua:57-108`)
```lua
local rpc = net.new_rpc_namespace()
rpc.opts_reliable(); rpc.opts_everywhere()   -- options apply to the next definition only
function rpc.foo(a, b) ... ctx.rpc_peer_id ... end
rpc.foo(1, 2)  -- bitser-encoded, broadcast to every peer (type 2), runs locally too if everywhere
```
- RPC ids are a **global registration counter** (`table.insert(rpc_inner.rpcs, v)`). Every peer must register RPCs in the same order: same mod version, same load_modules branches (these depend on host settings, so they match) and the same extra API modules. API modules use `new_rpc_namespace_with_id` to get stable ids.
- `net.send_to_host` is really a broadcast (TODO in `net.lua:223`).
- Synced vars: `rpc:create_var(name, cb)`.
- Other channels: `net.proxy_send` (text to the local proxy), `net.proxy_bin_send`, `net.send_flags`.

### Cross calls
Noita runs entity `LuaComponent` scripts in separate Lua states. `util.add_cross_call("ew_…", fn)` registers functions they can reach through `CrossCall`, e.g. `ew_thrown`, `ew_broken_wand`, `ew_run_streaming_event`, `ew_per_peer_seed`, `ew_spectator`. Look for these when a script in `files/resource/**` or an `append/` needs mod state. Data also passes through `GlobalsSetValue` (e.g. `ew_player_rng`, `ew_shooter_rng_<peer>`, `ew_wand_fired`), which gun.lua appends read.

## 6. Who is authoritative for what

| Thing | Authority | Where |
|---|---|---|
| Game settings, seed, game mode, run start/end | **host proxy** (`StartGame`) | `game_settings.rs`, `net.rs:684/836/1304/1541` |
| Each player's own body, inventory, perks, hp (local_health), wand casts | **that player** (broadcast RPCs) | `player_sync.lua`, `net_handling.lua` (`inventory`, `perks`, `fire`), `player_fns.lua` |
| Remote players' shots | **replayed locally** on every PC from the `fire` RPC (`np.UseItem` with the synced RNG), not position-synced | `net_handling.lua:176`, `init.lua:193` |
| Terrain chunks (128×128 px) | **per-chunk authority**, granted by the host proxy (`RequestAuthority`). Usually the nearest player with the lowest priority value; others listen. Host keeps `chunk_storage` of relinquished chunks. | `noita_proxy/src/net/world.rs`, `docs/distributed_world_sync.drawio`, Lua `world_sync.lua` |
| Explosion / cell-eater terrain cuts | detected in **host's** Noita (`explosion_cuts.lua`, host only), computed in host proxy over `chunk_storage` | `world.rs:1232-2340` |
| Enemies/items (DES) | **per-entity authority** = the peer whose camera is close (`AUTHORITY_RADIUS` 640, `shared/src/des.rs:8`). The host proxy `DesManager` tracks global ids and hands out authority (`RequestAuthority` every 7 frames). Remote peers get diffs only while "interested" (camera within `INTEREST_REQUEST_RADIUS` 1024). | `ewext/src/modules/entity_sync*.rs`, `noita_proxy/src/net/des.rs` |
| Enemy-fired projectiles | serialized by the shooter's authority and spawned remotely (`RemoteDes::Projectiles`) | `entity_sync.rs:911` |
| Unique flags (one-time spawns, moon, stevari, chest opens) | **host proxy** `state.flags` | `net.rs:902`, Lua `uniq_flags`, `flag_sync` |
| Orbs, fungal shifts, weather, streaming events | broadcast RPCs, some host-gated | the respective systems |

There is **no lockstep**. Each Noita runs its own simulation at its own rate, and nothing waits for a peer (see performance.md §5).

## 7. Settings flow

1. Host edits `GameSettings` in the proxy UI (`noita_proxy/src/game_settings.rs:13`; defaults in `DefaultSettings` `:51`; editor `show_editor` `:180`).
2. Host → peers: `NetMsg::StartGame{settings}` on peer connect (`net.rs:684`) and on (re)start (`resend_game_settings`, `net.rs:1304`). The peer stores it in `self.settings` (`net.rs:836`).
3. Each proxy → its Noita when the game connects: `on_ms_connection` (`net.rs:1002`) writes `seed`, `peer_id`, `host_id`, then `proxy_opt*` key/values through `ProxyOpt` (`net/proxy_opt.rs`: bool/num/str/GameMode → `proxy_opt_bool|num|proxy_opt key value`).
4. Lua: `net_handling.proxy.proxy_opt*` → `ctx.proxy_opt[key]` (`net_handling.lua:91-103`). `load_modules` branches on `ctx.proxy_opt.game_mode` (`"shared_health"`/`"local_health"`; the PvP local-health sub-mode is sent as separate bools).
5. **Adding a game setting** means touching four places: field in `GameSettings` plus a default in `DefaultSettings`, UI in `show_editor`, `state.try_ws_write_option("name", …)` in `on_ms_connection`, and reading `ctx.proxy_opt.name` in Lua. Per-player client-side knobs are Noita mod settings instead (`quant.ew/settings.lua`, read with `ModSettingGet("quant.ew.<id>")`).

Some mod settings do nothing: `entity_sync` ("every N frames"; replaced by time budgets in `616c3619`) and `rocks` (projectile cap) are never read anywhere. `chunk_target` was removed from settings.lua, but `init.lua:521` still reads it, gets nil and falls back to 24.

## 8. Where to look when adding a feature

| You want to… | Start here |
|---|---|
| Sync some gameplay state between players | new system dir `files/system/<x>/<x>.lua` returning a table with `on_*` hooks plus an RPC namespace; add `ctx.load_system("<x>")` in `init.lua:load_modules` (load order matters for RPC ids) |
| React to every spawned entity | `on_new_entity(arr)` hook (cost scales with entity spawn rate; keep it cheap) |
| Patch vanilla Lua/XML | `ModLuaFileAppend` / `ModTextFileSetContent` in the system file; look at `append/` dirs and `files/resource/` |
| Send something only the proxy needs | `net.proxy_send("key", "args")` + a match arm in `handle_message_to_proxy` (`net.rs:1319`) |
| Peer-to-peer native data (entities) | add a `RemoteDes` variant (`shared/src/des.rs:209`), send with `send_remotedes` in ewext, handle in `EntitySync::handle_remotedes` (`entity_sync.rs:378`) |
| Host-authoritative bookkeeping | proxy `NetMsg` variant (`net/messages.rs`) + handler in `handle_net_msg`, or a DES message (`DesToProxy`/`ProxyToDes`) |
| Terrain behaviour | `files/system/world_sync/`, `ewext/src/noita.rs` (encode), `ewext/src/noita/decode.rs`, `noita_proxy/src/net/world.rs` + `world/world_model*.rs` |
| A new proxy-side lobby/UI option | `app.rs`, `game_settings.rs`, `bookkeeping/settings.rs`, translations in `noita_proxy/assets/lang/` |
| Expose functionality to other mods | `files/api/ew_api.lua`, `ew_crosscalls.lua`, `extra_modules.lua`; example in `ew_api_example/` |
| Debug UI | `files/system/debug.lua` (`on_draw_debug_window(imgui)`, loaded when host enables `debug`) |

## 9. Building and testing

- `Justfile`: `build` (proxy), `build_ext` (ewext, cross target i686-pc-windows-gnu, nightly pinned in CI), `run`, `flamegraph`.
- Rust unit tests: `cargo test` in `noita_proxy/` (includes `world.rs` explosion/cut perf tests `:3141-3400`) and host-target tests in `ewext/` (the x86-only asm is stubbed off-target, `lib.rs:269`).
- Lua and ewext's in-game behaviour can only be checked in Noita.
