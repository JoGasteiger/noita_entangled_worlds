# Entangled Worlds: bug report research (2026-12-04)

This catalogues real bug reports, mostly from the last ~12 months, and checks each one against our clone (upstream `IntQuant/noita_entangled_worlds` at v1.6.8, last commit 2026-10-20).

**Sources**
- GitHub issues and comments. About 65 issues were read in full.
- Merged PRs and the commit log.
- Steam community threads, via a web agent. Reddit could not be fetched: both www and old.reddit refused, and the mirrors returned 429.
- Active forks.

**Key context**
- Nearly all fix work in 2026 came from one contributor, rdeaton, in an 8-PR series (#506–#513, v1.6.5, 2026-09-11) plus v1.6.7 (2026-10-20). Most issues filed **before Sep 2026** need to be re-checked against ≥1.6.5.
- Upstream maintainers say they have limited time (#385). bgkillas says most crashes are "physics colliding with self" or ewext (Rust), not Lua.
- **Two forks have significant unmerged work** that targets several of our symptoms. Both are worth reading before writing our own fixes; see the "Forks" section. They are unreviewed, and at least one looks heavily machine-generated.

**Fix-promise rating** means: how likely a code-only fix is, without running the game. H = high, M = medium, L = low.

**Status values**
- *open*: no matching fix found.
- *likely fixed by X*: a commit after the report addresses the described mechanism.
- *unclear*: neither applies.

Anything marked **(guess)** is my hypothesis and not verified.

---

## 1. World / terrain sync

| Issue | Date | Symptom | Repro / details | Status | Fix |
|---|---|---|---|---|---|
| **User report**, #444 comment, Steam | 2025-11 → now | Destroyed terrain reappears for the other player / "rebuilds itself" | #444: "chunks of the map another player has destroyed will re-appear partially for another player". | **Likely mostly fixed by `87de4066`** (v1.6.5), "write inbound deltas as deltas, not whole chunks". Before that commit, every inbound delta re-asserted the whole 128×128 chunk from the authority's cached view, which refilled craters. `bd3a0a50` (v1.6.5) fixed lost deltas on authority change, but only with ≥3 peers. **Remaining case:** the localh0st fork v1.6.11 also fixes "destroyed terrain (soft dirt) respawning on a peer until rejoin": on an `Authority→Listening` transfer the `inbound_model` was not seeded with the handed-off chunk_data. That fix is **not upstream**. If the user sees this on 1.6.8, this is the prime suspect. | H. `noita_proxy/src/net/world.rs` authority-transfer path; unit tests exist (`world.rs` ~L2500+). |
| #521 | 2026-09-28 | Thrown firecracker trajectory differs between peers; the guest passes through a wall, then gets stuck when "the host's map data" arrives | Guest had the explosion-without-wand perk. | open. Probably a terrain-desync symptom (guest's local terrain ≠ authority's). | M |
| #488 | 2026-05-17 | Earthquake-effect wand causes severe world desync | bgkillas: "expected". | open (won't fix?). Earthquake makes mass falling sand/physics. | L |
| #520 | 2026-09-28 | Teleportation Field disappears for the host but persists and works for the guest | — | open. Entity lifetime not synced. | M |
| #477 | 2026-04-08 | Enemies don't spawn in some biomes (empty desert, snow chasms) | Filed by IntQuant himself. | open | M |
| #491 | 2026-06-14 | In-world wands (pedestals, chests, shops) differ from singleplayer on the same seed, even beyond the intentionally randomized loadout | Seed 236304027, wand left of the first entrance. | open. Low impact. | M |
| #20 (old) | 2024 | HM collapse not synced; a client suffocated in invisible terrain after the host left | Background for section 3. | closed by disabling the collapse entirely (`6f876660`). | — |

## 2. Entity / item sync

| Issue | Date | Symptom | Repro / details | Status | Fix |
|---|---|---|---|---|---|
| **User report**, #442, #411, #408, #398, #409, #417 comment | 2025-07 → 2026-07 | Dropped or thrown wand / potion / tablet becomes **invisible for one player** (sometimes both); the other player picks it up and re-drops it and it reappears | "~30–50% of drops" (#442, #411) vs "1 in dozens" (#442 comment, laggy friend). Throwing the same item many times in a row reproduces it (#411). Started with 1.6.0's entity cache (#398). | **Likely largely fixed by `d205c210`** (v1.6.5), "stop a dropped item being taken from the player who dropped it". An operator-precedence bug (`a && b \|\| c`) plus `item_in_entity_inventory` misfiring on loose items made peers steal ownership of freshly dropped items and kill the owner's copy. Related commits: `148b1e6c`, `f3d386f3`, `f1d3072e`, the #509 cache rework, and `b6a04dc6` (reliable Steam sends were silently dropped on LimitExceeded, losing entity removals and authority handovers). No reports after 2026-09-11. If the user still sees invisible wands on 1.6.8, collect `ew_log`/noita logs and check DES authority handover (`ewext/src/modules/entity_sync/diff_model.rs`). | M (residual) |
| #493 | 2026-07-15 | After continuing a saved run, wands/items/monsters are gone (terrain kept) | Comment: happens with **IP hosting** after backing out and creating a new server. DES storage writes fine and the tree loads the right count, but no entities spawn. Nov 2026: another IP-host group confirms; "host vibecoded a fix", details unknown. | open. `#514` (versioned save dir) may have changed behaviour; not verified. | M–H. Compare the Steam vs IP self-join path in `noita_proxy/src/net/des.rs` / DES init. |
| #533 | 2026-12-02 | Orb count drifts between players until a mod restart, which then drops the missing orbs onto the player; can break the NG+ / 33-orb endings | — | open. **(guess)** In `quant.ew/files/system/orb_sync/orb_sync.lua`, `actual_orbs_update` adds an orb id to the session-local `spawned_orbs` as soon as it spawns a pickup entity at the player. If that entity is never actually picked up (unloaded, player dead/notplayer, etc.) it is never retried, and a restart clears `spawned_orbs`. That matches the report exactly. | **H.** Small Lua file; retry when `orbs_found_thisrun` still lacks the id after N seconds. |
| #522, #518 | 2026-09 | Alternate local health: heart item deleted when the carrier dies or polymorphs; revive leaves a body-less player | — | #518 closed; fixed by `#528`/`3b2dbd72` (v1.6.7) per a reporter. #522 open. | M |
| #501 | 2026-07-25 | Picking up a friend polymorphed into a potion mimic: can't throw them, they respawn as a fresh character | — | open | M |
| #436 | 2025-10 | Polymorph immunity (mods / eating a poly-mage corpse) → death fails: immortal player, wands deleted | Long dev thread. | **Fixed by PR #484** (k-Knight, 2026-04-27, serialize/deserialize instead of a poly effect) but still open. Likely closable. | — |
| #403, #445, #472 | 2025-06 → 2026-03 | "Invincible" enemies (HP rolls back to millions) | Desync where one peer killed the entity and the other missed the kill packet. | **Closed: fixed in 1.6.5** (`7ae8d0d6`, `b03bd561`, `334fdb21`, `#515`). | — |
| #423 | 2025-08 → 2026-05 | Kivi (sky boss) sets its HP to 12 and instakills the nearest player | Confirmed by 3 people. | open. `quant.ew/files/system/kivi_patch/` exists. | M–H |
| #466, #351, #379 | 2025-03 → 2026-08 | Kolmi invulnerable / fight doesn't start when a non-host picks up the sampo | Workaround: host picks it up, or the "give host sampo" option. | **Likely fixed by `07031c82` / `431841c5` / `d3001d7c`** (v1.6.5). #466 still open, with its last report before the fix. | — |
| #440 | 2025-10 | Sun stone never becomes the Sun Egg | 3 runs. | open | M |
| #417, #409 | 2025-07 → 11 | Tower portal (and coral chest) exists for only one player | Workaround: short tether on the host. | open; related to #402 (sync meditation cube portal spawn). | M |
| #430 | 2025-09 | Null shot + Omega sawblade doesn't hurt the caster but kills allies | — | open | M |
| #395, #393, #397 | 2025-06 | bgkillas TODOs: end-room statues, notplayer summon egg, heal damage numbers | — | open | H (small) |

## 3. Holy Mountain

| Issue | Date | Symptom | Repro / details | Status | Fix |
|---|---|---|---|---|---|
| **User report**: AFK ~45 min in HM → heavy lag → crash on moving; on reload the HM was erased and they fell into the level | — | — | No GitHub or Steam report matches this exact case. The closest are the vanilla Steam threads below and #447/#387 (crash loops tied to long runs and Homunculus). | open / unreported | L–M |
| Steam [3397427506586622235](https://steamcommunity.com/app/881100/discussions/0/3397427506586622235/) (2024) and [3129415222169902364](https://steamcommunity.com/app/881100/discussions/1/3129415222169902364/) (2021) | vanilla | A crash or kill during play, then reloading the autosave, can make an HM vanish (only the background remains); the HM pixel scene isn't reloaded | Repro: kill the process and reload, 1–5 cycles. **Workaround:** delete `save00/world/world_pixel_scenes.bin` to restore missing HMs. | Vanilla bug | — |

The "HM erased" half of the user's report is very likely this vanilla crash/reload bug, with EW causing the crash. Two EW-side aggravators **(guess)**:

1. The proxy saves `chunk_storage` only in `Drop for WorldManager` (`noita_proxy/src/net/world.rs` ~L2415), and the stored chunks can be stale. Stooberton's fork has "save the newest copy of live chunks when the host quits" and "do not hand out a stale stored chunk after its authority left".
2. After a reload, world sync may push an "air" snapshot of the HM chunks that was recorded while the pixel scene wasn't there.

The **lag** half could come from:
- unbounded growth of something while idle;
- the Steam reliable backlog (`b6a04dc6` now kicks after 30 s);
- or the other player being far away, so two active regions are simulated and synced.

Get a `noita_proxy` log and the noita log from the next occurrence.

| Issue | Date | Symptom | Repro / details | Status | Fix |
|---|---|---|---|---|---|
| **User report**: HM breaks inconsistently when a player leaves (wand tinkering disabled for the leaving player, etc.) | — | — | No direct report. **(analysis)** `quant.ew/data/scripts/buildings/workshop_exit.lua` replaces the vanilla exit trigger. On the **local** player's crossing it kills the nearest `workshop` entities (wand-edit zones), the `temple_areachecker`s, and sets `TEMPLE_COLLAPSED_<id>` / the temple active flag **only in that player's game**. The physical collapse is disabled (`6f876660`, "very lazily dont collapse mountain to prevent annoying desync"). So the leaver loses tinkering while the stayer keeps it. Nothing is synced: flags, areacheckers (which spawn the HM-exit portal and the "angered the gods" checks), or the workshop kill. If the leaver comes back, their HM is half-dead. | open (design gap) | **H** for a consistent policy: e.g. sync the "HM exited" event via RPC, or keep the workshop alive until all players have left. The localh0st fork v1.6.27 added an opt-in "Hold HM collapse until last player exits"; v1.6.14 a toggle to share Tinker-with-Wands-Everywhere. |
| #495, #461 | 2026-07 → 09 | HM shop's upper-row brick shelf (`shop_second_row.png` pixel scene) partly or entirely missing; spells fall into one row | Comment pinpoints `temple_altar.lua:173` `LoadPixelScene(shop_second_row.png)` and material `templebrick_noedge_static`. | open upstream. localh0st fork v1.6.11 syncs that `LoadPixelScene` across peers and waits on `DoesWorldExistAt` with larger bounds. | **H** |
| #444, #400 | 2025-06 → 11 | Shop items fall through the HM floor when players arrive at different times | Reporter's guess: items spawn before the HM terrain exists for the authority peer. | **Likely fixed by `ee1ccc25`** (v1.6.5), which holds synced items' gravity until `DoesWorldExistAt`. #400 is closed, #444 still open. | — |
| #415 | 2025-07 → 2026-11-26 | Local health alternate: the spectator's camera gets stuck in the temple and revive becomes impossible, run lost | Still reported 2026-11-26 (on post-1.6.7 builds). | open | M |
| #338 | 2025-02 | Revive glitches if the corpse is in hand rather than inventory | bgkillas: won't fix soon. | open | M |
| #457 | 2025-12 | Request: per-player HM shops | — | feature | M |

## 4. Performance

| Issue | Date | Symptom | Repro / details | Status | Fix |
|---|---|---|---|---|---|
| **User report**, #362, #425, #465, #469, Steam thread [689746847361678906](https://steamcommunity.com/app/881100/discussions/0/689746847361678906/) (Jan 2026), #313 | 2025-04 → 2026-02 | Much slower than singleplayer, worse with heavy projectile wands and when players are far apart. Disconnects when far apart (#362). The host is slow in boss fights (#425). LocQ (proxy queue) drops (#469). | #362: lag in the desert or with powerful wands disconnects a player, who can't rejoin until the other player goes back to where they were. Steam thread: latency "barely tolerable" even in the same region. | **Partly addressed in 2026:** `#507` hot-loop perf, `#508` lukki/homunculus scan cache, `a8e5292c` Nagle off, `5e330182`; `#527`/`c3302c49` native Rust world decode on by default (">3× perf", v1.6.7); `#529`/`d522fe8d` explosion budget dropped; `#515` reliable queueing + kicking laggards. **Not addressed upstream:** per-projectile sync cost (`OnProjectileFired`, `ewext.sync_projectile`). The localh0st fork v1.6.16 caps `sync_projectile` at 16/frame, merges duplicate LuaComponent scans, and adds an option to drop teammate projectile particles. **Far apart** = two simulated areas, each player authority for their chunks, so double the world-sync traffic. That is inherent to the architecture. | M. Profiling needs the game, but projectile-burst capping and Lua-side scans are code-only candidates. |
| #366, #373, #348, #360, #331 | 2025 | Periodic freezes, microlags on falling, seed-specific lag, flask slideshow | — | closed as "maybe better" by bgkillas (2025-06). | — |
| #475 | 2026-04 | Chunkmap display implemented suboptimally (IntQuant) | — | open | H (small) |

## 5. Crashes

| Issue | Date | Symptom | Repro / details | Status | Fix |
|---|---|---|---|---|---|
| **#387, #462, #447, #427, #433** (one cluster) | 2025-06 → **2026-11-02** | Random crashes that escalate into "crash on load whenever the friend joins"; the run is unrecoverable | Common log signature: `Lua error - PhysicsBodyIDGetTransform: couldn't find body with id: 2147483647` from `module_on_world_update` (ewext), plus `LoadSpriteTo() data/temp/temp_gun.png` ×3 and `slot empty, requesting items`, then a native access violation **0xC0000005 at noita.exe+0x4df60–0x4dfa0** (11 crashes, quant.ew 1.6.8 only, 2026-11-02). **Homunculus perk** appears in #387, #447 and #462; several users say blacklisting Homunculus fixed it. #447 workaround: each player alone walks to the next HM, then both rejoin. #462: deep parallel worlds, and players' `player.xml` diverging (negative damage multipliers from the weakness exploit). #433: proxy `os error 10054` (game side died). | **open, still occurs on 1.6.8.** `2147483647` is Noita's invalid-body sentinel (i32::MAX). `ewext/src/modules/entity_sync/diff_model.rs` `collect_phys_info` (~L1673) and the `set_transform` callers (~L1119, ~L2008) don't filter it. The localh0st fork v1.6.18 guards exactly this sentinel and negative IDs. The Lua error alone is probably not the native crash; bgkillas suggests physics bodies spawned overlapping. Homunculus link: `quant.ew/files/system/homunculus/`, `data/scripts/perks/homunculus_check_biome.lua` (spawns homunculi per biome check, possibly per player). | Sentinel guard **H** (trivial). Root-cause native crash **L–M** (needs a minidump). Homunculus duplication worth reading (**M**). |
| #449 | 2025-11 | Crash when hovering any wand ("no image") | Client lost progress on rejoin. | open | L |
| #412 | 2025-07 | Crash, possibly fork bomb | Log only. | open | L |
| #524, #435 comment | 2026-10 | Client progress (wands/perks/HP) rolls back after a crash or rejoin | — | open. localh0st fork added "crash backups" (`player_backup.dat`) in v1.6.16–1.6.23. | M |

## 6. Game-mode specific (local health, PvP, etc.)

| Issue | Date | Symptom | Status | Fix |
|---|---|---|---|---|
| #443 | 2025-11 | Random instant "holy" death after a "polymorphed" message, in and after leaving the Work (upper) | open | M |
| #381, #355 | 2025 | Dying while polymorphed (+ saving grace) → stuck at 1 HP / duplicated UI | open; maybe touched by #484. | M |
| #454 | 2025-11 | Request: grace time before the end fight (PvP) | feature | H |
| #407 | 2025-07 | Request: revive HP % | localh0st fork has it. | H |
| #363 | 2025-04 | Character mods overridden by EW cosmetics; other players show the default sprite | open. Workaround: move `player_cosmetics.lua`. | M |

## 7. Proxy / launcher / platform

These are low priority for our 2-player Steam setup.

| Issue | Symptom |
|---|---|
| #526, #532 | No launch command / bypass the launcher. |
| #504, #354 | Steam path detection: other disk, snap. |
| #480, #456, #455, #421, #386, #376 | macOS / Wine. |
| #439, #502 | NixOS. |
| #438, #476 | GOG / non-Steam. |
| #453 | IP and port settings not applied. |
| #384 | Proxy breaks audio on Linux. |
| #205 | Reconnect after a network drop. The localh0st fork v1.6.23 has "disconnect resilience". |
| #418, #420 | Misc. |
| CachyOS forum | Nettle assertion on Steam networking init after a system update (2026-05). Not EW code. |

## 8. Feature requests (user-relevant)

| Issue | Request | Notes | Fix |
|---|---|---|---|
| **#290** (2024-12, IntQuant) | Pause when everyone is paused | No implementation. `ctx.is_paused` exists in `quant.ew/files/core/ctx.lua` (local pause state). A comment proposes a pause poll. | M. Needs an RPC for pause state plus a way to actually halt simulation; vanilla pause is local only. |
| **Rebindable spectator keys** | — | **Mostly already exists.** Mod settings `rebind_lspectate` / `rspectate` / `sspectate` / `mspectate` (`quant.ew/settings.lua` L116–150). **Still hard-coded:** key 43 (Tab) for opening a spectated player's inventory, at `quant.ew/files/system/spectate/spectate.lua:412` and `notplayer_ai.lua:1587`. | H (trivial) |
| **#313** (2025-01) | Dedicated server | IntQuant: CLI-mode proxy is almost a dedicated server, but some logic needs a host Noita instance. | L |
| #448, #218, #457 | Enemy-possession mode, push perk, per-player shops | — | — |

---

## Forks with unmerged fixes (read before reimplementing)

**localh0st-/noita_entangled_worlds**
- 57 commits ahead, v1.6.9–v1.6.31, all released 2026-11-28 → 12-03. 0 stars; the pace and notes look heavily AI-generated.
- Relevant items:
  - v1.6.9: terrain pop-in, chunk discovery.
  - v1.6.10: world sync cadence, HM statue physics.
  - v1.6.11: HM shelf pixel-scene sync; the terrain respawn fix on authority transfer.
  - v1.6.16: projectile burst cap, crash backups.
  - v1.6.18: `PhysicsBodyIDGetTransform` sentinel guard; stale `ew_immortal` cleanup.
  - v1.6.27: hold HM collapse until the last player leaves.

**Stooberton/noita_entangled_worlds**, branch `audit-fixes`
- 128 commits ahead, 2026-11-22 → 25.
- World-model fixes:
  - "do not hand out a stale stored chunk after its authority left"
  - "save the newest copy of live chunks when the host quits"
  - "end chunk transfers that get no answer"
  - "convert the stored chunks when the game converts a material"
  - "give up all chunks when the local game disconnects"
- DES fixes:
  - "release an entity whose world streamed out instead of deleting it"
  - "track the wand a tracked enemy drops on death"
  - "remove a grabbed item from the proxy's storage ourselves"
- Plus several Lua perf commits.

**rdeaton** (the upstream contributor) has nothing beyond upstream.

---

## Top candidates to investigate

1. **Terrain respawn after an authority transfer** (user symptom). Check whether `noita_proxy/src/net/world.rs` seeds `inbound_model` on `Authority→Listening` and handles retried `LoseAuthority`. Compare with localh0st v1.6.11 and Stooberton's world-authority commits. Testable with the existing proxy unit tests. **H**
2. **HM exit consistency** (user symptom). Sync the exit trigger in `workshop_exit.lua` (+ `workshop_exit_final.lua`): kill workshop entities, set `TEMPLE_COLLAPSED_*` and the active flag for everyone, or only when the last player has left. Pure Lua. **H**
3. **Crash cluster `PhysicsBodyIDGetTransform 2147483647`** (#387/#462/#447, still on 1.6.8). Guard the sentinel in `noita_api`/`diff_model.rs` (trivial), then audit Homunculus spawning per peer. **H for the guard**, M for the root cause.
4. **Orb drift** (#533). Make `orb_sync.lua` retry an orb that `spawned_orbs` already contains but `orbs_found_thisrun` still lacks. **H**
5. **HM upper shelf missing** (#495). Sync or wait for the `shop_second_row.png` `LoadPixelScene`. **H**
6. **HM erased after crash and reload** (user symptom). Make proxy world persistence robust: save `chunk_storage` periodically and not only in `Drop`, and don't serve stale or air chunks for pixel-scene areas. Also tell the user the vanilla workaround (delete `save00/world/world_pixel_scenes.bin`). **M**
7. **Projectile-heavy lag** (user symptom). Cap or batch `sync_projectile` per frame and trim `OnProjectileFired` Lua work (see localh0st v1.6.16). **M**
8. **Continue-run entities missing with IP hosting** (#493). DES load path for self-join over IP. **M–H**
9. **Kivi instakill** (#423). `kivi_patch`. Confirmed by 3 users. **M–H**
10. **Hard-coded Tab key in spectate + pause-all** (#290). The Tab rebind is trivial. Pause-all is a medium-sized feature: an RPC plus local freeze via the `ctx.is_paused` plumbing. **H / M**

Honourable mentions: #415 (spectator camera stuck in the temple, reported 2026-11-26), #417 (tower portal for only one player). Re-check "invisible dropped wand" on 1.6.8 before investing: it is probably fixed by `d205c210`.
