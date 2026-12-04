# World sync fix design (reviewed by Fable, 2026-12-04)

Context: dev_notes/world_sync.md (A1/B1: listener edits are dropped; whole-chunk snapshots revert them).

## Design: listener edit forwarding + pending-edit overlay

1. **Recording (WorldModel, outbound):** in `apply_noita_update`, when a pixel changes and its old
   value was `PixelFlags::Fluid` (= static terrain), push `(offset, old)` into per-chunk
   `static_edits`. Cleared in `reset_change_tracking`, `forget_chunk`, `reset`.
2. **Collecting (add_end, before reset)** for chunks in Listening / WantToGetAuth /
   WaitingForAuthority / Transfer:
   - keep an edit only if the inbound pixel is known and == old (echo guard: authority writes
     land in inbound before they reach the game);
   - normalise new value: static stays as-is, anything else becomes air (avoid injecting
     fire/liquid into the authority's game; idempotent + monotone);
   - fake-air guard: skip the chunk this tick if it became all-air with a large edit count
     (unloaded 512-chunks encode as air), never forward Unknown;
   - store in `pending_edits[chunk][offset] = (value, tick)`;
   - in Listening/WantToGetAuth also send `ListenerEdit { delta: ChunkDelta }` to the authority.
3. **Authority (ListenerEdit handler):** require Authority state and source in listeners; mask
   to offsets whose outbound pixel is still Fluid; `inbound_model.apply_chunk_delta` (no extra
   model needed — inbound already holds authority chunks; cut emulation prefers outbound). The
   game re-encodes and the normal delta path propagates. Never write outbound directly.
4. **Ack/expiry:** an inbound ChunkPacket/ListenUpdate covering a pending offset removes it
   (authority has spoken). Expire after ~150 add_end ticks, on unload/reset.
5. **Snapshot overlay:** TransferOk / GotAuthority{Some}: apply snapshot to both models, then write
   pending values into inbound only (full write keeps my edits; my game's next report diffs
   against outbound and propagates as authority). Clear pending. ListenInitialResponse: apply,
   overlay pending onto inbound, re-send ListenerEdit to the new authority.

Wire: reuse `ChunkDelta` (RLE, bounds-clamped, messages lz4'd). Append the enum variant last;
old peers fail to decode and drop the NetMsg (degrades to today's behaviour). Lobbies gate on
ew_version.

## Smaller fixes
- **B2:** RelinquishAuthority from a non-registered sender: store its data, but keep the early
  return (don't touch authority_map, don't broadcast).
- **C5:** `reset()` clears explosion_heap/data/pointer (together) and last_request_priority.
- **C1:** do NOT call `reset()` on Noita reconnect (host would wipe storage + authority map).
  Add `drop_local_game_view()`: Authority chunks -> RelinquishAuthority with outbound data;
  Listening -> ListenStopRequest; then clear chunk_state, both models, chunk_last_update,
  pending edits. Call on game disconnect (`state.ms = None`) and in on_ms_connection.
  Prerequisite for forwarding (a reloaded game diffed against the pre-crash model would
  otherwise forward its whole diff as edits).

## Rejected alternatives
- Editor takes authority on equal priority: still delivers the old authority's snapshot
  (same revert), causes authority ping-pong, inherits the takeover hang.
- Merge-only without forwarding: fixes (b) but not (a).

## Test list
Two-WorldManager harness in `world.rs` tests: equal-priority listener destroys static ->
authority writes air there; no echo; both destroy same pixel -> no-op; non-static churn never
forwarded; Unknown/missing inbound -> no forward; static->liquid forwarded as air; H1
regression (edits in WantToGetAuth + Transfer survive TransferOk); ListenInitialResponse
overlay + resend; ListenerEdit to non-authority/from non-listener dropped; expiry/ack;
fake-air guard; B2; C5; C1; bitcode round trip.
