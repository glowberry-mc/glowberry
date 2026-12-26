//! Compare the packets from the cached visibility pass with a fresh scan of
//! every directed pair. Only chunk delivery and player state are inputs.
use super::*;
use glowberry_data::packets::play::clientbound::{
    ADD_ENTITY, ENTITY_POSITION_SYNC, REMOVE_ENTITIES,
};
use glowberry_protocol::Reader;

#[derive(Clone, Copy, Debug)]
enum Action {
    Move(i32, i32),
    Deliver(usize),
    Radius(i32),
    Percentage(u16),
    Idle,
}

#[derive(Clone, Copy, Debug)]
struct Step {
    player: usize,
    action: Action,
    busy: Option<usize>,
}

fn draw(rng: &mut crate::rng::Rng) -> Vec<Step> {
    // Bias towards chunk edges, the two-chunk radius and the 10% broadcast cap.
    let axis = |rng: &mut crate::rng::Rng| {
        let edge = [0, 16, 32, 51][rng.below(4) as usize];
        let sign = if rng.below(4) == 0 { -1 } else { 1 };
        sign * edge + rng.between(-1, 1) as i32
    };
    (0..64)
        .map(|_| Step {
            player: rng.below(3) as usize,
            action: match rng.below(10) {
                0..=3 => Action::Move(axis(rng), axis(rng)),
                4 | 5 => Action::Deliver(rng.below(3) as usize),
                6 => Action::Radius(rng.between(2, 4) as i32),
                7 => Action::Percentage(if rng.below(2) == 0 { 10 } else { 100 }),
                _ => Action::Idle,
            },
            busy: (rng.below(5) == 0).then(|| rng.below(3) as usize),
        })
        .collect()
}

fn visible(viewer: &Player, target: &Player, percentage: u16) -> bool {
    let [x, _, z] = target.position;
    let chunk = ChunkPos {
        x: (x / 16.).floor() as i32,
        z: (z / 16.).floor() as i32,
    };
    let radius = (16 * viewer.view.radius).min(512 * i32::from(percentage) / 100);
    viewer.chunks.sent.contains(&chunk)
        && (x - viewer.position[0]).hypot(z - viewer.position[2]) <= f64::from(radius)
}

impl Step {
    fn apply(self, game: &mut Game) {
        let Self { player, action, .. } = self;
        match action {
            Action::Move(x, z) => {
                game.players[player].position = [f64::from(x), 64., f64::from(z)];
                game.players[player].moved = true;
                game.update_view_centre(player);
            }
            Action::Deliver(target) => {
                let pos = game.players[target].view.center;
                let chunks = &mut game.players[player].chunks;
                if let Some(i) = chunks.pending.iter().position(|&p| p == pos) {
                    chunks.sent_chunk(i);
                }
            }
            Action::Radius(radius) => game.set_view(
                player,
                View {
                    radius,
                    ..game.players[player].view
                },
            ),
            Action::Percentage(value) => game.shared.config.entity_broadcast_range.set(value),
            Action::Idle => {}
        }
    }
}

fn packets(reader: &mut OutboundReceiver, players: &[Player]) -> Vec<(i32, i32)> {
    let mut actual = Vec::new();
    while let Ok(body) = reader.try_recv() {
        let mut r = Reader::new(&body);
        let kind = r.varint().unwrap();
        match kind {
            REMOVE_ENTITIES => assert_eq!(r.varint().unwrap(), 1),
            ADD_ENTITY | ENTITY_POSITION_SYNC => {}
            _ => continue,
        }
        let id = r.varint().unwrap();
        if kind == ENTITY_POSITION_SYNC {
            assert_eq!(r.varint().unwrap(), 0);
            let position = std::array::from_fn(|_| r.f64().unwrap());
            assert_eq!(
                Some(position),
                players
                    .iter()
                    .find(|p| p.entity_id == id)
                    .map(|p| p.position)
            );
        }
        actual.push((kind, id));
    }

    actual
}

#[test]
fn peer_packets_match_a_full_visibility_scan() {
    let (_dir, mut game, alice) = joined_game();
    let mut readers = [
        alice,
        join_reader(&mut game, 2, "bob"),
        join_reader(&mut game, 3, "carol"),
    ];
    // Reuse one buffer to put a viewer over the bulk threshold for one tick.
    let backlog = Bytes::from(vec![0; 1024 * 1024]);
    crate::checks::compare(
        0..32,
        draw,
        |step| {
            step.busy
                .map(|_| Step {
                    busy: None,
                    ..*step
                })
                .into_iter()
                .collect()
        },
        |steps| {
            let mut known = [[false; 3]; 3];
            game.shared.config.entity_broadcast_range.set(100);
            for player in &mut game.players {
                player.position = [0., 64., 0.];
                player.view = View {
                    center: ChunkPos { x: 0, z: 0 },
                    radius: 2,
                };
                player.peers.clear();
                player.chunks = ChunkSender::new(player.view);
                let centre = player.chunks.pending.len() - 1;
                player.chunks.sent_chunk(centre);
                player.moved = false;
            }
            for (tick, &step) in steps.iter().enumerate() {
                step.apply(&mut game);
                let percentage = game.shared.config.entity_broadcast_range.get();
                for reader in &mut readers {
                    while reader.try_recv().is_ok() {}
                }
                if let Some(i) = step.busy {
                    game.players[i].out.send(backlog.clone());
                    assert!(!game.players[i].out.can_send_bulk());
                }
                game.sync_peers();
                for (i, reader) in readers.iter_mut().enumerate() {
                    let viewer = &game.players[i];
                    let actual = packets(reader, &game.players);
                    let mut expected = Vec::new();
                    for (j, target) in game.players.iter().enumerate() {
                        let was = known[i][j];
                        let now = i != j
                            && visible(viewer, target, percentage)
                            && (was || step.busy != Some(i));
                        known[i][j] = now;
                        if now != was {
                            expected.push((
                                if now { ADD_ENTITY } else { REMOVE_ENTITIES },
                                target.entity_id,
                            ));
                        }
                        if now
                            && (!was
                                || (step.player == j && matches!(step.action, Action::Move(..))))
                        {
                            expected.push((ENTITY_POSITION_SYNC, target.entity_id));
                        }
                    }
                    if actual != expected {
                        return Err(format!(
                            "tick {tick}, viewer {i}: got {actual:?}, expected {expected:?}"
                        ));
                    }
                }
            }
            Ok(())
        },
    );
    game.shutdown();
}
