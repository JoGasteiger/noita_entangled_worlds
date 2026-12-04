# Holy Mountain, Spectator Controls, Pause, AFK Growth

Scope: code reading only. The game was not run. Line numbers refer to branch `dev-notes` at `99674cda`.
I checked vanilla Noita sources against the `NathanSnail/noitadata` mirror on GitHub
(`temple_altar.lua`, `temple_shared.lua`, `workshop_exit.{lua,xml}`, `workshop.xml`,
`workshop_allow_mods.xml`, `temple_areacheck_horizontal.xml`, `temple_check_for_leaks.lua`,
`mystery_teleport.{lua,xml}`), and the NoitaPatcher sources against `dextercd/NoitaPatcher`.

Confidence tags: **H** = high (read the whole code path), **M** = medium (one step inferred or engine behaviour assumed), **L** = low.

---

## 1. Holy Mountain (HM) in multiplayer

### 1.1 How vanilla works (the parts that matter)

- HM content comes from wang spawn functions in `data/scripts/biomes/temple_altar*.lua`:
  - `spawn_workshop` and `spawn_workshop_extra` create the `workshop` entities: `workshop.xml` plus `workshop_allow_mods.xml`, both tagged `workshop` and each with a `HitboxComponent`. **The engine allows wand editing while the player is inside a `workshop`-tagged hitbox.**
  - `spawn_areachecks` creates 2× `temple_areacheck_horizontal`. This is a `MaterialAreaCheckerComponent` on the top and bottom brick rows. If those bricks are missing, `temple_check_for_leaks.lua` runs. It sets `TEMPLE_SPAWN_GUARDIAN=1` and `TEMPLE_LEAKED_<id>`, which spawns Steve and angers the gods for the rest of the run.
  - `spawn_all_shopitems` spawns the shop items. **For a spell shop it also calls `LoadPixelScene("data/biome_impl/temple/shop_second_row.png", ...)` once per column. These are the "item-holding bricks".**
  - `spawn_all_perks`, `spawn_hp` (temple heart + spell refresher), `spawn_perk_reroll`, and `spawn_trigger_check_stats` (pacifist chest).
- `workshop_exit.xml` is a `CollisionTriggerComponent` with `required_tag="player_unit"` and `destroy_this_entity_when_triggered="1"`. Its script `workshop_exit.lua`:
  - kills the 3 nearest `workshop` entities, which ends wand editing;
  - kills the areacheckers within 512 px;
  - sets `TEMPLE_COLLAPSED_<id>=1` and `TEMPLE_ACTIVE_<x>_<y>=0`;
  - in vanilla, also loads `workshop_collapse.xml` (glowstone_altar → brick) and 2× `workshop_areadamage.xml` (curse damage in the HM for about 20 s).
- **All of this state is local:** Lua globals in that client's own world state, plus entities.

### 1.2 What EW changes. The actual rules as implemented

| Piece | Where | Behaviour in EW |
|---|---|---|
| `workshop_exit.lua` override | `quant.ew/data/scripts/buildings/workshop_exit.lua:4-57` | Same as vanilla, except: returns early in PvP (`CrossCall("ew_pvp")`, l.5), and **`workshop_collapse` / `workshop_areadamage` are commented out** (l.15-17). The HM no longer deforms and no longer damages anyone left inside. |
| `workshop_exit_final.lua` override | same dir | Same idea for the final arena. |
| Who can trigger the exit | `required_tag="player_unit"` | Only entities tagged `player_unit` **in that client's own world**. Remote player clones (`quant.ew/files/system/player/unmodified_base.xml:3`) have no `player_unit`. It is added only briefly around `np.UseItem` (`files/core/net_handling.lua:233-237`), which does not overlap the collision update. **The notplayer (dead player's AI body) has `player_unit`** (`files/system/local_health/notplayer/notplayer.xml:3`). |
| Workshop / exit / areacheck / perk / heart spawns | `files/system/wang_hooks/wang_hooks.lua:54-128` (`allow_patching`) | `spawn_workshop`, `spawn_workshop_extra`, `spawn_areachecks`, `spawn_all_perks`, `spawn_hp`, `spawn_perk_reroll` are **not** detoured, so every client spawns its own copy. Perks and hearts are excluded from entity sync (`ewext/src/modules/entity_sync.rs:31-41`), which gives per-player perks and hearts. |
| Shop items | `wang_hooks.lua:55`, `:257-274` | `spawn_all_shopitems` **is** detoured. It runs **only on the first client** that generates that chunk (uniq flag `wspwn_spawn_all_shopitems_<x>_<y>`, stored on the host proxy and saved to disk: `noita_proxy/src/net.rs:902-950,1662-1670`). The items then reach others through entity sync. `shop_hitbox.xml` is loaded on every client (`wang_hooks.lua:271-273`). |
| Steve | `files/system/stevari/stevari.lua`, `append.lua`; `files/core/net_handling.lua:50-74` | `temple_spawn_guardian` is replaced by a proxy flag `ew_spawn_stevari:<x/1024>:<y/1024>` (one per HM, persisted). The first requester wins and the result is broadcast to everyone. `TEMPLE_PEACE_WITH_GODS` is checked on the receiving side. |
| Pacifist chest | vanilla `workshop_trigger_check_stats.lua` | Not touched. Runs per client on that client's own `StatsBiomeGetValue("enemies_killed")`. |
| `gen_sync`, `spawn_hooks` | `quant.ew/init.lua:93,116-118` | **Not loaded (commented out).** `gen_sync.lua`, including the `ew_try_float`/`ew_try_stealable` tags (`gen_sync.lua:53-64`), is dead code. Nothing reads those tags anywhere. |

So the effective rule is:

> **Each client collapses its own copy of the HM when its own local `player_unit` entity crosses the exit trigger.** Nothing is synced. The client that leaves loses tinkering. The client that stays keeps it until its own player crosses the trigger. Areacheckers stay alive on a client until that client's player leaves.

That alone explains "sometimes it breaks when one leaves, sometimes only when both leave". Each player sees their own HM collapse only when they personally leave. The cases below are where that rule produces surprising or buggy results.

### 1.3 Suspected bugs / inconsistencies

**HM-1 (H). A player pulled back into the HM after leaving cannot tinker. Clients only, tether on.**
- Path: `files/system/player_tether/player_tether.lua:352-396`. A client below the host while the host is in an HM (`not not_actual_hm and y1 < y2`) gets teleported to the host or to the HM entrance (`new_pos` = `-678, y+149`, l.86-92). On that client the workshop entities are already dead (§1.2), so wand editing is gone, although the host can still edit.
- The host is never tethered (`if ctx.my_id == ctx.host_id then return`, l.316). **This is a host/client asymmetry.** You host, so this only hits your friend.
- The same applies to any other way of getting back in: a teleport wand, digging back up, falling back in, and so on.
- Fix sketch: see "HM-fix A" below (shared collapse). Cheaper option: when a local player is inside an HM box (`tether.not_in_hm` already has the boxes) and any *other* player is still inside, and the local HM is collapsed, recreate a `workshop_allow_mods.xml`-style hitbox entity at the HM. Remove it when everyone has left.

**HM-2 (M-H). Gods angered or Steve spawning when the *other* player leaves ("HM breaks when one player leaves").**
- The client that leaves kills its own areacheckers, so its digging and explosions near the HM floor or ceiling no longer anger the gods on its side. The pixels then reach the client that stayed (world sync). That client's areacheckers are still alive and fire `temple_check_for_leaks.lua`.
- Result: `TEMPLE_SPAWN_GUARDIAN=1` is set **on the client that stayed**. Steve appears through the stevari flag (broadcast to everyone). From then on, every later HM that this client generates first calls `temple_spawn_guardian` from `spawn_all_perks`, so Steve shows up in every HM.
- The same can happen with no digging at all. A world-sync write that briefly shows the brick rows as air (partial chunk, authority handover) triggers the checker on the non-authoritative client. The pixel-sync agent should confirm whether that can happen.
- Fix sketch: when any player leaves (RPC, see HM-fix A), kill the areacheckers for that temple id on **all** clients. Or require the leak to be seen by the chunk-authority client only: wrap `material_area_checker_failed` with a `CrossCall("ew_do_i_own", x, y)`-style check (`init.lua:373` already exposes `ew_do_i_own`).

**HM-3 (M). A dead player's AI body collapses the HM on its own client.**
- `files/system/notplayer_ai/notplayer_ai.lua:1091-1120` and `:1008-1087`. Every 60 frames (l.1645-1648) the notplayer is teleported to the "exit" coordinates of the area above the slowest alive player. Example: `191, 1514` for HM1, which lies **inside** the HM1 box (`player_tether.lua:94-104`: x -1024..512, y 1198..1536). The notplayer has `player_unit`, so it can fire `workshop_exit` (and the pacifist-chest trigger) on the dead player's client.
- After a revive in that HM, the revived player cannot tinker even though they never walked out. Whether `191, y` falls inside the 52×52 exit trigger box I could not verify offline. I am confident the comment calls it "exit".
- Fix sketch: in the `workshop_exit.lua` override, `if EntityHasTag(<triggering entity>, "ew_notplayer") then <re-spawn exit trigger> return end`. The collision trigger does not pass the triggering entity, so the practical version is in `collision_trigger()`: `if GameHasFlagRun("ew_flag_notplayer_active") then EntityLoad("data/entities/buildings/workshop_exit.xml", pos_x, pos_y) return end`, which re-arms the trigger. Or teleport the notplayer to a point past the trigger.

**HM-4 (H). #417 "Tower portal only exists for one player". Root cause found.**
- The Tower portal is `data/entities/buildings/mystery_teleport.xml`, spawned by **`spawn_essence`** in the `mystery_teleport` biome (`data/scripts/biomes/mystery_teleport.lua`). `spawn_essence = {}` is in `allow_patching` (`wang_hooks.lua:66`), so it runs only on the client that generates that chunk first (uniq flag). It is a plain building with a `TeleportComponent`: not an item, not an enemy, not in `phys_sync_allowed`. So entity sync never replicates it, and other players never get the portal.
- Fix (one line, the same mechanism already used for `mountain_hall.lua` at l.55):
  `spawn_essence = { "data/scripts/biomes/mystery_teleport.lua" },`
  Note: the flag is persisted, so an existing save keeps the bug for already-generated chunks. That is fine, because the portal is per-client again after the fix once the chunk regenerates (new run).
- Hand-off: other `allow_patching` entries that spawn non-synced buildings would have the same "only one player sees it" bug. That includes the "coral chest" comment in #417. The entity-sync agent should audit the list against `should_be_tracked` (`entity_sync.rs:326-347`).

**HM-5 (H for mechanism, M for "sometimes"). #495 "item-holding bricks missing".**
- The brick pixel scenes are loaded inside vanilla `spawn_all_shopitems`, which EW runs on one client only (HM row above). Every other client relies on world pixel sync to receive `templebrick_noedge_static` pixels from that client. When the generating client is not the chunk authority, or its chunk upload loses the race against the other side's own generation, the bricks never appear there. The items then fall onto the lower row. The Chinese comment on #495 confirms the material and that only generation writes it.
- `ewext/src/modules/entity_sync/diff_model.rs:2722-2770` (`hold_over_ungenerated_world`) treats the symptom for items. It does not bring the bricks back.
- The infrastructure for a fix already exists and is unused: `rpc.sync_pixel_scene` plus cross call `ew_sync_pixel_scene` (`wang_hooks.lua:276-289`), and the `LoadPixelScene` wrapper `wang_hooks/synced_pixel_scenes.lua`, whose include is commented out at `wang_hooks.lua:163`.
- Fix sketch: in `run_spawn_fn` (`wang_hooks.lua:231-253`), when `fn == "spawn_all_shopitems"`, prepend `dofile_once('mods/quant.ew/files/system/wang_hooks/synced_pixel_scenes.lua')` to the generated code. The winning client then broadcasts each `LoadPixelScene` (reliable) and every peer loads the same bricks. This handles different `TEMPLE_SHOP_ITEM_COUNT` values between clients, because positions come from the winner.
- Alternative that is deterministic without the network: in `ew_wang_detour` for `spawn_all_shopitems`, every client recomputes `SetRandomSeed(x,y); Random(1,count); Random(0,100)<=50` and loads the bricks itself. This breaks if `TEMPLE_SHOP_ITEM_COUNT` differs per client.
- Risk: `LoadPixelScene` on a not-yet-generated area. I believe Noita buffers pixel scenes until the area generates (M). After that, world sync could still overwrite them with stale air; the pixel agent should check.

**HM-6 (L-M). Pacifist chest duplicates or mismatches.**
- `workshop_trigger_check_stats` runs per client on that client's own biome kill stats. Kills by the other player are probably not counted on your client. Each qualifying client spawns its own `chest_random.xml`, which is an item and gets entity-synced. Possible outcomes: 0, 1 or 2 pacifist chests depending on who killed what.

**HM-7 (L). Rejoin or reload brings tinkering back** whenever Noita's own world state (with the `TEMPLE_COLLAPSED_*` globals and dead workshop entities) is not what gets restored. That depends on how the reload restores Noita's save; the pixel/arch agent knows this better. On a fresh Noita world the HM wang functions run again: workshop entities, exit trigger and areacheckers come back. Shop items do not, because the proxy flag persists. Perks are per-client and do come back.

### 1.4 HM-fix A: "HM stays open until every alive player has left" (recommended)

1. In `quant.ew/data/scripts/buildings/workshop_exit.lua`, replace the body (after the PvP check) with `CrossCall("ew_hm_exit", pos_x, pos_y)`. Keep the trigger self-destroying.
2. New system `files/system/holy_mountain/holy_mountain.lua` (load it in `init.lua`):
   - `temple_id = temple_pos_to_id(x, y)`, the same as vanilla.
   - On the local cross call: `rpc.player_left(temple_id, x, y)` with `opts_everywhere` and `opts_reliable`.
   - Each client keeps `left[temple_id] = {peer_id = true}`. Every ~30 frames, for each temple with pending exits, check whether all *alive, connected* peers (`ctx.players[p].status.is_alive`, ignoring notplayers) are in `left`, or have `position_to_area_number` past it. If so, run the original collapse locally: kill the 3 nearest `workshop`, the hint and the areacheckers within 512 px; set the globals; play the sound.
   - On the **first** `player_left` for a temple id, kill that temple's areacheckers on every client (fixes HM-2). Alternatively keep them and gate them by chunk authority.
   - Peer disconnect / `ctx.players` change: re-evaluate.
3. This also fixes HM-1 and, mostly, HM-3: ignore exits caused by notplayers (`GameHasFlagRun("ew_flag_notplayer_active")` locally).
4. Risk: low to medium. A pure Lua change with no engine interaction beyond what vanilla does.
   - Edge 1: a player who never enters an HM (stuck far behind) keeps everyone else's tinkering alive. That is arguably fine. Add the "area index past this HM" rule so falling past it counts as leaving.
   - Edge 2: PvP mode keeps its own path.

### 1.5 AFK 45 min → lag → crash → HM erased on reload (HM-logic angle)

- **No HM code in EW removes HM pixels.** `workshop_collapse` (the only vanilla pixel change, glowstone→brick) is disabled. Areacheckers only *read* pixels. Globals and proxy flags only decide whether *entities* (shop, Steve) spawn again, never terrain. So the erased HM has to come from the world-sync or chunk-persistence path: the pixel agent's area.
- How the HM logic can make the erased HM worse after a reload:
  - If Noita's world is regenerated and the proxy's saved chunks overwrite the HM area with air, fresh areacheckers (`TEMPLE_COLLAPSED_*` lost) fail immediately. That angers the gods: Steve spawns, plus `TEMPLE_SPAWN_GUARDIAN=1` for the rest of the run.
  - `wspwn_spawn_all_shopitems_*` and `ew_spawn_stevari:*` are persisted in the proxy `flags` file (`net.rs:1662-1670`). The shop is not respawned. If the shop items were not in the entity save, the shop stays empty.
- Relevant for the lag: EW calls `np.EnableGameSimulatePausing(false)` (`init.lua:11`). **Even with the Escape menu open, the world keeps simulating and syncing at full rate.** An AFK session therefore never pauses anything (see §3).

---

## 2. Spectator / dead-player controls

### 2.1 How it works

- `files/system/spectate/spectate.lua` (450 lines). `on_world_update` (l.324-449) reads input while not texting (l.355):
  - previous player: `InputIsKeyJustDown(tonumber(ModSettingGet("quant.ew.rebind_lspectate") or 54))` (`,`), **or gamepad button 13 (DPAD_LEFT), hardcoded** (l.357-358)
  - next player: setting `rebind_rspectate`, default 55 (`.`), **or gamepad 14 (DPAD_RIGHT), hardcoded** (l.368-369)
  - self: `rebind_sspectate`, default 56 (`/`) (l.378). No gamepad bind.
  - closest to cursor: `rebind_mspectate`, default 52 (`'`) (l.381). No gamepad bind.
  - open the spectated player's inventory: **`InputIsKeyJustDown(43)` (TAB) and gamepad 16 (BACK), hardcoded** (l.412-413). The same hardcoded pair is in `notplayer_ai.lua:1587-1588`.
- `files/system/spectator_helps/spectator_helps.lua`: the shield a dead player projects onto the spectated player. No key input; aiming uses the mouse or the right stick (l.124-128).
- **Rebinding already exists.** `quant.ew/settings.lua:99-192` has a "keybinds" category with `rebind_ping`, `rebind_lspectate`, `rebind_rspectate`, `rebind_sspectate`, `rebind_mspectate`, `rebind_ptt`, `text`, `stoptext`, and a `no_gamepad` checkbox. All use `MOD_SETTING_SCOPE_RUNTIME`, so they can be changed in game under Options → Mod Settings. The custom widget `ui_get_input` (l.56-97) is taken from the "Noita Fair" mod.
  - Left click starts listening for a key. Right or middle click resets to default.
  - The key list comes from parsing `data/scripts/debug/keycodes.lua` (`Key_*` lines only, l.36-46).

### 2.2 Gaps and bugs

1. **The inventory-peek key (TAB) cannot be rebound**, and all gamepad buttons (13, 14, 16, 18 for ping) are hardcoded (`spectate.lua:358,369,413`; `notplayer_ai.lua:1588`; `player_ping.lua:46`). The only gamepad option is all-or-nothing (`no_gamepad`).
2. **Mouse and gamepad buttons cannot be bound at all.** `pending_input` only scans `Key_*`. There is a hack: BACKSPACE (42) is displayed as "[MIDDLE MOUSE BUTTON]" for *every* bind (`settings.lua:91-93`), but only ping actually maps 42 to the middle mouse button (`player_ping.lua:45`). If you bind a spectate key to BACKSPACE, the UI shows "middle mouse" while it really listens for Backspace.
3. **The help text is hardcoded** (`spectate.lua:399-403`: "Use ',' and '.' keys…" / "d-pad-left and d-pad-right"). It ignores rebinds.
4. **Crash in "spectate closest to cursor"** (H): `spectate.lua:381-386`. If `EntityGetClosestWithTag(mx,my,"ew_peer")` returns an entity with no player data (or 0), `get_player_data_by_local_entity_id` returns nil and `camera_player.peer_id` throws. Spectate then stops updating for that frame. It is under tpcall, so you get error spam, not a game crash. Fix: `if pd == nil then goto skip end`.
5. Spectate keys are also read when the player is alive and while the Escape menu is open, because the simulation keeps running (§3). Harmless, but unexpected.
6. Possible conflict: D-pad left/right may already be bound in the user's gamepad layout. With `no_gamepad` the only choice is to drop all pad binds.

### 2.3 Implementation plan (small, low risk)

1. New `files/core/input_bind.lua` with a static-method class `InputBind`:
   - `InputBind.just_down(setting_id: string, default: string): boolean` and `InputBind.down(...)`.
   - Value format, backward compatible:
     - plain number `"54"`: keyboard key (old format);
     - `"m3"`: mouse button (`InputIsMouseButtonJustDown`);
     - `"j13"`: joystick button (`InputIsJoystickButtonJustDown(0, n)`);
     - `"0"`: unbound;
     - legacy ping `"42"`: middle mouse, only for `rebind_ping`.
   - `InputBind.label(setting_id)` returns a readable name for the help text. Build the name table by parsing `data/scripts/debug/keycodes.lua` in game: `Key_*`, `Mouse_*` and `JOY_BUTTON_*` are all there (DPAD_LEFT=13, DPAD_RIGHT=14, BACK=16, RIGHT_THUMB=18).
2. Split keyboard and pad into separate settings so both work at once:
   - `rebind_lspectate` / `rebind_lspectate_pad` (default `"j13"`)
   - `rebind_rspectate` / `_pad` (`"j14"`)
   - `rebind_sspectate` / `_pad` (`"0"`)
   - `rebind_mspectate` / `_pad` (`"0"`)
   - new `rebind_spectate_inv` (`"43"`) / `_pad` (`"j16"`)
   - `rebind_ping_pad` (`"j18"`)
   - Keep `no_gamepad` as a master switch.
3. `settings.lua` `pending_input`:
   - also scan `InputIsMouseButtonJustDown(3..7)`. Skip 1 and 2, because left and right click drive the widget; or ignore the frame in which listening started.
   - for `*_pad` settings, scan `InputIsJoystickButtonJustDown(0, 11..34)`.
   - Show the proper label and drop the BACKSPACE hack, except for the legacy ping value.
4. Replace the hardcoded reads in:
   - `spectate.lua:357-381,412-413`
   - `notplayer_ai.lua:1587-1588`
   - `player_ping.lua:45-46`
   Generate the help text from `InputBind.label`.
5. Fix the nil crash (§2.2 item 4).

- Gamepad notes:
  - `InputIsJoystickButtonJustDown(0, n)` reads only joystick 0.
  - Avoid analog "buttons" 1-10 and stick-moved 21-22 in the scanner, because a resting stick triggers them.
  - Pad binds cannot be captured with the mouse-driven widget unless the scan runs while the setting is in "waiting" state. That is fine, because the settings UI runs every frame.
- Risk: low. Settings stay strings, so old saved values stay valid.

---

## 3. Pause (#290)

### 3.1 Current behaviour

- `quant.ew/init.lua:11`: `np.EnableGameSimulatePausing(false)`. In NoitaPatcher (`src/game_pause.cpp`, `PatchedGameSimulate`), whenever `pause_state > 0` the game-simulate function runs **a second time with `pause_state` forced to 0**. So:
  - **in EW, the Escape menu and the inventory/wand menus do not pause the world.** Enemies keep attacking a player who is in the menu. `OnWorldPreUpdate`/`PostUpdate`, net I/O, world and entity sync all keep running.
  - `OnPausedChanged` (`init.lua:381-400`) only disables InventoryGui updates and the item pick-upper while paused, so the menu does not cause double-click item bugs.
- Because the simulation never stops, no network backlog builds up while someone sits in the menu. The proxy↔game socket has a reader thread that feeds an unbounded mpsc channel (`shared/src/message_socket.rs:40-73`) and is drained every frame (`net.lua:166-175`).
- **Even if every player is in the Escape menu, the game keeps running.** That is the gap #290 asks about.

### 3.2 APIs available

- Noita callbacks:
  - `OnPausedChanged(is_paused, is_inventory_pause)`, already used.
  - `OnPausePreUpdate()`: called every frame while the game is paused. It exists in the exe; NoitaPatcher searches for that exact string. It is only reached when simulate-pausing is enabled and the game is actually paused.
- NoitaPatcher (`Documentation/noitapatcher.lua:61-168`):
  - `EnableGameSimulatePausing(bool)`: a runtime bool, takes effect on the next frame, safe to toggle.
  - `SetPauseState(int) -> prev` and `GetPauseState()`. Documented safe values: `0` (unpaused), `1`, `4` (Escape menu), `>=32` (pause without GUI).
- Proxy: Steam keepalive and lobby are independent of Noita frames. The proxy detects a Noita disconnect only through socket closure (no frame-based timeout), so a paused game does not get dropped.

### 3.3 Options

**(a) "Everyone in the Escape menu ⇒ actually pause" (recommended first step, M confidence that it is robust)**
1. In `OnPausedChanged`, set `menu_paused = paused and not is_inventory_pause and np.GetPauseState() == 4`. Send `rpc.pause_state(menu_paused)`, reliable to everyone, and also a heartbeat every ~60 frames while paused. The simulation still runs at that point, so the normal net loop flushes it.
2. Each client keeps `ctx.players[p].menu_paused`. In `OnWorldPreUpdate`, if every connected peer, including me, reports `menu_paused`: `np.EnableGameSimulatePausing(true)`. Since `pause_state == 4`, the world now really stops on every machine.
3. Add `function OnPausePreUpdate()` in `init.lua`, which runs a pause-mode network pump:
   - `ewext.netmanager_recv()` loop. Decode; handle only `pause_state` RPCs and proxy control messages (`dc`, `join`, `peer_id`, `host_id`). **Push everything else into `net.deferred`**, which is replayed at the top of the next normal `net.update()`.
   - If any peer reports unpaused or disconnects, call `np.EnableGameSimulatePausing(false)`. The world resumes while my menu stays open, which is today's behaviour.
4. When the local player closes the menu, the game unpauses natively. `OnPausedChanged(false)` sends the rpc and calls `EnableGameSimulatePausing(false)` defensively.
5. Watchdog: in pause mode, use `GameGetRealWorldTimeSinceStarted()`. If no heartbeat from some peer for 5 s, resume.

- Risks:
  - The `net.update` split (deferral) is the only non-trivial code. Without deferral, RPC handlers would spawn entities and write pixels into a paused world. That probably works, but it is unproven.
  - Latency: at the moment of resuming, one player runs ~RTT/2 earlier than the other. Comparable to normal lag.
  - Wand-pickup menu, inventory and chat must not count as paused. Use `GetPauseState()==4` plus `not ctx.is_wand_pickup` plus `not ctx.is_texting`.
  - Low gameplay abuse: everyone must be in the menu.

**(b) Host "pause everyone" (feasible, M-L robustness)**
- The host presses a bind or a proxy button, which broadcasts `group_pause(true)`. Each client:
  - saves `prev = np.SetPauseState(32)` (pause with no GUI) and enables simulate-pausing;
  - draws "Paused by host" with Gui calls in `OnPausePreUpdate` (Gui in the pause callback is probably OK, M);
  - resumes on `group_pause(false)`, host disconnect, or watchdog.
- Extra problems on top of (a):
  - If a player opens and closes Escape during a group pause, the engine writes `pause_state` 4 → 0 and silently resumes that client. You would need to re-assert 32 every frame in `OnWorldPreUpdate`, which leaks one simulated frame.
  - Reading the unpause key in `OnPausePreUpdate` needs `InputIsKeyJustDown` to work while paused. Likely, but unverified.
  - Late joiners must get the state in `welcome`.
  - `OnPausedChanged` may or may not fire for API-set states (unknown).
- Ship only after (a) works.

**(c) "Menu protection", the cheapest and fully robust option**
- While `menu_paused` (Escape only), make the local player invulnerable: load a `PROTECTION_ALL` game effect with `frames=-1`, tagged for removal. Disable `ControlsComponent`. Show "[paused]" in the nickname for others. Undo all of it on unpause.
- Purely local and reuses existing mechanisms (`no_tinker`, `iron_stomach` show the effect-entity pattern).
- Downsides:
  - the world still runs (projectiles and liquids keep moving);
  - abuse needs a guard, e.g. protection only after 2 s in the menu and not within 3 s of taking damage (`ctx.my_player.last_hit`).

**Recommendation.** Do (c) plus (a). Both are Lua-only, with no engine pokes beyond a bool the mod already toggles at init, and each degrades to today's behaviour on failure. Leave (b) for later.

---

## 4. Unbounded per-frame growth (my topics)

| Item | Where | Growth? |
|---|---|---|
| **notplayer AI `state.ignore`** | `notplayer_ai.lua:648`, `:1543,1556,1570` | **Yes (H).** Every projectile within 256 px, and every TeleportComponent entity near a dead player's AI body, is appended. Nothing is ever removed. `table.contains` (O(n)) runs per projectile every 4 frames, so the cost grows roughly quadratically the longer a player stays dead. Entity IDs get reused, so newly spawned entities can be wrongly ignored. It is reset only when the notplayer state resets (`notplayer_ai.lua:1665`). Fix: make it a set (`ignore[id] = true`) and prune dead IDs every ~300 frames, as `stay_away` already does (l.891-896). **Relevant to the AFK report only if one player was dead.** |
| `state.empty_wands/bad_wands/good_wands` | `notplayer_ai.lua:235,256,298,1495,1510` | Bounded by the number of wands. |
| `net_handling.pending_requests` | `files/core/net_handling.lua:6,20-26`; `uniq_flags.lua:9-14` | Removed on reply. If the same flag is requested twice before a reply, the first coroutine is overwritten and never resumed. A tiny leak, only during chunk generation. |
| spectate components | `spectate.lua:170-270,428-447` | Add/remove pairs. No growth found. |
| spectator shields | `spectator_helps.lua:14-35,90-148` | One entity per helper. Re-sending every 300 frames is idempotent. No growth. |
| TWWE aura | `player_sync.lua:328-385` | Toggles `AddFlagPersistent`/`RemoveFlagPersistent("ew_twwe")` when you move ≥8 px near a player with the TWWE perk. That is disk-backed flag churn, not growth. |
| HM | n/a | No per-frame HM Lua in EW. The workshop entities are static hitboxes. |

**Conclusion for the 45-min AFK lag.** Nothing in HM, spectate or pause code grows while two living players idle in an HM. The only grower is the notplayer `ignore` list, which applies only if someone was dead. The real AFK factor in my scope is that **the simulation never pauses** (§3.1): 45 min of full simulation and sync, even in the menu. The arch/perf and pixel agents should look at what grows there.

---

## Priority list

1. **#417 Tower portal**: one-line fix, `spawn_essence = { "data/scripts/biomes/mystery_teleport.lua" }` (`wang_hooks.lua:66`). H.
2. **#495 bricks**: enable `synced_pixel_scenes.lua` only for `spawn_all_shopitems` runs (`wang_hooks.lua:163/231-253`). M-H.
3. **HM-fix A**: shared "collapse when all alive players have left" plus killing areacheckers on first exit. Fixes the tether pull-back loss of tinkering (HM-1, client only), false gods-anger after the other player leaves (HM-2), and notplayer-triggered collapse (HM-3). Lua only, low-medium risk.
4. **Spectator binds**: mostly already rebindable. Add the TAB/inventory bind, separate gamepad binds, mouse support, dynamic help text, and fix the nil crash in the near-cursor key. Low risk.
5. **Pause**: (c) menu protection plus (a) freeze when everyone is in the Escape menu, using `OnPausePreUpdate` and `EnableGameSimulatePausing` toggling. Medium effort; robust if the net-deferral is done carefully. (b) host-forced pause is feasible via `np.SetPauseState(32)` but has more edge cases.
6. Notplayer `state.ignore`: turn it into a set and prune it.
