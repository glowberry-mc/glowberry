//! Entities in chunks that no player holds. Vanilla keeps them, saves them
//! with the next flush and never lets two copies of one entity live.

use super::*;
use crate::world::Dimension;
use glowberry_data::block;

fn world(name: &str) -> TestWorld {
    TestWorld(std::env::temp_dir().join(format!("glowberry-{name}-{}", Uuid::new_v4())))
}

const FAR: ChunkPos = ChunkPos { x: 312, z: 312 };

/// The chunks the entities stand in.
fn area() -> impl Iterator<Item = ChunkPos> {
    (0..3).map(|x| ChunkPos {
        x: FAR.x + x,
        ..FAR
    })
}

fn open(dir: &TestWorld) -> Game {
    open_game(&dir.0)
}

/// A world with blank chunks already saved in the Nether and the End, so
/// loading them reads the disk without generating terrain.
fn prepared(dir: &TestWorld, dimension: Dimension) -> Game {
    if dimension != Dimension::Overworld {
        let mut game = open(dir);
        game.enter(dimension);
        for pos in area() {
            game.world.add_test_chunk(pos, 0);
            let corner = BlockPos::new(pos.x * 16, 0, pos.z * 16);
            game.world.set_block(corner, block::BEDROCK);
        }
        game.shutdown();
    }
    open(dir)
}

/// What a kill at this moment would leave.
fn killed(dir: &TestWorld) -> TestWorld {
    let copy = TestWorld(dir.0.with_extension(Uuid::new_v4().to_string()));
    copy_folder(&dir.0, &copy.0);
    copy
}

fn run(game: &mut Game, ticks: usize) {
    for _ in 0..ticks {
        game.tick();
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn console(game: &mut Game, line: &str) {
    crate::game::commands::console(game, line);
}

/// The UUIDs' last words of everything live in this dimension, in order.
fn live(game: &Game) -> Vec<u32> {
    let mut ids: Vec<_> = game
        .entities
        .all_slots()
        .map(|slot| game.entities.identity(slot).1 as u32)
        .collect();
    ids.sort_unstable();
    ids
}

/// Loads the area around [`FAR`] and lists what came back with it.
fn revisit(dir: &TestWorld, dimension: Dimension) -> Vec<u32> {
    let mut game = open(dir);
    game.enter(dimension);
    for pos in area() {
        load(&mut game, pos);
    }
    let found = live(&game);
    game.enter(Dimension::Overworld);
    game.world.shutdown();
    found
}

const MIXED: [(&str, i32, &str); 8] = [
    ("pig", 1, ""),
    ("item", 2, r#",Item:{id:"minecraft:diamond",count:3}"#),
    (
        "oak_boat",
        3,
        r#",Passengers:[{id:"cow",UUID:[I;0,0,0,9]}]"#,
    ),
    ("arrow", 4, ""),
    ("experience_orb", 5, ",Value:7"),
    ("zombie", 6, ",PersistenceRequired:1b"),
    ("minecart", 7, ""),
    ("tnt", 8, ",fuse:32000"),
];

fn summon_mixed(game: &mut Game, dimension: Dimension) {
    game.enter(dimension);
    for (kind, id, nbt) in MIXED {
        let nbt = format!("{{UUID:[I;0,0,0,{id}],NoGravity:1b,NoAI:1b{nbt}}}");
        let x = 4988.5 + f64::from(id) * 6.0;
        let nbt = crate::game::commands::saved_compound(&nbt).unwrap();
        game.summon(&format!("minecraft:{kind}"), [x, 100.0, 5000.5], nbt)
            .unwrap();
    }
}

#[test]
fn far_summons_survive_a_wait_and_a_restart_in_every_dimension() {
    for dimension in Dimension::ALL {
        let dir = world("far-summon");
        let mut game = prepared(&dir, dimension);
        summon_mixed(&mut game, dimension);
        let cow = "{UUID:[I;0,0,0,10],NoAI:1b,leash:[I;4992,100,5000]}";
        let cow = crate::game::commands::saved_compound(cow).unwrap();
        game.summon("minecraft:cow", [4992.5, 100.0, 5000.5], cow)
            .unwrap();
        run(&mut game, 45);
        assert!(game.entities.is_empty());
        game.shutdown();
        let mut storage = RegionStorage::new(
            dimension.folder(&dir.0).join("entities"),
            Compression::default(),
            1,
        );
        let stored = EntityChunk::from_bytes(&storage.read(312, 312).unwrap().unwrap()).unwrap();
        assert!(
            stored
                .entities
                .iter()
                .any(|e| e.int_array("leash") == Some(&[4992, 100, 5000]))
        );
        assert_eq!(
            revisit(&dir, dimension),
            [1, 2, 3, 4, 5, 6, 7, 8, 9, 10],
            "{dimension:?}"
        );
    }
}

#[test]
fn a_flush_straight_after_a_far_summon_keeps_it_through_a_kill() {
    for dimension in Dimension::ALL {
        let dir = world("far-flush");
        let mut game = prepared(&dir, dimension);
        summon_mixed(&mut game, dimension);
        game.save_and_flush();
        let killed = killed(&dir);
        run(&mut game, 45);
        game.shutdown();
        for dir in [&killed, &dir] {
            assert_eq!(
                revisit(dir, dimension),
                [1, 2, 3, 4, 5, 6, 7, 8, 9],
                "{dimension:?}"
            );
        }
    }
}

#[test]
fn a_mob_in_a_loaded_chunk_no_player_sees_survives_its_unload() {
    let dir = world("far-loaded");
    let mut game = open(&dir);
    load(&mut game, FAR);
    summon_mixed(&mut game, Dimension::Overworld);
    run(&mut game, 45);
    assert_eq!(game.world.loaded_chunks(), 0);
    assert!(game.entities.is_empty());
    // Back again without a restart, twice, once from the pending queue.
    for _ in 0..2 {
        for pos in area() {
            game.world.chunk(pos);
        }
        while game.world.waiting_chunks() > 0 {
            game.world.tick();
            game.install_entities();
        }
        assert_eq!(live(&game), [1, 2, 3, 4, 5, 6, 7, 8, 9]);
        run(&mut game, 25);
    }
    game.shutdown();
    assert_eq!(
        revisit(&dir, Dimension::Overworld),
        [1, 2, 3, 4, 5, 6, 7, 8, 9]
    );
}

/// The IO thread may read the chunk before or after the flush writes to it.
#[test]
fn a_flush_while_the_chunk_loads_keeps_one_copy() {
    for dimension in Dimension::ALL {
        let dir = world("far-loading");
        let mut game = prepared(&dir, dimension);
        summon_mixed(&mut game, dimension);
        game.enter(dimension);
        for pos in area() {
            game.world.chunk(pos);
        }
        assert_eq!(game.world.waiting_chunks(), 3);
        game.save_and_flush();
        let killed = killed(&dir);
        assert_eq!(revisit(&killed, dimension), [1, 2, 3, 4, 5, 6, 7, 8, 9]);
        game.enter(dimension);
        for pos in area() {
            load(&mut game, pos);
        }
        assert_eq!(live(&game), [1, 2, 3, 4, 5, 6, 7, 8, 9], "{dimension:?}");
        // The chunk is loaded now, so its next save replaces the early copy.
        game.entities.remove_where(|_, _| true);
        game.shutdown();
        assert!(revisit(&dir, dimension).is_empty(), "{dimension:?}");
    }
}

/// Selectors can't reach an entity in an unloaded chunk, but a portal, a
/// lead or a mod still can.
#[test]
fn an_entity_that_leaves_an_unloaded_chunk_after_a_save_is_not_left_behind() {
    let dir = world("far-moved");
    let mut game = open(&dir);
    for id in 1..=3 {
        console(
            &mut game,
            &format!("summon pig 5000.5 100 5000.5 {{UUID:[I;0,0,0,{id}],NoAI:1b}}"),
        );
    }
    game.save_and_flush();
    let moved = game.entities.find_mob_by_uuid(1).unwrap();
    let before = game.entities.mob(moved).pos;
    game.entities.mob_mut(moved).pos = [5016.5, 100.0, 5000.5];
    game.entities.refile(moved, before);
    let killed_mob = game.entities.find_mob_by_uuid(2).unwrap();
    game.entities.mob_mut(killed_mob).health = 0.0;
    game.save_and_flush();
    let killed = killed(&dir);
    game.shutdown();
    for dir in [&killed, &dir] {
        assert_eq!(revisit(dir, Dimension::Overworld), [1, 3]);
    }
}

/// A crash can leave an entity in the chunk it left and the one it reached.
/// Vanilla keeps the copy that is already live.
#[test]
fn a_stored_copy_of_a_live_entity_is_dropped() {
    let dir = world("far-copies");
    let pig = |x: f64, id: i32| {
        Compound::new()
            .with("id", "minecraft:pig")
            .with(
                "Pos",
                vec![Tag::Double(x), Tag::Double(100.0), Tag::Double(5000.5)],
            )
            .with("Motion", vec![Tag::Double(0.0); 3])
            .with("Rotation", vec![Tag::Float(0.0); 2])
            .with("NoAI", true)
            .with("UUID", vec![0_i32, 0, 0, id])
    };
    let mut storage = RegionStorage::new(overworld_folder(&dir.0), Compression::default(), 1);
    for (chunk, entities) in [
        (312, vec![pig(5000.5, 1), pig(5001.5, 2), pig(5002.5, 2)]),
        (
            313,
            vec![
                pig(5016.5, 1),
                pig(5017.5, 3).with("Passengers", vec![Tag::compound(pig(5017.5, 2))]),
            ],
        ),
    ] {
        let stored = EntityChunk {
            data_version: WORLD_VERSION,
            position: [chunk, 312],
            entities,
            extra: Compound::new(),
        };
        storage
            .write(chunk, 312, &stored.to_bytes().unwrap())
            .unwrap();
    }
    storage.close_all();
    assert_eq!(revisit(&dir, Dimension::Overworld), [1, 2, 3]);

    // One that lands in the unloaded chunk replaces the copy stored there.
    let mut game = open(&dir);
    console(
        &mut game,
        "summon pig 5000.5 100 5000.5 {UUID:[I;0,0,0,1],NoAI:1b}",
    );
    game.shutdown();
    let stored = EntityChunk::from_bytes(&storage.read(312, 312).unwrap().unwrap()).unwrap();
    assert_eq!(stored.entities.len(), 3);
}
