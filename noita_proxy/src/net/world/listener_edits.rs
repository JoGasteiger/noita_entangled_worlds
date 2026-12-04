//! Listener edit forwarding.
//!
//! Only the chunk authority's game is propagated to other players. Wand casts are replayed on
//! every machine, but not identically, so terrain a listener destroys in its own game used to be
//! dropped: the other player never saw it, and the listener's next whole-chunk snapshot (handover,
//! re-listen, grant from storage) rebuilt it.
//!
//! Now a listener records changes of *static* terrain in its game (see
//! `WorldModel::static_edits`) and sends them to the authority as `ListenerEdit`. Fluids, sand,
//! gases and fire are left alone: both games simulate those independently, so forwarding them
//! would just fight. The authority writes the edit into its game, and from there it propagates to
//! everyone through the normal delta path. Until the authority confirms a pixel, the edit is kept
//! in `pending_edits` and overlaid on any whole-chunk snapshot this peer receives.
//!
//! Design and review: dev_notes/world_sync_fix_design.md.

use tracing::debug;

use super::{
    ChunkState, WorldManager, WorldNetMessage,
    world_model::{ChunkCoord, ChunkDelta, chunk::CompactPixel},
};
use crate::net::{messages::Destination, omni::OmniPeerId};

/// Pending edits not confirmed by the authority after this many `add_end` calls are dropped.
pub(super) const PENDING_EDIT_TTL_UPDATES: u64 = 150;
/// A chunk whose edits in one update reach this count while it reads as all air is assumed to
/// be an unloaded area (the encoder reports those as air), not real destruction.
pub(super) const FAKE_AIR_EDIT_THRESHOLD: usize = 2048;

impl WorldManager {
    /// Collects local static terrain edits of chunks we are not the authority of. Must run after
    /// `chunk_updated_locally` and before the outbound change tracking is reset.
    pub(super) fn collect_listener_edits(&mut self, updated_chunks: &[ChunkCoord]) {
        for &chunk in updated_chunks {
            let authority = match self.chunk_state.get(&chunk) {
                Some(ChunkState::Listening { authority, .. })
                | Some(ChunkState::WantToGetAuth { authority, .. }) => Some(*authority),
                // Authority unknown right now; keep the edits so the snapshot that ends this
                // state doesn't revert them.
                Some(ChunkState::WaitingForAuthority) | Some(ChunkState::Transfer) => None,
                _ => continue,
            };
            let edits = self.local_static_edits(chunk);
            if edits.is_empty() {
                continue;
            }
            let pending = self.pending_edits.entry(chunk).or_default();
            for &(offset, pixel) in &edits {
                pending.insert(offset as u16, (pixel, self.current_update));
            }
            if let Some(authority) = authority {
                debug!("Forwarding {} terrain edits of {chunk:?}", edits.len());
                self.emit_msg(
                    Destination::Peer(authority),
                    WorldNetMessage::ListenerEdit {
                        delta: ChunkDelta::from_pixels(chunk, edits),
                    },
                );
            }
        }
    }

    /// The static terrain this game changed in `chunk` since the last update, as the values to
    /// forward.
    fn local_static_edits(&self, chunk: ChunkCoord) -> Vec<(usize, CompactPixel)> {
        let mut out: Vec<(usize, CompactPixel)> = Vec::new();
        for &(offset, old) in self.outbound_model.static_edits(chunk) {
            let offset = offset as usize;
            // Only edits of terrain we agreed on with the authority. If the inbound model already
            // has something else there, the change is the authority's own write reaching our
            // game (echo), or we were out of sync before.
            if self.inbound_model.compact_pixel(chunk, offset) != Some(old) {
                continue;
            }
            let Some(new) = self.outbound_model.compact_pixel(chunk, offset) else {
                continue;
            };
            if new == old || new.is_unknown() {
                continue;
            }
            // Static -> static is kept as is; anything else becomes air. That way we never inject
            // liquids or fire into the authority's game, and repeating an edit is harmless.
            let value = if new.is_static() {
                new
            } else {
                CompactPixel::air()
            };
            if out.last().is_some_and(|&(o, _)| o == offset) {
                continue;
            }
            out.push((offset, value));
        }
        if out.len() >= FAKE_AIR_EDIT_THRESHOLD && self.outbound_model.is_all_air(chunk) {
            debug!("Not forwarding edits of {chunk:?}: looks like an unloaded area");
            return Vec::new();
        }
        out
    }

    /// Authority side: write a listener's terrain edits into our game. Only pixels that are still
    /// static terrain in our game are touched, so our own changes win over the listener's.
    pub(super) fn handle_listener_edit(&mut self, source: OmniPeerId, delta: &ChunkDelta) {
        let chunk = delta.chunk_coord;
        let Some(ChunkState::Authority { listeners, .. }) = self.chunk_state.get(&chunk) else {
            debug!("Dropping terrain edits of {chunk:?} from {source}: not the authority");
            return;
        };
        if !listeners.contains(&source) {
            debug!("Dropping terrain edits of {chunk:?} from {source}: not a listener");
            return;
        }
        let accepted: Vec<(usize, CompactPixel)> = delta
            .pixels()
            .into_iter()
            .filter(|&(offset, pixel)| {
                self.outbound_model
                    .compact_pixel(chunk, offset)
                    .is_some_and(|current| current.is_static() && current != pixel)
            })
            .collect();
        if accepted.is_empty() {
            return;
        }
        // Into the game only. Our game then reports the change and it reaches every listener as
        // a normal delta; if the write fails, the game keeps reporting the old pixel instead.
        self.inbound_model
            .apply_chunk_delta(&ChunkDelta::from_pixels(chunk, accepted));
    }

    /// The authority sent pixels for `delta`'s chunk: it has the final say on those.
    pub(super) fn ack_pending_edits(&mut self, delta: &ChunkDelta) {
        let chunk = delta.chunk_coord;
        let Some(pending) = self.pending_edits.get_mut(&chunk) else {
            return;
        };
        for (offset, _) in delta.pixels() {
            pending.remove(&(offset as u16));
        }
        if pending.is_empty() {
            self.pending_edits.remove(&chunk);
        }
    }

    /// Drops pending edits the authority never confirmed.
    pub(super) fn expire_pending_edits(&mut self) {
        let now = self.current_update;
        self.pending_edits.retain(|_, pending| {
            pending.retain(|_, (_, tick)| now.saturating_sub(*tick) <= PENDING_EDIT_TTL_UPDATES);
            !pending.is_empty()
        });
    }

    fn pending_delta(&self, chunk: ChunkCoord) -> Option<ChunkDelta> {
        let pending = self.pending_edits.get(&chunk)?;
        Some(ChunkDelta::from_pixels(
            chunk,
            pending.iter().map(|(&o, &(px, _))| (o as usize, px)),
        ))
    }

    /// We just became the authority from someone else's snapshot (already applied to both
    /// models). Keep our unconfirmed edits in what gets written to our game; our game then reports
    /// them and, as the authority now, we send them to everyone.
    pub(super) fn overlay_pending_edits_as_authority(&mut self, chunk: ChunkCoord) {
        if let Some(delta) = self.pending_delta(chunk) {
            self.inbound_model.apply_chunk_delta(&delta);
            self.pending_edits.remove(&chunk);
        }
    }

    /// We just started listening from the authority's snapshot (already applied to the inbound
    /// model). Keep our unconfirmed edits in our game and send them to the new authority.
    pub(super) fn overlay_pending_edits_as_listener(
        &mut self,
        chunk: ChunkCoord,
        authority: OmniPeerId,
    ) {
        if let Some(delta) = self.pending_delta(chunk) {
            self.inbound_model.apply_chunk_delta(&delta);
            self.emit_msg(
                Destination::Peer(authority),
                WorldNetMessage::ListenerEdit { delta },
            );
        }
    }

    /// Our game disconnected or (re)connected. Whatever it had loaded is gone, so stop listening,
    /// give up our authority (handing the host our last copy, which is what a reloaded game gets
    /// back), and forget the local view. Unlike `reset()`, this keeps the host's storage and
    /// authority map, which describe the other players too.
    pub(crate) fn drop_local_game_view(&mut self) {
        let mut emit_queue = Vec::new();
        for (&chunk, state) in self.chunk_state.iter() {
            match state {
                ChunkState::Authority { .. } => emit_queue.push((
                    Destination::Host,
                    WorldNetMessage::RelinquishAuthority {
                        chunk,
                        chunk_data: self.outbound_model.get_chunk_data(chunk),
                        world_num: self.world_num,
                    },
                )),
                ChunkState::Listening { authority, .. }
                | ChunkState::WantToGetAuth { authority, .. } => emit_queue.push((
                    Destination::Peer(*authority),
                    WorldNetMessage::ListenStopRequest { chunk },
                )),
                _ => {}
            }
        }
        if !self.chunk_state.is_empty() {
            debug!(
                "Dropping local world view of {} chunks",
                self.chunk_state.len()
            );
        }
        for (dst, msg) in emit_queue {
            self.emit_msg(dst, msg);
        }
        self.chunk_state.clear();
        self.inbound_model.reset();
        self.outbound_model.reset();
        self.chunk_last_update.clear();
        self.last_request_priority.clear();
        self.pending_edits.clear();
    }
}
