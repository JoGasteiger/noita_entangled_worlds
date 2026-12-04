//! Two-peer tests of the chunk authority protocol, with a fake game per peer.
//!
//! Each `Peer` drives its `WorldManager` the way `net.rs` does every tick: report the game's
//! pixels (`add_update` + `add_end`), deliver emitted messages, `update()`, then write
//! `get_noita_updates()` back into the fake game.

use std::sync::atomic::{AtomicU32, Ordering};

use super::{
    ChunkState, WorldManager, WorldNetMessage,
    listener_edits::FAKE_AIR_EDIT_THRESHOLD,
    world_model::{
        CHUNK_SIZE, ChunkCoord, ChunkData, ChunkDelta,
        chunk::{CompactPixel, Pixel, PixelFlags},
        encoding::{NoitaWorldUpdate, PixelRunner, RawPixel},
    },
};
use crate::{
    bookkeeping::save_state::SaveState,
    net::{
        messages::{Destination, MessageRequest},
        omni::OmniPeerId,
    },
};

const AREA: usize = CHUNK_SIZE * CHUNK_SIZE;
const CHUNK: ChunkCoord = ChunkCoord(0, 0);
const HOST: OmniPeerId = OmniPeerId(1);
const CLIENT: OmniPeerId = OmniPeerId(2);
/// Static terrain, like rock_static.
const ROCK: RawPixel = RawPixel {
    material: 5,
    flags: 1,
};
const ROCK2: RawPixel = RawPixel {
    material: 6,
    flags: 1,
};
const AIR: RawPixel = RawPixel {
    material: 0,
    flags: 0,
};
const SAND: RawPixel = RawPixel {
    material: 7,
    flags: 0,
};
const WATER: RawPixel = RawPixel {
    material: 8,
    flags: 0,
};

static SAVE_DIR_COUNTER: AtomicU32 = AtomicU32::new(0);

struct Peer {
    id: OmniPeerId,
    world: WorldManager,
    game: Vec<RawPixel>,
}

impl Peer {
    fn new(id: OmniPeerId, is_host: bool) -> Self {
        let n = SAVE_DIR_COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("ew_sync_test_{}_{n}", std::process::id()));
        let (world, _, _, _, _) = WorldManager::new(is_host, id, SaveState::new(dir));
        Peer {
            id,
            world,
            game: vec![ROCK; AREA],
        }
    }

    /// The game reports the whole chunk, as world_sync.lua does.
    fn report(&mut self, priority: u8) {
        let mut runner = PixelRunner::new();
        for &px in &self.game {
            runner.put_pixel(px);
        }
        let update = runner.into_noita_update(0, 0, (CHUNK_SIZE - 1) as u8, (CHUNK_SIZE - 1) as u8);
        self.world.add_update(update);
        // Player and camera in chunk (0, 0), not a notplayer, world 0.
        self.world.add_end(priority, &[0, 0, 0, 0, 0, 0]);
    }

    /// Writes what the proxy sends to the game, skipping Unknown like the real decoders.
    fn apply_game_updates(&mut self) {
        for bytes in self.world.get_noita_updates() {
            let update = NoitaWorldUpdate::load(&bytes);
            assert_eq!((update.header.x, update.header.y), (0, 0));
            let mut offset = 0;
            for run in &update.runs {
                for _ in 0..run.length {
                    if run.data.material != u16::MAX {
                        self.game[offset] = run.data;
                    }
                    offset += 1;
                }
            }
        }
    }

    fn state(&self) -> Option<&ChunkState> {
        self.world.chunk_state.get(&CHUNK)
    }
}

/// Runs both peers' message exchange until it settles. `drop` can discard messages in flight.
fn pump(
    host: &mut Peer,
    client: &mut Peer,
    mut drop: impl FnMut(OmniPeerId, &WorldNetMessage) -> bool,
) -> Vec<(OmniPeerId, WorldNetMessage)> {
    let mut delivered = Vec::new();
    for _ in 0..32 {
        let mut queue: Vec<(OmniPeerId, MessageRequest<WorldNetMessage>)> = Vec::new();
        queue.extend(
            host.world
                .get_emitted_msgs()
                .into_iter()
                .map(|m| (host.id, m)),
        );
        queue.extend(
            client
                .world
                .get_emitted_msgs()
                .into_iter()
                .map(|m| (client.id, m)),
        );
        if queue.is_empty() {
            return delivered;
        }
        for (src, req) in queue {
            if drop(src, &req.msg) {
                continue;
            }
            delivered.push((src, req.msg.clone()));
            let targets: Vec<OmniPeerId> = match req.dst {
                Destination::Peer(p) => vec![p],
                Destination::Host => vec![HOST],
                Destination::Broadcast => vec![HOST, CLIENT],
                Destination::Peers(peers) => peers,
            };
            for target in targets {
                if target == src {
                    continue;
                }
                let peer = if target == HOST {
                    &mut *host
                } else {
                    &mut *client
                };
                peer.world.handle_msg(src, req.msg.clone());
            }
        }
    }
    panic!("messages did not settle");
}

fn keep_all(_: OmniPeerId, _: &WorldNetMessage) -> bool {
    false
}

/// One tick of both peers, like net.rs: report, exchange, update, write back.
fn tick(host: &mut Peer, client: &mut Peer, host_prio: u8, client_prio: u8) {
    host.report(host_prio);
    client.report(client_prio);
    pump(host, client, keep_all);
    host.world.update();
    client.world.update();
    pump(host, client, keep_all);
    host.apply_game_updates();
    client.apply_game_updates();
}

/// Host is the authority of the chunk, client listens to it.
fn host_authority_client_listening() -> (Peer, Peer) {
    let mut host = Peer::new(HOST, true);
    let mut client = Peer::new(CLIENT, false);
    host.report(0);
    pump(&mut host, &mut client, keep_all);
    host.world.update();
    pump(&mut host, &mut client, keep_all);
    tick(&mut host, &mut client, 0, 1);
    tick(&mut host, &mut client, 0, 1);
    assert!(matches!(host.state(), Some(ChunkState::Authority { .. })));
    assert!(matches!(
        client.state(),
        Some(ChunkState::Listening {
            authority: HOST,
            ..
        })
    ));
    (host, client)
}

fn count_listener_edits(msgs: &[(OmniPeerId, WorldNetMessage)], from: OmniPeerId) -> usize {
    msgs.iter()
        .filter(|(src, m)| *src == from && matches!(m, WorldNetMessage::ListenerEdit { .. }))
        .count()
}

#[test]
fn listener_destruction_reaches_authority() {
    let (mut host, mut client) = host_authority_client_listening();
    for o in 100..110 {
        client.game[o] = AIR;
    }
    tick(&mut host, &mut client, 0, 1);
    for o in 100..110 {
        assert_eq!(
            host.game[o], AIR,
            "pixel {o} should be destroyed on the authority"
        );
    }
    assert_eq!(host.game[99], ROCK);
    // The authority's game reports the change and sends it back; that confirms the edit.
    tick(&mut host, &mut client, 0, 1);
    assert!(client.world.pending_edits.is_empty());
    assert_eq!(client.game[105], AIR);
}

#[test]
fn authority_writes_are_not_echoed() {
    let (mut host, mut client) = host_authority_client_listening();
    host.game[200] = AIR;
    host.report(0);
    pump(&mut host, &mut client, keep_all);
    client.apply_game_updates();
    assert_eq!(client.game[200], AIR);
    client.report(1);
    let msgs = pump(&mut host, &mut client, keep_all);
    assert_eq!(count_listener_edits(&msgs, CLIENT), 0);
    assert!(client.world.pending_edits.is_empty());
}

#[test]
fn same_destruction_on_both_sides_is_harmless() {
    let (mut host, mut client) = host_authority_client_listening();
    host.game[300] = AIR;
    client.game[300] = AIR;
    client.report(1);
    pump(&mut host, &mut client, keep_all);
    host.report(0);
    pump(&mut host, &mut client, keep_all);
    host.apply_game_updates();
    client.apply_game_updates();
    assert_eq!(host.game[300], AIR);
    assert_eq!(client.game[300], AIR);
}

#[test]
fn non_static_changes_are_not_forwarded() {
    let (mut host, mut client) = host_authority_client_listening();
    // Make some sand appear on both sides first, then let it move on the client only.
    host.game[400] = SAND;
    host.game[401] = AIR;
    tick(&mut host, &mut client, 0, 1);
    assert_eq!(client.game[400], SAND);
    assert_eq!(client.game[401], AIR);
    client.game[400] = AIR;
    client.game[401] = WATER;
    client.report(1);
    let msgs = pump(&mut host, &mut client, keep_all);
    assert_eq!(count_listener_edits(&msgs, CLIENT), 0);
}

#[test]
fn static_to_liquid_is_forwarded_as_air_and_static_to_static_as_is() {
    let (mut host, mut client) = host_authority_client_listening();
    client.game[500] = WATER;
    client.game[501] = ROCK2;
    tick(&mut host, &mut client, 0, 1);
    assert_eq!(host.game[500], AIR);
    assert_eq!(host.game[501], ROCK2);
}

#[test]
fn authority_changes_win_over_listener_edits() {
    let (mut host, mut client) = host_authority_client_listening();
    // The authority turned the pixel into something non-static; the listener's later edit of
    // the (from its point of view still) static pixel must not override it.
    host.game[600] = SAND;
    host.report(0);
    client.game[600] = AIR;
    client.report(1);
    // Deliver the client's edit before the host's delta reaches the client.
    pump(&mut host, &mut client, keep_all);
    host.apply_game_updates();
    assert_eq!(host.game[600], SAND);
}

/// The host takes the chunk over from the client while digging. The edits it made as a listener
/// must survive the handover snapshot, which is the client's view.
#[test]
fn edits_survive_authority_transfer_snapshot() {
    let mut host = Peer::new(HOST, true);
    let mut client = Peer::new(CLIENT, false);
    client.report(1);
    pump(&mut host, &mut client, keep_all);
    client.world.update();
    pump(&mut host, &mut client, keep_all);
    tick(&mut host, &mut client, 2, 1);
    tick(&mut host, &mut client, 2, 1);
    assert!(matches!(client.state(), Some(ChunkState::Authority { .. })));
    assert!(matches!(host.state(), Some(ChunkState::Listening { .. })));

    // The host walks in (better priority) and digs; its forwarded edit is lost in flight.
    for o in 700..720 {
        host.game[o] = AIR;
    }
    host.report(0);
    pump(&mut host, &mut client, |src, m| {
        src == HOST && matches!(m, WorldNetMessage::ListenerEdit { .. })
    });
    assert!(matches!(
        host.state(),
        Some(ChunkState::WantToGetAuth { .. })
    ));
    assert!(!host.world.pending_edits.is_empty());

    // The client changes something unrelated, which hands the chunk over.
    client.game[10] = AIR;
    for _ in 0..4 {
        tick(&mut host, &mut client, 0, 1);
    }
    assert!(matches!(host.state(), Some(ChunkState::Authority { .. })));
    for o in 700..720 {
        assert_eq!(
            host.game[o], AIR,
            "host's edit at {o} was reverted by the handover"
        );
        assert_eq!(
            client.game[o], AIR,
            "host's edit at {o} never reached the client"
        );
    }
    assert_eq!(host.game[10], AIR);
}

#[test]
fn listener_edit_from_non_listener_is_dropped() {
    let (mut host, _client) = host_authority_client_listening();
    let delta = ChunkDelta::from_pixels(CHUNK, [(5, CompactPixel::air())]);
    host.world
        .handle_msg(OmniPeerId(99), WorldNetMessage::ListenerEdit { delta });
    host.apply_game_updates();
    assert_eq!(host.game[5], ROCK);
}

#[test]
fn listener_edit_to_non_authority_is_dropped() {
    let (_host, mut client) = host_authority_client_listening();
    let delta = ChunkDelta::from_pixels(CHUNK, [(5, CompactPixel::air())]);
    client
        .world
        .handle_msg(HOST, WorldNetMessage::ListenerEdit { delta });
    client.apply_game_updates();
    assert_eq!(client.game[5], ROCK);
}

#[test]
fn unconfirmed_edits_expire() {
    let (mut host, mut client) = host_authority_client_listening();
    client.game[800] = AIR;
    client.report(1);
    // Lose the edit, and keep the host from ever sending that pixel.
    pump(&mut host, &mut client, |src, m| {
        src == CLIENT && matches!(m, WorldNetMessage::ListenerEdit { .. })
    });
    assert!(!client.world.pending_edits.is_empty());
    for _ in 0..(super::listener_edits::PENDING_EDIT_TTL_UPDATES + 2) {
        client.report(1);
        client.world.get_emitted_msgs();
    }
    assert!(client.world.pending_edits.is_empty());
}

#[test]
fn unloaded_area_reading_as_air_is_not_forwarded() {
    let (mut host, mut client) = host_authority_client_listening();
    client.game = vec![AIR; AREA];
    client.report(1);
    let msgs = pump(&mut host, &mut client, keep_all);
    assert!(AREA >= FAKE_AIR_EDIT_THRESHOLD);
    assert_eq!(count_listener_edits(&msgs, CLIENT), 0);
    host.apply_game_updates();
    assert_eq!(host.game[0], ROCK);
}

#[test]
fn relinquish_from_old_authority_is_stored() {
    let mut host = Peer::new(HOST, true);
    host.world.authority_map.insert(CHUNK, (CLIENT, 0));
    let data = ChunkData::new(9);
    host.world.handle_msg(
        OmniPeerId(3),
        WorldNetMessage::RelinquishAuthority {
            chunk: CHUNK,
            chunk_data: Some(data),
            world_num: 0,
        },
    );
    assert!(host.world.chunk_storage.contains_key(&CHUNK));
    assert_eq!(host.world.authority_map.get(&CHUNK), Some(&(CLIENT, 0)));
    assert!(host.world.get_emitted_msgs().is_empty());
}

#[test]
fn reset_clears_explosion_state() {
    let mut host = Peer::new(HOST, true);
    host.world.explosion_pointer.insert(CHUNK, vec![0]);
    host.world.last_request_priority.insert(CHUNK, 1);
    host.world.reset();
    assert!(host.world.explosion_pointer.is_empty());
    assert!(host.world.explosion_data.is_empty());
    assert!(host.world.explosion_heap.is_empty());
    assert!(host.world.last_request_priority.is_empty());
}

#[test]
fn dropping_local_view_keeps_host_bookkeeping() {
    let (mut host, mut client) = host_authority_client_listening();
    let other = ChunkCoord(5, 5);
    host.world.authority_map.insert(other, (CLIENT, 0));
    host.world.chunk_storage.insert(other, ChunkData::new(3));
    host.game[900] = AIR;
    host.report(0);
    pump(&mut host, &mut client, keep_all);

    host.world.drop_local_game_view();
    pump(&mut host, &mut client, keep_all);
    assert!(host.world.chunk_state.is_empty());
    assert_eq!(host.world.authority_map.get(&other), Some(&(CLIENT, 0)));
    assert!(host.world.chunk_storage.contains_key(&other));
    // Our own chunk was handed to storage with our last view, so a reloaded game gets it back.
    let stored = host
        .world
        .chunk_storage
        .get(&CHUNK)
        .expect("relinquished chunk stored");
    let mut chunk = super::Chunk::default();
    stored.apply_to_chunk(&mut chunk);
    assert_eq!(chunk.compact_pixel(900), CompactPixel::air());
    assert!(host.world.authority_map.get(&CHUNK).is_none());
}

#[test]
fn reloaded_listener_gets_full_chunk_again() {
    let (mut host, mut client) = host_authority_client_listening();
    // The client's game crashes and comes back with an empty (air) world there.
    client.world.drop_local_game_view();
    pump(&mut host, &mut client, keep_all);
    client.game = vec![AIR; AREA];
    for _ in 0..3 {
        tick(&mut host, &mut client, 0, 1);
    }
    assert_eq!(client.game[1234], ROCK);
    assert_eq!(host.game[1234], ROCK);
}

#[test]
fn chunk_delta_round_trip() {
    let pixels = vec![
        (0, CompactPixel::air()),
        (1, CompactPixel::air()),
        (
            AREA - 1,
            Pixel {
                flags: PixelFlags::Fluid,
                material: 12,
            }
            .to_compact(),
        ),
    ];
    let delta = ChunkDelta::from_pixels(CHUNK, pixels.clone());
    assert_eq!(delta.pixels(), pixels);
    let msg = WorldNetMessage::ListenerEdit { delta };
    let bytes = bitcode::encode(&msg);
    let WorldNetMessage::ListenerEdit { delta } = bitcode::decode(&bytes).unwrap() else {
        panic!("wrong variant");
    };
    assert_eq!(delta.pixels(), pixels);
    // A radius-30 disc of destruction stays small on the wire.
    let mut disc = Vec::new();
    for y in 0..CHUNK_SIZE as i32 {
        for x in 0..CHUNK_SIZE as i32 {
            if (x - 64).pow(2) + (y - 64).pow(2) <= 900 {
                disc.push(((x + y * CHUNK_SIZE as i32) as usize, CompactPixel::air()));
            }
        }
    }
    let bytes = bitcode::encode(&ChunkDelta::from_pixels(CHUNK, disc));
    assert!(bytes.len() < 2048, "disc delta is {} bytes", bytes.len());
}
