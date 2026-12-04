# Entity & item sync (DES) — deep dive

Branch `dev-notes` on v1.6.8 (HEAD `99674cda`). Static analysis only; the game was not run.
Line refs are for this tree. Abbreviations: `diff_model` = `ewext/src/modules/entity_sync/diff_model.rs`,
`es.rs` = `ewext/src/modules/entity_sync.rs`, `proxy des` = `noita_proxy/src/net/des.rs`.

## 1. Components and where each part runs

| Piece | Where | Role |
|---|---|---|
| `EntitySync` module | `es.rs` | Per frame: tracks new entities, runs the local diff, applies remote diffs, kills things, talks to the proxy |
| `LocalDiffModel` | `diff_model:56` | Entities **this peer owns** (authority). `Lid -> EntityID` bimap + `EntityEntryPair{last,current,gid}` |
| `RemoteDiffModel` (one per peer) | `diff_model:269` | Local copies of **another peer's** entities: `tracked: Lid->EntityID`, `entity_infos`, `lid_to_gid` |
| `InterestTracker` | `ewext/src/modules/entity_sync/interest.rs` | Which peers get our diffs (their camera within 1024 px of ours, dropped beyond 1536) |
| `DesManager` | `proxy des` | **Runs on the host proxy only.** Stores `FullEntityData` for every uploaded gid, an R-tree of entities nobody owns, and `authority: Gid->Peer`. Saved to `des_entity_storage` |
| Lua glue | `quant.ew/files/system/entity_sync_helper/*`, `core/inventory_helper.lua`, `init.lua` | Throw and death callbacks, plus syncing the player's inventory (a separate path from DES) |

Message types live in `shared/src/des.rs`: `RemoteDes` goes peer to peer, and `DesToProxy`/`ProxyToDes` go between a peer and the host proxy.
A client's `DesToProxy` is forwarded to the host as `ForwardDesToProxy` (`noita_proxy/src/net.rs:1242-1251`).
Inbound messages are handled in Lua's `net.update()` during **pre-update**, by `netmanager_recv` (`ewext/src/lib.rs:320-358`).
Errors there are only printed.
`module_on_world_update` is called from the `ewext_init` system hook (`quant.ew/files/system/ewext_init/ewext_init.lua:109`), which also runs inside `OnWorldPreUpdate`.

## 2. Identity

* **Gid**: a random `u64` (`track_and_upload_entity`, `diff_model:1100`). It is global and is the key in the proxy store.
  Collisions between random gids are negligible.
  Projectile gids are deterministic, `peer * rng` (`lib.rs:686-698`), so multicast projectiles that share an rng collide.
  That only matters for `waiting_for_lid` (`diff_model:1707`), not for items.
* **Lid**: a per-peer `u32` counter that is never reused within a session (`alloc_lid`, `diff_model:886`).
  It **restarts at 0 when the game restarts**. Remote models are cleared by `RemoveEntities`/`ExitedInterest`, but **not** by `RemoteDes::Reset` (`es.rs:485`).
* Each entity carries the `ew_gid_lid` VariableStorage: string = gid, int = lid, **bool = "this peer owns it"** (`diff_model:997-1000`, remote copies `2700-2707`).
  The tag `ew_des` (`DES_TAG`) marks a DES-managed entity.
  `util.do_i_own` (`quant.ew/files/resource/util_min.lua`) reads the bool, and so do the chest, forge and sun scripts.

## 3. Authority lifecycle

1. **New entity, local spawn.** `on_world_update` scans ids above `look_current_entity` (`es.rs:675`) and pushes them through `should_be_tracked` (`es.rs:326`).
   A root `ItemComponent` entity, or one tagged enemy/ew_synced/etc., passes unless it is excluded (`es.rs:127-139`: wand_good, nightmare wand, player units, ...).
   It is then tracked with a new random gid and put in `upload` (`diff_model:1095`).
   Lua's pre-update scan calls `on_new_entity(kill=true)` (`init.lua:559-585`, `lib.rs:444`).
   That kills `ew_des`-tagged entities that reappear from Noita's own save (`es.rs:569-613`), because DES restores them itself.
2. **Upload.** Items are uploaded straight away by `upload_new_items` (`diff_model:223`), before their first update.
   Everything else is uploaded through `get_pos_data` (`diff_model:89`), along with periodic `UpdatePosition`s.
   The proxy stores the data and sets `authority = source` (`proxy des:73-78`).
3. **Diffing.** `update_tracked_entities` (`diff_model:1281`) runs under a time budget (3 ms) in round-robin order.
   - The first pass of an entity pushes `EntityInit` with the full `EntityInfo`.
   - Later passes push `CurrentEntity(lid)` followed by `Set*` deltas.
   - Both are sent reliably to interested peers (`clear_buffer`, `es.rs:142`).
   - A newly interested peer gets `make_init` for every entity in one message (`es.rs:715-729`).
4. **Release or transfer** (`update_entity`, `diff_model:691-719`).
   - If the entity is beyond 640 px of our camera, or our player is far from our camera (`should_transfer`, `1336-1346`), we hand it over.
   - If a player is within 512 px of it, we send `TransferAuthorityTo(peer)`. Otherwise we send `ReleaseAuthority`: the gid goes into the R-tree.
   - In both cases we send `UpdateWand` + `UpdatePosition` first, kill our copy (`safe_entitykill`), and send `RemoveEntity(lid)` to peers.
5. **Acquire.** Every 7 frames each peer sends `RequestAuthority{pos}` (`es.rs:891`).
   The proxy drains R-tree points within 512 px and replies `GotAuthority(FullEntityData)` (`proxy des:126-152`).
   The peer respawns the entity from `spawn_info`, then applies hp, wand, phys and synced vars and tracks it under the **same gid** as `dont_upload` (`update_pending_authority`, `diff_model:1177-1278`).
6. **Remote side.**
   - `apply_init` stores the info (`diff_model:1710`). `apply_entities` (`2210`) spawns missing copies with `spawn_entity_by_data` + `init_remote_entity` (`2509`).
   - `init_remote_entity` strips AI and damage, adds the `ew_immortal` lua, sets `wait_for_kill_flag`, sets `ew_gid_lid.bool = false`, and **for non-physics entities (wands, cards) calls `ephemerial()`**. That sets the Entity filename index to 0 (`lib.rs:243-265`).
   - Full passes go through `inner` (`1784`). Cheap passes only set position and hp.
   - Kills arrive as `KillEntity` and removals as `RemoveEntity`, and are handled in `kill_entities` (`2325`).
7. **Peer leaves.** The proxy runs `noita_disconnected` (authority is freed back into the tree) and `RemoveEntities(peer)`, after which everyone kills that peer's copies (`net.rs:735-741, 894-900`).

## 4. Items: world vs inventory (two separate sync systems)

* **Items on the ground** are DES entities with `kind == EntityKind::Item`.
* **Items in a player's inventory are not DES entities.**
  - The player's whole inventory is serialized in Lua (`inventory_helper.get_item_data`, `inventory_helper.lua:103`).
  - It is sent when the hash or count changes (every 5 frames), when the inventory GUI closes, or when a new player connects (`init.lua:535-547`).
  - Receivers **kill and rebuild** that player's puppet inventory on every message (`set_item_data`, `inventory_helper.lua:302-370`).
    Each rebuilt item gets `ew_gid_lid.bool=false`, has its `ew_remove_on_send` components stripped, and receives a kill-on-throw `cbs/throw_item.lua`.
    It is also `notrack`ed, so DES ignores it.
  - Remote puppets cannot pick anything up: `ItemPickUpperComponent only_pick_this_entity` is set to a bogus id (`system/player/unmodified_base.xml:302-306`).
* **Owner picks up its own item.** `update_entity` sees the item in an inventory whose root has no `ew_client` tag (`diff_model:406-410`) and runs `temporary_untrack_item` (`761`).
  That sends `DeleteEntity(gid, Some(entity))` to the proxy, removes `ew_des`, installs `item_notify.lua` as the `script_throw_item`, and sends `RemoveEntity(lid)` so peers kill their copy.
  If the proxy does not know the gid, it answers by **killing that raw entity id** on our side (`proxy des:115-124`, `es.rs:371-373`). This is the dup guard.
* **Non-owner picks up a remote copy.**
  1. `inner` detects `taken_over` (`diff_model:1795-1812`). It removes the tag, installs `item_notify`, and queues `RequestGrab(lid)`. The lid **stays in `tracked`**; only `entity_infos` loses it (`2318-2321`).
  2. The owner runs `entity_grabbed` (`1627`). It kills its own copy, sends `DeleteEntity(gid, None)`, and queues `LocalizeEntity(lid, grabber)`.
  3. The grabber unmaps the lid without killing it (`1740-1748`).
* **Throw or drop.** `script_throw_item` → `item_notify.lua` → `CrossCall("ew_thrown")` → queued in `entity_sync_helper.lua:157-166` → next pre-update `ewext.des_item_thrown` (`entity_sync_helper.lua:189-197`) → `cross_item_thrown` (`es.rs:500`).
  The item is tracked as a brand-new entity: new gid, new lid, `ew_gid_lid` cleared, then serialized and uploaded.
  **This is the only way an item leaving an inventory becomes visible to other peers.** There is no fallback scan, because the entity id is old and `on_new_entity` never sees it.
* **Where the `item_notify` component comes from:**
  - Rust: `temporary_untrack_item`, or the `taken_over` path in `inner`.
  - Lua: `ensure_notify_component`, which only runs when the item count changed since the last check (`inventory_helper.lua:386-417`).
  - `setup_inventory`, which runs once, at spawn (`init.lua:493`).

## 5. Wand serialization paths

* **Item blob**: `serialize_entity` → Lua `EwextSerialize` = `util.serialize_entity` = `np.SerializeEntity` (`noita_api/src/serialize.rs`, `ewext_init.lua:15-16`).
  - Items are always `EntitySpawnInfo::Serialized`.
  - Non-items with no physics bodies use `Filename` (`diff_model:982-991`).
  - The blob is taken **once, at track time** (TODO at `diff_model:989`). Nothing refreshes it later, and authority transfers respawn from this stored blob.
* **Deserialization**: `util.deserialize_entity` does `EntityCreateNew` + `np.DeserializeEntity` (`core/util.lua:358-370`).
  It **always returns an entity**, so bad data gives an empty, invisible entity rather than an error, unless the Lua call itself throws.
* **Wands held by enemies**: `info.wand = (gid?, blob, entity_id)` (`diff_model:437-471`). The `SetWand` diff is sent only when the wand *entity id* changes (`1410-1420`).
  - Remote side: `give_wand(delete=true)` (`2969`). The wand is deserialized into the copy's `inventory_quick` and gets `kill_on_drop.lua` (kills itself whenever it is root) plus `ew_spawned_wand`.
  - New authority: `give_wand(delete=false)` **leaves the wand loose in the world** at the enemy position, with world components on (`3070-3074`). `on_new_entity` then tracks it as a new item.
* **Player inventory wands**: `inventory_helper.serialize_single_item`, then `EZWand(item):PickUp(player)` on the receiver (`lib/EZWand.lua:1243-1274`). It toggles `enabled_in_world/hand/inventory` and disables `SpriteParticleEmitterComponent`.

## 6. Save, load and continue

* The host proxy loads `des_entity_storage` into the store and R-tree (`proxy des:35-56`) and saves it on drop (`proxy des:212-218`).
* In-game, `ew_des`-tagged entities from Noita's save are killed on load (`es.rs:569-613`) and come back only through `RequestAuthority` from the proxy store.
  Untagged loose items (anything that fell out of DES) are re-tracked as new on load, so **reloading "fixes" an untracked invisible item**. That is a useful diagnostic.
* Inventory items persist only through Noita's own player save.
* `des.reset()` wipes the store on `StartGame`, `reset_world` and `end_run` (`net.rs:836-841, 1371-1375, 1541-1560`).

## 7. Status of the v1.6.5 fix (d205c210)

`d205c210` "stop a dropped item being taken from the player who dropped it" **is in HEAD**. It fixed three things:
* `kind==Item && a || b` operator precedence in `inner`'s `taken_over` (now `diff_model:1795-1796`).
* `item_in_entity_inventory` returning true for a loose item (`2784-2801`).
* Serializing a blob that still carried the old `ew_gid_lid` owner flag (`978-980`).

That bug made the **non-thrower** claim a freshly dropped item. The thrower's copy was then killed through `RequestGrab`, and the item showed up only for the other player.
That matches the original #442/#411 reports ("disappears for the person dropping it, buddy can pick it up"). Those issues were likely mostly fixed by it.
**It does not explain the user's symptom.** In the user's case the *other* player cannot see a wand, and re-dropping it does not help.

## 8. Suspected bugs

Ranked by fit to the user's symptom: host sees the wand, client never does, and picking it up and dropping it again does not fix it.

### S1. Drops that never fire `script_throw_item`, or items missing `item_notify`, are never re-tracked (best fit, medium)

* **Path.** Re-tracking an item that leaves an inventory depends *only* on `item_notify.lua` firing (section 4). If it does not fire, the item lies on the host's ground untracked, and the client never gets an `EntityInit`.
  The client's puppet copy is killed on the next inventory message. The host keeps seeing the item, and the client never will.
* **Ways it fails to fire:**
  1. **The item lacks the component.**
     - `remove_non_send` strips `ew_des_lua` from every item re-created by `set_item_data(local_ent=true)`, which local_health uses on the notplayer transition and on revive (`local_health.lua:410-457, 792-799`; `inventory_helper.lua:230-236`).
     - `ensure_notify_component` only runs when `#items ~= last_count` (`inventory_helper.lua:401-407`). After a rebuild with the same item count, every item has **no throw notify** until the count next changes.
  2. **Pickup with an unchanged count.** If all four wand slots are full, picking up a wand is a swap, so the count stays the same and `ensure_notify_component` never runs for the new wand.
     If that wand was itself an untracked ground item, it never gets the component, and it stays untracked across any number of swap pickups and drops.
     This explains "stays invisible after being picked up and dropped again".
  3. **Unverified engine behaviour.** It is not known whether the wand-pickup swap screen (`OnPausedChanged is_wand_pickup`), or the inventory-GUI drag-out drop, call `script_throw_item` on the item they drop.
     If not, every swap drop is invisible to peers. This needs one in-game test: with full wand slots, swap a wand and check whether the other player sees the dropped one.
* **Fix sketch.**
  - (a) Run `ensure_notify_component` on every inventory check, not only when the count changes. It is cheap: one `EntityGetFirstComponentIncludingDisabled` per item.
  - (b) Stop stripping `ew_des_lua` for `local_ent=true` rebuilds.
  - (c) Add a fallback in Rust. Every N frames, scan root `ItemComponent` entities near the camera that are untracked and not `ew_des`-tagged but carry `ew_gid_lid` (they were once synced) or have `has_been_picked_by_player`, and `track_and_upload` them.
    This makes DES independent of the throw callback.

### S2. A deterministic failure in the first `update_entity` silently untracks the item before any init is sent (medium-low, fits persistence)

* **Path.**
  1. `update_tracked_entities` handles an `Err` from `update_entity` with `print_error` + `untrack_entity` (`diff_model:1369-1372`).
  2. On the first pass no `EntityInit` has been sent yet, so peers only receive `RemoveEntity` for a lid they never knew.
  3. The entity stays alive on the host, untracked but still `ew_des`-tagged with `ew_gid_lid.bool=true`.
  4. Each re-throw re-tracks it and fails again in the same way, so the item is permanently invisible to peers.
* **Candidates** for a failing `?` on a particular wand:
  - `get_game_effects()` (`noita_api/src/lib.rs:341`) parses a `GameEffectComponent` effect string with strum. An effect name the enum lacks makes it error, and it also serializes child entities that carry the `projectile` tag.
  - `ItemComponent` getters, `ItemCostComponent.cost()`, `does_world_exist_at`.
  - `track_entity_inner` failing inside `des_item_thrown` (`es.rs:500`) has the same effect, but the error goes to the Lua caller.
* **Fix sketch.** Make per-field collection in `update_entity` best-effort, logging and defaulting instead of using `?`. Do not untrack an entity whose `last` is `None` because of a read error; retry instead.
  Add `game_print` diagnostics that include the gid and filename so the user can report it.

### S3. A remote spawn error wedges the receiver (medium-low; would show as repeated errors)

* **Path.**
  1. In `apply_entities`, `spawn_entity_by_data(...)?` and `init_remote_entity(...)?` propagate (`diff_model:2298-2311`).
  2. The caller pushes the error and **`break`s the peer loop**, and `errors.finish()?` returns from `on_world_update` (`es.rs:797-842`).
  3. That skips `kill_entities`, `spawn_once`, `RequestAuthority` and `get_pos_data` for the frame.
  4. `remote_index` is not advanced, so the same entity fails every frame. Entities later in that peer's hash order never get a full pass or a spawn.
  5. If `init_remote_entity` fails after a successful spawn, the spawned copy is never put in `tracked`, so a **new copy is spawned every frame**.
* **Separate weakness.** `util.deserialize_entity` hides bad data by returning an empty entity, which is invisible.
* **Fix sketch.** Handle spawn and init errors per entity: drop the info after N failures, kill a half-initialized spawn, and never `?` out of the loop.

### S4. Lost `EntityInit` means the entity is never shown until interest is lost and regained (low)

* **Path 1, socket.** In `clear_buffer`, if the socket send fails, `uninit()` still drains `init_buffer` (`es.rs:143-160`), and `last` has already been set (`diff_model:1380-1387`). The init is never retried, and later updates for that lid are ignored by receivers (`diff_model:1738`).
* **Path 2, Steam size limit.** The proxy forwards one Steam message per `RemoteMsg`. Over about 512 KB, Steam fails it with `InvalidParameter`, which becomes `MessageTooLong`, and it is **only logged** (`net.rs:306-324`, `omni.rs:118`).
  A `make_init` holding all entities of a busy area, such as a shop with many serialized wands and enemies, could exceed this. The newly interested peer would then see nothing from that owner.
* **Fix sketch.** On send error, clear `last` so the init is redone. Chunk `EntityInit` vectors, for example to 64 KB or less per message.

### S5. A stale `tracked` mapping after a takeover kills an item later (medium for the "disappears for both" variants of #411/#442)

* **Path.** After `taken_over`, `RemoteDiffModel.tracked` still maps the owner's lid to an entity that is now ours (`diff_model:2318-2321`). It is cleaned up only by `LocalizeEntity`.
  The owner ignores `RequestGrab` if it no longer has the lid (`diff_model:1634-1636`), for example because it had just released or transferred it, or picked it up itself.
  Any later `RemoveEntity` or `KillEntity` for that lid then kills our copy (`kill_entities`, `2436-2446`), and so does `ExitedInterest` or `RemoveEntities` (`remove_entities`, `315-333`).
  The copy may be in our hand, or already thrown and re-tracked as ours. In the second case our untrack then removes the other peer's copy too.
* **Fix sketch.** Remove the lid from `tracked` at takeover time, keeping a separate `pending_grab` set. Ignore `RemoveEntity` and `KillEntity` for lids we took over.
  Have the owner answer `RequestGrab` for unknown lids with `LocalizeEntity` anyway.

### S6. Taken-over copies keep their remote-copy state (low-medium; #493/#436 inventory losses)

* **Path.** `init_remote_entity` calls `ephemerial()`, which zeroes the filename index, on every remote copy without a physics body (`diff_model:2709-2717`, `lib.rs:264`). That includes wands, cards and most items.
  Picking a copy up does not undo this. A wand you picked up from another player's drop may therefore not survive Noita's own save on quit and continue, or a polymorph/notplayer serialize round trip. This was not verified against the engine.
* **Related state the copy keeps.**
  - `ew_gid_lid.bool=false`, so `do_i_own` is false for your own item. This affects chest-open and forge logic.
  - `ew_immortal`, `wait_for_kill_flag` and zeroed `ExplodeOnDamage` stay until the next `get_item_data` strips some of them (`inventory_helper.lua:116-124`).
* **Fix sketch.** On `taken_over`, undo the remote-copy changes: restore the filename index (keep the original index, or re-serialize and deserialize), set the bool to true or remove it, and remove `ew_immortal`.

### S7. IP hosting wipes the DES store on start (high for #493-IP; not the user's Steam setup)

* **Path.** The tangled host emits `PeerConnected(PeerId(0))` for **itself** (`noita_proxy/tangled/src/lib.rs:43-49`).
  The host then sends `StartGame{init:true}` to itself through the loopback (`net.rs:683-695`), and the handler unconditionally runs `state.des.reset()` (`net.rs:836-841`).
  The loaded `des_entity_storage` is wiped: monsters, wands and items vanish on continue. This matches #493's "IP hosting only" comment.
* **Fix.** Skip the `StartGame` send to `my_id`, or only `des.reset()` on clients or when `!init`.

### S8. Proxy store hygiene (low)

* `DeleteEntity` removes the store entry *before* `remove_gid_from_tree`. The tree lookup goes through the store, so it is a no-op and leaves a stale R-tree point (`proxy des:115-121`).
  A later `RequestAuthority` drains it, logs a warning and leaves a bogus `authority` entry. Fix: swap the two lines.
* `Upload` for a gid already in the tree does not remove the old point (`proxy des:73-79`), which can create double authority and therefore duplicates.
* Double authority can also come from a transient peer disconnect. `noita_disconnected` frees all of that peer's gids while its game keeps owning them, so `DeleteEntity` from one owner turns into a raw-id kill on the other owner's pickup (`proxy des:122-123`).

### Other notes and not-a-bug findings

* Remote player puppets cannot pick items up (bogus `only_pick_this_entity`), which rules out puppet-pickup races.
* Shop items falling through the floor (#444) is addressed by `hold_over_ungenerated_world` (`diff_model:2737`). It applies on track and on every update for loose items. It holds only by disabling `SimplePhysicsComponent`, so items without one (physics-body items) are not held.
* Chest loot appears to be spawned locally on every peer through `ChestOpen` → `add_lua_init_component` (`es.rs:388-413`), and each peer then tracks its own copy. This is a possible duplicate source; check in game.
* Enemy authority transfer drops a loose copy of the enemy's wand (`give_wand(delete=false)`). This looks intentional, since the enemy re-picks it, but it is a duplicate source if that fails.

## 9. Diagnostics to ask the user for

1. When a wand is invisible to the client, does a host **save and continue** make it appear? If so, it was untracked: S1 or S2.
2. Check `noita_log.txt` and the screen for `Failed to update local entity`, `Failed to apply entity infos` or `uhh something went wrong` near the time it happened. Their presence points to S2/S3.
3. Did the wand pass through a full wand inventory (a swap), a death or revive (notplayer), or a polymorph before it became invisible? That points to S1.

## 10. Tests

Unit tests exist only for budget helpers: `diff_model:3156-3198` (4 tests), plus `noita_api/src/poly_gid.rs`.
There are none for sync logic, because almost all of it needs the Lua and Noita runtime.
To run them (not run here; ewext normally targets `i686-pc-windows-gnu` with a pinned nightly per CI):
```
cd ewext && CARGO_TARGET_DIR=/tmp/<scratch>/target-entity ~/.cargo/bin/cargo test --lib entity_sync
cd noita_api && ~/.cargo/bin/cargo test poly_gid
```
Pure-logic candidates for new tests:
* `DesManager` (store, tree and authority invariants, including S8). It needs no game.
* `get_pos_data` spreading.
* An `InterestTracker` hysteresis check.
