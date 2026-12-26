use glowberry_anvil::Difficulty;
use glowberry_data::{Aabb, block};
use glowberry_protocol::packets::{block::BlockPos, play::GameMode};

use super::{ChunkPos, Compound, ItemId, ItemStack, Tag, TestWorld, join_probe, load, open_game};
use crate::rng::Rng;

const START: [f64; 3] = [8.5, -60.0, 8.5];

struct Sample {
    pos: [f64; 3],
    velocity: [f64; 3],
    on_ground: bool,
    last_sent: [f64; 3],
    hit: Option<Hit>,
}

struct Hit {
    z: f64,
    centre_distance: f64,
    box_gap: f64,
    position_lag: f64,
}

fn distance(a: [f64; 3], b: [f64; 3]) -> f64 {
    (0..3).map(|i| (a[i] - b[i]).powi(2)).sum::<f64>().sqrt()
}

fn box_gap(a: Aabb, b: Aabb) -> f64 {
    let [x, y, z] =
        std::array::from_fn(|i| (b.min[i] - a.max[i]).max(a.min[i] - b.max[i]).max(0.0));
    x.hypot(z).hypot(y)
}

fn trace(case: &str, ticks: usize) -> Vec<Sample> {
    let (kind, separation) = match case {
        "adult" | "baby" | "boosted" | "ice" => ("zombie", 20.0),
        "skeleton" => ("skeleton", 20.0),
        "tempt" => ("cow", 8.0),
        "stroll" => ("cow", 0.0),
        _ => unreachable!(),
    };
    let dir = TestWorld(
        std::env::temp_dir().join(format!("glowberry-movement-{}", uuid::Uuid::new_v4())),
    );
    let mut game = open_game(&dir.0);
    game.world.set_day_time(18_000);
    game.world.set_difficulty(Difficulty::Normal);
    for x in -1..=1 {
        for z in -1..=2 {
            load(&mut game, ChunkPos { x, z });
        }
    }
    if case == "ice" {
        for z in 0..32 {
            for x in 7..=9 {
                game.world.set_block(BlockPos::new(x, -61, z), block::ICE);
            }
        }
    }
    let target = [START[0], START[1], START[2] + separation];
    join_probe(&mut game, target);
    let player = &mut game.players[0];
    player.spawn_protection = 0;
    if case == "stroll" {
        player.game_mode = GameMode::Spectator;
    }
    if case == "tempt" {
        player.inventory.set_slot(
            36,
            ItemStack::new(ItemId::from_name("minecraft:wheat").unwrap(), 1, None),
        );
    }
    game.rng = Rng::seeded(42);

    let mut data = Compound::new();
    if case == "baby" {
        data.insert("IsBaby", true);
    }
    let attribute = match case {
        "skeleton" => Some(("minecraft:follow_range", 32.0_f64)),
        "boosted" => Some(("minecraft:movement_speed", 1.5)),
        _ => None,
    };
    if let Some((id, base)) = attribute {
        let mut attribute = Compound::new();
        attribute.insert("id", id);
        attribute.insert("base", base);
        data.insert("attributes", vec![Tag::Compound(Box::new(attribute))]);
    }
    let id = game.next_entity_id;
    game.summon(&format!("minecraft:{kind}"), START, data)
        .unwrap();
    let slot = game.entities.by_id(id).unwrap();
    let player_id = game.players[0].entity_id;
    let mob = game.entities.mob_mut(slot);
    mob.on_ground = true;
    mob.vel[1] = -0.0784;
    if kind != "cow" {
        mob.goal_target = player_id;
    }

    let mut samples = Vec::with_capacity(ticks);
    for _ in 0..ticks {
        game.ticks += 1;
        let mob = game.entities.mob(slot);
        let before = mob.pos;
        let last_sent = mob.sync.base;
        let gap = box_gap(mob.bbox(), game.players[0].hitbox());
        let health = game.players[0].vitals.health;
        game.tick_entities();
        let player = &mut game.players[0];
        let hit = (kind == "zombie" && player.vitals.health < health).then(|| Hit {
            z: before[2],
            centre_distance: distance(before, target),
            box_gap: gap,
            position_lag: distance(before, last_sent),
        });
        if hit.is_some() {
            player.vitals.health = 20.0;
        }
        player.vitals.tick();
        game.sync_mob(slot, true);
        let mob = game.entities.mob(slot);
        samples.push(Sample {
            pos: mob.pos,
            velocity: mob.vel,
            on_ground: mob.on_ground,
            last_sent: mob.sync.base,
            hit,
        });
    }
    game.world.shutdown();
    samples
}

#[test]
fn ground_acceleration_matches_vanilla() {
    // Horizontal distance per tick, from the start of each walk in tools/movement-probe.
    let bow_or_wheat = [
        0.0625,
        0.096_625_003_964,
        0.115_257_258_292,
        0.125_430_470_337,
        0.130_985_044_759,
        0.134_017_842_745,
    ];
    for (case, expected) in [
        (
            "adult",
            [
                0.052_900_001_919,
                0.081_783_406_322,
                0.097_553_746_958,
                0.106_164_353_945,
                0.110_865_745_906,
                0.113_432_706_215,
            ],
        ),
        (
            "baby",
            [
                0.119_024_999_177,
                0.184_012_656_277,
                0.219_495_921_175,
                0.238_869_786_059,
                0.249_447_917_515,
                0.255_223_577_960,
            ],
        ),
        ("skeleton", bow_or_wheat),
        ("tempt", bow_or_wheat),
        (
            "stroll",
            [
                0.040_000_000_507,
                0.061_840_003_321,
                0.073_764_646_244,
                0.080_275_502_033,
                0.083_830_429_709,
                0.085_771_420_445,
            ],
        ),
        (
            "ice",
            [
                0.012_140_350_115,
                0.022_967_114_906,
                0.032_622_424_243,
                0.041_233_029_555,
                0.048_911_967_768,
                0.055_760_045_218,
            ],
        ),
    ] {
        let samples = trace(case, if case == "stroll" { 300 } else { 6 });
        let mut start = START;
        let speeds = samples.iter().map(|sample| {
            let [x, _, z] = sample.pos;
            let speed = (x - start[0]).hypot(z - start[2]);
            start = sample.pos;
            speed
        });
        let mut steps = speeds.skip_while(|speed| *speed == 0.0);
        for (i, expected) in expected.into_iter().enumerate() {
            let actual = steps.next().expect("mob started walking");
            assert!(
                (actual - expected).abs() < 3.0e-9,
                "{case} step {}: {actual}",
                i + 1
            );
        }
    }

    // A boosted zombie reaches full input while its acceleration keeps increasing.
    let boosted = trace("boosted", 1);
    assert!((boosted[0].pos[2] - 10.0).abs() < 1.0e-9);
}

#[test]
fn zombies_first_hit_matches_vanilla() {
    for (case, contact_tick, gap) in [("adult", 162, 0.780436876005), ("baby", 74, 0.631912990922)]
    {
        let samples = trace(case, contact_tick);
        let (tick, hit) = samples
            .iter()
            .enumerate()
            .find_map(|(index, sample)| sample.hit.as_ref().map(|hit| (index + 1, hit)))
            .expect("zombie reached the target");
        assert_eq!(tick, contact_tick, "{case}");
        assert!(
            (hit.box_gap - gap).abs() < 1.0e-9,
            "{case}: {}",
            hit.box_gap
        );
    }
}

#[test]
#[ignore = "prints the matching trace for tools/movement-probe"]
fn mob_movement_trace() {
    for (name, ticks) in [
        ("adult", 210),
        ("baby", 120),
        ("boosted", 1),
        ("skeleton", 100),
        ("tempt", 100),
        ("stroll", 800),
        ("ice", 50),
    ] {
        let mut last_sent = START;
        for (index, sample) in trace(name, ticks).into_iter().enumerate() {
            let tick = index + 1;
            if let Some(hit) = sample.hit {
                let Hit {
                    z,
                    centre_distance,
                    box_gap,
                    position_lag,
                } = hit;
                println!(
                    "hit {name} {tick} {z:.12} {centre_distance:.12} {box_gap:.12} {position_lag:.12}"
                );
            }
            let [x, y, z] = sample.pos;
            let [vx, vy, vz] = sample.velocity;
            println!(
                "move {name} {tick} {x:.12} {y:.12} {z:.12} {vx:.12} {vy:.12} {vz:.12} {}",
                sample.on_ground
            );
            if sample.last_sent != last_sent {
                let [x, y, z] = sample.last_sent;
                println!("packet {name} {tick} base {x:.12} {y:.12} {z:.12}");
                last_sent = sample.last_sent;
            }
        }
    }
}

#[test]
fn queued_mob_movement_keeps_each_body_in_order_across_ticks() {
    use glowberry_protocol::{encode, packets::play};

    let dir = TestWorld(
        std::env::temp_dir().join(format!("glowberry-movement-{}", uuid::Uuid::new_v4())),
    );
    let mut game = open_game(&dir.0);
    load(&mut game, ChunkPos { x: 0, z: 0 });
    let mut out = join_probe(&mut game, START);
    let entity_id = game.next_entity_id;
    game.summon("minecraft:cow", START, Compound::new())
        .unwrap();
    let slot = game.entities.by_id(entity_id).unwrap();
    game.players[0].tracking.insert(entity_id);
    game.sync_mob(slot, false);
    while out.try_recv().is_ok() {}

    let mob = game.entities.mob_mut(slot);
    mob.sync.angles = [0; 3];
    mob.pos[0] += 0.25;
    mob.yaw = 45.;
    mob.pitch = 10.;
    mob.head_yaw = 90.;
    mob.vel = [0.25, 0., 0.];
    mob.sync.mark_urgent();
    let on_ground = mob.on_ground;
    let movement = encode(&play::MoveEntityPosRot {
        entity_id,
        delta: play::PositionDelta::Linear([1024, 0, 0]),
        yaw: mob.yaw,
        pitch: mob.pitch,
        on_ground,
    });
    let head = encode(&play::RotateHead {
        entity_id,
        head_yaw: mob.head_yaw,
    });
    let motion = encode(&play::SetEntityMotion {
        entity_id,
        velocity: mob.vel,
    });
    game.sync_mob(slot, true);

    let mob = game.entities.mob_mut(slot);
    mob.ticks += 1;
    mob.on_ground = !on_ground;
    mob.sync.mark_urgent();
    let absolute = encode(&play::EntityPositionSync {
        entity_id,
        path: play::PositionPath::Linear(mob.pos),
        yaw: mob.yaw,
        pitch: mob.pitch,
        head_yaw: mob.head_yaw,
        on_ground: mob.on_ground,
    });
    game.sync_mob(slot, true);
    for expected in [movement, head, motion.clone(), absolute, motion] {
        assert_eq!(out.try_recv().unwrap(), expected);
    }
    assert!(out.try_recv().is_err());
    game.world.shutdown();
}
