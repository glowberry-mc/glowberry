use glowberry_anvil::gamerules::{RuleValue, find_rule};

use super::*;
use crate::game::entity_chunks::tests::{
    TestWorld, join_probe, load, open_game, open_game_with_mobs,
};
use glowberry_data::BlockState;

pub(super) fn flat_game() -> (Game, TestWorld) {
    let dir = TestWorld(std::env::temp_dir().join(format!("glowberry-spawn-{}", Uuid::new_v4())));
    // Village residents would count towards the population before the first spawn pass.
    let mut game = open_game_with_mobs(&dir.0, crate::entity::mob::MobRegistry::vanilla(), false);
    let mut spawn = game.world.spawn();
    spawn.pos = [-1024, -60, -1024];
    game.world.set_spawn(spawn);
    game.spawning.random.reseed(42);
    (game, dir)
}

fn add_flat_anchor(game: &mut Game, x: i32) {
    for dx in -8..=8 {
        for z in -8..=8 {
            load(
                game,
                ChunkPos {
                    x: x.div_euclid(16) + dx,
                    z,
                },
            );
        }
    }
    join_probe(game, [f64::from(x), -60.0, 8.0]);
    game.players.last_mut().unwrap().game_mode = GameMode::Creative;
}

#[test]
fn caps_count_the_union_of_player_chunk_squares() {
    let (mut game, _dir) = flat_game();
    join_probe(&mut game, [8.0, -60.0, 8.0]);
    game.spawning.collect_anchors(&game.players, true);
    assert_eq!(game.spawning.cap_chunks.len(), 289);
    assert_eq!(
        game.spawning
            .cap_chunks
            .iter()
            .filter(|&&pos| game.spawning.anchors[0].in_range(pos))
            .count(),
        193
    );
    join_probe(&mut game, [88.0, -60.0, 8.0]);
    game.spawning.collect_anchors(&game.players, true);
    assert_eq!(game.spawning.cap_chunks.len(), 374);
    game.players[1].position[0] += 240.0;
    game.spawning.collect_anchors(&game.players, true);
    assert_eq!(game.spawning.cap_chunks.len(), 578);
    game.players[0].game_mode = GameMode::Spectator;
    game.spawning.collect_anchors(&game.players, true);
    assert_eq!(game.spawning.cap_chunks.len(), 578);
    assert_eq!(game.spawning.anchors.len(), 1);
    game.spawning.collect_anchors(&game.players, false);
    assert_eq!(game.spawning.cap_chunks.len(), 289);
    game.world.shutdown();
}

#[test]
fn vanished_body_no_longer_contributes_to_spawning_or_caps() {
    let (_dir, mut game, _alice) = crate::game::tests::joined_game();
    game.acknowledge_spawn(0);
    game.kill(0);
    for _ in 0..19 {
        game.tick_player_effects(0);
    }
    game.spawning.collect_anchors(&game.players, true);
    assert_eq!(game.spawning.cap_chunks.len(), 289);
    game.tick_player_effects(0);
    game.spawning.collect_anchors(&game.players, true);
    assert!(game.spawning.anchors.is_empty());
    assert!(game.spawning.cap_chunks.is_empty());
    assert!(pick_player(game.players.iter(), &mut game.rng).is_none());
    let _other = join_probe(&mut game, [8., -60., 8.]);
    let picked = pick_player(game.players.iter(), &mut game.rng).unwrap();
    assert_eq!(picked.entity_id, game.players[1].entity_id);
}

#[test]
fn watching_credits_takes_the_player_out_of_natural_spawning() {
    let (mut game, _dir) = flat_game();
    join_probe(&mut game, [8.0, -60.0, 8.0]);
    game.spawning.collect_anchors(&game.players, true);
    assert_eq!(game.spawning.anchors.len(), 1);
    assert_eq!(game.spawning.cap_chunks.len(), 289);
    game.players[0].credits_pending = true;
    game.spawning.collect_anchors(&game.players, true);
    assert!(game.spawning.anchors.is_empty());
    assert!(game.spawning.cap_chunks.is_empty());
    game.world.shutdown();
}

#[test]
fn overworld_monster_light_matches_vanilla_outdoors() {
    let mut rng = CarverRandom::new(1);
    let midnight = sky_darken(18000, 0.0, 0.0);
    let noon = sky_darken(6000, 0.0, 0.0);
    assert_eq!((midnight, noon), (11, 0));
    for (time, rain, thunder, expected) in [
        (12000, 0.0, 0.0, 0),
        (12500, 0.0, 0.0, 3),
        (13000, 0.0, 0.0, 6),
        (13500, 0.0, 0.0, 9),
        (22500, 0.0, 0.0, 9),
        (6000, 1.0, 0.0, 3),
        (12500, 1.0, 0.0, 6),
        (6000, 1.0, 1.0, 5),
        (12500, 1.0, 1.0, 7),
        (18000, 1.0, 1.0, 11),
    ] {
        assert_eq!(sky_darken(time, rain, thunder), expected, "at clock {time}");
    }
    let rule = monster_light_rule(crate::world::Dimension::Overworld);
    let mut thunder_rng = CarverRandom::new(1);
    assert_eq!(
        (0..1000)
            .filter(|_| monster_light(15, || 0, 10, &mut thunder_rng, rule))
            .count(),
        207,
    );
    assert_eq!(
        (0..1000)
            .filter(|_| monster_light(15, || 0, midnight, &mut rng, rule))
            .count(),
        268
    );
    assert!((0..1000).all(|_| !monster_light(15, || 0, noon, &mut rng, rule)));
    assert!((0..1000).all(|_| !monster_light(0, || 1, midnight, &mut rng, rule)));
    assert!((0..1000).all(|_| monster_light(0, || 0, noon, &mut rng, rule)));
}

fn flat_pass<'a>(shade: u8) -> SpawnPass<'a> {
    SpawnPass {
        shade,
        spawn: [-1024., -60., -1024.],
        view_distance: 10,
        bounds: SpawnBoundsCache::default(),
    }
}

#[test]
fn seeded_zombie_attempt_matches_the_vanilla_column_probe() {
    let (mut game, _dir) = flat_game();
    for x in 3..=5 {
        for z in -1..=1 {
            load(&mut game, ChunkPos { x, z });
        }
    }
    join_probe(&mut game, [8.0, -60.0, 8.0]);
    game.spawning.collect_anchors(&game.players, true);
    game.spawning.random.reseed(385);
    game.spawning.try_chunk(
        &mut SpawnWorld {
            terrain: &game.world,
            entities: &mut game.entities,
            next_id: &mut game.next_entity_id,
            entity_chunks: &game.entity_chunks,
        },
        ChunkPos { x: 4, z: 0 },
        Category::Monster,
        &mut flat_pass(11),
    );
    let slot = game
        .entities
        .mob_slots()
        .next()
        .expect("a zombie was placed");
    let mob = game.entities.mob(slot);
    assert_eq!(mob.pos, [78.5, -60.0, 13.5]);
    let saved = crate::entity::saved::StoredEntity::Mob(mob.clone())
        .into_nbt()
        .unwrap();
    let attributes = saved.list("attributes").unwrap();
    assert_eq!(
        attributes[0].as_compound().unwrap().double("base"),
        Some(35.0)
    );
    game.world.shutdown();
}

#[test]
fn flat_world_spawns_creatures_on_tick_400_and_zombies_at_night() {
    let (mut game, _dir) = flat_game();
    add_flat_anchor(&mut game, 8);
    let creatures = |game: &Game| {
        game.entities
            .mob_slots()
            .filter(|&slot| {
                spawns::category(game.entities.mob(slot).type_id) == Some(Category::Creature)
            })
            .count()
    };
    game.world.set_day_time(18000);
    game.world.set_difficulty(Difficulty::Peaceful);
    // Loading the chunks takes a variable number of ticks. Each spawn pass
    // advances the seeded random stream, so run just the one before tick 400.
    game.world.tick_at(CREATURE_INTERVAL - 1);
    game.spawn_natural_mobs();
    assert_eq!(game.entities.mob_slots().count(), 0);
    game.world.tick();
    game.spawn_natural_mobs();
    assert!((1..=13).contains(&creatures(&game)));
    game.world.set_difficulty(Difficulty::Normal);
    assert!(
        game.world
            .set_game_rule(find_rule("spawn_monsters").unwrap(), RuleValue::Bool(false))
    );
    for _ in 0..10 {
        game.world.tick();
        game.spawn_natural_mobs();
    }
    assert_eq!(game.entities.mob_slots().count(), creatures(&game));
    assert!(
        game.world
            .set_game_rule(find_rule("spawn_monsters").unwrap(), RuleValue::Bool(true))
    );
    assert!(
        game.world
            .set_game_rule(find_rule("spawn_mobs").unwrap(), RuleValue::Bool(false))
    );
    for _ in 0..10 {
        game.world.tick();
        game.spawn_natural_mobs();
    }
    assert_eq!(game.entities.mob_slots().count(), creatures(&game));
    assert!(
        game.world
            .set_game_rule(find_rule("spawn_mobs").unwrap(), RuleValue::Bool(true))
    );
    for _ in 0..50 {
        game.world.tick();
        game.spawn_natural_mobs();
    }
    let monsters = game
        .entities
        .mob_slots()
        .map(|slot| game.entities.mob(slot))
        .filter(|mob| spawns::category(mob.type_id) == Some(Category::Monster));
    let mut count = 0;
    for mob in monsters {
        if mob.vehicle != 0 {
            let vehicle = game.entities.mob(game.entities.by_id(mob.vehicle).unwrap());
            assert_eq!(
                mob.pos,
                crate::entity::riding::seat(vehicle, (mob.ty.riding.rider_offset)(mob))
            );
            assert!(
                game.entities
                    .excluded_from_spawn_caps(game.entities.by_id(mob.id).unwrap())
            );
            continue;
        }
        let distance = distance_squared(mob.pos, game.players[0].position);
        assert!(distance > 24.0_f64.powi(2) && distance <= 128.0_f64.powi(2));
        assert_eq!(mob.pos[1], -60.0);
        count += 1;
    }
    assert!((70..=73).contains(&count), "{count} flat-world monsters");
    game.world.shutdown();
}

#[test]
fn separate_players_have_local_caps_beneath_the_shared_global_cap() {
    let (mut game, _dir) = flat_game();
    add_flat_anchor(&mut game, 8);
    add_flat_anchor(&mut game, 328);
    if game.world.game_time() % CREATURE_INTERVAL == 0 {
        game.world.tick();
    }
    game.world.set_difficulty(Difficulty::Normal);
    game.world.set_day_time(18_000);
    let spawn_existing = |game: &mut Game| {
        game.summon("minecraft:zombie", [8.5, -60.0, 30.5], Default::default())
            .unwrap();
    };
    for _ in 0..70 {
        spawn_existing(&mut game);
    }
    game.spawn_natural_mobs();
    let left = game
        .entities
        .mob_slots()
        .filter(|&slot| game.entities.mob(slot).pos[0] < 160.0)
        .count();
    assert_eq!(left, 70);
    assert!(game.entities.mob_slots().count() > left);

    game.entities.remove_where(|_, slot| slot.is_mob());
    for _ in 0..140 {
        spawn_existing(&mut game);
    }
    game.spawn_natural_mobs();
    assert_eq!(game.entities.mob_slots().count(), 140);
    game.world.shutdown();
}

#[test]
fn distance_despawn_removes_only_nonpersistent_monsters() {
    use glowberry_nbt::Compound;

    let (mut game, _dir) = flat_game();
    add_flat_anchor(&mut game, 8);
    game.world.set_difficulty(Difficulty::Normal);
    game.world.set_day_time(18_000);
    let names = [
        "pig", "cow", "sheep", "chicken", "zombie", "creeper", "skeleton", "stray",
    ];
    for name in names {
        for distance in [32.0, 129.0] {
            let pos = [8.0 + distance, -60.0, 8.0];
            game.summon(
                &format!("minecraft:{name}"),
                pos,
                Compound::new().with("NoAI", true),
            )
            .unwrap();
        }
    }
    game.summon(
        "minecraft:zombie",
        [137.0, -60.0, 16.0],
        Compound::new().with("PersistenceRequired", true),
    )
    .unwrap();
    load(&mut game, ChunkPos { x: 8, z: 1 });
    game.tick_entities();
    let gone = game
        .entities
        .mob_slots()
        .map(|slot| game.entities.mob(slot))
        .filter(|mob| mob.death_ticks == 20)
        .map(|mob| mob.type_id.name())
        .collect::<Vec<_>>();
    assert_eq!(
        gone,
        [
            "minecraft:zombie",
            "minecraft:creeper",
            "minecraft:skeleton",
            "minecraft:stray"
        ]
    );
    game.world.shutdown();
}

#[test]
fn daylight_idle_bonus_depends_on_the_kind_of_hostile() {
    let (mut game, _dir) = flat_game();
    game.world.set_difficulty(Difficulty::Normal);
    join_probe(&mut game, [8., -60., 8.]);
    game.players[0].game_mode = GameMode::Creative;
    load(&mut game, ChunkPos { x: 3, z: 0 });
    for (kind, day, night) in [
        ("ghast", 1, 1),
        ("slime", 1, 1),
        ("magma_cube", 1, 1),
        ("phantom", 1, 1),
        ("hoglin", 1, 1),
        ("camel_husk", 1, 1),
        ("zombie_nautilus", 1, 1),
        ("shulker", 1, 1),
        ("warden", 3, 1),
        ("zoglin", 3, 1),
        ("blaze", 3, 3),
        ("vex", 3, 3),
        ("witch", 3, 3),
        ("pillager", 3, 3),
    ] {
        for (time, expected) in [(6000, day), (18000, night)] {
            game.world.set_day_time(time);
            let slot = game
                .summon(
                    &format!("minecraft:{kind}"),
                    [48.5, -60., 8.5],
                    glowberry_nbt::Compound::new().with("Invulnerable", true),
                )
                .unwrap();
            for _ in 0..4 {
                game.tick_entities();
            }
            assert_eq!(
                game.entities.mob(slot).idle_ticks(),
                4 * expected,
                "{kind} at {time}"
            );
            game.entities.remove_where(|_, slot| slot.is_mob());
        }
    }
    game.world.shutdown();
}

#[test]
fn monsters_age_their_despawn_timer_faster_in_bright_light() {
    use glowberry_nbt::Compound;

    let (mut game, _dir) = flat_game();
    join_probe(&mut game, [8.0, -60.0, 8.0]);
    game.players[0].game_mode = GameMode::Creative;
    let pos = [48.5, -60.0, 8.5];
    load(&mut game, ChunkPos { x: 3, z: 0 });
    game.world.set_difficulty(Difficulty::Normal);
    for (time, idle, no_ai_idle) in [(6000, 12, 8), (12500, 12, 8), (18000, 4, 0)] {
        game.world.set_day_time(time);
        for (no_ai, expected) in [(false, idle), (true, no_ai_idle)] {
            game.summon(
                "minecraft:zombie",
                pos,
                Compound::new()
                    .with("NoAI", no_ai)
                    .with("Invulnerable", true),
            )
            .unwrap();
            for _ in 0..4 {
                game.tick_entities();
            }
            let slot = game.entities.mob_slots().next().unwrap();
            assert_eq!(game.entities.mob(slot).goals.hostile().idle_ticks, expected);
            game.entities.remove_where(|_, slot| slot.is_mob());
        }
    }
    game.world.shutdown();
}

#[test]
fn an_idle_enderman_still_chases_a_visible_endermite() {
    use glowberry_nbt::Compound;

    let (mut game, _dir) = flat_game();
    game.rng = crate::rng::Rng::seeded(42);
    join_probe(&mut game, [8.5, -14.0, 8.5]);
    game.players[0].game_mode = GameMode::Creative;
    game.world.set_difficulty(Difficulty::Normal);
    game.world.set_day_time(6000);
    for x in -1..=1 {
        for z in -1..=1 {
            load(&mut game, ChunkPos { x, z });
        }
    }
    let start = [8.5, -60.0, 8.5];
    game.summon(
        "minecraft:enderman",
        start,
        Compound::new().with("NoAI", true),
    )
    .unwrap();
    let slot = game.entities.mob_slots().next().unwrap();
    // Age the idle clock in daylight without letting it start a walk.
    for _ in 0..50 {
        game.tick_entities();
    }
    game.world.set_day_time(18_000);
    game.entities.mob_mut(slot).no_ai = false;
    for _ in 0..400 {
        game.tick_entities();
        assert_eq!(game.entities.mob(slot).pos, start);
    }
    game.summon(
        "minecraft:endermite",
        [0.5, -60.0, 8.5],
        Compound::new().with("NoAI", true),
    )
    .unwrap();
    for _ in 0..100 {
        game.tick_entities();
        if game.entities.mob(slot).pos[0] < 4.0 {
            break;
        }
    }
    assert!(game.entities.mob(slot).pos[0] < 4.0);
    game.world.shutdown();
}

#[test]
fn strays_and_frostbite_need_direct_sky_to_spawn() {
    use glowberry_data::{EntityTypeId, block};

    let (mut game, _dir) = flat_game();
    let spot = BlockPos::new(8, -60, 8);
    let powder = BlockPos::new(8, -59, 8);
    let roof = BlockPos::new(8, -58, 8);
    load(&mut game, ChunkPos::of_block(spot));
    let registry = game.world.mob_registry();
    let spawn_rule = |name| {
        registry
            .get(EntityTypeId::from_name(name).unwrap())
            .unwrap()
    };
    let stray = spawn_rule("minecraft:stray");
    let frostbite = spawn_rule("minecraft:frostbite");
    let skeleton = spawn_rule("minecraft:skeleton");
    for (powder_state, roof_state, stray_allowed, skeleton_allowed) in [
        (block::AIR, block::AIR, true, true),
        (block::AIR, block::STONE, false, true),
        (block::AIR, block::POWDER_SNOW, false, true),
        (block::POWDER_SNOW, block::AIR, false, false),
    ] {
        game.world.set_block(powder, powder_state);
        game.world.set_block(roof, roof_state);
        game.world.tick();
        let world = SpawnWorld {
            terrain: &game.world,
            entities: &mut game.entities,
            next_id: &mut game.next_entity_id,
            entity_chunks: &game.entity_chunks,
        };
        let rolls = |ty: RegisteredMob| {
            let kind = ty.natural_spawn().unwrap();
            let mut random = CarverRandom::new(1);
            (0..1_000)
                .filter(|_| world.ground_allows(spot, ty, kind, 11, &mut random))
                .count()
        };
        assert_eq!(rolls(skeleton) > 0, skeleton_allowed);
        assert_eq!(rolls(stray) > 0, stray_allowed);
        assert_eq!(rolls(frostbite) > 0, stray_allowed);
    }
    game.world.shutdown();
}

// Match the spawn probe's world seed, placement stream and batch size.
fn slime_rolls(biome: &str, pos: BlockPos, light: u8, time: i64) -> (usize, i32) {
    let biomes = glowberry_data::SyncedRegistry::get("minecraft:worldgen/biome").unwrap();
    let id = biomes.id_of(&format!("minecraft:{biome}")).unwrap() as u16;
    let mut random = CarverRandom::new(1);
    let accepted = (0..256)
        .filter(|_| slime_spawn(42, pos, id, time, || light, &mut random))
        .count();
    (accepted, random.next_i32())
}

#[test]
fn slime_chunks_wrap_coordinate_products_and_stop_at_y_40() {
    // The distant pairs exercise 32-bit overflow on each axis, including
    // the square of z, whose multiplier alone is applied at 64 bits.
    for (x, z, expected) in [
        (0, 0, false),
        (2, 0, true),
        (-1_700_000, 12, true),
        (-1_700_000, 13, false),
        (8, 1_700_000, false),
        (9, 1_700_000, true),
    ] {
        assert_eq!(slime_chunk(42, ChunkPos { x, z }), expected, "{x}, {z}");
    }
    for (y, expected) in [(39, 25), (40, 0)] {
        let pos = BlockPos::new(40, y, 8);
        assert_eq!(slime_rolls("plains", pos, 15, 18_000).0, expected, "y={y}");
    }
}

#[test]
fn surface_slimes_follow_the_moon_height_and_light_in_both_swamps() {
    let phases = [0.5, 0.375, 0.25, 0.125, 0.0, 0.125, 0.25, 0.375];
    for (day, chance) in phases.into_iter().enumerate() {
        let time = 18_000 + day as i64 * 24_000;
        assert_eq!(spawns::surface_slime_chance(time), chance, "day {day}");
    }
    for biome in ["swamp", "mangrove_swamp"] {
        for (y, light, time, expected) in [
            (50, 0, 18_000, 0),
            (51, 0, 18_000, 130),
            (69, 0, 18_000, 130),
            (70, 0, 18_000, 0),
            (64, 7, 18_000, 9),
            (64, 8, 18_000, 0),
            (64, 0, 114_000, 0),
        ] {
            let pos = BlockPos::new(40, y, 8);
            let (count, _) = slime_rolls(biome, pos, light, time);
            assert_eq!(count, expected, "{biome} y={y} light={light} time={time}");
        }
    }
    assert_eq!(
        slime_rolls("plains", BlockPos::new(40, 64, 8), 0, 18_000).0,
        0
    );
}

#[test]
fn slime_placement_matches_vanilla_probe() {
    let Ok(path) = std::env::var("GLOWBERRY_SLIME_TRACE") else {
        return;
    };
    let trace = std::fs::read_to_string(path).unwrap();
    let mut flat = 0;
    let mut swamp = 0;
    for line in trace.lines() {
        let fields = line.split_whitespace().collect::<Vec<_>>();
        let [
            "slime",
            "NATURAL",
            biome,
            x,
            y,
            z,
            light,
            time,
            expected,
            next,
        ] = fields.as_slice()
        else {
            continue;
        };
        let pos = BlockPos::new(x.parse().unwrap(), y.parse().unwrap(), z.parse().unwrap());
        let (accepted, draw) =
            slime_rolls(biome, pos, light.parse().unwrap(), time.parse().unwrap());
        assert_eq!(accepted, expected.parse::<usize>().unwrap(), "{line}");
        assert_eq!(draw, next.parse::<i32>().unwrap(), "{line}");
        if pos.y == -60 {
            flat += accepted;
        }
        if *biome != "plains" && pos.y > 50 {
            swamp += accepted;
        }
    }
    assert!(flat > 0 && swamp > 0, "missing slime trace samples");
}

#[test]
fn daylight_flat_world_spawns_slimes_in_slime_chunks() {
    let (mut game, _dir) = flat_game();
    add_flat_anchor(&mut game, 8);
    game.world.set_difficulty(Difficulty::Normal);
    game.world.set_day_time(6000);
    for _ in 0..200 {
        game.spawn_natural_mobs();
    }
    let mut sizes = [0; 5];
    for mob in game
        .entities
        .mob_slots()
        .map(|slot| game.entities.mob(slot))
    {
        if spawns::category(mob.type_id) != Some(Category::Monster) {
            continue;
        }
        assert_eq!(mob.type_id.name(), "minecraft:slime");
        let [x, y, z] = mob.pos;
        assert_eq!(y, -60.0);
        assert!(slime_chunk(42, ChunkPos::containing(x, z)));
        let size = cube::size(mob);
        assert_eq!(mob.health, (size * size) as f32);
        sizes[size as usize] += 1;
    }
    assert!(sizes[1] > 0 && sizes[2] > 0 && sizes[4] > 0, "{sizes:?}");
    game.world.shutdown();
}

#[test]
fn ghast_ground_and_chance_match_the_vanilla_probe() {
    use glowberry_data::{EntityTypeId, block};

    let (mut game, _dir) = flat_game();
    let place = BlockPos::new(8, -60, 8);
    load(&mut game, ChunkPos::of_block(place));
    let ty = game
        .world
        .mob_registry()
        .get(EntityTypeId::from_name("minecraft:ghast").unwrap())
        .unwrap();
    assert_eq!(ty.dimensions(), (4.0, 4.0));
    for (ground, expected) in [
        (block::NETHERRACK, 17),
        (block::NETHER_WART_BLOCK, 17),
        (block::MAGMA_BLOCK, 17),
        (block::BEDROCK, 0),
        (block::GLASS, 0),
    ] {
        game.world.set_block(BlockPos::new(8, -61, 8), ground);
        let world = SpawnWorld {
            terrain: &game.world,
            entities: &mut game.entities,
            next_id: &mut game.next_entity_id,
            entity_chunks: &game.entity_chunks,
        };
        let mut random = CarverRandom::new(1);
        let count = (0..400)
            .filter(|_| world.ground_allows(place, ty, ty.natural_spawn().unwrap(), 0, &mut random))
            .count();
        assert_eq!(count, expected, "ground {ground:?}");
    }
    game.world.shutdown();
}

#[test]
fn strider_lava_columns_match_the_vanilla_probe() {
    use glowberry_data::{EntityTypeId, block, property};

    let (mut game, _dir) = flat_game();
    let place = BlockPos::new(8, -59, 8);
    load(&mut game, ChunkPos::of_block(place));
    let ty = game
        .world
        .mob_registry()
        .get(EntityTypeId::from_name("minecraft:strider").unwrap())
        .unwrap();
    assert_eq!(ty.dimensions(), (0.9, 1.7));
    let (air, lava, stone, water) = (block::AIR, block::LAVA, block::STONE, block::WATER);
    let flowing = lava.with(property::LEVEL, 4).unwrap();
    let falling = lava.with(property::LEVEL, 8).unwrap();
    let slab = block::OAK_SLAB.with(property::WATERLOGGED, true).unwrap();
    let tall = |top: BlockState| [vec![stone], vec![lava; 40], vec![top]].concat();
    let mut random = CarverRandom::new(1);
    // Each column runs upwards from the block below the spawn point; the
    // world is air beyond it. Recorded with `tools/mob-probe/run.sh <dir> strider`.
    for (column, allowed) in [
        (vec![stone, air, air, air], false),
        (vec![lava, air, air, air], false),
        (vec![stone, lava, air, air], true),
        (vec![lava, lava, lava, air], true),
        (vec![lava, lava, lava, stone], false),
        (vec![stone, lava, stone, air], false),
        (vec![stone, flowing, air, air], true),
        (vec![stone, falling, air], true),
        // Whatever is below the spawn point.
        (vec![air, lava, air], true),
        (vec![water, lava, air], true),
        // The spawn point has to be lava.
        (vec![stone, water, air], false),
        (vec![stone, slab, air], false),
        (vec![stone, stone, lava, air], false),
        // Air other than the first block over the lava doesn't help, and
        // what lies beyond the air doesn't matter.
        (vec![stone, lava, air, stone], true),
        (vec![stone, lava, block::CAVE_AIR], true),
        (vec![stone, lava, block::VOID_AIR], true),
        (vec![stone, lava, block::FIRE], false),
        (vec![stone, lava, block::TORCH], false),
        (vec![stone, lava, block::GLASS], false),
        (vec![stone, lava, block::SHORT_GRASS], false),
        (vec![stone, lava, block::MAGMA_BLOCK, air], false),
        (vec![stone, lava, water], false),
        (vec![stone, lava, slab], false),
        // Lava above the spawn point, flowing or not, is part of the column.
        (vec![stone, lava, flowing, air], true),
        (vec![stone, lava, falling, air], true),
        (vec![stone, lava, flowing, flowing, air], true),
        (vec![stone, lava, lava, water], false),
        (vec![stone, lava, lava, slab], false),
        (vec![stone, lava, lava, block::FIRE], false),
        (vec![stone, lava, lava, block::CAVE_AIR], true),
        // Lava of any height.
        (tall(air), true),
        (tall(stone), false),
    ] {
        for (index, state) in column.into_iter().enumerate() {
            game.world
                .set_block(BlockPos::new(8, place.y + index as i32 - 1, 8), state);
        }
        let world = SpawnWorld {
            terrain: &game.world,
            entities: &mut game.entities,
            next_id: &mut game.next_entity_id,
            entity_chunks: &game.entity_chunks,
        };
        assert_eq!(
            world.ground_allows(place, ty, ty.natural_spawn().unwrap(), 0, &mut random),
            allowed
        );
        for y in place.y - 1..place.y + 45 {
            game.world.set_block(BlockPos::new(8, y, 8), air);
        }
    }
    // Lava that reaches the top of the world is open to the sky.
    let top = game.world.max_y();
    for (above, allowed) in [(lava, true), (stone, false)] {
        game.world.set_block(BlockPos::new(8, top - 2, 8), stone);
        game.world.set_block(BlockPos::new(8, top - 1, 8), lava);
        game.world.set_block(BlockPos::new(8, top, 8), above);
        let world = SpawnWorld {
            terrain: &game.world,
            entities: &mut game.entities,
            next_id: &mut game.next_entity_id,
            entity_chunks: &game.entity_chunks,
        };
        assert_eq!(
            world.ground_allows(
                BlockPos::new(8, top - 1, 8),
                ty,
                ty.natural_spawn().unwrap(),
                0,
                &mut random,
            ),
            allowed
        );
    }
    game.world.shutdown();
}

#[test]
fn nether_piglin_and_hoglin_placements_match_vanilla() {
    use glowberry_data::{EntityTypeId, block};

    let (mut game, _dir) = flat_game();
    let spot = BlockPos::new(8, -60, 8);
    let below = BlockPos::new(8, -61, 8);
    let chunk = ChunkPos::of_block(spot);
    load(&mut game, chunk);
    game.world
        .set_block(BlockPos::new(10, -60, 8), block::SHROOMLIGHT);
    for (ground, expected) in [
        (block::STONE, [true, true, true]),
        (block::NETHER_WART_BLOCK, [false, false, false]),
        (block::WARPED_WART_BLOCK, [true, true, true]),
        (block::MAGMA_BLOCK, [false, true, false]),
        (block::GLASS, [false, false, false]),
    ] {
        game.world.set_block(below, ground);
        game.world.tick();
        assert!(
            game.world
                .loaded(chunk)
                .unwrap()
                .light()
                .level(Channel::Block, 8, -60, 8)
                > 7
        );
        let world = SpawnWorld {
            terrain: &game.world,
            entities: &mut game.entities,
            next_id: &mut game.next_entity_id,
            entity_chunks: &game.entity_chunks,
        };
        let mut random = CarverRandom::new(1);
        for (name, allowed) in [
            "minecraft:piglin",
            "minecraft:zombified_piglin",
            "minecraft:hoglin",
        ]
        .into_iter()
        .zip(expected)
        {
            let ty = game
                .world
                .mob_registry()
                .get(EntityTypeId::from_name(name).unwrap())
                .unwrap();
            let kind = ty.natural_spawn().unwrap();
            assert_eq!(
                world.ground_allows(spot, ty, kind, 0, &mut random),
                allowed,
                "{name} on {ground:?}"
            );
        }
    }
    let fortress = spawns::structure_overrides(Category::Monster)
        .iter()
        .find(|entry| entry.id == "minecraft:fortress")
        .unwrap();
    assert!(fortress.list.entries.iter().any(|entry| {
        entry.entity.name() == "minecraft:zombified_piglin"
            && game
                .world
                .mob_registry()
                .get(entry.entity)
                .unwrap()
                .natural_spawn()
                .is_some()
    }));
    game.world.shutdown();
}

#[test]
#[ignore = "records a flat-world sample for the vanilla mob probe comparison"]
fn natural_distribution_sample() {
    use glowberry_anvil::WorldGenSettings;

    let (mut game, dir) = flat_game();
    if let Ok(biome) = std::env::var("MOB_PROBE_BIOME") {
        game.world.shutdown();
        let mut settings = WorldGenSettings::read(&dir.0).unwrap().unwrap();
        settings
            .data
            .compound_mut("dimensions")
            .unwrap()
            .compound_mut("minecraft:overworld")
            .unwrap()
            .compound_mut("generator")
            .unwrap()
            .compound_mut("settings")
            .unwrap()
            .insert("biome", biome);
        settings.write(&dir.0).unwrap();
        game = open_game(&dir.0);
        game.spawning.random.reseed(42);
    }
    add_flat_anchor(&mut game, 8);
    let day = std::env::var("MOB_PROBE_DAY").is_ok();
    game.world.set_difficulty(Difficulty::Normal);
    game.world.set_day_time(if day { 6000 } else { 18000 });
    while (game.world.game_time() % CREATURE_INTERVAL == 0) != day {
        game.world.tick();
    }
    let ticks = std::env::var("MOB_PROBE_TICKS")
        .map(|value| value.parse::<u32>().unwrap())
        .unwrap_or(120);
    for tick in 0..ticks {
        game.spawn_natural_mobs();
        println!("sample {tick} {}", game.entities.mob_slots().count());
        for slot in game.entities.mob_slots() {
            let mob = game.entities.mob(slot);
            let [x, y, z] = mob.pos;
            let distance = distance_squared(mob.pos, game.players[0].position).sqrt();
            println!(
                "spawn {tick} {} ({x}, {y}, {z}) {distance:.2}",
                mob.type_id.name()
            );
            if matches!(mob.type_id.name(), "minecraft:skeleton" | "minecraft:stray") {
                assert_eq!(mob.equipment("mainhand").item().name(), "minecraft:bow");
            }
        }
        game.entities.remove_where(|_, slot| slot.is_mob());
    }
    game.world.shutdown();
}

#[test]
fn aquatic_packs_and_placements_match_vanilla() {
    use glowberry_data::{EntityTypeId, SyncedRegistry};
    let Some(path) = std::env::var_os("GLOWBERRY_WATER_SPAWNS") else {
        return;
    };
    let mobs = crate::entity::mob::MobRegistry::vanilla();
    let biomes = SyncedRegistry::get("minecraft:worldgen/biome").unwrap();
    let category = |name: &str| match name {
        "WATER_CREATURE" => Category::WaterCreature,
        "WATER_AMBIENT" => Category::WaterAmbient,
        "UNDERGROUND_WATER_CREATURE" => Category::UndergroundWaterCreature,
        "AXOLOTLS" => Category::Axolotls,
        "CREATURE" => Category::Creature,
        _ => panic!("unknown category {name}"),
    };
    let mut packs = 0;
    let mut rules = 0;
    let mut types = 0;
    let mut land = 0;
    let mut sizes = [[0_i32; 3]; 2];
    let mut baby = std::collections::BTreeMap::<_, [i32; 2]>::new();
    let mut matching = [0_i32; 2];
    let mut group = aquatic::Group::default();
    let mut last = (String::new(), 0);
    for line in std::fs::read_to_string(path).unwrap().lines() {
        let fields: Vec<_> = line.split_whitespace().collect();
        if fields[0] == "pack" {
            let biome = biomes.id_of(fields[1]).unwrap() as u16;
            let list = spawns::natural(biome, category(fields[2]));
            assert!(
                list.entries
                    .iter()
                    .any(|entry| entry.entity.name() == fields[3]
                        && [entry.weight, entry.min, entry.max]
                            == std::array::from_fn(|i| fields[i + 4].parse::<u8>().unwrap())),
                "{line}"
            );
            packs += 1;
            continue;
        }
        let id = EntityTypeId::from_name(fields[1]).unwrap();
        let ty = mobs.get(id).unwrap();
        if let Some(NaturalSpawn::Animal { ground_tag }) = ty.natural_spawn() {
            match fields[0] {
                "land" => {
                    let floor = glowberry_data::BlockId::from_name(fields[4]).unwrap();
                    let y = fields[2].parse::<i32>().unwrap();
                    let allowed = animal_allows(
                        ground_tag,
                        floor.default_state(),
                        0,
                        fields[3].parse().unwrap(),
                    ) && (!ty.hooks().beach || on_beach(y, 63));
                    assert_eq!(if allowed { "128" } else { "0" }, fields[5], "{line}");
                    land += 1;
                }
                "young" => {
                    let theirs = fields[2].parse::<i32>().unwrap();
                    let ours = (0..2048)
                        .filter(|&seed| {
                            let mut mob = Mob::new(ty, 1, [0.; 3]);
                            mob.set_generated(
                                &glowberry_data::spawns::Spot::of(0),
                                1,
                                glowberry_anvil::Difficulty::Normal,
                                &mut FeatureRandom::new(seed * 7919),
                            );
                            mob.age < 0
                        })
                        .count() as i32;
                    assert_eq!(ours == 0, theirs == 0, "{line}");
                    assert!((ours - theirs).abs() < 70, "{line} got {ours}");
                }
                _ => {}
            }
            continue;
        }
        let Some(NaturalSpawn::Water(species)) = ty.natural_spawn() else {
            assert_eq!(id.name(), "minecraft:tadpole");
            continue;
        };
        match fields[0] {
            "type" => {
                let cat = category(fields[2]);
                assert_eq!(spawns::category(id), Some(cat));
                assert_eq!(cat.cap(), fields[3].parse::<u32>().unwrap());
                assert_eq!(species.range, fields[4].parse::<f64>().unwrap());
                assert_eq!(species.cluster, fields[5].parse::<u8>().unwrap());
                types += 1;
            }
            "rule" => {
                let column = fields[4].as_bytes();
                let blocks = [1, 2, 3].map(|i| match column[i] {
                    b'w' => block::WATER,
                    b'c' => block::CLAY,
                    b'p' => block::SEAGRASS,
                    b's' => block::STONE,
                    b'a' => block::AIR,
                    _ => panic!("{line}"),
                });
                let allowed = water_spawn(
                    species,
                    fields[2].parse::<i32>().unwrap() - 63,
                    blocks,
                    || fields[3].parse().unwrap(),
                    || biomes.id_of(fields[6]).unwrap() as u16,
                );
                assert_eq!(if allowed { "128" } else { "0" }, fields[5], "{line}");
                rules += 1;
            }
            "group" => {
                let index = fields[3].parse::<u8>().unwrap();
                let seed = fields[2].parse::<i64>().unwrap() * 7919 + i64::from(index) * 17;
                if index == 0 {
                    group = aquatic::Group::default();
                }
                let mut rng = FeatureRandom::new(seed);
                let mut mob = Mob::new(ty, 1, [0.; 3]);
                mob.id = i32::from(index) + 1;
                mob.set_generated(
                    &glowberry_data::spawns::Spot::of(0),
                    if ty.hooks().young_chance > 0. {
                        index
                    } else {
                        0
                    },
                    glowberry_anvil::Difficulty::Normal,
                    &mut rng,
                );
                group.join(&mut mob, index, &mut rng);
                let small = fields[4] == "true";
                match id.name() {
                    "minecraft:salmon" => {
                        sizes[0][match fields[5] {
                            "0.35" => 0,
                            "0.7" => 1,
                            "1.05" => 2,
                            _ => panic!("{line}"),
                        }] += 1;
                        sizes[1][usize::from(mob.state[1])] += 1;
                    }
                    "minecraft:axolotl" => {
                        assert_eq!(mob.age < 0, small);
                        assert!(mob.variant < 4);
                    }
                    name if ty.hooks().young_chance > 0. => {
                        let [theirs, ours] = baby.entry(name).or_default();
                        *theirs += i32::from(small);
                        *ours += i32::from(mob.age < 0);
                    }
                    "minecraft:tropical_fish" => {
                        if index == 0 {
                            last = (fields[6].to_owned(), aquatic::pattern(&mob));
                        } else {
                            matching[0] += i32::from(fields[6] == last.0);
                            matching[1] += i32::from(aquatic::pattern(&mob) == last.1);
                        }
                    }
                    _ => {}
                }
            }
            _ => panic!("{line}"),
        }
    }
    let total: usize = (0..biomes.entries.len())
        .flat_map(|id| {
            [
                Category::WaterAmbient,
                Category::WaterCreature,
                Category::UndergroundWaterCreature,
                Category::Axolotls,
            ]
            .map(|cat| spawns::natural(id as u16, cat).entries.len())
        })
        .sum();
    assert_eq!(packs, total);
    assert_eq!(types, 9);
    assert!(rules > 7_000 && sizes[0].iter().sum::<i32>() == 1024);
    for i in 0..3 {
        assert!((sizes[0][i] - sizes[1][i]).abs() < 85, "{sizes:?}");
    }
    assert_eq!((land, baby.len()), (800, 4), "{baby:?}");
    for (name, [theirs, ours]) in baby {
        assert!((theirs - ours).abs() < 40, "{name} {theirs} {ours}");
    }
    assert!((matching[0] - matching[1]).abs() < 90, "{matching:?}");
}

#[test]
fn variant_spawns_match_vanilla() {
    let Some(path) = std::env::var_os("GLOWBERRY_VARIANT_SPAWNS") else {
        return;
    };
    let biomes = glowberry_data::SyncedRegistry::get("minecraft:worldgen/biome").unwrap();
    let registry = crate::entity::mob::MobRegistry::vanilla();
    let (mut game, _dir) = flat_game();
    let mut rows = 0;
    for line in std::fs::read_to_string(path).unwrap().lines() {
        let fields: Vec<_> = line.split_whitespace().collect();
        let ["spawn", name, region, y, sky, light, floor, expected] = fields[..] else {
            continue;
        };
        let ty = registry
            .get(glowberry_data::EntityTypeId::from_name(name).unwrap())
            .unwrap();
        let kind = ty.natural_spawn().unwrap();
        let biome = biomes.id_of(&format!("minecraft:{region}")).unwrap() as u16;
        let height = y.parse::<i32>().unwrap();
        let pos = BlockPos::new(8, height, 8);
        game.world.add_test_chunk(ChunkPos::of_block(pos), biome);
        for dy in -1..=1 {
            let state = match (floor, dy) {
                ("dry" | "pool", -1) => block::STONE,
                ("dry", _) => block::AIR,
                ("pool" | "deep", _) => block::WATER,
                _ => panic!("{line}"),
            };
            game.world
                .set_block(BlockPos::new(8, height + dy, 8), state);
        }
        let world = SpawnWorld {
            terrain: &game.world,
            entities: &mut game.entities,
            next_id: &mut game.next_entity_id,
            entity_chunks: &game.entity_chunks,
        };
        let light = light.parse::<u8>().unwrap();
        let mut random = CarverRandom::new(1);
        // The probe supplies sky visibility independently of the two light channels.
        let count = (0..1024)
            .filter(|_| {
                world.placement_allows(pos, ty, kind, 0, &mut random, || {
                    (light, light, sky == "true", 63)
                })
            })
            .count();
        assert_eq!(count, expected.parse::<usize>().unwrap(), "{line}");
        rows += 1;
    }
    game.world.shutdown();
    assert_eq!(rows, 384);
}

#[test]
fn variant_spawns_install_the_recorded_jockeys() {
    let Some(path) = std::env::var_os("GLOWBERRY_VARIANT_SPAWNS") else {
        return;
    };
    let trace = std::fs::read_to_string(path).unwrap();
    let (mut game, _dir) = flat_game();
    let mut random = CarverRandom::new(42);
    for (kind, mount, weapon) in [
        (
            "minecraft:husk",
            "minecraft:camel_husk",
            "minecraft:iron_spear",
        ),
        (
            "minecraft:drowned",
            "minecraft:zombie_nautilus",
            "minecraft:trident",
        ),
    ] {
        let recorded = trace
            .lines()
            .find(|line| line.starts_with("mount ") && line.contains(mount))
            .unwrap();
        assert!(recorded.contains(weapon));
        let mut found = false;
        for _ in 0..512 {
            let mut mob = Mob::new(
                crate::entity::mob::test_type(kind),
                crate::host::uuid().as_u128(),
                [8.5, 50., 8.5],
            );
            mob.id = game.next_entity_id;
            let slot = setup::Group::default().place(
                &mut replay_world(&mut game).1,
                mob,
                0,
                0,
                &mut random,
            );
            let root = game.entities.root(slot);
            if root == slot {
                continue;
            }
            let vehicle = game.entities.mob(root);
            assert_eq!(vehicle.type_id.name(), mount);
            let seats: Vec<_> = game
                .entities
                .links
                .riders(vehicle.id)
                .map(|id| game.entities.mob(game.entities.by_id(id).unwrap()))
                .collect();
            assert_eq!(seats[0].equipment("mainhand").item().name(), weapon);
            if kind == "minecraft:husk" {
                assert!(
                    recorded.contains("minecraft:parched") && recorded.contains("minecraft:bow")
                );
                assert_eq!(seats[1].type_id.name(), "minecraft:parched");
                assert_eq!(
                    seats[1].equipment("mainhand").item().name(),
                    "minecraft:bow"
                );
                assert_ne!(seats[0].pos, seats[1].pos);
            }
            found = true;
            break;
        }
        assert!(found, "missing {mount}");
    }
    game.world.shutdown();
}

#[test]
fn variant_spawns_equipment_and_mount_rates() {
    let Some(path) = std::env::var_os("GLOWBERRY_VARIANT_GROUPS") else {
        return;
    };
    let (mut game, _dir) = flat_game();
    let mut random = CarverRandom::new(42);
    let mut split = [[0_i32; 3]; 2];
    let mut rows = 0;
    for line in std::fs::read_to_string(path)
        .unwrap()
        .lines()
        .filter(|line| line.starts_with("equip "))
    {
        let mut fields = line.splitn(4, ' ');
        let difficulty = match fields.nth(1).unwrap() {
            "NORMAL" => Difficulty::Normal,
            "HARD" => Difficulty::Hard,
            _ => panic!("{line}"),
        };
        game.world.set_difficulty(difficulty);
        let name = fields.next().unwrap();
        // Pool rare chicken riders across hands. The two large mounted
        // groups always carry their own weapon.
        let group = |key: &str| match (name, key) {
            ("minecraft:husk", "iron_spear+mounted") | ("minecraft:drowned", "trident+mounted") => {
                key.to_owned()
            }
            (_, key) if key.ends_with("+mounted") => "chicken".to_owned(),
            _ => key.to_owned(),
        };
        let mut expected = std::collections::BTreeMap::new();
        for pair in fields.next().unwrap().trim_matches(['{', '}']).split(", ") {
            let (key, count) = pair.split_once('=').unwrap();
            let key = key.trim_end_matches("+armour");
            *expected.entry(group(key)).or_insert(0) += count.parse::<i32>().unwrap();
        }
        let mut observed = std::collections::BTreeMap::new();
        let ty = crate::entity::mob::test_type(name);
        for id in 1..=4096 {
            let mut mob = Mob::new(ty, id, [8.5, 50., 8.5]);
            mob.id = game.next_entity_id;
            let slot = setup::Group::default().place(
                &mut replay_world(&mut game).1,
                mob,
                0,
                0,
                &mut random,
            );
            let mob = game.entities.mob(slot);
            let hand = mob
                .equipment("mainhand")
                .item()
                .name()
                .trim_start_matches("minecraft:");
            let key = if mob.vehicle != 0 {
                format!("{hand}+mounted")
            } else {
                hand.to_owned()
            };
            *observed.entry(group(&key)).or_insert(0) += 1_i32;
        }
        for (i, hand) in ["iron_shovel", "iron_sword", "iron_spear"]
            .into_iter()
            .enumerate()
        {
            split[0][i] += expected.get(hand).copied().unwrap_or_default();
            split[1][i] += observed.get(hand).copied().unwrap_or_default();
        }
        for key in observed.keys() {
            assert!(
                expected.contains_key(key.as_str()),
                "{line} unexpected {key}"
            );
        }
        for (key, count) in expected {
            if key == "air" {
                continue;
            }
            let got = observed.get(&key).copied().unwrap_or(0);
            // Independent spawn samples. Compare each hand and mounted group separately.
            assert!(
                got > 0 && f64::from((count - got).abs()) < 4. * f64::from(count + got).sqrt(),
                "{line} {key} got {got}"
            );
        }
        rows += 1;
    }
    // Pool the rarer weapons across both difficulties and the two types
    // sharing the roll. A change in the overall rate should not hide a bias.
    let shares = split.map(|counts| {
        let total = f64::from(counts.iter().sum::<i32>());
        counts.map(|count| f64::from(count) / total)
    });
    for (reference, actual) in shares[0].into_iter().zip(shares[1]) {
        assert!((reference - actual).abs() < 0.1, "{split:?}");
    }
    assert_eq!(rows, 6);
    game.world.shutdown();
}

#[test]
fn farm_animals_spawn_like_vanilla() {
    use glowberry_data::{BlockId, SyncedRegistry};
    let Some(path) = std::env::var_os("GLOWBERRY_FARM_SPAWNS") else {
        return;
    };
    let (mut game, _dir) = flat_game();
    let pos = BlockPos::new(8, 80, 8);
    load(&mut game, ChunkPos::of_block(pos));
    let ty = crate::entity::mob::test_type("minecraft:mooshroom");
    let kind = ty.natural_spawn().unwrap();
    let mut floors = 0;
    let mut rolls = 0;
    let mut herds = 0;
    for line in std::fs::read_to_string(path).unwrap().lines() {
        let fields: Vec<_> = line.split_whitespace().collect();
        match fields[..] {
            [
                "mooshroom",
                "MOTION_BLOCKING_NO_LEAVES",
                width,
                height,
                "ground",
            ] => {
                assert_eq!(
                    ty.dimensions(),
                    (width.parse().unwrap(), height.parse().unwrap())
                );
                assert!(matches!(kind, NaturalSpawn::Animal { .. }));
            }
            ["floor", ..] | ["ocelot", ..] => {
                let (animal, name, light, seed, sea, expected) = match fields[..] {
                    ["floor", animal, name, light, expected] => {
                        floors += 1;
                        (animal, name, light.parse::<u8>().unwrap(), 42, 63, expected)
                    }
                    ["ocelot", offset, seed, expected] => {
                        rolls += 1;
                        (
                            "minecraft:ocelot",
                            "minecraft:grass_block",
                            0,
                            seed.parse().unwrap(),
                            pos.y - offset.parse::<i32>().unwrap(),
                            expected,
                        )
                    }
                    _ => panic!("{line}"),
                };
                let ty = crate::entity::mob::test_type(animal);
                let kind = ty.natural_spawn().unwrap();
                let state = BlockId::from_name(name).unwrap().default_state();
                game.world.set_block(BlockPos::new(8, 79, 8), state);
                let world = SpawnWorld {
                    terrain: &game.world,
                    entities: &mut game.entities,
                    next_id: &mut game.next_entity_id,
                    entity_chunks: &game.entity_chunks,
                };
                for (sky, block) in [(light, 0), (0, light)] {
                    let allowed = world.placement_allows(
                        pos,
                        ty,
                        kind,
                        11,
                        &mut CarverRandom::new(seed),
                        || (sky, block, true, sea),
                    );
                    assert_eq!(allowed, expected == "true", "{line}");
                }
            }
            ["herd", name, weight, min, max, variant] => {
                let biome = SyncedRegistry::get("minecraft:worldgen/biome")
                    .unwrap()
                    .id_of(name)
                    .unwrap() as u16;
                let entry = spawns::natural(biome, Category::Creature)
                    .entries
                    .iter()
                    .find(|e| e.entity.name() == "minecraft:mooshroom")
                    .unwrap();
                assert_eq!(
                    [entry.weight, entry.min, entry.max],
                    [weight, min, max].map(|v| v.parse::<u8>().unwrap())
                );
                let mut mob = Mob::new(ty, 1, [8.5, 80., 8.5]);
                mob.set_generated(
                    &glowberry_data::spawns::Spot::of(biome),
                    0,
                    Difficulty::Normal,
                    &mut FeatureRandom::new(42),
                );
                let saved = crate::entity::saved::StoredEntity::Mob(mob)
                    .into_nbt()
                    .unwrap();
                assert_eq!(saved.str("Type"), Some(variant));
                herds += 1;
            }
            _ => panic!("{line}"),
        }
    }
    assert_eq!((floors, rolls, herds), (144, 64, 1));
}

#[test]
fn illager_patrols_match_vanilla() {
    use crate::entity::{
        mob::{test_type, vanilla::illager},
        saved::StoredEntity,
    };
    let Ok(path) = std::env::var("GLOWBERRY_PATROL_TRACE") else {
        return;
    };
    let trace = std::fs::read_to_string(path).unwrap();
    let (mut game, _dir) = flat_game();
    game.world.set_day_time(126000);
    game.world.set_difficulty(Difficulty::Normal);
    add_flat_anchor(&mut game, 2048);
    let biomes = glowberry_data::SyncedRegistry::get("minecraft:worldgen/biome").unwrap();
    for (biome, expected) in [
        ("minecraft:mushroom_fields", false),
        ("minecraft:plains", true),
    ] {
        let id = biomes.id_of(biome).unwrap() as u16;
        assert_eq!(
            glowberry_data::BiomeClimate::get(id).unwrap().patrols,
            expected
        );
    }
    assert_eq!(spawns::patrol_start(), 120000);
    let ty = test_type(illager::PILLAGER);
    assert!(matches!(ty.natural_spawn(), Some(NaturalSpawn::Outpost)));
    assert!(trace.contains("outpost STRUCTURE Weighted[value=minecraft:pillager*(1-1)"));
    let mut random = FeatureRandom::new(42);
    let mut groups = 0;
    for line in trace.lines() {
        let fields: Vec<_> = line.split_whitespace().collect();
        match fields[..] {
            ["clock", time, allowed] => assert_eq!(
                time.parse::<i64>().unwrap() >= spawns::patrol_start(),
                allowed == "true"
            ),
            ["light", light, accepted] => assert_eq!(
                patrol::light_allows(light.parse().unwrap()),
                accepted == "true"
            ),
            ["leaders", expected, total] => {
                let mut leaders = 0_i32;
                for i in 0..total.parse().unwrap() {
                    let mut mob = Mob::new(ty, i, [0.; 3]);
                    mob.set_generated(
                        &glowberry_data::spawns::Spot::of(0),
                        0,
                        Difficulty::Normal,
                        &mut random,
                    );
                    leaders += i32::from(!mob.equipment("head").is_empty());
                }
                assert!((leaders - expected.parse::<i32>().unwrap()).abs() < 60);
            }
            ["groups", rule, expected] => {
                game.world.set_game_rule(
                    find_rule("spawn_patrols").unwrap(),
                    RuleValue::Bool(rule == "true"),
                );
                for _ in 0..100 {
                    game.spawning.patrol_delay = 0;
                    game.try_patrol();
                    if game
                        .entities
                        .mob_slots()
                        .any(|s| game.entities.mob(s).type_id.name() == illager::PILLAGER)
                    {
                        groups += 1;
                        break;
                    }
                }
                assert_eq!(groups, expected.parse::<i32>().unwrap());
            }
            _ => {}
        }
    }
    let mut members = 0;
    let mut leaders = 0;
    for s in game.entities.mob_slots() {
        let mob = game.entities.mob(s);
        if mob.type_id.name() != illager::PILLAGER {
            continue;
        }
        members += 1;
        let data = StoredEntity::Mob(mob.clone()).into_nbt().unwrap();
        assert_eq!(data.bool("Patrolling"), Some(true));
        if data.bool("PatrolLeader") == Some(true) {
            leaders += 1;
            assert_eq!(
                mob.equipment("head").item().name(),
                "minecraft:white_banner"
            );
            assert_eq!(mob.equipment_drop_chance("head"), 2.);
            assert!(
                crate::loot::mob_equipment_drops(mob, 0., &mut game.rng)
                    .iter()
                    .any(|(_, item)| item.item().name() == "minecraft:white_banner")
            );
            assert!(data.contains("patrol_target"));
        }
    }
    assert!(trace.contains(&format!("pack true {members} {leaders}")));
    let captain = game
        .entities
        .mob_slots()
        .find(|&s| {
            game.entities
                .mob(s)
                .extra
                .as_ref()
                .is_some_and(|data| data.bool("PatrolLeader") == Some(true))
        })
        .unwrap();
    let follower = game
        .entities
        .mob_slots()
        .find(|&s| s != captain && game.entities.mob(s).type_id.name() == illager::PILLAGER)
        .unwrap();
    let member = game.entities.mob(captain);
    let target = member
        .extra
        .as_ref()
        .unwrap()
        .int_array("patrol_target")
        .unwrap();
    assert_eq!(target[1], 0);
    assert!((-500..500).contains(&target[0]) && (-500..500).contains(&target[2]));
    if trace.contains("survived true") {
        let [x, y, z] = member.pos.map(|v| v as i32);
        for _ in 0..4000 {
            assert!(!game.check_despawn(captain, 0));
        }
        let set_target = |game: &mut Game, target: [i32; 3]| {
            std::sync::Arc::make_mut(game.entities.mob_mut(captain).extra.as_mut().unwrap())
                .insert("patrol_target", glowberry_nbt::Tag::int_array(target));
        };
        set_target(&mut game, [x + 100, y, z]);
        let lead = game.patrol_goal(captain).unwrap();
        let follow = game.patrol_goal(follower).unwrap();
        assert_eq!(
            game.entities
                .mob(follower)
                .extra
                .as_ref()
                .unwrap()
                .int_array("patrol_target")
                .unwrap(),
            lead.feet.map(|n| n.floor() as i32)
        );
        let leg = trace.lines().find(|r| r.starts_with("leg 1 ")).unwrap();
        let [a, b] = [lead, follow].map(|t| match t.pursuit {
            Some(crate::entity::mob::Pursuit::Walk { speed }) => speed,
            _ => panic!("expected a patrol leg"),
        });
        assert!(leg.ends_with(&format!(" {a} {b}")), "{leg}");
        for row in trace.lines().filter_map(|l| l.strip_prefix("bend ")) {
            let (distance, expected) = row.split_once(' ').unwrap();
            set_target(&mut game, [x + distance.parse::<i32>().unwrap(), y, z]);
            let [tx, _, tz] = game.patrol_goal(captain).unwrap().feet;
            let tx = tx.floor() as i32 - x + 40;
            let tz = tz.floor() as i32 - z;
            assert_eq!(expected, format!("BlockPos{{x={tx}, y=-60, z={tz}}}"));
        }
        set_target(&mut game, [x + 4, y, z]);
        game.patrol_goal(captain);
        let next = game
            .entities
            .mob(captain)
            .extra
            .as_ref()
            .unwrap()
            .int_array("patrol_target")
            .unwrap();
        assert_ne!(next, [x + 4, y, z]);
        assert_eq!(next[1], y);
        game.entities.remove_where(|_, s| s != captain);
        assert!(game.patrol_goal(captain).is_none());
        assert_ne!(
            game.entities
                .mob(captain)
                .extra
                .as_ref()
                .unwrap()
                .bool("Patrolling"),
            Some(true)
        );
    }
    for ty in [0, -60] {
        let prefix = format!("xorbit {ty} ");
        if !trace.lines().any(|l| l.starts_with(&prefix)) {
            continue;
        }
        game.entities.remove_where(|_, _| true);
        let target = [2054, ty, 8];
        let captain = game
            .summon(
                illager::PILLAGER,
                [2048., -60., 8.],
                glowberry_nbt::Compound::new()
                    .with("Patrolling", true)
                    .with("PatrolLeader", true)
                    .with("patrol_target", glowberry_nbt::Tag::int_array(target)),
            )
            .unwrap();
        let follower = game
            .summon(
                illager::PILLAGER,
                [2049., -60., 8.],
                glowberry_nbt::Compound::new(),
            )
            .unwrap();
        if ty == 0 {
            let feet = game.patrol_goal(captain).unwrap().feet;
            assert!((feet[0] - 2048.).hypot(feet[2] - 8.) < 4.);
            assert_eq!(
                game.entities
                    .mob(follower)
                    .extra
                    .as_ref()
                    .unwrap()
                    .bool("Patrolling"),
                Some(true)
            );
        }
        let mut elapsed = 0;
        for row in trace.lines().filter_map(|l| l.strip_prefix(&prefix)) {
            let (tick, rest) = row.split_once(' ').unwrap();
            let tick = tick.parse::<usize>().unwrap();
            for _ in elapsed..tick {
                game.tick_entities();
            }
            elapsed = tick;
            let mob = game.entities.mob(captain);
            let kept = mob
                .extra
                .as_ref()
                .unwrap()
                .int_array("patrol_target")
                .unwrap()
                == target;
            assert_eq!(
                kept,
                rest.starts_with(&format!("BlockPos{{x=46, y={ty}, z=0}}")),
                "{row}"
            );
            if kept {
                assert!(
                    (mob.pos[0] - 2054.5).hypot(mob.pos[2] - 8.5) < 16.,
                    "{row}: {:?}",
                    mob.pos
                );
            }
        }
    }
    game.world.shutdown();
}

#[test]
fn phantom_spawns_match_vanilla() {
    let Ok(path) = std::env::var("GLOWBERRY_PHANTOM_TRACE") else {
        return;
    };
    for line in std::fs::read_to_string(path).unwrap().lines() {
        let values: Vec<i32> = line
            .split_whitespace()
            .map(|v| v.parse().unwrap())
            .collect();
        let mut random = CarverRandom::new(values[1].into());
        random.below(60);
        let pack = phantom_pack(
            &mut random,
            values[0],
            2.25,
            Difficulty::Hard,
            BlockPos::new(0, 80, 0),
        );
        assert_eq!(pack.map_or(0, |(_, n)| n), values[2], "{line}");
        if let Some((pos, n)) = pack {
            assert_eq!(
                values[3..],
                [pos.x, pos.y, pos.z].repeat(n as usize),
                "{line}"
            );
        }
    }
}

#[test]
fn insomnia_needs_an_open_sky_and_the_phantom_rule() {
    use glowberry_data::{custom_stat::TIME_SINCE_REST, stat_type::CUSTOM};
    let (mut game, _dir) = flat_game();
    load(&mut game, ChunkPos { x: 0, z: 0 });
    let _client = join_probe(&mut game, [4., 80., 4.]);
    game.world.set_difficulty(Difficulty::Hard);
    game.world.set_day_time(18000);
    game.world.step_time_and_weather();
    game.world.tick();
    let rule = find_rule("spawn_phantoms").unwrap();
    game.players[0]
        .statistics
        .add(CUSTOM, TIME_SINCE_REST, 144000);
    game.world.set_game_rule(rule, RuleValue::Bool(false));
    game.try_phantoms();
    assert_eq!(game.spawning.phantom_wait, 0);
    game.world.set_game_rule(rule, RuleValue::Bool(true));
    let roof = BlockPos::new(4, 85, 4);
    for state in [block::STONE, block::AIR] {
        game.world.set_block(roof, state);
        game.world.tick();
        game.spawning.phantom_wait = 0;
        game.spawning.random.reseed(1);
        game.try_phantoms();
        assert_eq!(
            game.entities.mob_slots().count(),
            if state == block::AIR { 2 } else { 0 }
        );
    }
}

#[test]
fn mount_groups_match_vanilla() {
    let Some(path) = std::env::var_os("GLOWBERRY_MOUNT_SPAWNS") else {
        return;
    };
    let trace = std::fs::read_to_string(path).unwrap();
    let (mut game, _dir) = flat_game();
    let mut group = setup::Group::default();
    let mut groups = 0;
    for line in trace.lines() {
        let row: Vec<_> = line.split_whitespace().collect();
        let ["group", name, ordinal, _, health, speed, jump, riders] = row[..] else {
            panic!("{line}")
        };
        let index = ordinal.parse::<i64>().unwrap();
        if index == 0 {
            group = setup::Group::default();
            groups += 1;
        }
        let id = format!("minecraft:{name}");
        let ty = game
            .world
            .mob_registry()
            .get(glowberry_data::EntityTypeId::from_name(&id).unwrap())
            .unwrap();
        let mut mob = Mob::new(ty, crate::host::uuid().as_u128(), [8.5, 50., 8.5]);
        mob.id = game.next_entity_id;
        let slot = group.place(
            &mut replay_world(&mut game).1,
            mob,
            0,
            index as u8,
            &mut CarverRandom::new(800 + index),
        );
        let mob = game.entities.mob(slot);
        for (actual, expected) in [
            (f64::from(mob.max_health()), health),
            (mob.speed(), speed),
            (
                mob.attribute(
                    "minecraft:jump_strength",
                    mob.ty.hooks.mount.unwrap().jump(),
                ),
                jump,
            ),
        ] {
            assert!(
                (actual - expected.parse::<f64>().unwrap()).abs() < 1e-6,
                "{line}: {actual}"
            );
        }
        let vehicle = mob.id;
        let passengers = game
            .entities
            .links
            .riders(vehicle)
            .map(|r| {
                game.entities
                    .mob(game.entities.by_id(r).unwrap())
                    .type_id
                    .name()
                    .trim_start_matches("minecraft:")
            })
            .collect::<Vec<_>>();
        assert_eq!(format!("[{}]", passengers.join(", ")), riders);
    }
    assert_eq!(groups, 9);
    game.shutdown();
}

#[test]
fn categories_match_vanilla() {
    let Some(path) = std::env::var_os("GLOWBERRY_CATEGORY_TRACE") else {
        return;
    };
    let trace = std::fs::read_to_string(path).unwrap();
    let biomes = glowberry_data::SyncedRegistry::get("minecraft:worldgen/biome").unwrap();
    let mut packs = 0;
    let mut samples = 0;
    for row in trace.lines() {
        let fields = row.split_whitespace().collect::<Vec<_>>();
        let number = |i: usize| fields[i].parse::<usize>().unwrap();
        let biome = || biomes.id_of(fields[1]).unwrap() as u16;
        match fields[0] {
            "pack" => {
                let list = spawns::natural(biome(), Category::ALL[number(2)]);
                for ticket in number(3)..number(3) + number(5) {
                    let entry = list.pick(ticket as u32).unwrap();
                    assert_eq!(entry.entity.name(), fields[4], "{row}");
                    assert_eq!(
                        [entry.weight, entry.min, entry.max],
                        [5, 6, 7].map(|i| number(i) as u8),
                        "{row}"
                    );
                }
                packs += 1;
            }
            "density" => {
                let id = glowberry_data::EntityTypeId::from_name(fields[2]).unwrap();
                let cost = spawns::cost(id, biome).unwrap();
                let mut density = Density::default();
                for y in 0..number(3) {
                    density.add(BlockPos::new(0, y as i32, 0), cost);
                }
                assert_eq!(
                    density.allows(BlockPos::new(number(4) as i32, 0, 0), cost),
                    fields[5] == "true",
                    "{row}"
                );
                samples += 1;
            }
            "spawner" | "trial" => {}
            _ => panic!("{row}"),
        }
    }
    let total: usize = (0..biomes.entries.len())
        .flat_map(|i| Category::ALL.map(|c| spawns::natural(i as u16, c).entries.len()))
        .sum();
    assert_eq!(packs, total);
    assert!(samples > 0);
}

#[test]
fn density_follows_counted_mobs_across_biomes() {
    let (mut game, _dir) = flat_game();
    game.enter(crate::world::Dimension::Nether);
    let biomes = glowberry_data::SyncedRegistry::get("minecraft:worldgen/biome").unwrap();
    let valley = biomes.id_of("minecraft:soul_sand_valley").unwrap() as u16;
    let forest = biomes.id_of("minecraft:warped_forest").unwrap() as u16;
    game.world.add_test_chunk(ChunkPos { x: -1, z: 0 }, valley);
    game.world.add_test_chunk(ChunkPos { x: 0, z: 0 }, forest);
    for (x, persistent) in [(-0.5, false), (4.5, true), (5.5, false)] {
        game.summon(
            "minecraft:skeleton",
            [x, 64., 0.5],
            glowberry_nbt::Compound::new().with("PersistenceRequired", persistent),
        )
        .unwrap();
    }
    let enderman = glowberry_data::EntityTypeId::from_name("minecraft:enderman").unwrap();
    let cost = spawns::cost(enderman, || forest).unwrap();
    let world = SpawnWorld {
        terrain: &game.world,
        entities: &mut game.entities,
        next_id: &mut game.next_entity_id,
        entity_chunks: &game.entity_chunks,
    };
    let pass = &mut game.spawning;
    assert_eq!(pass.count(&world)[Category::Monster as usize], 2);
    // The valley skeleton is five blocks from the first cell and six from the second.
    assert!(!pass.density.allows(BlockPos::new(4, 64, 0), cost));
    assert!(pass.density.allows(BlockPos::new(5, 64, 0), cost));
    world.entities.remove_where(|_, slot| slot.is_mob());
    pass.count(&world);
    assert!(pass.density.allows(BlockPos::new(4, 64, 0), cost));
    game.world.shutdown();
}

#[test]
fn idle_rolls_match_vanilla() {
    let Some(path) = std::env::var_os("GLOWBERRY_DESPAWN_TRACE") else {
        return;
    };
    let (mut game, _dir) = flat_game();
    game.world.set_difficulty(Difficulty::Normal);
    join_probe(&mut game, [8., -60., 8.]);
    let trace = std::fs::read_to_string(path).unwrap();
    let mut bat_cases = 0;
    for row in trace
        .lines()
        .filter_map(|row| row.strip_prefix("idle-roll "))
    {
        let fields = row.split_whitespace().collect::<Vec<_>>();
        let distance = fields[1].parse::<f64>().unwrap();
        let slot = game
            .summon(
                fields[0],
                [8. + distance, -60., 8.],
                glowberry_nbt::Compound::new()
                    .with("Patrolling", fields[0] == "minecraft:pillager"),
            )
            .unwrap();
        let mob = game.entities.mob_mut(slot);
        let mut state = mob.goals.hostile();
        state.idle_ticks = fields[2].parse().unwrap();
        mob.goals.set_hostile(state);
        let bound = fields[4].parse::<u32>().unwrap();
        if bound > 0 {
            let roll = fields[3].parse::<u32>().unwrap();
            game.rng = (0..100_000)
                .map(crate::rng::Rng::seeded)
                .find(|rng| rng.clone().below(bound) == roll)
                .unwrap();
        }
        let mut expected = game.rng.clone();
        if bound > 0 {
            expected.below(bound);
        }
        assert_eq!(game.check_despawn(slot, 11), fields[5] == "true", "{row}");
        assert_eq!(game.rng.clone().next_u64(), expected.next_u64(), "{row}");
        if fields[0] == "minecraft:bat" {
            bat_cases += 1;
        }
    }
    assert_eq!(bat_cases, 28);
    let mut distances = Vec::new();
    for row in trace
        .lines()
        .filter_map(|line| line.strip_prefix("despawn-type minecraft:bat "))
    {
        let (distance, removed) = row.split_once(' ').unwrap();
        let distance = distance.parse::<i32>().unwrap();
        let slot = game
            .summon(
                "minecraft:bat",
                [8. + f64::from(distance), -60., 8.],
                glowberry_nbt::Compound::new(),
            )
            .unwrap();
        assert_eq!(
            game.check_despawn(slot, 11),
            removed.parse::<bool>().unwrap(),
            "{row}"
        );
        distances.push(distance);
    }
    assert_eq!(distances, [32, 129]);
    game.world.shutdown();
}

#[test]
fn aborted_ambient_packs_match_vanilla() {
    let Some(path) = std::env::var_os("GLOWBERRY_AMBIENT_TRACE") else {
        return;
    };
    let trace = std::fs::read_to_string(path).unwrap();
    let (mut game, _dir) = flat_game();
    join_probe(&mut game, [8., -60., 8.]);
    game.spawning.collect_anchors(&game.players, true);
    for x in 1..=7 {
        for z in -3..=3 {
            load(&mut game, ChunkPos { x, z });
        }
    }
    for row in trace.lines().filter_map(|line| line.strip_prefix("type ")) {
        let mut fields = row.split_whitespace();
        let id = glowberry_data::EntityTypeId::from_name(fields.next().unwrap()).unwrap();
        if let Some(ty) = game.world.mob_registry().get(id) {
            assert_eq!(
                ty.cluster_limit(),
                fields.nth(1).unwrap().parse::<u8>().unwrap(),
                "{row}"
            );
        }
    }
    let mut attempts = 0;
    for row in trace
        .lines()
        .filter_map(|line| line.strip_prefix("ambient-abort "))
    {
        let (seed, next) = row.split_once(' ').unwrap();
        game.spawning.random.reseed(seed.parse().unwrap());
        let placed = game.spawning.try_chunk(
            &mut SpawnWorld {
                terrain: &game.world,
                entities: &mut game.entities,
                next_id: &mut game.next_entity_id,
                entity_chunks: &game.entity_chunks,
            },
            ChunkPos { x: 4, z: 0 },
            Category::Ambient,
            &mut flat_pass(11),
        );
        assert_eq!(placed, 0);
        assert_eq!(
            game.spawning.random.next_i32(),
            next.parse::<i32>().unwrap(),
            "{row}"
        );
        attempts += 1;
    }
    assert!(attempts > 0);
    game.world.shutdown();
}

fn replay_world(game: &mut Game) -> (&mut Cycle, SpawnWorld<'_>) {
    (
        &mut game.spawning,
        SpawnWorld {
            terrain: &game.world,
            entities: &mut game.entities,
            next_id: &mut game.next_entity_id,
            entity_chunks: &game.entity_chunks,
        },
    )
}

/// Whether one of a type may appear there, for a mob without a light roll.
pub(in crate::game) fn one_allowed(
    game: &mut Game,
    name: &str,
    reason: &str,
    pos: BlockPos,
) -> bool {
    game.world.settle_test_light();
    let kind = glowberry_data::EntityTypeId::from_name(&format!("minecraft:{name}")).unwrap();
    let ty = game.world.mob_registry().get(kind).unwrap();
    let shade = current_shade(&game.world);
    if reason == "SPAWNER" {
        // StandProbe asks the placement rule directly, even in Peaceful.
        return game.spawner_placement(ty, pos);
    }
    let (cycle, world) = replay_world(game);
    let rule = ty.natural_spawn().unwrap();
    world.ground_allows(pos, ty, rule, shade, &mut cycle.random)
}

#[test]
fn live_passes_match_vanilla() {
    let Some(path) = std::env::var_os("GLOWBERRY_PASS_TRACE") else {
        return;
    };
    let trace = std::fs::read_to_string(path).unwrap();
    let (mut game, _dir) = flat_game();
    game.world.set_difficulty(Difficulty::Normal);
    join_probe(&mut game, [8., -60., 8.]);
    game.spawning.collect_anchors(&game.players, true);
    let biomes = glowberry_data::SyncedRegistry::get("minecraft:worldgen/biome").unwrap();
    for x in 1..=7 {
        for z in -3..=3 {
            load(&mut game, ChunkPos { x, z });
        }
    }
    let mut passes = 0;
    let mut failures = 0;
    for plot in trace.split("\nplot ").skip(1) {
        let (header, rows) = plot.split_once('\n').unwrap_or((plot, ""));
        let h = header.split_whitespace().collect::<Vec<_>>();
        let name = h[0];
        let biome = biomes.id_of(name).unwrap() as u16;
        for x in 1..=7 {
            for z in -3..=3 {
                game.world.fill_test_biome(ChunkPos { x, z }, biome);
            }
        }
        // The aborts recording: every biome over the same patchwork.
        if h.get(1) == Some(&"mosaic") && passes == 0 {
            for x in 16..128 {
                for z in -48..64 {
                    let mut set = |y, state| game.world.set_block(BlockPos::new(x, y, z), state);
                    match (x * 3 + z * 5).rem_euclid(7) {
                        0 | 1 => {
                            set(-61, block::WATER);
                            set(-60, block::WATER);
                        }
                        2 => {
                            set(-60, block::GLASS);
                        }
                        3 => {
                            set(-61, block::SAND);
                        }
                        _ => {}
                    }
                }
            }
        }
        // Animals on one floor, as the sky goes dark.
        let mut shade = 11;
        if h.get(1) == Some(&"footing") {
            shade = h[3].parse().unwrap();
            let floor: BlockState = h[2].parse().unwrap();
            for x in 16..128 {
                for z in -48..64 {
                    game.world.set_block(BlockPos::new(x, -60, z), block::AIR);
                    game.world.set_block(BlockPos::new(x, -61, z), floor);
                }
            }
        } else if name == "minecraft:river" && h.len() == 1 {
            for x in 16..128 {
                for z in -48..64 {
                    for (y, state) in [(-61, block::CLAY), (-60, block::WATER), (-59, block::WATER)]
                    {
                        game.world.set_block(BlockPos::new(x, y, z), state);
                    }
                }
            }
        }
        let (cycle, mut world) = replay_world(&mut game);
        for pass in rows.split("pass ").skip(1) {
            let (header, events) = pass.split_once('\n').unwrap();
            let (cat, seed) = header.split_once(' ').unwrap();
            let (expected, next) = events.split_once("next ").unwrap();
            world.entities.remove_where(|_, slot| slot.is_mob());
            cycle.count(&world);
            cycle.random.reseed(seed.parse().unwrap());
            cycle.trace = Some(Vec::new());
            cycle.try_chunk(
                &mut world,
                ChunkPos { x: 4, z: 0 },
                Category::ALL[cat.parse::<usize>().unwrap()],
                &mut flat_pass(shade),
            );
            let actual = cycle.trace.take().unwrap();
            let draw = cycle.random.next_i32();
            // Glowberry has no such mob yet, so the pass goes another way from
            // here on.
            if let Some(at) = actual.iter().position(|line| line.starts_with("dormant ")) {
                assert!(
                    actual[..at]
                        .iter()
                        .map(String::as_str)
                        .eq(expected.lines().take(at)),
                    "{name} {header}: {actual:?} expected {events:?}"
                );
                continue;
            }
            if !actual.iter().eq(expected.lines())
                || draw != next.lines().next().unwrap().parse::<i32>().unwrap()
            {
                failures += 1;
                eprintln!("{name} {header}: {actual:?} {draw} expected {events:?}");
            }
            passes += 1;
        }
    }
    assert!(passes > 0);
    assert_eq!(failures, 0, "of {passes}");
    game.world.shutdown();
}

fn setup_gear(mob: &Mob) -> String {
    use glowberry_protocol::item::{Component, ComponentType};
    let kind = ComponentType::from_name("minecraft:enchantments").unwrap();
    let names = glowberry_data::SyncedRegistry::get("minecraft:enchantment").unwrap();
    let mut out = String::new();
    for slot in [
        "mainhand", "offhand", "feet", "legs", "chest", "head", "body", "saddle",
    ] {
        let stack = mob.equipment(slot);
        if stack.is_empty() {
            continue;
        }
        out.push_str(&format!("{slot}={}", stack.item().name()));
        let mut list = Vec::new();
        if let Some(Some(Component::Enchantments(e))) = stack.patch().and_then(|p| p.get(kind)) {
            for e in e.iter() {
                list.push(format!("{}:{}", names.entries[e.id as usize], e.level));
            }
        }
        list.sort();
        for e in list {
            out.push_str(&format!("+{e}"));
        }
        out.push(';');
    }
    if out.is_empty() { "-".into() } else { out }
}

fn normalise_gear(s: &str) -> String {
    if s == "-" {
        return s.into();
    }
    let mut out = String::new();
    for part in s.split(';').filter(|p| !p.is_empty()) {
        let mut pieces = part.split('+');
        let head = pieces.next().unwrap();
        let mut rest = pieces.collect::<Vec<_>>();
        rest.sort();
        out.push_str(head);
        for r in rest {
            out.push('+');
            out.push_str(r);
        }
        out.push(';');
    }
    out
}

fn check_attributes(mob: &Mob, setup: &[&str], row: &str) {
    let mut fields = row.split_whitespace().skip(1);
    for &key in &setup[1..5] {
        assert_eq!(fields.next(), Some(key));
    }
    let fields = fields
        .map(|s| s.split_once('=').unwrap())
        .collect::<Vec<_>>();
    let field = |key: &str| {
        fields
            .iter()
            .find(|(name, _)| *name == key)
            .map(|(_, value)| *value)
    };
    let check = |key: &str, actual: f64| {
        let value = field(key).unwrap();
        let expected = if value == "-" {
            0.
        } else {
            value.parse::<f64>().unwrap()
        };
        assert!(
            (actual - expected).abs() <= 1e-7 * expected.abs().max(1.),
            "{row}: {key} got {actual}"
        );
    };
    check("minecraft:max_health", f64::from(mob.max_health()));
    check("minecraft:knockback_resistance", 1. - mob.knockback_scale());
    check("minecraft:movement_speed", mob.speed());
    check(
        "minecraft:spawn_reinforcements",
        mob.attribute("minecraft:spawn_reinforcements", 0.),
    );
    if field("minecraft:spawn_reinforcements") != Some("-") {
        check("health", f64::from(mob.health));
    }
    check("minecraft:follow_range", mob.follow_range());
    let mut effects = mob
        .effects
        .iter()
        .map(|effect| {
            format!(
                "{}:{}:{}",
                effect.id.name().trim_start_matches("minecraft:"),
                effect.duration,
                effect.amplifier
            )
        })
        .collect::<Vec<_>>();
    effects.sort();
    assert_eq!(effects.join(","), field("effects").unwrap(), "{row}");
}

#[test]
fn live_setup_matches_vanilla() {
    let Some(path) = std::env::var_os("GLOWBERRY_PASS_TRACE") else {
        return;
    };
    let trace = std::fs::read_to_string(path).unwrap();
    let (mut game, _dir) = flat_game();
    load(&mut game, ChunkPos { x: 4, z: 0 });
    let mut group = setup::Group::default();
    let mut failures = 0;
    let mut cases = 0;
    let mut skipped = 0;
    let mut recorded = std::collections::HashSet::new();
    let mut rows = trace.lines().peekable();
    game.world.set_day_time(18000);
    while let Some(row) = rows.next() {
        if let Some(region) = row.strip_prefix("region ") {
            let (time, inhabited) = region.split_once(' ').unwrap();
            game.world.set_day_time(time.parse().unwrap());
            game.world
                .set_test_inhabited(ChunkPos { x: 4, z: 0 }, inhabited.parse().unwrap());
            continue;
        }
        if !row.starts_with("setup ") {
            continue;
        }
        let f = row.split_whitespace().collect::<Vec<_>>();
        let gear = rows
            .next()
            .expect("missing equipment row")
            .split_whitespace()
            .collect::<Vec<_>>();
        assert_eq!(gear[0], "gear-setup");
        assert_eq!(gear[1..5], f[1..5]);
        let doors = gear[6].parse::<bool>().unwrap();
        let gear = normalise_gear(gear[5]);
        let attrs = rows
            .next_if(|line| line.starts_with("attr-setup "))
            .expect("missing attribute row");
        recorded.insert(f[2]);
        let Some(ty) = game
            .world
            .mob_registry()
            .get(glowberry_data::EntityTypeId::from_name(f[2]).unwrap())
        else {
            continue;
        };
        let difficulty = match f[1] {
            "EASY" => Difficulty::Easy,
            "NORMAL" => Difficulty::Normal,
            "HARD" => Difficulty::Hard,
            _ => panic!("{row}"),
        };
        if game.world.difficulty() != difficulty {
            game.world.set_difficulty(difficulty);
        }
        let index = f[4].parse().unwrap();
        if index == 0 {
            group = setup::Group::default();
        } else if group.solitary {
            skipped += 1;
            continue;
        }
        let individual = 100 + f[3].parse::<u128>().unwrap() / 7919;
        let mut mob = Mob::new(ty, individual, [70.5, -60., 7.5]);
        mob.id = game.next_entity_id;
        let biome = game.world.biome([70, -60, 7]);
        let (cycle, mut world) = replay_world(&mut game);
        world.entities.remove_where(|_, slot| slot.is_mob());
        cycle.random.reseed(f[3].parse().unwrap());
        let slot = group.place(&mut world, mob, biome, index, &mut cycle.random);
        let mob = world.entities.mob(slot);
        let left = mob.flags.left_handed();
        let draw = cycle.random.next_i32();
        let pickup = mob.picks_up_loot();
        let actual = setup_gear(mob);
        let hand = mob.equipment("mainhand").item().name();
        let bonus = mob.follow_range() / mob.ty.follow_range - 1.;
        check_attributes(mob, &f, attrs);
        if (bonus - f[10].parse::<f64>().unwrap()).abs() > 1e-10
            || pickup != (f[7] == "true")
            || gear != actual
            || doors != mob.flags.breaks_doors()
            || hand != f[8]
            || draw != f[9].parse::<i32>().unwrap()
            || left != (f[6] == "true")
            || (mob.age < 0) != (f[5] == "true")
        {
            failures += 1;
            eprintln!(
                "{row} got {draw} left {left} pickup {pickup} {hand} {bonus} gear {actual} want {gear} doors {} want {doors} baby {}",
                mob.flags.breaks_doors(),
                mob.age < 0
            );
        }
        cases += 1;
    }
    assert!(cases > 0);
    if trace.contains("region ") {
        let mut missing: Vec<_> = game
            .world
            .mob_registry()
            .names()
            // The probe records living mobs. Mannequins share our registry
            // but have no natural spawn setup in vanilla.
            .filter(|name| !crate::entity::mob::test_type(name).hooks().lifeless)
            .filter(|name| !recorded.contains(name))
            .collect();
        missing.sort_unstable();
        assert!(
            missing.is_empty(),
            "no setup recorded for {}",
            missing.join(", ")
        );
    }
    eprintln!("replayed {cases} registered mobs, skipped {skipped} members after solitary leaders");
    assert_eq!(failures, 0, "of {cases}");
    game.world.shutdown();
}

#[test]
fn cap_layouts_match_vanilla() {
    let Some(path) = std::env::var_os("GLOWBERRY_CAP_TRACE") else {
        return;
    };
    let trace = std::fs::read_to_string(path).unwrap();
    let (mut game, _dir) = flat_game();
    game.world.set_difficulty(Difficulty::Normal);
    game.world.set_day_time(18000);
    join_probe(&mut game, [8., -60., 8.]);
    join_probe(&mut game, [168., -60., 8.]);
    for x in 0..=11 {
        for z in -3..=3 {
            load(&mut game, ChunkPos { x, z });
        }
    }
    let mut cases = 0;
    for row in trace.lines().filter(|row| row.starts_with("layout ")) {
        let f = row.split_whitespace().collect::<Vec<_>>();
        let n = |i: usize| f[i].parse::<usize>().unwrap();
        game.players[1].position[0] = 8. + n(1) as f64;
        game.spawning.collect_anchors(&game.players, true);
        let category = Category::ALL[n(4)];
        let target = ChunkPos {
            x: n(6) as i32,
            z: 0,
        };
        game.entities.remove_where(|_, slot| slot.is_mob());
        for _ in 0..n(5) {
            game.summon(f[3], [8., -60., 8.], Default::default())
                .unwrap();
        }
        let (cycle, mut world) = replay_world(&mut game);
        let mut total = cycle.count(&world);
        let caps = cycle.limits(1 << n(4));
        assert_eq!(cycle.cap_chunks.len(), n(2), "{row}");
        let global = total[n(4)] < caps[n(4)];
        let local = cycle.local_open(target, category);
        assert_eq!((global, local), (f[7] == "true", f[8] == "true"), "{row}");
        cycle.random.reseed(0);
        cycle.candidates.clear();
        cycle.candidates.push(target);
        cycle.run_candidates(&mut world, 10, &mut total, caps);
        let added = total[n(4)] - n(5) as u32;
        assert_eq!(added as usize, n(9), "{row}");
        assert_eq!(
            cycle.random.next_i32(),
            f[10].parse::<i32>().unwrap(),
            "{row}"
        );
        cases += 1;
    }
    assert!(cases > 0);
    game.world.shutdown();
}

#[test]
fn bat_spawns_match_vanilla() {
    let Some(path) = std::env::var_os("GLOWBERRY_BAT_SPAWNS") else {
        return;
    };
    let biomes = glowberry_data::SyncedRegistry::get("minecraft:worldgen/biome").unwrap();
    let mut packs = 0;
    let mut rolls = 0;
    let mut night = false;
    for row in std::fs::read_to_string(path).unwrap().lines() {
        let fields: Vec<_> = row.split_whitespace().collect();
        match fields.as_slice() {
            ["pack", name, expected @ ..] => {
                let biome = biomes.id_of(name).unwrap() as u16;
                let entries = spawns::natural(biome, Category::Ambient).entries;
                let actual: Vec<_> = entries
                    .iter()
                    .flat_map(|entry| {
                        [
                            entry.entity.name().to_owned(),
                            entry.weight.to_string(),
                            entry.min.to_string(),
                            entry.max.to_string(),
                        ]
                    })
                    .collect();
                assert_eq!(actual, *expected, "{row}");
                packs += 1;
            }
            ["roll", _, _, y, light, "true", bits, next] => {
                let mut rng = CarverRandom::new(1);
                let y = y.parse().unwrap();
                let light = light.parse().unwrap();
                let mut actual = 0_i64;
                for i in 0..64 {
                    if bat_roll(y, 64, || light, &mut rng) {
                        actual |= 1_i64 << i;
                    }
                }
                assert_eq!(actual, bits.parse::<i64>().unwrap(), "{row}");
                assert_eq!(rng.next_i32(), next.parse::<i32>().unwrap(), "{row}");
                rolls += 1;
            }
            ["night", sky, shade, bits, next] => {
                let (mut game, _dir) = flat_game();
                game.world.set_day_time(18_000);
                for x in -1..=1 {
                    for z in -1..=1 {
                        load(&mut game, ChunkPos { x, z });
                    }
                }
                for x in 0..16 {
                    for z in 0..16 {
                        game.world.set_block(BlockPos::new(x, -58, z), block::STONE);
                    }
                }
                game.world.settle_test_light();
                let pos = BlockPos::new(8, -60, 8);
                assert_eq!(game.world.sky_light(pos), sky.parse::<u8>().unwrap());
                assert_eq!(current_shade(&game.world), shade.parse::<u8>().unwrap());
                assert!(
                    game.world.sky_light(pos) > 3
                        && game.world.local_brightness(pos, current_shade(&game.world)) == 0
                );
                let mut rng = CarverRandom::new(1);
                let mut actual = 0_i64;
                for i in 0..64 {
                    if bat_spawn(&game.world, pos, current_shade(&game.world), &mut rng) {
                        actual |= 1_i64 << i;
                    }
                }
                assert_eq!(actual, bits.parse::<i64>().unwrap(), "{row}");
                assert_eq!(rng.next_i32(), next.parse::<i32>().unwrap(), "{row}");
                game.world.shutdown();
                night = true;
            }
            ["date", ..] => {}
            _ => panic!("{row}"),
        }
    }
    assert_eq!(packs, biomes.entries.len());
    assert_eq!(rolls, 198);
    assert!(night);
}

#[test]
fn bat_plots_match_vanilla() {
    let Some(path) = std::env::var_os("GLOWBERRY_BAT_PLOTS") else {
        return;
    };
    let (mut game, _dir) = flat_game();
    for x in -1..=1 {
        for z in -1..=1 {
            load(&mut game, ChunkPos { x, z });
        }
    }
    let ty = crate::entity::mob::test_type("minecraft:bat");
    let mut counts = [0; 3];
    let mut previous = None;
    for row in std::fs::read_to_string(path).unwrap().lines() {
        let fields: Vec<_> = row.split_whitespace().collect();
        let value = |prefix: &str| fields.iter().find_map(|f| f.strip_prefix(prefix)).unwrap();
        let (floor, y, sky, time, reason) = match fields.as_slice() {
            ["dark", time, reason, ..] => {
                counts[0] += 1;
                (
                    "minecraft:stone",
                    0,
                    value("sky=").parse().unwrap(),
                    *time,
                    *reason,
                )
            }
            ["floor", floor, reason, ..] => {
                counts[1] += 1;
                (*floor, 0, 0, "noon", *reason)
            }
            ["case", _, time, ..] => {
                counts[2] += 1;
                (
                    value("below=Block{").strip_suffix('}').unwrap(),
                    value("y=").parse().unwrap(),
                    value("sky=").parse().unwrap(),
                    *time,
                    "NATURAL",
                )
            }
            _ => panic!("{row}"),
        };
        game.world.set_day_time(match time {
            "noon" => 6000,
            "sunset" => 12500,
            "midnight" => 18000,
            _ => panic!("{row}"),
        });
        let pos = BlockPos::new(8, y, 8);
        // Each step in from the edge of the overhang removes one sky light level.
        if previous != Some((y, sky)) {
            if let Some((old, _)) = previous {
                for x in -6..=22 {
                    for z in -6..=22 {
                        game.world
                            .set_block(BlockPos::new(x, old + 2, z), block::AIR);
                    }
                }
                game.world
                    .set_block(BlockPos::new(8, old - 1, 8), block::AIR);
            }
            let radius = 14 - i32::from(sky);
            for x in 8 - radius..=8 + radius {
                for z in 8 - radius..=8 + radius {
                    game.world
                        .set_block(BlockPos::new(x, y + 2, z), block::STONE);
                }
            }
            previous = Some((y, sky));
        }
        let state = glowberry_data::BlockId::from_name(floor)
            .unwrap()
            .default_state();
        game.world.set_block(BlockPos::new(8, y - 1, 8), state);
        game.world.settle_test_light();
        let shade = current_shade(&game.world);
        assert_eq!(game.world.sky_light(pos), sky, "{row}");
        let light = if fields[0] == "floor" {
            value("light=")
        } else {
            assert_eq!(shade, value("darken=").parse::<u8>().unwrap(), "{row}");
            value("maxlocal=")
        };
        assert_eq!(
            game.world.local_brightness(pos, shade),
            light.parse::<u8>().unwrap(),
            "{row}"
        );
        game.spawning.random = CarverRandom::new(1);
        let mut actual = 0_i64;
        for i in 0..64 {
            let allowed = match reason {
                "NATURAL" => {
                    let (cycle, world) = replay_world(&mut game);
                    world.ground_allows(
                        pos,
                        ty,
                        ty.natural_spawn().unwrap(),
                        shade,
                        &mut cycle.random,
                    )
                }
                "SPAWNER" => game.spawner_allows(ty, [8.5, f64::from(y), 8.5], None),
                _ => panic!("{row}"),
            };
            if allowed {
                actual |= 1_i64 << i;
            }
        }
        assert_eq!(actual, value("bits=").parse::<i64>().unwrap(), "{row}");
        assert_eq!(
            game.spawning.random.next_i32(),
            value("next=").parse::<i32>().unwrap(),
            "{row}"
        );
    }
    assert_eq!(counts, [36, 20, 20]);
    game.world.shutdown();
}

#[test]
fn ambient_pass_places_bats_below_the_surface_on_peaceful() {
    let (mut game, _dir) = flat_game();
    game.world.set_difficulty(Difficulty::Peaceful);
    let chunk = ChunkPos { x: 4, z: 0 };
    load(&mut game, chunk);
    join_probe(&mut game, [8., -60., 8.]);
    for x in 64..80 {
        for z in 0..16 {
            game.world.set_block(BlockPos::new(x, -61, z), block::STONE);
            game.world.set_block(BlockPos::new(x, -58, z), block::STONE);
            if x == 64 || x == 79 || z == 0 || z == 15 {
                for y in -60..=-59 {
                    game.world.set_block(BlockPos::new(x, y, z), block::STONE);
                }
            }
        }
    }
    game.world.settle_test_light();
    game.spawning.collect_anchors(&game.players, true);
    let (cycle, mut world) = replay_world(&mut game);
    let mut placed = 0;
    for _ in 0..256 {
        placed = cycle.try_chunk(&mut world, chunk, Category::Ambient, &mut flat_pass(15));
        if placed != 0 {
            break;
        }
    }
    assert!((1..=4).contains(&placed));
    let bats = game
        .entities
        .mob_slots()
        .filter(|&s| {
            let mob = game.entities.mob(s);
            mob.type_id.name() == "minecraft:bat" && mob.pos[1] == -60. && mob.age == 0
        })
        .count();
    assert_eq!(bats, placed as usize);
    game.world.shutdown();
}

#[test]
fn rabbit_spawns_match_vanilla() {
    let Some(path) = std::env::var_os("GLOWBERRY_RABBIT_SPAWNS") else {
        return;
    };
    let trace = std::fs::read_to_string(path).unwrap();
    groups_match_vanilla("minecraft:rabbit", &trace, 16, |mob| {
        mob.variant.to_string()
    });
}

#[test]
fn wildlife_spawns_match_vanilla() {
    use crate::entity::mob::vanilla::{armadillo, fox, goat, panda, polar_bear};

    let Some(path) = std::env::var_os("GLOWBERRY_WILDLIFE_SPAWNS") else {
        return;
    };
    let trace = std::fs::read_to_string(path).unwrap();
    type Traits = fn(&Mob) -> String;
    let traits: [(&str, usize, Traits); 5] = [
        (goat::NAME, 68, |mob| goat::screams(mob).to_string()),
        (fox::NAME, 68, |mob| {
            let held = mob.equipment("mainhand");
            let held = if held.is_empty() {
                ""
            } else {
                held.item().name()
            };
            format!("{}:{held}", if fox::snowy(mob) { "snow" } else { "red" })
        }),
        (armadillo::NAME, 68, |_| "-:".into()),
        (panda::NAME, 68, |mob| {
            let [main, hidden] = panda::genes(mob).map(panda::Gene::name);
            format!("{main}:{hidden}:{:?}:{}", mob.health, panda_bases(mob))
        }),
        (polar_bear::NAME, 4 * 68, |_| "-:".into()),
    ];
    let mut groups = trace
        .split("mob ")
        .skip(1)
        .map(|mob| mob.split_once('\n').unwrap());
    for (name, spots, traits) in traits {
        let (named, rows) = groups.next().unwrap();
        assert_eq!(named, name);
        groups_match_vanilla(name, rows, spots, traits);
    }
}

/// The attributes whose base isn't what every panda has.
fn panda_bases(mob: &Mob) -> String {
    let own = [("max_health", 20.), ("movement_speed", f64::from(0.15_f32))];
    let mut bases = String::new();
    for (name, usual) in own {
        let base = mob.attribute(&format!("minecraft:{name}"), usual);
        if base != usual {
            bases += &format!("{name}={base:?};");
        }
    }
    bases + "follow_range=16.0;"
}

/// Checks where a mob may spawn, its packs in every biome and what each member
/// of a group is given, down to the next draw from the level's stream.
fn groups_match_vanilla(name: &str, trace: &str, spots: usize, traits: fn(&Mob) -> String) {
    use crate::entity::mob::test_type;
    use glowberry_data::{BlockId, SyncedRegistry};

    let (mut game, _dir) = flat_game();
    let pos = BlockPos::new(8, 80, 8);
    load(&mut game, ChunkPos::of_block(pos));
    let ty = test_type(name);
    let biomes = SyncedRegistry::get("minecraft:worldgen/biome").unwrap();
    let mut seen = HashSet::new();
    let mut rng = CarverRandom::default();
    let mut group = setup::Group::default();
    let mut biome = 0;
    let mut expected_members = 0;
    let mut floors = 0;
    let mut lines = trace.lines().peekable();
    while let Some(line) = lines.next() {
        let fields: Vec<_> = line.split_whitespace().collect();
        match fields[..] {
            ["floor", block, light, expected] => {
                floors += 1;
                let state = BlockId::from_name(block).unwrap().default_state();
                game.world.set_block(BlockPos::new(8, 79, 8), state);
                let (_, world) = replay_world(&mut game);
                let light = light.parse().unwrap();
                for (sky, block) in [(light, 0), (0, light)] {
                    let actual = world.placement_allows(
                        pos,
                        ty,
                        ty.natural_spawn().unwrap(),
                        11,
                        &mut rng,
                        || (sky, block, true, 63),
                    );
                    assert_eq!(actual, expected == "true", "{line}");
                }
            }
            ["in", held] => {
                let id = biomes.id_of(held).unwrap() as u16;
                game.world.fill_test_biome(ChunkPos::of_block(pos), id);
            }
            ["cell", block, up, expected] => {
                let state = BlockId::from_name(block).unwrap().default_state();
                let at = BlockPos::new(8, 80 + up.parse::<i32>().unwrap(), 8);
                for (at, state) in [
                    (BlockPos::new(8, 79, 8), glowberry_data::block::GRASS_BLOCK),
                    (at, state),
                ] {
                    game.world.set_block(at, state);
                }
                let (_, world) = replay_world(&mut game);
                let kind = ty.natural_spawn().unwrap();
                let actual =
                    world.placement_allows(pos, ty, kind, 11, &mut rng, || (15, 0, true, 63));
                assert_eq!(actual, expected == "true", "{name} {line}");
                game.world.set_block(at, glowberry_data::block::AIR);
            }
            ["biome", held] => {
                assert_eq!(expected_members, 0);
                biome = biomes.id_of(held).unwrap() as u16;
                assert!(seen.insert(biome));
                let pack = lines.next_if(|l| l.starts_with("pack ")).map(|row| {
                    let mut fields = row.split_whitespace().skip(1);
                    let values: [u8; 3] =
                        std::array::from_fn(|_| fields.next().unwrap().parse().unwrap());
                    expected_members = 32 * usize::from(values[2]);
                    values
                });
                for entries in [
                    spawns::natural(biome, Category::Creature).entries,
                    spawns::creatures(biome).entries,
                ] {
                    let actual = entries
                        .iter()
                        .find(|e| e.entity.name() == name)
                        .map(|e| [e.weight, e.min, e.max]);
                    assert_eq!(actual, pack, "{held}");
                }
            }
            ["member", seed, index, age, kind, left, range, draw] => {
                expected_members -= 1;
                let index = index.parse().unwrap();
                if index == 0 {
                    rng.reseed(seed.parse().unwrap());
                    group = setup::Group::default();
                }
                let mut mob = Mob::new(ty, 1, [8.5, 80., 8.5]);
                group.prepare(
                    &game.world,
                    &mut mob,
                    biome,
                    index,
                    &mut rng,
                    &mut FeatureRandom::new(42),
                );
                assert_eq!(mob.age, age.parse::<i32>().unwrap(), "{line}");
                assert_eq!(traits(&mob), kind, "{line}");
                assert_eq!(mob.flags.left_handed(), left == "true", "{line}");
                assert!(
                    (mob.follow_range() - range.parse::<f64>().unwrap()).abs() < 1e-10,
                    "{line}"
                );
                assert_eq!(rng.next_i32(), draw.parse::<i32>().unwrap(), "{line}");
            }
            _ => panic!("{line}"),
        }
    }
    assert_eq!(expected_members, 0);
    assert_eq!(seen.len(), biomes.entries.len());
    assert_eq!(floors, spots);
}

#[test]
fn guardian_placement_matches_vanilla() {
    let Some(path) = std::env::var_os("GLOWBERRY_GUARDIAN_SPAWNS") else {
        return;
    };
    let (mut game, _dir) = flat_game();
    let pos = BlockPos::new(8, 50, 8);
    load(&mut game, ChunkPos::of_block(pos));
    let ty = crate::entity::mob::test_type("guardian");
    let mut rows = 0;
    let mut sky_rows = 0;
    for line in std::fs::read_to_string(path).unwrap().lines() {
        let fields: Vec<_> = line.split_whitespace().collect();
        match fields[..] {
            ["cap", "MONSTER", cap, cluster] => {
                assert_eq!(Category::Monster.cap().to_string(), cap);
                assert_eq!(ty.cluster_limit().to_string(), cluster);
            }
            ["placement", difficulty, sky, column, count] => {
                game.world.set_difficulty(match difficulty {
                    "PEACEFUL" => Difficulty::Peaceful,
                    "EASY" => Difficulty::Easy,
                    "NORMAL" => Difficulty::Normal,
                    "HARD" => Difficulty::Hard,
                    _ => panic!("{line}"),
                });
                for (y, c) in (49..).zip(column.bytes()) {
                    game.world.set_block(
                        BlockPos::new(8, y, 8),
                        match c {
                            b'w' => block::WATER,
                            b'p' => block::SEAGRASS,
                            b's' => block::STONE,
                            b'a' => block::AIR,
                            _ => panic!("{line}"),
                        },
                    );
                }
                game.world.set_block(
                    BlockPos::new(8, 55, 8),
                    if sky == "true" {
                        block::AIR
                    } else {
                        block::STONE
                    },
                );
                game.world.settle_test_light();
                let (_, world) = replay_world(&mut game);
                let exposed = sky == "true";
                let successes = (0..512)
                    .filter(|seed| {
                        world.placement_allows(
                            pos,
                            ty,
                            ty.natural_spawn().unwrap(),
                            0,
                            &mut CarverRandom::new(seed * 7919),
                            || (0, 0, exposed, 63),
                        )
                    })
                    .count();
                assert_eq!(successes.to_string(), count, "{line}");
                rows += 1;
            }
            ["sky_water", scenario, expected] => {
                for y in 48..=80 {
                    game.world.set_block(BlockPos::new(8, y, 8), block::AIR);
                }
                let sample = if scenario.starts_with("above_sea") {
                    for y in 69..=71 {
                        game.world.set_block(BlockPos::new(8, y, 8), block::WATER);
                    }
                    if scenario == "above_sea_stone" {
                        game.world.set_block(BlockPos::new(8, 75, 8), block::STONE);
                    }
                    BlockPos::new(8, 70, 8)
                } else {
                    for y in 49..=62 {
                        game.world.set_block(BlockPos::new(8, y, 8), block::WATER);
                    }
                    match scenario {
                        "open_50" => {}
                        "stone_55" => {
                            game.world.set_block(BlockPos::new(8, 55, 8), block::STONE);
                        }
                        "stone_62" => {
                            game.world.set_block(BlockPos::new(8, 62, 8), block::STONE);
                        }
                        "stone_63" => {
                            game.world.set_block(BlockPos::new(8, 63, 8), block::STONE);
                        }
                        "stone_70" => {
                            game.world.set_block(BlockPos::new(8, 70, 8), block::STONE);
                        }
                        "glass_55" => {
                            game.world.set_block(BlockPos::new(8, 55, 8), block::GLASS);
                        }
                        "ice_62" => {
                            game.world.set_block(BlockPos::new(8, 62, 8), block::ICE);
                        }
                        "kelp_55" => {
                            game.world
                                .set_block(BlockPos::new(8, 55, 8), block::KELP_PLANT);
                        }
                        "wslab_55" => {
                            game.world.set_block(
                                BlockPos::new(8, 55, 8),
                                block::OAK_SLAB
                                    .with(glowberry_data::property::WATERLOGGED, true)
                                    .unwrap(),
                            );
                        }
                        _ => panic!("{line}"),
                    }
                    BlockPos::new(8, 50, 8)
                };
                game.world.settle_test_light();
                let (_, world) = replay_world(&mut game);
                assert_eq!(
                    world.exposed_water(sample, 63),
                    expected == "true",
                    "{line}"
                );
                sky_rows += 1;
            }
            _ => panic!("{line}"),
        }
    }
    assert_eq!(rows, 64);
    assert_eq!(sky_rows, 11);
    game.world.shutdown();
}

#[test]
fn guardian_review_sky_matches_vanilla() {
    let Some(path) = std::env::var_os("GLOWBERRY_GUARDIAN_REVIEW_TRACE") else {
        return;
    };
    let trace = std::fs::read_to_string(path).unwrap();
    let (mut game, _dir) = flat_game();
    load(&mut game, ChunkPos::of_block(BlockPos::new(8, 50, 8)));
    let water = |state: glowberry_data::BlockState| {
        state
            .with(glowberry_data::property::WATERLOGGED, true)
            .unwrap()
    };
    let mut rows = 0;
    for line in trace.lines().filter(|l| l.starts_with("rv sky ")) {
        let fields: Vec<_> = line.split_whitespace().collect();
        let name = fields[2];
        let expected = fields[3] == "true";
        let state = match name {
            "bubble_55" => block::BUBBLE_COLUMN,
            "seagrass_55" => block::SEAGRASS,
            "kelp_top_55" => block::KELP,
            "pickle_55" => water(block::SEA_PICKLE),
            "packed_ice_62" => block::PACKED_ICE,
            "blue_ice_62" => block::BLUE_ICE,
            "frosted_ice_62" => block::FROSTED_ICE,
            "leaves_55" => water(block::OAK_LEAVES),
            "prismarine_55" => block::PRISMARINE,
            "glass_pane_55" => block::GLASS_PANE,
            _ => panic!("{line}"),
        };
        for y in 48..=90 {
            game.world.set_block(BlockPos::new(8, y, 8), block::AIR);
        }
        for y in 49..=62 {
            game.world.set_block(BlockPos::new(8, y, 8), block::WATER);
        }
        let y: i32 = name[name.len() - 2..].parse().unwrap();
        game.world.set_block(BlockPos::new(8, y, 8), state);
        game.world.settle_test_light();
        let (_, world) = replay_world(&mut game);
        assert_eq!(
            world.exposed_water(BlockPos::new(8, 50, 8), 63),
            expected,
            "{line}"
        );
        rows += 1;
    }
    assert_eq!(rows, 10);
    game.world.shutdown();
}
fn night(simulation: u8) -> (Game, TestWorld, crate::net::OutboundReceiver) {
    let (mut game, dir) = flat_game();
    game.shared.config.simulation_distance.set(simulation);
    game.shared.config.view_distance.set(simulation);
    game.world.set_day_time(18000);
    let packets = join_probe(&mut game, [8.5, -60., 8.5]);
    game.players[0].game_mode = GameMode::Creative;
    (game, dir, packets)
}

#[test]
fn difficulty_samples_the_mob_rule_until_monsters_are_toggled() {
    let (mut game, _dir, _packets) = night(2);
    let mobs = find_rule("spawn_mobs").unwrap();
    let monsters = find_rule("spawn_monsters").unwrap();
    game.world.set_game_rule(mobs, RuleValue::Bool(false));
    game.change_difficulty(Difficulty::Hard);
    game.world.set_game_rule(mobs, RuleValue::Bool(true));
    game.world.set_game_rule(monsters, RuleValue::Bool(true));
    let count = |game: &Game| {
        game.entities
            .mob_slots()
            .filter(|&slot| {
                spawns::category(game.entities.mob(slot).type_id) == Some(Category::Monster)
            })
            .count()
    };
    for _ in 0..20 {
        game.tick();
    }
    assert_eq!(count(&game), 0);
    game.world.set_game_rule(monsters, RuleValue::Bool(false));
    game.world.set_game_rule(monsters, RuleValue::Bool(true));
    for _ in 0..20 {
        game.tick();
    }
    assert!(count(&game) > 0);
    game.world.shutdown();
}

#[test]
fn peaceful_nights_spawn_riderless_horses() {
    let (mut game, _dir, _packets) = night(2);
    game.change_difficulty(Difficulty::Peaceful);
    for _ in 0..160 {
        game.tick();
    }
    let mut horses = 0;
    for slot in game.entities.mob_slots() {
        let mob = game.entities.mob(slot);
        if spawns::category(mob.type_id) == Some(Category::Monster) {
            assert_eq!(mob.type_id.name(), "minecraft:zombie_horse");
            assert!(game.entities.links.riders(mob.id).next().is_none());
            horses += 1;
        }
    }
    assert!(horses > 0);
    game.world.shutdown();
}

#[test]
fn a_short_view_still_spawns_on_the_simulation_boundary() {
    let (mut game, _dir, _packets) = night(5);
    game.change_difficulty(Difficulty::Hard);
    for _ in 0..20 {
        game.tick();
    }
    assert_eq!(game.players[0].view.radius, 2);
    assert!(game.entities.mob_slots().any(|slot| {
        let mob = game.entities.mob(slot);
        let [x, _, z] = mob.pos;
        let pos = ChunkPos::containing(x, z);
        pos.x.abs().max(pos.z.abs()) == 5
            && spawns::category(mob.type_id) == Some(Category::Monster)
    }));
    game.world.shutdown();
}

#[test]
fn inhabited_time_raises_local_difficulty_once_per_playing_tick() {
    let (mut game, _dir, _alice) = night(3);
    game.change_difficulty(Difficulty::Normal);
    game.world
        .set_game_rule(find_rule("spawn_mobs").unwrap(), RuleValue::Bool(false));
    let _bob = join_probe(&mut game, [8.5, -60., 8.5]);
    let centre = ChunkPos { x: 0, z: 0 };
    let edge = ChunkPos { x: 3, z: 3 };
    let outside = ChunkPos { x: 4, z: 0 };
    for pos in [centre, edge, outside] {
        load(&mut game, pos);
        game.world.set_test_inhabited(pos, 0);
    }
    for _ in 0..19 {
        game.tick();
    }
    let expected = 2.0 * (0.75 + 0.75 * (19.0_f32 / 3_600_000.0));
    assert_eq!(game.world.regional_difficulty(centre), expected);
    assert_eq!(game.world.regional_difficulty(edge), expected);
    assert_eq!(game.world.regional_difficulty(outside), 1.5);
    for player in &mut game.players {
        player.game_mode = GameMode::Spectator;
    }
    game.tick();
    assert_eq!(game.world.regional_difficulty(centre), expected);
    game.world.shutdown();
}
