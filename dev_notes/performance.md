# Performance analysis: "much slower than singleplayer"

**Reported problem:** two players over Steam on different networks, with the user hosting. FPS is much worse than singleplayer. It gets worse with projectile-heavy wands and when the players are far apart, and long runs get hard to play.
Refs are from `dev-notes` @ `99674cda` (v1.6.8). This is static analysis only, because the game can't run here. The impact estimates are informed guesses; §8 says how to measure them.

## 0. Verdict up front

1. **The network does not block the game.** The slower PC doesn't cap the faster one (§5). Lag over the network shows up as rubber-banding or late terrain, not as low FPS.
2. **"Noita simulates both players' areas locally" is mostly refuted for terrain.** Nothing keeps the remote player's area loaded on your machine:
   - the `chunk_loader` (StreamingKeepAlive) child is commented out in the remote-player XML (`files/system/player/unmodified_base.xml:593`)
   - Lua world sync only sends ±3 chunks around **your own** player (`world_sync.lua:116`, `:215`)
   - the proxy drops chunks outside ±3 of your own position (`world.rs:510` `should_kill`)

   Each PC simulates its own neighbourhood's pixels, as in singleplayer.
3. What *is* duplicated on every PC is **every player's wand casting**. Remote shots are replayed locally with `np.UseItem`, with no distance cull (`net_handling.lua:176-243`). Every PC therefore runs gun.lua and simulates projectiles, explosions and particles for both players' wands. Explosive projectiles add host-only per-frame Lua work (`explosion_cuts`). Projectile-heavy wands cost roughly twice what they do in singleplayer on each machine, plus EW overhead.
4. The two settings most likely to explain "much slower than singleplayer" are **engine settings that EW changes**:
   - `GRID_FLEXIBLE_MAX_UPDATES` is forced off by default (mod setting `flex`, `init.lua:481-482`, `:527-531`; `settings.lua:281`). The pixel sim can no longer shed work under load.
   - The host's `STREAMING_CHUNK_TARGET` is forced to 24; vanilla is 12, per the old setting text in commit `94bd01bb` (`init.lua:519-525`). The user is the host.
   - In addition, the game log is on by default with instant flush (`enable_log` default true → `magic_numbers.xml`, `init.lua:38-42`).

   All three can be checked by the user without code changes (§7, A).
5. On top of that, EW adds bounded native work on the main thread. ewext entity sync can take ~5-6 ms/frame by design (§2.1); at 60 fps a frame is 16.7 ms. Some of this work is wasted when nobody is near you (§2.2). That is the main code-level explanation for "worse when far apart": each PC then owns all entities in its area.
6. A **dedicated server would not help** this slowdown (§9).

## 1. Per-frame Lua work (main thread)

Each frame runs `OnWorldPreUpdate` → `on_world_pre_update_inner` (`init.lua:498`) and `OnWorldPostUpdate` (`init.lua:663`).

| Work | Ref | Frequency | Scales with | Est. impact |
|---|---|---|---|---|
| `net.update()`: drain **all** inbound messages, bitser-decode RPCs, apply world chunks (native decode) and entity diffs (ewext) | `net.lua:166`, `lib.rs:320` | every frame, **unbounded** | inbound traffic | low on average; **spikes** after a network hitch, because a backlog is applied in one frame |
| New-entity scan `last_n+1..EntitiesGetMaxID()` (alive check, HomingComponent lookup) and `on_new_entity(arr)` fan-out | `init.lua:557-586` | every frame | **entity spawn rate** (projectiles, particles-as-entities) | medium with projectile wands |
| `on_new_entity` consumers: `uniq_flags` (tags, root, filename, PositionSeed, transform), `orb_sync` (OrbComponent, filename, AbilityComponent), `explosion_cuts` (host), `telekenisis`, `ewext.module_on_new_entity`, `pvp` | `uniq_flags.lua:20`, `orb_sync.lua:65`, `explosion_cuts.lua:173`, `telekenisis.lua:87`, `ewext_init.lua:112` | per new entity | spawn rate × ~15-25 engine calls | medium (a bullet-hose wand plus its replay on the other PC can spawn 100s of entities/s) |
| `explosion_cuts.on_world_update` (**host only**): for every tracked explosive or cell-eater entity, every frame, ~12 `ComponentObjectGetValue2`/`ComponentGetValue2` calls in `update()`; string building and `proxy_send` per death | `explosion_cuts.lua:113-150`, `:181-235` | every frame | live explosive projectiles, **both players'** (the remote ones are replayed locally) | **medium-high on host with bomb/explosive wands**; matches "user hosts, worse with projectiles" |
| `OnProjectileFired` per projectile: hooks (ewext lock, polymorph), seed-chain tables, `EntityGetComponent(LuaComponent)` loop with string compares, `EntityGetFilename`, tag checks; for remote shooters a second LuaComponent loop plus lifetime/velocity fps scaling | `init.lua:193-339` | per projectile | projectiles of both players | low-medium |
| `player_sync`: serialize inputs/position, unreliable RPC every frame; cosmetics/children every 32 frames | `player_sync.lua:181` | every frame | players | low |
| `world_sync.on_world_update`: `ModSettingGet` every frame, then `encode_area` of 1-4 chunks (128×128) in Rust, `ffi.string` copy (up to ~82 KB), `proxy_bin_send` | `world_sync.lua:215-260`, `:100-113` | ~1.3 chunks/frame average at interval 4 | constant | low (Rust encode); the Lua string copy and GC are the visible part |
| `player_arrows` GUI and `ModSettingGet` every frame; `proxy_info` cam_pos string every 4 frames; `game_effect_sync`/`effect_data_sync` every 15 frames; `worms` scans every `enemy` every 10 frames | `player_arrows.lua:29`, `proxy_info.lua:5`, `worms.lua:22` | — | — | low |
| Lua GC churn from string concatenation (`cam_pos`, explosion args), `bitser.dumps` per RPC, per-frame tables | various | — | — | low-medium, shows as periodic GC hitches |

Most per-frame Lua is already gated with `% N`. The Lua costs that scale badly are the ones driven by **entity spawn rate** and the **host's explosion tracking**.

## 2. ewext entity sync (Rust, main thread)

`EntitySync::on_world_update` (`ewext/src/modules/entity_sync.rs:617`) runs every frame from `ewext_init.lua:107`. Its time budgets are all measured from the start of the call:

| Phase | Budget | Ref |
|---|---|---|
| `track_and_upload_entity` loop over newly tracked entities | stops at 2 ms | `entity_sync.rs:678-688` |
| spawning remote entities | 1 ms | `diff_model.rs:1273` |
| `update_tracked_entities`: diff every entity **you own** against last state (positions, hp, anims, effects, wands, limbs, phys bodies…) | stops at 3 ms | `diff_model.rs:1281`, `:1575` |
| `apply_entities` per remote peer: apply diffs to remote copies | `5000 µs − elapsed`, floor 1 ms per peer | `diff_model.rs:2155-2162`, `entity_sync.rs:790-830` |

**Impact: high.** On a busy frame ewext can spend about 5-6 ms on the main thread, more than a third of a 60 fps frame. That is on top of Noita's own work.

### 2.1 Why being far apart makes it worse
- When the players are close, the DES splits authority: entities near the other player's camera are theirs, and you only apply cheaper updates.
- When they are far apart, **each PC owns every entity around it**. `update_tracked_entities` then walks all of them every frame, up to its 3 ms cap.
- Every enemy-fired projectile is serialized (`serialize_entity`) in `on_projectile_fired` (`entity_sync.rs:911-966`).

### 2.2 Wasted work when nobody is interested
When no peer is within `INTEREST_REQUEST_RADIUS` (1024 px, `shared/src/des.rs:11`), all of this still happens:
- `clear_buffer` still bitcode-encodes `EntityInit`/`EntityUpdate` and writes them to the proxy with `Destination::Peers([])` (`entity_sync.rs:142-189`, `send_remotedes_ret` `:983`). The proxy then drops them (`net.rs:1259-1266`).
- Enemy projectiles are still serialized, then sent to an empty peer list (`entity_sync.rs:731-753`).
- `DeadEntities` go to all *non*-interested peers, which append them to their `spawn_once` list (`entity_sync.rs:755-771`, handler at `:462`).

### 2.3 Long-run growth
The `spawn_once` list grows without bound while the players are apart (comment at `entity_sync.rs:206-209`). Only `len/20` entries are scanned per frame, so the steady cost is small. When a player walks into the other player's old area, though, it replays enemy spawns and kills there (`EntityID::load` + `inflict_damage`), and that can spike.

## 3. Projectile and wand sync

- **Player shots** are not position-synced. The shooter sends a reliable `fire` RPC per cast (`init.lua:177`, `:640-655`), and every other PC replays the cast through `np.UseItem` on the remote player's copy (`net_handling.lua:176-243`). This costs:
  - a full gun.lua evaluation (expensive for big multicast/trigger wands)
  - all resulting projectiles, explosions, particles and terrain changes, simulated locally

  There is **no distance check**, so a far-away teammate's shots are simulated on your PC too, in an area your PC hasn't loaded. Noita's behaviour for projectiles in unloaded chunks (no collisions, so they may live out their full lifetime; `lifetime = -1` projectiles such as `rock.xml` and `propane_tank.xml` may never die, see the comment at `init.lua:165-168`) is **not verifiable here**. It is a plausible source of entity build-up during far-apart fights; the in-game check is in §8.
- The 12 heavy projectile types in `entity_sync_helper.lua:125-142` (rocks, bombs, black holes…) are additionally position-synced through ewext (`init.lua:297-301` → `sync_projectile`, `entity_sync.rs:528`).
- The `rocks` mod setting ("max amount of proj to be synced", `settings.lua:344`) is **not read anywhere**, so it does nothing.
- **Enemy shots** are serialized by the authority and sent as `RemoteDes::Projectiles` (see §2).

**Impact:** high for projectile-heavy play, but most of it is inherent to the replay design. Each PC pays for both players' wands.

## 4. World pixel sync costs

- **Encode (sender):** Rust `encode_area` (`ewext/src/noita.rs:91`). Around 1.3 chunks of 16 K pixels per frame at the default interval of 4 (`world_sync.lua:116-213`). Cheap.
- **Decode (receiver):** native by default (`world_sync.lua:21-24` → `ewext/src/noita/decode.rs:340`). The old per-pixel Lua path is the fallback (`world_sync.lua:289-293`). Decode only touches chunks loaded locally, and chunk deltas only flow when another player **listens** on your chunks, i.e. when you are near each other (`world.rs:338-372`, `:437-460`).
- **When the players are far apart there is no pixel traffic between them**; each is the sole authority of its own chunks. Far-apart play adds only:
  - authority request and relinquish traffic to the host on chunk enter/leave (`world.rs:521-604`)
  - the host's `chunk_storage` (all relinquished chunks of the run, never pruned; `world.rs:873`, `:905`)
  - host-side explosion recomputation over that storage (`world.rs:1721+`). This runs on the **proxy thread**, not in the game.
- **Proxy CPU per chunk update:** `apply_noita_update` diff into `outbound_model` and `get_chunk_delta` per listener, with lz4+bitcode per send (`net.rs:306-331`; `send` also clones the encoded buffer needlessly, `net.rs:312-313`).
- **Minimap thread:** wakes every 16 ms and runs `create_image` for every stored or received chunk, **even though the map is disabled by default** (`no_chunkmap`/`no_chunkmap_to_players` default true, `net.rs:290-291`; the thread at `world.rs:236-255` doesn't check the flags).

**Impact on game FPS:** low. On the host it costs some CPU on other cores (proxy main thread, map thread, Steam, VoIP threads; VoIP is on by default, `audio_settings.rs:51`). That only matters if the host CPU has few cores.

## 5. Does the game ever wait for the network? (No.)

- Lua → proxy: `ewext.netmanager_send` is a `BufWriter` (256 KB) `write_all` (`message_socket.rs:70`, `:102`). It is flushed once per frame (`net.lua:174`). It can only block if the proxy's **reader thread** stops reading, because the kernel buffer then fills. That thread does nothing but read into an unbounded channel (`message_socket.rs:46-63`), so it doesn't happen in practice. Write timeout is 10 s.
- Proxy → Lua: `try_recv`, non-blocking (`message_socket.rs:91`, `lib.rs:320`). Only the initial `netmanager_connect` blocks (`lib.rs:294`).
- No frame lockstep, no ack wait, no host frame barrier. Each game runs at its own speed. The mod even rescales remote projectile lifetimes and velocities by the fps ratio (`init.lua:309-322`, `:341-356`, `util.fps_ratio` `util.lua:435`), which confirms that the games run unsynchronised.
- The proxy loop has an 8 ms minimum period (`net.rs:665-669`), and Steam reliable messages can back up (`steam_networking.rs:394-420`, no `SendRate*` config). Both add **latency**, not frame time.
- **Conclusion:** the slower PC does not cap the faster one. A slow peer's player and its owned enemies just update less smoothly on your screen.

## 6. Message sizes and frequency (per player, steady state)

| Stream | Rate | Size |
|---|---|---|
| `player_update` RPC (unreliable) | every frame | ~100-200 B |
| `cam_pos` → proxy → `PlayerPosition` broadcast (**reliable**) | every 4 frames | small |
| entity `InterestRequest`/`CameraPos` | every 5 frames | small |
| entity diffs `EntityUpdate` (reliable) | every frame when near | ~KBs when many enemies |
| world `ChunkPacket` deltas | when near and terrain changes | up to tens of KB |
| `fire` RPC (reliable) | per cast | ~100 B + rng list |
| VoIP `AudioData` (reliable) | when talking | ~opus frames |

All of this fits comfortably in Steam's default rate, but bursts (explosions near each other mean big chunk deltas, plus many entity inits) can hit `LimitExceeded` and the backlog. Expect rubber-banding, not FPS loss.

## 7. Optimization candidates, ranked by impact × safety

Legend: **[user]** = no code change; **[build/tests]** = can be verified by build and unit tests only (no game needed for correctness, though the speedup still needs an in-game check); **[game]** = needs in-game testing for correctness.

### A. Try first, no code needed
1. **Turn on the `flexible updates` mod setting** (`settings.lua:281`, runtime scope, applied by `init.lua:527-531`). **[user]**
   - EW sets `GRID_FLEXIBLE_MAX_UPDATES` from this setting, which defaults to false.
   - I believe the vanilla magic number is 1 (lets the pixel sim reduce its update work under load). Check `data/magic_numbers.xml` in the Noita install.
   - EW's own `end_fight.lua:197` sets it to 1 "to fix lag".
   - **Possibly the single biggest gap vs. singleplayer.** The risk is the "buggy" note in the setting description (probably more terrain desync between peers).
2. **Turn off `enable log`** (`settings.lua:309`; new-game scope). The default loads `magic_numbers.xml` with `DEBUG_LOG_INSTANT_FLUSH=1`, `DEBUG_LUA_REPORT_SLOW_SCRIPTS=1`, `DEBUG_LOG_STD_COUT=1`. A flush on every log line is costly whenever anything spams the log (ewext errors print a full backtrace per error, `lib.rs:537-544`). **[user]**
3. **Check `logger.txt` for repeating errors.** An error inside an every-frame hook costs `Backtrace::force_capture`, GamePrint and an instant-flushed log write every frame. **[user]**
4. **Disable VoIP** in the proxy if it isn't used. This frees host CPU on other cores. **[user]**

### B. Code changes
| # | Change | Where | Impact | Safety | Verify |
|---|---|---|---|---|---|
| 1 | Host `STREAMING_CHUNK_TARGET`: stop forcing 24 (vanilla 12). It was added in 2024 because "host must load enemies for clients to render" (commit `56533c54`), which the current per-peer DES architecture makes obsolete. Make it a setting again, or drop it. | `init.lua:519-525` | medium-high on host (fewer resident chunks and fewer live off-screen entities) | medium (check enemies and items still sync at range) | [game] |
| 2 | Fix the Lua perf instrumentation: `is_measure_perf_enabled` reads `ctx.proxy_opt.log_performance`, which the proxy never sends. Use `ModSettingGet("quant.ew.log_performance")` at load. That turns on the per-hook timing that already exists (`ctx.lua:34-71`). | `ctx.lua:34-37` | none directly; **makes everything else measurable** | very high | [build/tests] trivially; output in-game |
| 3 | Skip entity-sync sends and serialization when no peer is interested: early-out in `clear_buffer`/`send_remotedes_ret` when `Destination::Peers(v)` is empty, and skip `serialize_entity` in `on_projectile_fired` when `interest_tracker` is empty | `entity_sync.rs:142-189`, `:731-753`, `:911-966`, `:983` | medium when far apart (removes encode + socket + proxy decode per frame; serialize per enemy shot) | high (the proxy already drops these; `make_init` on new interest sends full state) | [build/tests] + game smoke test |
| 4 | `explosion_cuts`: read the explosion config (`ComponentObjectGetValue2` ×9) **once** when the entity is first seen, and only refresh position per frame. Build the arg strings only on death. | `explosion_cuts.lua:113-150`, `:181-235` | medium on host with explosive wands | high (radius/config don't change in flight for almost all projectiles; keep the per-frame re-read for entities whose `config_explosion` scripts mutate it) | [game] |
| 5 | Lower the ewext frame budgets (5 ms apply, 3 ms diff, 2 ms track) or make them a mod setting; or diff owned entities every 2nd frame when no peer is interested (what the dead `entity_sync` setting used to do, `616c3619`) | `diff_model.rs:2155`, `:1575`, `entity_sync.rs:684` | high ceiling (directly caps up to ~5-6 ms/frame) | medium (less smooth remote enemies; authority-transfer logic lives in `update_entity`, so don't skip that part) | unit tests exist for the budget fn (`diff_model.rs:3161-3195`) [build/tests] + [game] |
| 6 | Budget inbound processing in `net.update()`: cap messages or time per frame and leave the rest queued, so a post-hitch backlog doesn't land in one frame | `net.lua:166-175`, `lib.rs:320` | medium (stutter after lag spikes) | medium (ordering is kept if you just stop draining; the Rust channel buffers) | [game] |
| 7 | `on_new_entity` fan-out: merge the per-entity checks of `uniq_flags`/`orb_sync`/main scan into one pass, cache `EntityGetFilename` once, early-out on `projectile` tag before filename lookups | `init.lua:557-586`, `uniq_flags.lua:20`, `orb_sync.lua:65` | low-medium with projectile spam | high | [game] |
| 8 | Remote-shot distance cull: if the remote shooter is beyond some radius (e.g. > 2 screens, outside your loaded area), skip `np.UseItem` replay, or replay without spawning projectiles | `net_handling.lua:176` | potentially high for far-apart combat | **low**: shots can affect shared state (terrain via the shooter's world authority is fine, but polymorph, homing, perks with global effects, mana/charge state of the replayed wand, the seed chain in `init.lua:228-264`) | [game] heavy testing |
| 9 | Minimap thread: skip `create_image` when `no_chunkmap` is set; prune `chunk_storage`/`spawn_once` by world_num or age | `world.rs:236-255`, `entity_sync.rs:191` | low (proxy CPU and memory, long runs) | high | [build/tests] |
| 10 | Remove dead settings `entity_sync`, `rocks` (or wire them up) so users don't tune knobs that do nothing | `settings.lua:330`, `:~345` | none (UX) | very high | [build/tests] |
| 11 | Steam: set `SendRateMin/Max` and `SendBufferSize` explicitly on the connections | `steam_networking.rs` (connection setup) | latency and rubber-band only | medium | [game] |

Ranking by impact × safety: **A1, A2, B2, B3, B4, B1, B5, B6, B7, B9, B11, B8.**
B2 comes first among the code changes because without it every other number is a guess.

## 8. How to measure before changing anything

1. In Noita mod settings, turn on `log_performance`. ewext then prints `[t0..tn]` µs per phase every frame (`entity_sync.rs:904-907`). Once B2 is in, the Lua per-hook timings print as well.
2. Compare FPS with `flexible updates` on vs. off, and `enable log` on vs. off (A1/A2).
3. Far-apart test:
   - with the `debug` game setting, the debug window can show `EntitiesGetMaxID` growth
   - or call `EntityGetInRadius` at the remote player's position on the host: do the replayed projectiles pile up there?
   - compare host FPS while the other player fights far away vs. idles far away. If FPS drops only while they fight, the shot replay (§3) is the cause. If it drops while they idle too, look at entity ownership (§2) and the host chunk target (B1).
4. Proxy-side CPU: `just flamegraph` (Justfile) on the proxy. The `world.rs` perf tests (`:3141-3400`) cover explosion cuts.

## 9. Would a dedicated server (#313) help?

**Not for this slowdown.**
- In this architecture the "server" side (proxy `NetManager`, chunk authority bookkeeping, `chunk_storage`, DES, flags, explosion cut computation) is a small amount of CPU on **other threads/processes**. It never blocks Noita (§5).
- Every player still has to run Noita locally, simulating their own area and replaying everyone's wands.
- A headless proxy-only host would remove only:
  - the host proxy's CPU from the user's PC (small)
  - possibly the host-only Lua work (`explosion_cuts`, `on_world_update_host` systems), but only if those were redesigned, because they currently need a host *Noita* instance
- It adds a network hop unless the server is better placed than the players.
- Hosted Noita simulation on a server isn't possible (no headless Noita), so the server can't take over simulating the far-away player's area either.

The FPS levers are local: the engine settings (§7 A), ewext budgets and wasted work, and the cost of the shot replay.
