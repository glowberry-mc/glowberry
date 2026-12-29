use super::*;
use crate::{
    entity::fireball::{BULLET_NAME, Fireball, Guidance},
    game::{
        commands,
        entity_chunks::tests::{load, open_game},
    },
};
use glowberry_data::block;

const CENTRE: [f64; 3] = [4.5, 100., 4.5];

fn shelf() -> (tempfile::TempDir, Game) {
    let dir = tempfile::tempdir().unwrap();
    let mut game = open_game(dir.path());
    commands::console(&mut game, "gamerule spawn_mobs false");
    commands::console(&mut game, "difficulty normal");
    load(&mut game, ChunkPos { x: 0, z: 0 });
    for x in 0..16 {
        for z in 0..16 {
            game.world.set_block(BlockPos::new(x, 99, z), block::STONE);
        }
    }
    (dir, game)
}

#[test]
fn a_shell_turns_to_a_wall_and_pushes_away_from_it() {
    let (_dir, mut game) = shelf();
    game.world.set_block(BlockPos::new(4, 99, 4), block::AIR);
    game.world.set_block(BlockPos::new(5, 100, 4), block::STONE);
    let shell = game
        .summon(
            shulker::NAME,
            [4.2, 100.2, 4.7],
            Compound::new()
                .with("NoAI", true)
                .with("Peek", 100i8)
                .with("Color", 14i8),
        )
        .unwrap();
    let pig = game
        .summon(
            "minecraft:pig",
            [3.6, 100., 4.5],
            Compound::new().with("NoAI", true),
        )
        .unwrap();
    for _ in 0..20 {
        game.tick_mob(shell, 0);
    }
    let mob = game.entities.mob(shell);
    assert_eq!(mob.pos, CENTRE);
    assert_eq!(mob.state[..3], [5, 100, 14]);
    assert_eq!(mob.bbox().min, [3., 100., 4.]);
    assert!(game.entities.mob(pig).pos[0] < 2.7);
    assert!(mob.data.is_none() && mob.extra.is_none());
    assert!(game.world.solid_bodies.iter().any(|b| b.id == mob.id));
    shulker::peek(game.entities.mob_mut(shell), 0);
    assert_eq!(
        game.entities
            .mob(shell)
            .registered_attribute("minecraft:armor"),
        Some(20.)
    );
    for _ in 0..20 {
        game.tick_mob(shell, 0);
    }
    assert_eq!(game.entities.mob(shell).bbox().min, [4., 100., 4.]);
}

fn hit_open_shell(game: &mut Game, seed: u64) -> bool {
    game.rng = crate::rng::Rng::seeded(seed);
    let shell = game
        .summon(
            shulker::NAME,
            CENTRE,
            Compound::new().with("Peek", 100i8).with("Color", 2i8),
        )
        .unwrap();
    let bullet = game
        .summon(BULLET_NAME, [3.9, 100.5, 4.5], Compound::new())
        .unwrap();
    game.entities.fireball_mut(bullet).velocity = [0.4, 0., 0.];
    game.tick_mob(shell, 0);
    game.tick_fireball(bullet);
    let parent = game.entities.mob(shell);
    assert_eq!(parent.health, 26.);
    let child = game.entities.mob_slots().find(|&s| s != shell);
    if let Some(child) = child {
        let child = game.entities.mob(child);
        assert_eq!(child.pos, CENTRE);
        assert_eq!(child.state[..3], [0, 0, 2]);
        assert_eq!(child.health, 30.);
        assert_eq!(parent.state[1], 0);
        assert_ne!(parent.pos, child.pos);
    }
    game.entities.remove_where(|_, _| true);
    game.world.solid_bodies.clear();
    child.is_some()
}

#[test]
fn a_bullet_can_leave_another_shell_of_the_same_colour() {
    let (_dir, mut game) = shelf();
    assert!((0..32).any(|seed| hit_open_shell(&mut game, seed)));
}

#[test]
fn vanilla_shulker_copies() {
    let Some(path) = std::env::var_os("GLOWBERRY_SHULKER_TRACE") else {
        return;
    };
    let trace = std::fs::read_to_string(path).unwrap();
    let expected = trace
        .lines()
        .find_map(|line| line.strip_prefix("copies 100 "))
        .unwrap()
        .split_whitespace()
        .last()
        .unwrap()
        .parse::<usize>()
        .unwrap();
    let (_dir, mut game) = shelf();
    for (x, z) in [(-1, 0), (0, -1), (-1, -1)] {
        load(&mut game, ChunkPos { x, z });
    }
    for x in -6..16 {
        for z in -6..16 {
            game.world.set_block(BlockPos::new(x, 99, z), block::STONE);
        }
    }
    let copies = (0..256)
        .filter(|&seed| hit_open_shell(&mut game, seed))
        .count();
    // Different random streams. Three standard deviations for the difference
    // between two counts of 256 independent trials, rounded up.
    assert!(
        copies.abs_diff(expected) <= 34,
        "{copies} copies, vanilla {expected}"
    );
}

#[test]
fn an_arrow_or_damage_command_can_shoot_down_a_bullet() {
    let (_dir, mut game) = shelf();
    let floating = |game: &mut Game| {
        game.summon(
            BULLET_NAME,
            [5.5, 101., 5.5],
            Compound::new().with("NoGravity", true),
        )
        .unwrap()
    };
    let bullet = floating(&mut game);
    let arrow = game
        .summon(
            "minecraft:arrow",
            [4.5, 101., 5.5],
            Compound::new().with(
                "Motion",
                [1., 0., 0.].map(glowberry_nbt::Tag::Double).to_vec(),
            ),
        )
        .unwrap();
    game.tick_arrow(arrow);
    assert!(game.entities.removed(bullet) && game.entities.removed(arrow));
    assert_eq!(game.entities.arrow(arrow).pos, [5.34375, 101., 5.5]);
    game.entities.remove_where(|_, _| true);
    let other = floating(&mut game);
    commands::console(&mut game, "damage @e[type=shulker_bullet,limit=1] 3 magic");
    assert!(game.entities.removed(other));
}

fn lane(game: &mut Game) -> (Slot, Slot) {
    let pig = game
        .summon(
            "minecraft:pig",
            [12.5, 100., 4.5],
            Compound::new().with("NoAI", true),
        )
        .unwrap();
    let target = saved::uuid_words(game.entities.mob(pig).uuid.as_u128());
    let bullet = game
        .summon(
            BULLET_NAME,
            [4.5, 100.5, 4.5],
            Compound::new()
                .with("Target", target)
                .with("Dir", 5i8)
                .with("Steps", 50)
                .with("TXD", 0.15f64),
        )
        .unwrap();
    (pig, bullet)
}

#[test]
fn a_reloaded_bullet_lifts_its_target_and_an_orphan_falls() {
    let (_dir, mut game) = shelf();
    let (pig, bullet) = lane(&mut game);
    for _ in 0..12 {
        game.tick_fireball(bullet);
    }
    let mut data = saved::write_fireball(game.entities.fireball(bullet).clone());
    assert_eq!(data.int("Steps"), Some(38));
    assert!(!data.contains("acceleration_power") && !data.contains("Item"));
    data.remove("UUID");
    let pos = game.entities.fireball(bullet).pos;
    let second = game.summon(BULLET_NAME, pos, data).unwrap();
    for _ in 12..36 {
        game.tick_fireball(second);
    }
    assert!(game.entities.fireball(second).removed);
    assert_eq!(game.entities.mob(pig).health, 6.);
    assert_eq!(
        game.entities.mob(pig).effects.level("minecraft:levitation"),
        1
    );
    game.entities.mob_mut(pig).health = 0.;
    game.tick_fireball(bullet);
    assert_eq!(game.entities.fireball(bullet).velocity[1], -0.04);
    commands::console(&mut game, "difficulty peaceful");
    game.tick_fireball(bullet);
    assert!(game.entities.fireball(bullet).removed);
    assert!(size_of::<Fireball>() <= 144);
    assert!(size_of::<Guidance>() <= 80);
}

#[test]
fn vanilla_shulker_tracking() {
    use glowberry_data::packets::play::clientbound as ids;
    let Some(path) = std::env::var_os("GLOWBERRY_SHULKER_TRACE") else {
        return;
    };
    let (_dir, mut game) = shelf();
    let mut out = crate::game::entity_chunks::tests::join_probe(&mut game, [4.5, 100., 9.5]);
    let (_, bullet) = lane(&mut game);
    let id = game.entities.fireball(bullet).id;
    game.players[0].tracking.insert(id);
    let trace = std::fs::read_to_string(path).unwrap();
    for tick in 0..36 {
        if tick != 0 {
            game.tick_fireball(bullet);
            game.turn_guided(bullet);
        }
        game.sync_fireball(bullet, true);
        let mut packets = Vec::new();
        while let Ok(packet) = out.try_recv() {
            let mut reader = glowberry_protocol::Reader::new(&packet);
            let name = match reader.varint().unwrap() {
                ids::MOVE_ENTITY_POS => "Pos",
                ids::MOVE_ENTITY_POS_ROT => "PosRot",
                ids::MOVE_ENTITY_ROT => "Rot",
                ids::ENTITY_POSITION_SYNC => "ClientboundEntityPositionSyncPacket",
                ids::SET_ENTITY_MOTION => "ClientboundSetEntityMotionPacket",
                _ => continue,
            };
            if reader.varint().unwrap() == id {
                packets.push(name);
            }
        }
        // Pairing already gives the initial position.
        if tick > 0 {
            let prefix = format!("track {tick} ");
            let expected: Vec<_> = trace
                .lines()
                .filter_map(|s| s.strip_prefix(&prefix))
                .collect();
            assert_eq!(packets, expected, "tick {tick}");
        }
    }
}

#[test]
fn vanilla_lid_and_flight() {
    let Some(path) = std::env::var_os("GLOWBERRY_SHULKER_TRACE") else {
        return;
    };
    let (_dir, mut game) = shelf();
    let (pig, bullet) = lane(&mut game);
    let mut shell = Mob::new(crate::entity::mob::test_type(shulker::NAME), 17, CENTRE);
    shulker::peek(&mut shell, 100);
    let mut count = [0; 3];
    for line in std::fs::read_to_string(path).unwrap().lines() {
        let fields: Vec<_> = line.split_whitespace().collect();
        match fields[0] {
            "lid" if fields[1].contains("Peek:100b") => {
                shulker::animate(&mut shell);
                let top: f64 = fields[11].trim_end_matches(',').parse().unwrap();
                assert_eq!(shell.bbox().max[1], top, "{line}");
                count[0] += 1;
            }
            "guide" => {
                game.tick_fireball(bullet);
                let ball = game.entities.fireball(bullet);
                for (text, vector) in [(fields[2], ball.pos), (fields[3], ball.velocity)] {
                    for (n, v) in text.split(',').zip(vector) {
                        assert!(
                            (n.parse::<f64>().unwrap() - v).abs() < 1e-12,
                            "{line} {vector:?}"
                        );
                    }
                }
                assert_eq!(
                    game.entities.mob(pig).health,
                    fields[6].parse::<f32>().unwrap()
                );
                count[1] += 1;
            }
            "fall" => {
                let t = fields[1].parse::<f64>().unwrap();
                let expected = fields[2].split(',').nth(1).unwrap().parse::<f64>().unwrap();
                if t == 0. {
                    let orphan = game
                        .summon(BULLET_NAME, [5.5, 105., 5.5], Compound::new())
                        .unwrap();
                    assert_eq!(game.entities.fireball(orphan).pos[1], expected);
                } else {
                    let orphan = game.entities.at(game.entities.len() - 1);
                    game.tick_fireball(orphan);
                    assert!((game.entities.fireball(orphan).pos[1] - expected).abs() < 1e-12);
                }
                count[2] += 1;
            }
            _ => {}
        }
    }
    assert_eq!(count, [24, 36, 16]);
}

#[test]
fn closed_shell_bounces_an_arrow() {
    let (_dir, mut game) = shelf();
    let shell = game.summon(shulker::NAME, CENTRE, Compound::new()).unwrap();
    let arrow = game
        .summon("minecraft:arrow", [3.5, 100.5, 4.5], Compound::new())
        .unwrap();
    game.entities.arrow_mut(arrow).velocity = [1., 0., 0.];
    game.tick_arrow(arrow);
    assert_eq!(game.entities.mob(shell).health, 30.);
    assert!(game.entities.arrow(arrow).velocity[0] < 0. && !game.entities.removed(arrow));
}

#[test]
fn copies_require_an_open_shell_and_count_neighbours_from_the_lid() {
    let (_dir, mut game) = shelf();
    let mut try_hit = |seed, peek, height| {
        game.entities.remove_where(|_, _| true);
        game.world.solid_bodies.clear();
        let shell = game
            .summon(shulker::NAME, CENTRE, Compound::new().with("Peek", peek))
            .unwrap();
        for _ in 0..20 {
            settle(&mut game, shell);
        }
        for x in 2..7 {
            game.summon(
                shulker::NAME,
                [f64::from(x), height, 5.],
                Compound::new().with("NoAI", true),
            )
            .unwrap();
        }
        let bullet = game
            .summon(BULLET_NAME, [3.9, 100.5, 4.5], Compound::new())
            .unwrap();
        game.entities.fireball_mut(bullet).velocity = [0.4, 0., 0.];
        game.rng = crate::rng::Rng::seeded(seed);
        game.tick_fireball(bullet);
        let parent = game.entities.mob(shell);
        assert_eq!(parent.health, 26.);
        (parent.pos != CENTRE, game.entities.mob_slots().count())
    };
    // Repeat a successful hit with just the lid or the crowd changed.
    let seed = (0..64)
        .find(|&seed| try_hit(seed, 100i8, 110.) == (true, 7))
        .unwrap();
    assert_eq!(try_hit(seed, 100i8, 109.), (true, 6));
    assert_eq!(try_hit(seed, 0i8, 110.), (false, 6));
}

#[test]
fn a_lid_leaves_its_fellow_rider_and_a_floating_bullet_in_place() {
    let (_dir, mut game) = shelf();
    let boat = game
        .summon("minecraft:oak_boat", CENTRE, Compound::new())
        .unwrap();
    let shell = game
        .summon(shulker::NAME, CENTRE, Compound::new().with("Peek", 100i8))
        .unwrap();
    game.entities.mount(boat, shell);
    let above = [4.5, 101., 4.5];
    let bullet = game.summon(BULLET_NAME, above, Compound::new()).unwrap();
    let cloud = game
        .summon(crate::entity::cloud::NAME, above, Compound::new())
        .unwrap();
    let _rx = crate::game::entity_chunks::tests::join_probe(&mut game, above);
    let player = &mut game.players[0];
    player.controls.vehicle = game.entities.boat(boat).id;
    player.awaiting_teleport = None;
    game.entities
        .links
        .board(boat, player.controls.vehicle, player.entity_id, true);
    for _ in 0..20 {
        settle(&mut game, shell);
    }
    assert_eq!(game.players[0].position, above);
    assert!(game.players[0].awaiting_teleport.is_none());
    assert_eq!(game.entities.fireball(bullet).pos, above);
    assert_eq!(game.entities.cloud(cloud).pos, above);
}

#[test]
fn tridents_hit_a_bullet_and_start_returning_only_with_loyalty() {
    use crate::entity::arrow::Kind;
    let (_dir, mut game) = shelf();
    let _rx = crate::game::entity_chunks::tests::join_probe(&mut game, [12.5, 100., 4.5]);
    for loyalty in [0, 3] {
        let bullet = game
            .summon(BULLET_NAME, [5.5, 101., 5.5], Compound::new())
            .unwrap();
        let slot = game
            .summon("minecraft:trident", [4.5, 101.15, 5.5], Compound::new())
            .unwrap();
        let arrow = game.entities.arrow_mut(slot);
        arrow.kind = Kind::Trident {
            loyalty,
            dealt: false,
            returning: false,
        };
        arrow.owner = game.players[0].uuid.as_u128();
        arrow.velocity = [1., 0., 0.];
        game.tick_arrow(slot);
        let arrow = game.entities.arrow(slot);
        assert!(game.entities.removed(bullet) && !arrow.removed);
        assert_eq!(arrow.pos[0], 5.34375);
        assert!(matches!(
            arrow.kind,
            Kind::Trident {
                dealt: true,
                returning: false,
                ..
            }
        ));
        assert!(arrow.velocity[0] < 0.);
        game.tick_arrow(slot);
        assert_eq!(game.entities.arrow(slot).kind.returning(), loyalty > 0);
        game.entities.remove_where(|_, _| true);
    }
}

#[test]
fn snowballs_and_eggs_break_bullets_but_a_bottle_only_shatters() {
    let (_dir, mut game) = shelf();
    for (name, hit) in [
        ("minecraft:snowball", true),
        ("minecraft:egg", true),
        ("minecraft:experience_bottle", false),
    ] {
        let bullet = game
            .summon(BULLET_NAME, [5.5, 101., 5.5], Compound::new())
            .unwrap();
        let thrown = game
            .summon(name, [4.5, 101.15, 5.5], Compound::new())
            .unwrap();
        game.entities.fireball_mut(thrown).velocity = [1., 0., 0.];
        game.tick_fireball(thrown);
        assert!(game.entities.removed(thrown), "{name}");
        assert_eq!(game.entities.removed(bullet), hit, "{name}");
        game.entities.remove_where(|_, _| true);
    }
}

#[test]
fn editing_the_timer_keeps_the_last_bullet_update_and_zero_stays_zero() {
    use crate::entity::fireball::Payload;
    let (_dir, mut game) = shelf();
    let (_, slot) = lane(&mut game);
    game.sync_fireball(slot, true);
    game.tick_fireball(slot);
    commands::console(
        &mut game,
        "data merge entity @e[type=shulker_bullet,limit=1] {Steps:0}",
    );
    game.tick_fireball(slot);
    let Payload::Guided(guide) = &game.entities.fireball(slot).payload else {
        panic!()
    };
    assert_eq!(game.entities.tracking(slot).base, [4.5, 100.5, 4.5]);
    assert_eq!(game.entities.tracking(slot).phase(), 1);
    assert_eq!(guide.remaining, 0);
    assert_eq!(guide.direction, Some(5));
}

#[test]
fn a_bullet_keeps_its_last_sent_base_until_the_next_update() {
    use crate::entity::fireball::Payload;
    let (_dir, mut game) = shelf();
    let (_, slot) = lane(&mut game);
    game.sync_fireball(slot, true);
    for (command, to) in [
        ("tp @e[type=shulker_bullet] 6.5 100.5 4.5", 6.5),
        (
            "data merge entity @e[type=shulker_bullet,limit=1] {Pos:[8.5d,100.5d,4.5d]}",
            8.5,
        ),
    ] {
        commands::console(&mut game, command);
        let ball = game.entities.fireball(slot);
        assert!(matches!(ball.payload, Payload::Guided(_)));
        assert_eq!(ball.pos, [to, 100.5, 4.5]);
        assert_eq!(game.entities.tracking(slot).base, [4.5, 100.5, 4.5]);
    }
    game.sync_fireball(slot, true);
    assert_eq!(game.entities.tracking(slot).base, [8.5, 100.5, 4.5]);
}

#[test]
fn closing_replaces_a_modifier_made_by_command() {
    let (_dir, mut game) = shelf();
    let data = commands::probe_tag("{Peek:100b,NoAI:1b}");
    let slot = game.summon(shulker::NAME, CENTRE, data).unwrap();
    let armour = |game: &Game| {
        game.entities
            .mob(slot)
            .registered_attribute("minecraft:armor")
    };
    for _ in 0..20 {
        shulker::animate(game.entities.mob_mut(slot));
    }
    let open = game.entities.mob(slot).bbox();
    let entity = "@e[type=shulker,limit=1]";
    let modify = |value: &str| format!("attribute {entity} minecraft:armor modifier {value}");
    commands::console(&mut game, &modify("add minecraft:covered 5 add_value"));
    assert_eq!(armour(&game), Some(5.));
    // An edit of something else leaves the odd figure alone.
    commands::console(
        &mut game,
        &format!("data merge entity {entity} {{Color:3b}}"),
    );
    assert_eq!(armour(&game), Some(5.));
    shulker::peek(game.entities.mob_mut(slot), 0);
    assert_eq!(armour(&game), Some(20.));
    shulker::peek(game.entities.mob_mut(slot), 100);
    assert_eq!(armour(&game), Some(0.));

    // Armour given to an open shell doesn't move its lid.
    commands::console(
        &mut game,
        &format!(
            "data merge entity {entity} {{attributes:[{{id:\"minecraft:armor\",base:0.0d,modifiers:[{{id:\"minecraft:covered\",amount:20.0d,operation:\"add_value\"}}]}}]}}"
        ),
    );
    assert_eq!(armour(&game), Some(20.));
    let now = game.entities.mob(slot).bbox();
    assert_eq!((now.min, now.max), (open.min, open.max));
}
