# World (pixel/terrain) sync: how it works and suspected bugs

Scope: pixel world sync only (proxy `WorldManager`, `WorldModel`, the Lua encoder/decoder,
ewext native encode/decode, host-side explosion/cut emulation). Entity sync, holy-mountain
logic and general perf are covered elsewhere.

Version checked: branch `dev-notes`, which matches release v1.6.8 for everything below
(87de4066, bd3a0a50, d522fe8d and c3302c49 are all in v1.6.8). Nothing was run in-game.

---

## 1. Design overview

### 1.1 Data units

* **World chunk = 128x128 px** (`CHUNK_SIZE`, `noita_proxy/src/net/world/world_model.rs:18`).
  Coordinates use `div_euclid`/`rem_euclid` (`world_model.rs:128-135`). Lua does the same with
  `math.floor(px/128)` (`world_sync.lua:229-231`). Pixel offset is `x + y*128` everywhere,
  including the cut code (`world.rs:1268`, `1442`). I found no off-by-one in chunk coordinates.
* **Wire formats**
  * Game to proxy, and proxy to game: `NoitaWorldUpdate` = packed 12-byte header plus 5-byte runs
    `{u16 len-1, i16 material, u8 flags}` (`world_model/encoding.rs:7-24`, `world.lua:12-35`,
    `ewext/src/noita/decode.rs:36-46`). Material `-1` (`u16::MAX`) means "unknown, skip".
    `flags&1` means "static liquid".
  * Proxy to proxy: `ChunkData` (full chunk RLE of `CompactPixel`) and `ChunkDelta` (RLE of
    `Option<CompactPixel>`, `None` = not part of the delta) (`world_model.rs:37-49`).
  * `CompactPixel` = 12 bits: `(material+1)<<1 | flag`, 4095 = Unknown. Materials >= 2046
    degrade to Unknown and are never synced (`world_model/chunk.rs:27-63`).
* **Encoder** (`ewext/src/noita.rs:91-145`, called from `world.lua:186-216`): unloaded 512-chunk
  gives air (0). **Box2D/"Solid" cells are encoded as air (0)**. Liquid cells carry the static
  flag. Lua only encodes a 128-chunk when `DoesWorldExistAt` (`world_sync.lua:103-116`).
* **Decoder** (native default since c3302c49: `ewext/src/noita/decode.rs:330-480`; Lua fallback:
  `world.lua:226-316`): skips `-1`, skips existing Solid cells, compares material only (not
  the static flag), `remove_cell` then `construct_cell`. Writes to unloaded chunks are silently
  dropped.

### 1.2 Per-proxy state (`WorldManager`, `world.rs:179-211`)

| field | meaning |
|---|---|
| `outbound_model` | what *my game* reported (fed by `add_update`, `world.rs:333`). Per-pixel `changed` bits produce the deltas I send. |
| `inbound_model` | what peers told me. Changed bits plus `full_write_chunks` decide what gets written to my game (`world_model.rs:265-275`). |
| `chunk_state` | per-chunk state machine (`ChunkState`, `world.rs:141-168`). |
| `authority_map` | **host only**: chunk to (authority peer, priority). |
| `chunk_storage` | **host only**: last full snapshot of chunks nobody holds, plus host-side explosion/cut emulation. |
| `is_storage_recent` | host: storage is newer than the models (set by cuts, cleared when my game or a ListenUpdate touches the chunk). |
| `explosion_heap/explosion_data/explosion_pointer` | host: explosions whose rays still have to be applied to chunks that are not in storage yet. |

### 1.3 Outbound tick (who sends what, when)

1. Lua `world_sync.on_world_update` (`world_sync.lua:219-260`) encodes rings of chunks around
   the player on a frame schedule (`get_all_chunks`, `world_sync.lua:120-217`) and ends each
   batch with `KEY_WORLD_END` carrying a **priority**. The player's own chunk is priority 0,
   ring 1 is 1, rings 2-3 are 2, and notplayer/spectating is 16. **Lower number wins.**
2. Proxy `add_update` diffs each encoded chunk against `outbound_model`. Changed pixels get
   `changed` bits and the chunk goes into `updated_chunks` (`world_model.rs:150-218`).
   A chunk nobody changed never enters the state machine.
3. `add_end` (`world.rs:338-373`) calls `chunk_updated_locally` for every updated chunk
   (`world.rs:375-507`):
   * no state: `RequestAuthority{priority}` (sent in the next `update()`, `world.rs:536-550`).
   * `Authority`: send the delta to every listener (`ChunkPacket`), or an inline
     `ListenUpdate{take_auth:true}` to a pending higher-priority `new_authority`. After that,
     `stop_sending=true` (`world.rs:448-500`).
   * `Listening` with a better local priority: go to `WantToGetAuth` and send `LoseAuthority`
     to the authority (`world.rs:404-422`).
   * **Every other case (Listening with an equal or worse priority, WaitingForAuthority, Transfer,
     WantToGetAuth with no priority change): the local delta is discarded.** `add_end` then
     calls `outbound_model.reset_change_tracking()` (`world.rs:372`).

### 1.4 Authority protocol (host arbitrates)

* `RequestAuthority` goes to the host (`world.rs:739-772`):
  * free: `emit_got_authority` (`world.rs:685-718`). This sends `GotAuthority{chunk_data =
    storage}` if storage has the chunk. If storage has no copy, it sends `None` and the new
    authority uploads its own copy with `UpdateStorage` (`world.rs:836-857`). If pending
    explosion rays exist for the chunk and there is no storage, the host first asks the
    requester for its chunk (`GetChunk`), carves the explosion into it, and only then grants
    (`world.rs:697-704`, `859-881`).
  * taken, and the requester has a better priority with `can_wait=false`:
    `emit_transfer_authority`, which **updates `authority_map` immediately** (`world.rs:720-734`).
    The requester then sends `RequestAuthorityTransfer` to the old authority. The old authority
    replies `TransferOk{full chunk, listeners}` to the requester, `UpdateStorage` to the host,
    and goes to `UnloadPending` (`world.rs:1087-1117`). The new authority installs the snapshot
    in both models (so the game gets a **full write**) and sends `NotifyNewAuthority` to the
    listeners (`world.rs:1118-1143`).
  * otherwise: `AuthorityAlreadyTaken`. The requester sends `ListenRequest` to the authority,
    which replies `ListenInitialResponse{full chunk}`. The listener gets a **full write**
    (`world.rs:917-977`).
* Unloading: `update()` (`world.rs:509-639`) uses `should_kill` (about ±3 chunks around the
  player, or ±2 around the player and camera) to move far chunks to `UnloadPending`. An
  authority sends `RelinquishAuthority{full outbound chunk}` to the host. The host stores it and
  broadcasts `ListenAuthorityRelinquished`, which makes listeners drop the chunk and re-request
  (`world.rs:883-916`, `1062-1064`). `UnloadPending` chunks are removed from both models
  (`world.rs:630-638`).
* Peer leaves or is kicked: `handle_peer_left` (`world.rs:1181-1230`) drops that peer's entries
  from `authority_map` and broadcasts `ListenAuthorityRelinquished`. **No chunk data is
  recovered**, so the next grant comes from whatever storage holds.

### 1.5 Inbound tick

`ChunkPacket`/`ListenUpdate` are applied as deltas only if the chunk is `Listening` or
`WantToGetAuth`; everything else is dropped with `continue` (`world.rs:1037-1061`).
`get_noita_updates` (`world.rs:641-651`) emits deltas as "changed pixels plus -1 everywhere
else". Chunks that received a snapshot (`apply_chunk_data`) in this tick are emitted **whole**
(`world_model.rs:258-275`, `366-373`; change 87de4066). Updates are written to the game socket.
If the socket is down (`state.ms == None`) they are silently dropped (`net.rs:583-586`) and
change tracking is reset anyway.

### 1.6 Explosion and terrain cuts (host only)

* `explosion_cuts.lua` (host only, `explosion_cuts.lua:181-240`) watches every projectile with
  `on_death_explode` and every `CellEaterComponent` and `MagicConvertMaterialComponent` entity.
  It sends `cut_through_world_explosion` (batched by `flush_exp`), `cut_through_world_line`/
  `_circle` (cell eaters; one message per frame of movement), and `_circle` with a material
  (convert). Since d522fe8d these go out on the frame they happen. `GameCutThroughWorldVertical`
  (beam from sky) gives `cut_through_world` (`world_sync_cuts/*.lua`).
* The proxy (`net.rs:1419-1510`) carves these into **host `chunk_storage` only**
  (`world.rs:1232-1565`, `1721-1775`, `2042-2075`). Source pixels come from storage if
  `is_storage_recent`, else from `outbound`/`inbound` model, else from storage, else ("nice
  terraforming") an all-Unknown chunk. The result goes back into storage and the chunk is
  marked `is_storage_recent`. Explosions do ray marching with per-material durability and
  hardness from the `material_list` message (`net.rs:1377-1418`). Rays that leave the known
  chunks are parked in `explosion_pointer`/`explosion_data` and applied when someone is first
  granted that chunk.
* This only matters for chunks that nobody is currently loading: it reaches a game only through
  a `GotAuthority` that carries storage data. Loaded chunks get the explosion from the games
  themselves, because projectiles are entity-synced and explode on both sides.

### 1.7 Persistence

* `chunk_storage` is the only persisted world state. It is loaded in `WorldManager::new`
  (`world.rs:257`) and saved **only in `Drop for WorldManager`** (`world.rs:2415-2422`), and only
  if `mark_game_started` ran (`bookkeeping/save_state.rs:57-61`). Nothing is saved periodically.
* `reset()` (`world.rs:653-661`) runs on world_num change (`world.rs:385-394`), `reset_world`
  (ending), `StartGame`, and `end_run`. It **does not clear `explosion_heap`,
  `explosion_data`, `explosion_pointer`, `last_request_priority` or `materials`**.
* **Nothing in world sync reacts to the Noita game disconnecting or reconnecting while the proxy
  keeps running.** `NoitaDisconnected` only touches DES/entities (`net.rs:587-592`, `895-901`).
  `on_ms_connection` (`net.rs:1002+`) does not reset or resync the world.
* The host also broadcasts every storage update as `MapData` for the minimap (`net.rs:653-662`,
  thread in `world.rs:236-255`).

### 1.8 Intended design (docs/distributed_world_sync.drawio)

States: Unsynced, Request authority, Authority, Listener, Transfer. The labels say "Got authority
(also load existing state here, if any)", "Relinquish authority (and save existing state to
host)", "Authority taken because higher priority (and send existing state to new authority)",
and "On error: retry". The code follows this. The diagram has no notion of a listener
contributing edits: **only the authority's game is ever truth**.

---

## 2. Suspected bugs

Ranked by how well each one explains the user's symptoms. Confidence is my estimate from
reading the code only.

### (b) "Destroyed terrain rebuilds itself for the host"

**B1. Full-snapshot writes stomp the receiver's un-propagated local edits. Confidence: high.**
Code path: every authority change installs a snapshot taken from *someone else's* view and writes
it to the game whole (`full_write_chunks`, `world_model.rs:366-373`):
* `TransferOk` (`world.rs:1118-1143`): the host had a better priority, so it took over (A).
  The snapshot is the client's outbound model, which does not contain the host edit that
  triggered the takeover (that edit was discarded at `world.rs:403-507` while the host was
  Listening or WantToGetAuth). Result: the crater refills on the host.
* `ListenInitialResponse` (`world.rs:959-977`): the host loses authority (old authority goes to
  `UnloadPending` at `world.rs:1101`, and the models forget the chunk at `world.rs:630-638`).
  Its next local change re-enters `RequestAuthority`, then `AuthorityAlreadyTaken`, then
  `ListenRequest`, and the client's full chunk arrives one Steam round trip later. Anything the
  host destroyed during that window was never sent and is overwritten.
* `GotAuthority{storage}` (`world.rs:685-718`, `836-848`): the client relinquishes
  (`world.rs:588-608`). Storage now holds the client's view, which lacks host-only edits.
  `ListenAuthorityRelinquished` (`world.rs:1062`) makes the host re-request, and the host gets
  the client's view written whole.

Race: any time terrain destruction happened on the listener's game but not the authority's
(non-replicated effects, nondeterministic explosions, cell eaters, physics, or debris
differences). Edits by a listener are never merged; the next snapshot erases them.

Fix sketch:
1. Let listeners forward their deltas to the authority (new `ListenerDelta` message, applied by
   the authority to its inbound model and so to its game) instead of dropping them at
   `world.rs:503`.
2. Or, at minimum, when a snapshot is applied, keep pixels that the receiver changed locally
   since the previous tick: merge `outbound.changed` over the snapshot before marking
   `full_write`.
3. On `TransferOk`, the new authority should prefer its *own* outbound pixels where it has
   changes, and send those as a delta to listeners.

**B2. A Relinquish dropped during the transfer race leaves stale storage, which is then
granted. Confidence: medium.**
Code path: `emit_transfer_authority` sets `authority_map[chunk] = requester` *before* the
transfer happens (`world.rs:720-727`). If the old authority relinquishes at the same time (it
moved away), its `RelinquishAuthority{fresh data}` hits `state.0 != source` and is discarded
**including the data** (`world.rs:894-901`). Its `RequestAuthorityTransfer` handler then sees
`UnloadPending` or no state and replies `TransferFailed` (`world.rs:1110-1116`). The requester
sends `RelinquishAuthority{None}` and re-requests (`world.rs:1144-1166`). The host now has no
authority and old storage, so it grants `GotAuthority{stale storage}` and the game gets a full
write. Recent destruction reverts, and because the requester is now authority, the stale
terrain also spreads to the other player (also counts toward (a)).
Fix: in `RelinquishAuthority`, always store `chunk_data` if it is `Some` (it is the freshest full
copy the host will ever see), even when the sender is no longer the registered authority. Better
still, version storage (see B4).

**B3. A re-request by the current authority can receive stale storage. Confidence: low-medium.**
`emit_got_authority` (`world.rs:685-705`): when `source == authority` and there are pending
`explosion_pointer` rays and storage exists, it carves the stored copy and sends **storage** as
`GotAuthority` chunk data, which overwrites everything the authority did since its last upload.
This happens e.g. after a peer-side `reset()` (world_num change) while the host still maps it as
authority, or after `AskForAuthority`/`TransferFailed` loops. The `//TODO doesn't work` comment
on that line points here too.
Fix: never send storage to the peer that is already authority. Instead, send the explosion
rays (or a carved delta computed against the authority's uploaded copy).

**B4. Storage has no freshness or versioning. Confidence: medium (design weakness behind
B1-B3 and C2).**
Storage is only refreshed on relinquish or transfer. Any path that clears authority without data
(`handle_peer_left` `world.rs:1215-1229`, `RelinquishAuthority{None}` `world.rs:1076-1083` and
`1159-1165`) leaves a snapshot that may be tens of minutes old. The next grant writes it whole.
Fix: have the authority push periodic `UpdateStorage` (for example on every N-th delta, or
apply its deltas to host storage when the host listens), or add a generation counter per chunk
and refuse to grant from storage older than the last delta the host saw.

### (a) "Destroyed terrain sometimes not synced to the other player"

**A1. Listener edits are discarded by design. Confidence: high.**
`chunk_updated_locally` (`world.rs:403-507`) drops the delta for Listening chunks with equal or
worse priority, for `WantToGetAuth` with no priority change, and for `WaitingForAuthority` and
`Transfer`. `add_end` then wipes change tracking (`world.rs:372`). Two players standing in the
same or adjacent chunks (a holy mountain) both have priority 0 or 1, so **neither takes over
from the other**. Whatever the non-authority destroys reaches the other player only if their own
game happened to simulate the same destruction. When the host is the listener, host destruction
is "not synced to the other player", which matches the report.
Fix: same as B1.1 (forward listener deltas to the authority). Alternatively, on equal priority,
let the editor take authority.

**A2. Takeover can hang in `WantToGetAuth` forever. Confidence: medium.**
The handoff only happens when the *authority* next changes that chunk locally (the `take_auth`
branch lives inside `chunk_updated_locally`'s Authority arm, `world.rs:448-500`). If the
authority's copy is static, it never sends `ListenUpdate{take_auth}`. The would-be authority
stays in `WantToGetAuth`, and all its edits are dropped (A1).
Fix: handle `LoseAuthority` immediately (`world.rs:794-813`): send `take_auth` from the message
handler, or let the host transfer directly.

**A3. Since 87de4066 nothing self-heals. Confidence: medium-high as an amplifier.**
Inbound updates are now written as deltas only (`world_model.rs:226-250`). Every lost write is
now permanent until the next snapshot event. Losses include:
* the game socket is down (`net.rs:583-586`, then `reset_change_tracking`);
* the target 512-chunk is not loaded in the receiver's game (`decode.rs:399-410`);
* an existing Box2D/Solid cell sits there (`decode.rs:421-425`);
* `construct_cell` returns null;
* a native decode rejection drops the whole blob (`world_sync.lua:271-293`);
* a `ChunkPacket` arrives while the chunk is in a non-Listening state (`world.rs:1056`).

The 6a50a715 commit message and `world_sync.lua` comments still assume "world sync is a
full-chunk resend, so a dropped chunk is corrected by the next one". That stopped being true
with 87de4066.
Fix: periodic low-rate full resync. For example, the authority sends a full `ChunkData` per
listened chunk every N seconds, or a checksum per chunk triggers a resend on mismatch. Also stop
resetting inbound tracking while `ms` is `None`.

**A4. `stop_sending` blocks deltas to all listeners during a handoff. Confidence: low for two
players.**
Once `take_auth` is sent, *all* listeners stop getting deltas (`world.rs:466-500`) until the
transfer completes. Those deltas are never resent; `TransferOk` reaches only the new authority.
With two players the only listener is the new authority, so this is mostly harmless here.

**A5. Minor fidelity issues. Confidence: low.**
* Box2D cells are encoded as air (`ewext/src/noita.rs:117`), so receivers get air written where
  the sender has physics bodies.
* Decode compares material only, so static and dynamic liquid mismatches persist
  (`decode.rs:427-436`).
* Lua decode uses the wrong mask: `bit.band(flags, C.CELL_TYPE_LIQUID)` (`world.lua:283`).
  This only matters on the fallback path.
* Materials >= 2046 are never synced (`chunk.rs:56-60`).
* A material-id mismatch between players (mod order) corrupts everything. Look for
  "MATERIALS DIFFER" in game (`explosion_cuts.lua:157-168`).
* New authority after `TransferOk` registers itself in its own `listeners` (the set came from
  the old authority and includes the requester) and sends `ChunkPacket`s to itself
  (`world.rs:1126-1142`). This is harmless.
* `TransferOk` priority falls back to 0 because `last_request_priority` is not set on the
  `ListenUpdate`/`AskForAuthority` request paths (`world.rs:1005-1011`, `780-791`, `1138`).
  It self-corrects via `ChangePriority`.

### (c) 45 min AFK in a holy mountain, then lag, crash, and the holy mountain erased after reload

**C1. No world resync when Noita reconnects to a running proxy. Confidence: medium-high that
this contributes.**
When Noita crashes and is restarted against the same proxy, `WorldManager` keeps
`chunk_state`, `authority_map`, `outbound_model` and `inbound_model` from before the crash.
Nothing in `net.rs:587-592`, `895-901` or `on_ms_connection` touches world sync. Consequences:
* The reloaded player keeps its old Listening states, so it **never gets a full snapshot again**
  for those chunks (only deltas). Whatever its reloaded world looks like stays that way.
* If the reloaded player is authority for the holy mountain chunks, its freshly loaded world is
  diffed against the pre-crash `outbound_model` (`world_model.rs:150-218`). Every difference is
  pushed to the other player as an **authoritative delta**. If Noita's own save after the crash
  lacks the holy mountain pixels (chunks that stayed loaded for 45 minutes and were never
  written to disk, or regenerated without the pixel scene), the other player's holy mountain
  is erased too.
* All inbound deltas sent while the game was down are dropped (A3).

Fix: on `on_ms_connection` (and `NoitaDisconnected`), call `world.reset()` locally. Relinquish
held authority to the host *with* data from `outbound_model` before resetting. Have the other
peers send `ListenStopRequest`/re-listen so the reconnecting game gets full `ListenInitialResponse`
snapshots from the healthy peer.

**C2. Host storage is persisted only on clean proxy exit, and granted blindly on reload.
Confidence: medium.**
`world_chunks.bit` is written only in `Drop for WorldManager` (`world.rs:2415`). After a proxy
restart, every chunk anyone requests is granted with storage data and written **whole** to the
game (`world.rs:685-718`, `836-848`). That storage holds whatever was last relinquished, plus
host cut emulation (C3), possibly from an older session. A full write of a stale or carved
snapshot over the holy mountain chunks removes or alters it. Storage cannot be told apart from
fresh terrain because there is no version or timestamp.
Fix: persist storage periodically. On load, mark all stored chunks as "hint only". For the first
grant after a load, ask the requester for its copy (as `GetChunk` already does) and prefer it,
then carve pending explosions into it.

**C3. Host cut emulation ignores the game's own protections. Confidence: medium as a source of
wrong storage; low that it explains this exact incident.**
* `cut_through_world_line`/`_circle` (cell eaters, material conversion; `world.rs:1281-1565`)
  remove any pixel that is Unknown or `can_remove(true,false)`. That covers every static or
  sand material regardless of durability and of the CellEater's own `ignored_material`/
  `materials` filters (`explosion_cuts.lua:69-112` only checks `only_stain`,
  `limited_materials` and physics bodies). Holy mountain brick (`templebrick_static`, static
  liquid) qualifies. Worm-type cell eaters near a holy mountain therefore carve holy mountain
  brick in host storage.
* With "nice terraforming", chunks with no information get air circles regardless of material.
* The explosion path checks durability via `materials`, but `materials` lookups default to "no
  resistance / removable" for unknown ids (`world.rs:1433-1436`, `1642-1648`, `1945-1950`).
  `material_list` parsing stops at the **first** entry that fails to parse, because the
  `while let` needs all 7 fields (`net.rs:1380-1417`). For example, a `CellDataChild` without
  `wang_color` sends the Lua string `"nil"`. That silently truncates the table. Check the proxy
  log for "bad materials data".
* All of this lands in storage and becomes visible only through C2 or B2-B4. That is exactly
  what happens after a crash or reload.

Fix: have the eater cut respect durability and the component's material filters (send them from
Lua), and never carve `[indestructible]`/temple materials. Fail loudly on `material_list` parse
errors instead of truncating.

**C4. Lag or backlog leads to a kick, which grants stale storage. Confidence: low-medium.**
A long-lagging session can hit `SendBacklogStuck`, after which the host kicks the client
(`net.rs:744-756`). `handle_peer_left` then drops all the client's authority without data
(`world.rs:1215-1229`). The host re-requests and receives full writes of old storage (B4/C2).
So a lag-induced disconnect is itself a path to "terrain reverts or disappears".

**C5. Unbounded explosion state. Confidence: high that it exists; low that it caused the
45-minute lag.**
`explosion_heap` and `explosion_data` only grow. They are popped only when an explosion had no
unloaded part (`world.rs:1768-1770`) and are never compacted. `explosion_pointer` entries for
chunks nobody visits live forever. **`reset()` clears none of them**, so after `end_run` or
`StartGame` the old run's pending rays get carved into the new run's chunks with the same
coordinates the first time they are granted (`world.rs:697-704`). An idle holy mountain
produces few explosions, so this is unlikely to be the 45-minute lag source. Nothing else in
`WorldManager` grows per tick: `chunk_last_update` and `last_request_priority` are bounded by
chunks visited.
Fix: clear all three in `reset()`. Expire pointers older than N minutes and drop heap entries
with no pointers left.

**Not world sync, but worth handing to the holy mountain/entity agents:** after a crash, Noita's
own save will not contain chunks that stayed loaded for the whole session. Pixel scenes are
mirrored to peers via `ew_sync_pixel_scene` (`wang_hooks/synced_pixel_scenes.lua`,
`wang_hooks.lua:274-288`), and spawn functions are gated by the persisted uniq-flags
(`wang_hooks.lua:256-266`). Whether a regenerated holy mountain chunk gets its pixel scene again
after a crash depends on that logic. If it does not, C1 then propagates the hole to the other
player.

On "crashed when moving": nothing conclusive in world sync. The native decode (default-on since
c3302c49, `decode.rs`) calls `remove_cell` and then may skip `construct_cell` (null result,
material out of range). If `remove_cell` does not null the slot, that leaves a dangling cell
pointer. The Lua path has the same pattern, so it is probably fine, but toggling
`quant.ew.native_world_decode` off is a cheap A/B test if crashes repeat.

---

## 3. Tests

* Existing: `world_model.rs:392-597` (wire bounds, delta-vs-snapshot emission), `chunk.rs:136-185`
  (compact pixel round trip and a perf micro-benchmark), and `world.rs:2614-3406` (explosion,
  cut image and perf tests, `#[serial]`, writing `/tmp/ew_tmp_save`). None of them cover the
  authority state machine.
* Run (not run during this review):
  `cd noita_proxy && CARGO_TARGET_DIR=<scratch>/target-world ~/.cargo/bin/cargo test --lib net::world::world_model`
  (or `--lib world` for the explosion tests, which are slow). Running them in release is
  advisable.
* Suggested extension: build a two-peer harness in a `#[cfg(test)]` module of `world.rs`. Create
  host and client `WorldManager::new(...)`, pump `get_emitted_msgs()` into the other side's
  `handle_msg(src, msg)`, drive each side with `add_update(NoitaWorldUpdate)` and
  `add_end(prio, &[world_num])`, and read `get_noita_updates()`. Repro tests worth writing
  first:
  1. Listener with equal priority edits a pixel: assert it reaches the authority (fails today,
     A1).
  2. Listener with better priority edits, then a takeover happens: assert the edit survives the
     `TransferOk` full write (fails today, B1).
  3. Relinquish racing a transfer: assert storage holds the relinquished data (fails today, B2).
  4. `reset()` clears explosion state (fails today, C5).
