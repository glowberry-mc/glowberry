//! Entities in chunks that no player holds. Vanilla keeps them, saves them
//! with the next flush and never lets two copies of one entity live.

use super::*;
use crate::world::{Dimension, entity_homes::Failures};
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

/// These are about what the IO threads have written and when.
fn open(dir: &TestWorld) -> Game {
    open_game_on_threads(&dir.0)
}

/// Saves blank chunks around [`FAR`], so loading them reads the disk without
/// generating terrain.
fn blank(dir: &TestWorld, dimension: Dimension) {
    let mut game = open(dir);
    game.enter(dimension);
    for pos in area() {
        game.world.add_test_chunk(pos, 0);
        let corner = BlockPos::new(pos.x * 16, 0, pos.z * 16);
        game.world.set_block(corner, block::BEDROCK);
    }
    game.shutdown();
}

/// The Nether and the End would take a while to generate.
fn prepared(dir: &TestWorld, dimension: Dimension) -> Game {
    if dimension != Dimension::Overworld {
        blank(dir, dimension);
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

/// `/tp` sends things to chunks that nobody has loaded.
#[test]
fn a_teleport_into_an_unloaded_chunk_survives_a_kill() {
    for dimension in [Dimension::Overworld, Dimension::Nether] {
        let dir = world("far-teleport");
        blank(&dir, Dimension::Overworld);
        blank(&dir, Dimension::Nether);
        let mut game = open(&dir);
        let [far, beside] = EITHER;
        load(&mut game, far);
        let boat = Stack("oak_boat", 1, vec![Stack("cow", 2, vec![])]).nbt(HERE);
        game.summon("minecraft:oak_boat", HERE, boat).unwrap();
        pig(&mut game, 3, HERE);
        game.save_and_flush();
        let there = |id| (dimension, beside, id);
        let here = |id| (Dimension::Overworld, far, id);
        assert_eq!(on_disk(&dir), [1, 2, 3].map(here));
        let [x, y, z] = BESIDE;
        let name = dimension.id();
        console(
            &mut game,
            &format!("execute in {name} run tp @e {x} {y} {z}"),
        );
        // Killed before anything is saved, it is all where it was.
        assert_eq!(on_disk(&killed(&dir)), [1, 2, 3].map(here));
        game.save_and_flush();
        let killed = killed(&dir);
        assert_eq!(on_disk(&killed), [1, 2, 3].map(there));
        game.enter(dimension);
        game.unload_chunks();
        drain(&mut game);
        assert!(game.entities.is_empty());
        game.shutdown();
        for dir in [&killed, &dir] {
            assert_eq!(on_disk(dir), [1, 2, 3].map(there));
            assert_eq!(revisit(dir, dimension), [1, 2, 3]);
        }
    }
}

#[test]
fn unloading_only_the_fence_preserves_the_lead() {
    let dir = world("fence");
    let mut game = open_game(&dir.0);
    let west = ChunkPos { x: 0, z: 0 };
    let east = ChunkPos { x: 1, z: 0 };
    load(&mut game, west);
    load(&mut game, east);
    game.world
        .set_block(BlockPos::new(15, -60, 8), block::OAK_FENCE);
    let cow = game
        .summon(
            "minecraft:cow",
            [16.5, -60., 8.5],
            Compound::new()
                .with("NoAI", true)
                .with("leash", vec![15, -60, 8]),
        )
        .unwrap();
    game.tick_entities();
    let old = game.entities.knots().next().unwrap().id;
    game.persist_entities(true, |_, _, _, pos| pos == west);
    game.world.unload_unless(|pos| pos != west);
    game.tick_entities();
    let data = game.entities.snapshot_data(cow).unwrap();
    assert_eq!(data.int_array("leash"), Some([15, -60, 8].as_slice()));
    assert!(game.entities.knots().next().is_none());
    load(&mut game, west);
    game.tick_entities();
    let new = game.entities.knots().next().unwrap().id;
    assert_ne!(old, new);
    assert_eq!(game.entities.links.leads[0].holder, new);
    assert_eq!(game.entities.slots().count(), 0);
    game.shutdown();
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
        let mut wait = Wait::new("the three chunks");
        while game.world.waiting_chunks() > 0 {
            game.world.tick();
            game.install_entities();
            wait.on_world(&game.world);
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

fn pig(game: &mut Game, id: i32, pos: [f64; 3]) {
    let nbt = format!("{{UUID:[I;0,0,0,{id}],NoAI:1b,NoGravity:1b}}");
    let nbt = crate::game::commands::saved_compound(&nbt).unwrap();
    game.summon("minecraft:pig", pos, nbt).unwrap();
}

const HERE: [f64; 3] = [5000.5, 100.0, 5000.5];
/// In the chunk after [`FAR`].
const BESIDE: [f64; 3] = [5016.5, 100.0, 5000.5];

fn move_pig(game: &mut Game, id: u128, to: [f64; 3]) {
    let slot = game.entities.find_mob_by_uuid(id).unwrap();
    let before = std::mem::replace(&mut game.entities.mob_mut(slot).pos, to);
    game.entities.refile(slot, before);
}

fn remove(game: &mut Game, id: u128) {
    let gone = game
        .entities
        .remove_where(|entities, slot| entities.identity(slot).1 == id);
    assert_eq!(gone.len(), 1);
}

/// Asks for a stored chunk and waits until the IO thread has read it. Nothing
/// ticks, so the game has yet to see what was read.
fn read_ahead(game: &mut Game, pos: ChunkPos) {
    assert!(game.world.chunk(pos).is_none());
    game.world.flush_save().recv().unwrap();
    assert!(game.world.is_loading(pos));
}

fn tick_until(game: &mut Game, mut done: impl FnMut(&Game) -> bool) {
    let mut wait = Wait::new("the entities");
    while !done(game) {
        wait.on_world(&game.world);
        game.world.tick();
        game.install_entities();
    }
}

/// The UUIDs' last words in a stored entity chunk, passengers included.
fn stored(dir: &TestWorld, pos: ChunkPos) -> Vec<u32> {
    stored_in(&overworld_folder(&dir.0), pos)
}

fn stored_in(folder: &Path, pos: ChunkPos) -> Vec<u32> {
    fn collect(entity: &Compound, ids: &mut Vec<u32>) {
        ids.push(entity.int_array("UUID").unwrap()[3] as u32);
        for rider in entity.list("Passengers").into_iter().flatten() {
            collect(rider.as_compound().unwrap(), ids);
        }
    }
    let mut storage = RegionStorage::new(folder, Compression::default(), 1);
    let mut ids = Vec::new();
    if let Some(bytes) = storage.read(pos.x, pos.z).unwrap() {
        let chunk = EntityChunk::from_bytes(&bytes).unwrap();
        chunk.entities.iter().for_each(|e| collect(e, &mut ids));
    }
    ids.sort_unstable();
    ids
}

#[test]
fn an_entity_removed_while_its_chunk_loads_stays_gone() {
    for flushes in 0..=2 {
        let dir = world("far-removed");
        blank(&dir, Dimension::Overworld);
        let mut game = open(&dir);
        pig(&mut game, 1, HERE);
        pig(&mut game, 2, HERE);
        game.save_and_flush();
        read_ahead(&mut game, FAR);
        remove(&mut game, 1);
        game.save();
        for _ in 0..flushes {
            game.save_and_flush();
        }
        if flushes > 0 {
            assert_eq!(revisit(&killed(&dir), Dimension::Overworld), [2]);
        }
        load(&mut game, FAR);
        assert_eq!(live(&game), [2], "{flushes} flushes");
        game.shutdown();
        assert_eq!(revisit(&dir, Dimension::Overworld), [2]);
    }
}

#[test]
fn an_entity_that_leaves_a_loading_chunk_is_only_where_it_went() {
    for returns in [false, true] {
        let dir = world("far-left");
        blank(&dir, Dimension::Overworld);
        let mut game = open(&dir);
        pig(&mut game, 1, HERE);
        pig(&mut game, 2, HERE);
        game.save_and_flush();
        read_ahead(&mut game, FAR);
        move_pig(&mut game, 1, BESIDE);
        game.save();
        let expected = if returns {
            move_pig(&mut game, 1, HERE);
            game.save();
            HERE
        } else {
            // Nothing holds the chunk it reached, so it goes to the disk.
            game.unload_chunks();
            assert_eq!(live(&game), [2]);
            BESIDE
        };
        load(&mut game, FAR);
        assert_eq!(live(&game), if returns { vec![1, 2] } else { vec![2] });
        load(&mut game, ChunkPos::containing(BESIDE[0], BESIDE[2]));
        assert_eq!(live(&game), [1, 2]);
        let slot = game.entities.find_mob_by_uuid(1).unwrap();
        assert_eq!(game.entities.mob(slot).pos, expected);
        game.shutdown();
        assert_eq!(revisit(&dir, Dimension::Overworld), [1, 2]);
    }
}

/// Only a chunk that is still generating can be cancelled.
#[test]
fn an_entity_removed_around_a_cancelled_load_stays_gone() {
    let dir = world("far-cancelled");
    let mut game = open(&dir);
    game.enter(Dimension::Nether);
    let view = View {
        center: FAR,
        radius: 1,
    };
    for id in 1..=3 {
        pig(&mut game, id, HERE);
    }
    game.save_and_flush();
    game.world.set_views(vec![view]);
    assert!(game.world.chunk(FAR).is_none());
    remove(&mut game, 1);
    game.save();
    game.world.set_views(Vec::new());
    tick_until(&mut game, |game| !game.world.is_loading(FAR));
    assert!(
        game.world.loaded(FAR).is_none(),
        "the load wasn't cancelled"
    );
    remove(&mut game, 2);
    game.save();
    game.world.set_views(vec![view]);
    assert!(game.world.chunk(FAR).is_none());
    tick_until(&mut game, |game| game.world.loaded(FAR).is_some());
    assert_eq!(live(&game), [3]);
    game.shutdown();
    assert_eq!(revisit(&dir, Dimension::Nether), [3]);
}

#[test]
fn an_entity_removed_from_a_chunk_that_failed_to_load_stays_gone() {
    let dir = world("far-failed");
    let region = Dimension::Overworld.folder(&dir.0).join("region");
    let mut storage = RegionStorage::new(region, Compression::default(), 1);
    storage.write(FAR.x, FAR.z, b"not a chunk").unwrap();
    storage.close_all();
    let mut game = open(&dir);
    pig(&mut game, 1, HERE);
    pig(&mut game, 2, HERE);
    game.save_and_flush();
    read_ahead(&mut game, FAR);
    remove(&mut game, 1);
    game.save();
    tick_until(&mut game, |game| game.world.loaded(FAR).is_some());
    assert!(!game.world.has_entity_chunk(FAR));
    game.save_and_flush();
    assert_eq!(stored(&dir, FAR), [2]);
    game.unload_chunks();
    assert!(game.entities.is_empty());
    game.shutdown();
    assert_eq!(stored(&dir, FAR), [2]);
}

#[test]
fn a_dimension_stays_open_until_its_removals_are_saved() {
    let dir = world("far-closing");
    let mut game = prepared(&dir, Dimension::Nether);
    game.enter(Dimension::Nether);
    pig(&mut game, 1, HERE);
    game.save_and_flush();
    remove(&mut game, 1);
    game.enter(Dimension::Overworld);
    game.ticks += 601;
    game.close_idle_dimensions();
    assert!(game.is_open(Dimension::Nether));
    game.enter(Dimension::Nether);
    game.unload_chunks();
    assert!(game.entity_chunks.is_empty());
    game.world.flush_save().recv().unwrap();
    game.enter(Dimension::Overworld);
    game.ticks += 601;
    game.close_idle_dimensions();
    assert!(!game.is_open(Dimension::Nether));
    game.shutdown();
    assert!(revisit(&dir, Dimension::Nether).is_empty());
}

fn write_stored(dir: &TestWorld, pos: ChunkPos, entities: Vec<Compound>) {
    let mut storage = RegionStorage::new(overworld_folder(&dir.0), Compression::default(), 1);
    let chunk = EntityChunk {
        data_version: WORLD_VERSION,
        position: [pos.x, pos.z],
        entities,
        extra: Compound::new(),
    };
    storage
        .write(pos.x, pos.z, &chunk.to_bytes().unwrap())
        .unwrap();
    storage.close_all();
}

/// `kind`, its UUID and its riders, stacked a block apart.
struct Stack(&'static str, i32, Vec<Stack>);

impl Stack {
    fn nbt(self, pos: [f64; 3]) -> Compound {
        let Self(kind, id, riders) = self;
        let nbt = Compound::new()
            .with("id", format!("minecraft:{kind}"))
            .with("Pos", Vec::from(pos.map(Tag::Double)))
            .with("Motion", vec![Tag::Double(0.0); 3])
            .with("Rotation", vec![Tag::Float(0.0); 2])
            .with("NoAI", true)
            .with("UUID", vec![0_i32, 0, 0, id]);
        if riders.is_empty() {
            return nbt;
        }
        let above = [pos[0], pos[1] + 1.0, pos[2]];
        let riders = riders.into_iter().map(|r| Tag::compound(r.nbt(above)));
        nbt.with("Passengers", riders.collect::<Vec<_>>())
    }
}

/// The trees and which of their UUIDs were live elsewhere come from a run of
/// vanilla 26.4. It refuses only those entities. Their riders stay where
/// they were stored with their own riders on their backs.
#[test]
fn a_live_uuid_only_drops_its_own_entity_from_a_stored_tree() {
    let dir = world("far-trees");
    let pair = |ids: [i32; 3]| {
        let [boat, cow, chicken] = ids;
        let riders = vec![Stack("chicken", chicken, vec![])];
        Stack("oak_boat", boat, vec![Stack("cow", cow, riders)]).nbt(HERE)
    };
    let two_seats = Stack(
        "oak_boat",
        40,
        vec![
            Stack("cow", 41, vec![]),
            Stack("pig", 42, vec![Stack("chicken", 43, vec![])]),
        ],
    );
    let tower = Stack("chicken", 52, vec![Stack("rabbit", 53, vec![])]);
    let tower = Stack("cow", 50, vec![Stack("pig", 51, vec![tower])]);
    let trees = vec![
        pair([10, 11, 12]),
        pair([20, 21, 22]),
        pair([30, 31, 32]),
        two_seats.nbt(HERE),
        tower.nbt(HERE),
    ];
    write_stored(&dir, FAR, trees);
    let mut game = open(&dir);
    load(&mut game, ORIGIN);
    let elsewhere = [10, 21, 32, 40, 50, 51];
    for id in elsewhere {
        pig(&mut game, id, [8.5, -60.0, 8.5]);
    }
    load(&mut game, FAR);
    let all = [
        10, 11, 12, 20, 21, 22, 30, 31, 32, 40, 41, 42, 43, 50, 51, 52, 53,
    ];
    assert_eq!(live(&game), all);
    let mut vehicles: Vec<_> = game
        .entities
        .all_slots()
        .filter_map(|slot| {
            let (id, uuid, _) = game.entities.identity(slot);
            let vehicle = game.entities.links.vehicle(id)?;
            let vehicle = game.entities.by_id(vehicle).unwrap();
            Some((uuid, game.entities.identity(vehicle).1))
        })
        .collect();
    vehicles.sort_unstable();
    assert_eq!(vehicles, [(12, 11), (31, 30), (43, 42), (53, 52)]);
    for (id, up) in [(11, 1.0), (22, 2.0), (41, 1.0), (42, 1.0), (52, 2.0)] {
        let slot = game.entities.find_mob_by_uuid(id).unwrap();
        assert_eq!(
            game.entities.mob(slot).pos,
            [HERE[0], HERE[1] + up, HERE[2]]
        );
    }
    game.save_and_flush();
    let far: Vec<_> = all
        .into_iter()
        .filter(|id| !elsewhere.contains(&(*id as i32)))
        .collect();
    assert_eq!(stored(&dir, FAR), far);
    game.shutdown();
    assert_eq!(stored(&dir, FAR), far);
}

/// The same goes for a copy the IO thread replaces in the stored chunk.
#[test]
fn replacing_a_stored_entity_keeps_its_riders() {
    let dir = world("far-replaced");
    let chicken = vec![Stack("chicken", 3, vec![])];
    let boat = Stack("oak_boat", 1, vec![Stack("cow", 2, chicken)]);
    let cart = Stack("minecart", 4, vec![Stack("cow", 5, vec![])]);
    write_stored(&dir, FAR, vec![boat.nbt(HERE), cart.nbt(HERE)]);
    let mut game = open(&dir);
    pig(&mut game, 1, HERE);
    pig(&mut game, 5, HERE);
    game.shutdown();
    assert_eq!(stored(&dir, FAR), [1, 2, 3, 4, 5]);
    let mut storage = RegionStorage::new(overworld_folder(&dir.0), Compression::default(), 1);
    let chunk = EntityChunk::from_bytes(&storage.read(FAR.x, FAR.z).unwrap().unwrap()).unwrap();
    let cart = chunk.entities.iter().find(|e| {
        let uuid = e.int_array("UUID").unwrap();
        uuid[3] == 4
    });
    assert!(!cart.unwrap().contains("Passengers"));
    assert_eq!(revisit(&dir, Dimension::Overworld), [1, 2, 3, 4, 5]);
}

#[test]
fn a_far_entity_that_did_not_change_is_not_written_again() {
    let dir = world("far-unchanged");
    let mut game = open(&dir);
    summon_mixed(&mut game, Dimension::Overworld);
    game.save_and_flush();
    let region = overworld_folder(&dir.0).join("r.9.9.mca");
    let written = || fs::metadata(&region).unwrap().modified().unwrap();
    let before = written();
    std::thread::sleep(Duration::from_millis(20));
    game.save_and_flush();
    // Letting go of them has nothing to add either.
    game.unload_chunks();
    assert!(game.entities.is_empty());
    game.save_and_flush();
    assert_eq!(written(), before);
    game.shutdown();
    assert_eq!(
        revisit(&dir, Dimension::Overworld),
        [1, 2, 3, 4, 5, 6, 7, 8, 9]
    );
}

#[test]
fn a_forced_chunk_keeps_its_mobs_until_it_is_let_go() {
    let dir = world("far-forced");
    let mut game = open(&dir);
    console(&mut game, "forceload add 5000 5000");
    run(&mut game, 1);
    // One waits at the edge of the area, before that chunk has loaded.
    pig(&mut game, 1, HERE);
    pig(&mut game, 2, [HERE[0] + 32.0, HERE[1], HERE[2]]);
    let mut wait = Wait::new("the area");
    while game.world.loaded_chunks() < 25 {
        wait.on_world(&game.world);
        run(&mut game, 1);
    }
    run(&mut game, 45);
    assert_eq!(live(&game), [1, 2]);
    game.save();
    run(&mut game, 45);
    game.world.flush_save().recv().unwrap();
    let killed = killed(&dir);
    game.shutdown();
    for dir in [&killed, &dir] {
        let mut game = open(dir);
        let mut wait = Wait::new("the area and its mobs");
        while live(&game) != [1, 2] || game.world.loaded_chunks() < 25 {
            wait.on_world(&game.world);
            run(&mut game, 1);
        }
        run(&mut game, 45);
        assert_eq!(live(&game), [1, 2]);
        console(&mut game, "forceload remove 5000 5000");
        run(&mut game, 45);
        assert_eq!(game.world.loaded_chunks(), 0);
        assert!(game.entities.is_empty() && game.entity_chunks.is_empty());
        game.shutdown();
        assert_eq!(revisit(dir, Dimension::Overworld), [1, 2]);
    }
}

#[test]
fn a_waiting_command_keeps_the_mobs_around_its_chunks() {
    let dir = world("far-waiting");
    let mut game = open(&dir);
    let beside = ChunkPos::containing(BESIDE[0], BESIDE[2]);
    load(&mut game, ORIGIN);
    load(&mut game, beside);
    pig(&mut game, 1, BESIDE);
    pig(&mut game, 2, [8.5, -60.0, 8.5]);
    // Lands in FAR, which can't arrive while nothing ticks the world.
    let spread = "execute positioned 8.5 -60 8.5 run spreadplayers 5000 5000 0 1 false @e[type=pig,distance=..1]";
    console(&mut game, spread);
    assert_eq!(game.later.len(), 1);
    game.unload_chunks();
    assert!(game.world.loaded(beside).is_some());
    assert_eq!(live(&game), [1]);
    game.save_and_flush();
    assert_eq!(revisit(&killed(&dir), Dimension::Overworld), [1]);
    let mut wait = Wait::new("the spread");
    while !game.later.is_empty() {
        wait.on_world(&game.world);
        run(&mut game, 1);
    }
    run(&mut game, 45);
    assert!(game.entities.is_empty());
    game.shutdown();
    assert_eq!(revisit(&dir, Dimension::Overworld), [1]);
}

const WRITES: Failures = Failures {
    reads: false,
    writes: true,
};
const EITHER: [ChunkPos; 2] = [FAR, ChunkPos { x: 313, z: 312 }];

/// The UUIDs' last words in each entity chunk and in players' files.
fn on_disk(dir: &TestWorld) -> Vec<(Dimension, ChunkPos, u32)> {
    let mut found = Vec::new();
    for dimension in [Dimension::Overworld, Dimension::Nether] {
        let folder = dimension.folder(&dir.0).join("entities");
        for pos in EITHER {
            let ids = stored_in(&folder, pos);
            found.extend(ids.into_iter().map(|id| (dimension, pos, id)));
        }
    }
    found
}

/// The mount in a player's file, if any.
fn mount_on_disk(dir: &TestWorld, player: Uuid) -> Option<u32> {
    let file = glowberry_anvil::PlayerData::read(&dir.0, player.as_u128()).unwrap()?;
    let mount = file.data.compound("RootVehicle")?.compound("Entity")?;
    Some(mount.int_array("UUID").unwrap()[3] as u32)
}

/// Waits until every open dimension has written what it was sent, without
/// starting a save.
fn drain(game: &mut Game) {
    game.flush_dimensions();
}

/// Moves a mob to another dimension, as a portal does.
fn cross(game: &mut Game, id: u128, to: Dimension, pos: [f64; 3]) {
    let slot = game.entities.find_mob_by_uuid(id).unwrap();
    let mut entry = game.entities.snapshot(slot).unwrap();
    let StoredEntity::Mob(mob) = &mut entry else {
        panic!("not a mob")
    };
    mob.pos = pos;
    remove(game, id);
    let entity_id = game.next_entity_id;
    game.next_entity_id += 1;
    game.enter(to);
    game.install_entity(entry, entity_id);
}

/// Keeps a chunk of the dimension loaded.
fn hold(game: &mut Game, dimension: Dimension, pos: ChunkPos) {
    use crate::game::portals::Travel;
    game.travels.push(Travel::holding(dimension, pos));
}

/// The bug the unload pass had: it cleared the chunk a mob had left before
/// anything had stored it elsewhere.
#[test]
fn an_unload_keeps_the_last_stored_copy_of_a_live_entity() {
    for held in [false, true] {
        let dir = world("far-last-copy");
        blank(&dir, Dimension::Overworld);
        let mut game = open(&dir);
        pig(&mut game, 1, HERE);
        pig(&mut game, 2, HERE);
        game.save_and_flush();
        let [far, beside] = EITHER;
        if held {
            load(&mut game, beside);
            hold(&mut game, Dimension::Overworld, beside);
        } else {
            read_ahead(&mut game, beside);
        }
        move_pig(&mut game, 1, BESIDE);
        remove(&mut game, 2);
        game.unload_chunks();
        drain(&mut game);
        assert_eq!(live(&game), [1]);
        assert_eq!(on_disk(&dir), [(Dimension::Overworld, far, 1)]);
        // The copy never comes back while the mob is live.
        load(&mut game, far);
        load(&mut game, beside);
        assert_eq!(live(&game), [1]);
        game.save_and_flush();
        assert_eq!(on_disk(&dir), [(Dimension::Overworld, beside, 1)]);
        assert_eq!(game.world.homes().outstanding(), [0; 3]);
        game.shutdown();
        assert_eq!(on_disk(&dir), [(Dimension::Overworld, beside, 1)]);
    }
}

#[test]
fn a_mob_that_crosses_keeps_its_copy_until_the_other_side_is_stored() {
    let dir = world("far-crossed");
    blank(&dir, Dimension::Overworld);
    blank(&dir, Dimension::Nether);
    let mut game = open(&dir);
    pig(&mut game, 1, HERE);
    game.save_and_flush();
    let [far, beside] = EITHER;
    cross(&mut game, 1, Dimension::Nether, BESIDE);
    game.enter(Dimension::Overworld);
    game.unload_chunks();
    drain(&mut game);
    assert_eq!(on_disk(&dir), [(Dimension::Overworld, far, 1)]);

    // The Nether lets go of the mob, but is slow to write it.
    game.enter(Dimension::Nether);
    let resume = game.world.pause_io();
    game.unload_chunks();
    assert!(game.entities.is_empty());
    game.enter(Dimension::Overworld);
    game.unload_chunks();
    game.world.flush_save().recv().unwrap();
    assert_eq!(on_disk(&dir), [(Dimension::Overworld, far, 1)]);
    drop(resume);
    drain(&mut game);
    game.unload_chunks();
    drain(&mut game);
    assert_eq!(on_disk(&dir), [(Dimension::Nether, beside, 1)]);
    assert_eq!(game.world.homes().outstanding(), [0; 3]);

    // Back again, and the Nether can't close over the copy it still has.
    game.enter(Dimension::Nether);
    load(&mut game, beside);
    cross(&mut game, 1, Dimension::Overworld, HERE);
    game.enter(Dimension::Nether);
    game.unload_chunks();
    drain(&mut game);
    assert!(game.world.homes().has_left_copies());
    game.enter(Dimension::Overworld);
    game.ticks += 601;
    game.close_idle_dimensions();
    assert!(game.is_open(Dimension::Nether));
    game.shutdown();
    assert_eq!(on_disk(&dir), [(Dimension::Overworld, far, 1)]);
}

#[test]
fn a_mount_keeps_its_stored_copy_until_the_players_file_has_it() {
    for leaves in [false, true] {
        let dir = world("far-mount");
        blank(&dir, Dimension::Overworld);
        let mut game = open(&dir);
        pig(&mut game, 1, HERE);
        game.save_and_flush();
        let _packets = join_probe(&mut game, HERE);
        let player = game.players[0].uuid;
        let slot = game.entities.find_mob_by_uuid(1).unwrap();
        let mount = game.entities.identity(slot).0;
        game.board_player(0, mount);
        // They ride on, and the chunk is out of view.
        game.players[0].view.center = ORIGIN;
        game.unload_chunks();
        drain(&mut game);
        assert_eq!(stored(&dir, FAR), [1]);
        assert_eq!(mount_on_disk(&dir, player), None);
        if leaves {
            let resume = game.world.pause_io();
            game.leave(1, None);
            assert!(game.entities.is_empty());
            game.unload_chunks();
            assert_eq!(stored(&dir, FAR), [1]);
            drop(resume);
            drain(&mut game);
            // The next pass clears what the file has made redundant.
            game.unload_chunks();
            drain(&mut game);
        } else {
            game.save_and_flush();
        }
        assert_eq!(mount_on_disk(&dir, player), Some(1));
        assert!(stored(&dir, FAR).is_empty());
        assert_eq!(game.world.homes().outstanding(), [0; 3]);
        game.shutdown();
        assert_eq!(mount_on_disk(&dir, player), Some(1));
        assert!(stored(&dir, FAR).is_empty());
    }
}

#[test]
fn a_failed_write_is_tried_again_at_the_next_flush() {
    let dir = world("far-retry");
    blank(&dir, Dimension::Overworld);
    let mut game = open(&dir);
    pig(&mut game, 1, HERE);
    pig(&mut game, 2, HERE);
    game.save_and_flush();
    let [far, beside] = EITHER;
    // One dies and one is let go of in the next chunk, but neither the
    // removal nor the new home can be written.
    remove(&mut game, 1);
    move_pig(&mut game, 2, BESIDE);
    game.world.homes().fail(WRITES);
    game.unload_chunks();
    drain(&mut game);
    assert!(game.entities.is_empty() && game.entity_chunks.is_empty());
    assert_eq!(stored(&dir, far), [1, 2]);
    assert!(stored(&dir, beside).is_empty());
    let [released, _, unwritten] = game.world.homes().outstanding();
    assert_eq!((released, unwritten), (1, 2));

    // Loads see the chunks as they should be.
    load(&mut game, far);
    assert!(game.entities.is_empty());
    load(&mut game, beside);
    assert_eq!(live(&game), [2]);
    game.unload_chunks();

    game.world.homes().fail(Failures::default());
    game.save_and_flush();
    assert_eq!(game.world.homes().outstanding(), [0; 3]);
    assert_eq!(on_disk(&dir), [(Dimension::Overworld, beside, 2)]);
    game.shutdown();
}

#[test]
fn a_save_that_failed_elsewhere_does_not_free_the_copy() {
    let dir = world("far-elsewhere");
    blank(&dir, Dimension::Overworld);
    blank(&dir, Dimension::Nether);
    let mut game = open(&dir);
    pig(&mut game, 1, HERE);
    game.save_and_flush();
    let [far, beside] = EITHER;
    cross(&mut game, 1, Dimension::Nether, BESIDE);
    game.world.homes().fail(WRITES);
    game.save_and_flush();
    assert_eq!(on_disk(&dir), [(Dimension::Overworld, far, 1)]);
    game.world.homes().fail(Failures::default());
    game.save_and_flush();
    assert_eq!(on_disk(&dir), [(Dimension::Nether, beside, 1)]);
    assert_eq!(game.world.homes().outstanding(), [0; 3]);
    game.shutdown();
}

const GARBAGE: &[u8] = b"not a chunk";

/// Leaves an entity chunk that can't be read.
fn spoil(dir: &TestWorld, pos: ChunkPos) {
    let mut storage = RegionStorage::new(overworld_folder(&dir.0), Compression::default(), 1);
    storage.write(pos.x, pos.z, GARBAGE).unwrap();
    storage.close_all();
}

fn is_spoilt(dir: &TestWorld, pos: ChunkPos) -> bool {
    let mut storage = RegionStorage::new(overworld_folder(&dir.0), Compression::default(), 1);
    storage.read(pos.x, pos.z).unwrap().as_deref() == Some(GARBAGE)
}

/// Nothing can be stored in the chunk the mob reached, whether the game has
/// seen that yet or not, so the copy it left has to stay.
#[test]
fn an_unreadable_chunk_keeps_neither_a_mob_nor_the_last_copy_from_it() {
    for loaded in [false, true] {
        let dir = world("far-unreadable");
        blank(&dir, Dimension::Overworld);
        let [far, beside] = EITHER;
        spoil(&dir, beside);
        let mut game = open(&dir);
        pig(&mut game, 1, HERE);
        game.save_and_flush();
        if loaded {
            load(&mut game, beside);
        }
        move_pig(&mut game, 1, BESIDE);
        for _ in 0..2 {
            game.save_and_flush();
            assert_eq!(live(&game), [1]);
            assert_eq!(stored(&dir, far), [1]);
        }
        for _ in 0..2 {
            game.unload_chunks();
            drain(&mut game);
            assert_eq!(live(&game), if loaded { vec![1] } else { vec![] });
        }
        assert_eq!(stored(&dir, far), [1]);
        assert_eq!(game.world.loaded_chunks(), 0);
        if loaded {
            // It can leave again, and nothing is left waiting for the chunk.
            move_pig(&mut game, 1, HERE);
            game.save_and_flush();
            game.unload_chunks();
            assert!(game.entities.is_empty() && game.entity_chunks.is_empty());
        }
        game.shutdown();
        assert!(is_spoilt(&dir, beside));
        assert_eq!(revisit(&killed(&dir), Dimension::Overworld), [1]);
    }
}

/// A chunk that can be read again takes everything that waited for it.
#[test]
fn writes_wait_for_a_chunk_that_can_not_be_read() {
    let dir = world("far-waits");
    blank(&dir, Dimension::Overworld);
    let [far, beside] = EITHER;
    write_stored(&dir, beside, vec![Stack("pig", 9, vec![]).nbt(BESIDE)]);
    let mut game = open(&dir);
    for id in 1..=3 {
        pig(&mut game, id, HERE);
    }
    game.save_and_flush();
    game.world.homes().fail(Failures {
        reads: true,
        writes: false,
    });
    move_pig(&mut game, 1, BESIDE);
    game.unload_chunks();
    drain(&mut game);
    assert!(game.entities.is_empty());
    game.world.homes().fail(Failures::default());
    assert_eq!(stored(&dir, far), [1, 2, 3]);
    load(&mut game, far);
    load(&mut game, beside);
    assert_eq!(live(&game), [1, 2, 3, 9]);
    game.save_and_flush();
    assert_eq!(game.world.homes().outstanding(), [0; 3]);
    assert_eq!(stored(&dir, far), [2, 3]);
    assert_eq!(stored(&dir, beside), [1, 9]);
    game.shutdown();
}

/// A kill in the middle of a crossing can leave the mob in both dimensions.
/// Whichever loads first keeps it, riders and all.
#[test]
fn a_mob_stored_in_two_dimensions_only_loads_once() {
    let template = world("far-both");
    blank(&template, Dimension::Overworld);
    blank(&template, Dimension::Nether);
    let mut game = open(&template);
    let [far, beside] = EITHER;
    let boat = Stack("oak_boat", 1, vec![Stack("cow", 2, vec![])]).nbt(HERE);
    game.summon("minecraft:oak_boat", HERE, boat).unwrap();
    pig(&mut game, 3, HERE);
    game.save_and_flush();
    let slot = game.entities.all_slots().next().unwrap();
    let id = game.entities.identity(slot).0;
    game.move_entity(id, Dimension::Nether, BESIDE);
    game.enter(Dimension::Overworld);
    cross(&mut game, 3, Dimension::Nether, BESIDE);
    for dimension in [Dimension::Overworld, Dimension::Nether] {
        game.enter(dimension);
        game.unload_chunks();
        drain(&mut game);
    }
    let killed_midway = killed(&template);
    game.shutdown();
    let mut both = [(Dimension::Overworld, far), (Dimension::Nether, beside)];
    let twice: Vec<_> = both
        .iter()
        .flat_map(|&(dimension, pos)| [1, 2, 3].map(|id| (dimension, pos, id)))
        .collect();
    assert_eq!(on_disk(&killed_midway), twice);
    for _ in 0..2 {
        let dir = killed(&killed_midway);
        let mut game = open(&dir);
        for (dimension, pos) in both {
            game.enter(dimension);
            load(&mut game, pos);
            // The other dimension is parked, not closed.
            hold(&mut game, dimension, pos);
        }
        assert!(game.entities.is_empty());
        game.enter(both[0].0);
        assert_eq!(live(&game), [1, 2, 3]);
        game.save_and_flush();
        let once = [1, 2, 3].map(|id| (both[0].0, both[0].1, id));
        assert_eq!(on_disk(&dir), once);
        game.shutdown();
        both.reverse();
    }
}

/// The same goes for the mount in a player's file.
#[test]
fn a_mount_that_is_live_in_another_dimension_is_not_restored() {
    let dir = world("far-both-mount");
    blank(&dir, Dimension::Overworld);
    for elsewhere in [false, true] {
        let mut game = open(&dir);
        pig(&mut game, 1, HERE);
        let _packets = join_probe(&mut game, HERE);
        let player = game.players[0].uuid;
        let slot = game.entities.find_mob_by_uuid(1).unwrap();
        game.board_player(0, game.entities.identity(slot).0);
        game.leave(1, None);
        game.shutdown();
        assert_eq!(mount_on_disk(&dir, player), Some(1));

        let mut game = open(&dir);
        if elsewhere {
            game.enter(Dimension::Nether);
            pig(&mut game, 1, BESIDE);
            game.enter(Dimension::Overworld);
        }
        let file = glowberry_anvil::PlayerData::read(&dir.0, player.as_u128());
        let (out, _packets) = crate::net::play_channel();
        let joining = crate::game::Joining {
            conn: 1,
            ip: std::net::Ipv4Addr::LOCALHOST.into(),
            uuid: player,
            name: "Rider".into(),
            properties: Vec::new(),
            client: Default::default(),
            out,
        };
        game.join(joining, Ok(file.unwrap()));
        assert_eq!(live(&game), if elsewhere { vec![] } else { vec![1] });
        game.shutdown();
    }
}

#[derive(Clone, Copy, Debug)]
enum Action {
    Summon,
    Remove,
    Move,
    Cross,
    Load,
    Request,
    Hold(bool),
    Save,
    Flush,
    Fail(bool, bool),
    Unload,
}

#[derive(Clone, Copy, Debug)]
struct Step {
    dimension: Dimension,
    spot: usize,
    pick: usize,
    action: Action,
    drain: bool,
}

/// Each completed write is a possible kill. Even a save which has only
/// written one dimension must leave a copy of every surviving saved pig.
#[test]
fn no_order_of_events_loses_or_doubles_an_entity() {
    use Action::*;
    let template = world("model");
    blank(&template, Dimension::Overworld);
    blank(&template, Dimension::Nether);
    crate::checks::compare(
        1..4,
        |rng| {
            let mut steps = Vec::new();
            // Two independent handovers behind one unreadable chunk. Neither
            // pig has a copy elsewhere that could disguise a dropped write.
            let dimension = Dimension::ALL[rng.below(2) as usize];
            let spot = rng.below(2) as usize;
            for action in [
                Fail(true, false),
                Summon,
                Unload,
                Summon,
                Unload,
                Fail(false, false),
                Load,
                Flush,
            ] {
                steps.push(Step {
                    dimension,
                    spot,
                    pick: 0,
                    action,
                    drain: true,
                });
            }
            for _ in 0..150 {
                let action = match rng.below(13) {
                    0 | 1 => Summon,
                    2 => Remove,
                    3 | 4 => Move,
                    5 => Cross,
                    6 => Load,
                    7 => Request,
                    8 => Hold(rng.below(2) == 0),
                    9 => Save,
                    10 => Flush,
                    11 => Fail(rng.below(3) == 0, rng.below(2) == 0),
                    _ => Unload,
                };
                steps.push(Step {
                    dimension: Dimension::ALL[rng.below(2) as usize],
                    spot: rng.below(2) as usize,
                    pick: rng.below(256) as usize,
                    action,
                    drain: rng.below(4) != 0,
                });
            }
            steps
        },
        |_| vec![],
        |steps| {
            model(&killed(&template), steps);
            Ok(())
        },
    );
}

fn model(dir: &TestWorld, steps: &[Step]) {
    use Action::*;
    use std::collections::{BTreeMap, BTreeSet};
    const SPOTS: [[f64; 3]; 2] = [HERE, BESIDE];
    const BOTH: [Dimension; 2] = [Dimension::Overworld, Dimension::Nether];
    let disk_works = |game: &Game| {
        for dimension in BOTH {
            game.world
                .homes()
                .in_dimension(dimension)
                .fail(Failures::default());
        }
    };
    let mut game = open_game(&dir.0);
    let kills = Arc::new(std::sync::Mutex::new(Vec::new()));
    let record = kills.clone();
    let path = dir.0.clone();
    game.world.homes().observe_writes(move || {
        let mut disk = BTreeSet::new();
        for dimension in BOTH {
            for pos in EITHER {
                disk.extend(stored_in(&dimension.folder(&path).join("entities"), pos));
            }
        }
        record.lock().unwrap().push(disk);
    });
    let mut homes = BTreeMap::<u32, (Dimension, ChunkPos)>::new();
    let mut saved = BTreeSet::new();
    for (
        step,
        &Step {
            dimension,
            spot,
            pick,
            action,
            drain: flush,
        },
    ) in steps.iter().enumerate()
    {
        let (pos, chunk) = (SPOTS[spot], EITHER[spot]);
        game.enter(dimension);
        let ids = live(&game);
        let id = ids.get(pick % ids.len().max(1)).copied();
        match (action, id) {
            (Summon, _) => {
                pig(&mut game, step as i32 + 1, pos);
                homes.insert(step as u32 + 1, (dimension, chunk));
            }
            (Remove, Some(id)) => {
                remove(&mut game, id.into());
                homes.remove(&id);
            }
            (Move, Some(id)) => {
                move_pig(&mut game, id.into(), pos);
                homes.insert(id, (dimension, chunk));
            }
            (Cross, Some(id)) => {
                let to = BOTH[usize::from(dimension == BOTH[0])];
                cross(&mut game, id.into(), to, pos);
                homes.insert(id, (to, chunk));
            }
            (Load, _) => load(&mut game, chunk),
            (Request, _) if game.world.loaded(chunk).is_none() && !game.world.is_loading(chunk) => {
                read_ahead(&mut game, chunk);
            }
            (Hold(held), _) => {
                game.travels.clear();
                if held {
                    hold(&mut game, dimension, chunk);
                }
            }
            (Save, _) => game.save(),
            (Flush, _) => {
                disk_works(&game);
                game.save_and_flush();
                let disk: BTreeMap<_, _> = on_disk(dir)
                    .into_iter()
                    .map(|(dimension, pos, id)| (id, (dimension, pos)))
                    .collect();
                assert_eq!(disk, homes);
                assert_eq!(on_disk(dir).len(), homes.len());
                assert_eq!(game.world.homes().outstanding(), [0; 3]);
            }
            (Fail(reads, writes), _) => game.world.homes().fail(Failures { reads, writes }),
            (Unload, _) => game.unload_chunks(),
            _ => (),
        }
        if flush {
            drain(&mut game);
        }
        for disk in std::mem::take(&mut *kills.lock().unwrap()) {
            saved.retain(|id| homes.contains_key(id));
            assert!(
                saved.is_subset(&disk),
                "step {step} lost {:?}",
                saved.difference(&disk)
            );
            saved.extend(disk);
        }
        for dimension in BOTH {
            game.enter(dimension);
            let ids = live(&game);
            let once = ids.windows(2).all(|pair| pair[0] != pair[1]);
            let expected = |id| homes.get(id).is_some_and(|home| home.0 == dimension);
            assert!(once && ids.iter().all(expected));
        }
    }
    // Everything comes back once, first here and then after a restart. A chunk
    // that failed to load has to go before it can be read again.
    disk_works(&game);
    game.travels.clear();
    for dimension in BOTH {
        game.enter(dimension);
        game.unload_chunks();
    }
    for restart in [false, true] {
        if restart {
            game.shutdown();
            assert_eq!(on_disk(dir).len(), homes.len());
            game = open_game(&dir.0);
        }
        for dimension in BOTH {
            game.enter(dimension);
            for pos in EITHER {
                load(&mut game, pos);
            }
            let expected = homes.iter().filter(|(_, home)| home.0 == dimension);
            let expected: Vec<_> = expected.map(|(&id, _)| id).collect();
            assert_eq!(live(&game), expected);
        }
    }
    game.shutdown();
}

#[test]
fn a_guide_keeps_its_landmark_and_entities_together() {
    let dir = world("guide");
    let mut game = open_game(&dir.0);
    load(&mut game, FAR);
    pig(&mut game, 1, HERE);
    game.entities.guide_view = crate::world::MapSearch::loading(FAR).load_view();
    game.unload_chunks();
    assert_eq!(live(&game), [1]);
    assert!(game.world.loaded(FAR).is_some());
    game.entities.guide_view = None;
    game.unload_chunks();
    assert!(game.entities.is_empty());
    game.shutdown();
}

#[test]
fn a_repaired_nether_chunk_takes_its_pig_without_a_player_returning() {
    let dir = world("nether-repair");
    blank(&dir, Dimension::Nether);
    let mut game = open_game(&dir.0);
    game.enter(Dimension::Nether);
    game.world.homes().fail(Failures {
        reads: true,
        writes: false,
    });
    load(&mut game, FAR);
    pig(&mut game, 1, HERE);
    game.unload_chunks();
    drain(&mut game);
    game.world.homes().fail(Failures::default());
    let mut wait = Wait::new("repaired chunk to take its pig");
    while !game.entities.is_empty() {
        game.unload_chunks();
        drain(&mut game);
        wait.on_world(&game.world);
    }
    assert!(game.entity_chunks.is_empty());
    assert!(game.world.homes().is_settled());
    game.shutdown();
    assert_eq!(revisit(&dir, Dimension::Nether), [1]);
}

/// Leave a handover waiting for a read, without a flush that would retry it.
fn pending_handover(dir: &TestWorld) -> Game {
    blank(dir, Dimension::Nether);
    let mut game = open_game(&dir.0);
    game.enter(Dimension::Nether);
    game.world.homes().fail(Failures {
        reads: true,
        writes: false,
    });
    pig(&mut game, 1, HERE);
    game.unload_chunks();
    game.world.tick();
    assert_eq!(game.world.homes().outstanding(), [1, 0, 1]);
    game
}

#[test]
fn a_recovered_handover_lets_the_nether_close() {
    let dir = world("nether-handover");
    let mut game = pending_handover(&dir);
    load(&mut game, FAR);
    pig(&mut game, 2, HERE);
    game.world.homes().fail(Failures::default());
    game.unload_chunks();
    game.world.tick(); // The probe can now store the first pig.
    assert_eq!(live(&game), [2]);
    remove(&mut game, 2);
    game.unload_chunks();
    game.world.tick();
    game.enter(Dimension::Overworld);
    game.close_dimensions_empty_for(0);
    assert!(!game.is_open(Dimension::Nether));
    game.shutdown();
    assert_eq!(revisit(&dir, Dimension::Nether), [1]);
}

#[test]
fn a_load_reports_the_last_waiting_write() {
    let dir = world("nether-load");
    let mut game = pending_handover(&dir);
    game.world.homes().fail(Failures::default());
    load(&mut game, FAR);
    assert_eq!(live(&game), [1]);
    assert!(game.world.homes().is_settled());
    game.shutdown();
}

fn failed_logout() -> (TestWorld, Game, Uuid, std::path::PathBuf) {
    let dir = world("retry-player");
    let mut game = open_game(&dir.0);
    pig(&mut game, 1, HERE);
    let _packets = join_probe(&mut game, HERE);
    let player = game.players[0].uuid;
    let slot = game.entities.find_mob_by_uuid(1).unwrap();
    game.board_player(0, game.entities.identity(slot).0);
    let temp = dir.0.join(format!("players/data/{player}.dat.tmp"));
    fs::create_dir_all(&temp).unwrap();
    game.leave(1, None);
    drain(&mut game);
    assert_eq!(mount_on_disk(&dir, player), None);
    assert_eq!(game.world.homes().outstanding()[0], 1);
    (dir, game, player, temp)
}

#[test]
fn a_mount_in_a_failed_logout_is_retried() {
    let (dir, mut game, player, temp) = failed_logout();
    fs::remove_dir(temp).unwrap();
    game.save_and_flush();
    assert_eq!(mount_on_disk(&dir, player), Some(1));
    assert_eq!(game.world.homes().outstanding(), [0; 3]);
    game.shutdown();
}

#[test]
fn rejoining_before_retry_restores_the_mount_and_supersedes_the_failed_save() {
    let (dir, mut game, player, temp) = failed_logout();
    game.world.load_player(1, player.as_u128());
    drain(&mut game);
    game.world.tick();
    let read = game.world.players_read().pop().unwrap();
    let (out, _packets) = crate::net::play_channel();
    game.join(
        crate::game::Joining {
            conn: 1,
            ip: std::net::Ipv4Addr::LOCALHOST.into(),
            uuid: player,
            name: "Rider".into(),
            properties: Vec::new(),
            client: Default::default(),
            out,
        },
        read.data,
    );
    assert_eq!(live(&game), [1]);
    game.dismount(0);
    fs::remove_dir(temp).unwrap();
    game.save_and_flush();
    assert_eq!(mount_on_disk(&dir, player), None);
    assert_eq!(stored(&dir, FAR), [1]);
    assert_eq!(game.world.homes().outstanding(), [0; 3]);
    game.shutdown();
}

#[test]
fn mount_crash_recovery_after_the_new_dimension_cannot_write() {
    let dir = world("mount-crossing");
    let mut game = prepared(&dir, Dimension::Nether);
    pig(&mut game, 1, HERE);
    let _packets = join_probe(&mut game, HERE);
    let player = game.players[0].uuid;
    let slot = game.entities.find_mob_by_uuid(1).unwrap();
    game.board_player(0, game.entities.identity(slot).0);
    game.save_and_flush();
    assert_eq!(mount_on_disk(&dir, player), Some(1));
    game.dismount(0);
    cross(&mut game, 1, Dimension::Nether, HERE);
    let nether = game.world.homes().clone();
    nether.fail(Failures {
        writes: true,
        reads: false,
    });
    game.enter(Dimension::Overworld);
    game.leave(1, None);
    drain(&mut game);
    assert_eq!(mount_on_disk(&dir, player), None);
    assert_eq!(nether.outstanding()[2], 1);
    assert!(on_disk(&dir).is_empty());
    nether.fail(Failures::default());
    drain(&mut game);
    assert_eq!(on_disk(&dir), [(Dimension::Nether, FAR, 1)]);
    assert_eq!(mount_on_disk(&dir, player), None);
    game.shutdown();
}

fn board(game: &mut Game, player: usize, pig: u128) {
    let slot = game.entities.find_mob_by_uuid(pig).unwrap();
    game.board_player(player, game.entities.identity(slot).0);
    assert_ne!(game.players[player].controls.vehicle, 0);
}

#[test]
fn mount_crash_a_rotation_leaves_one_copy_in_each_file() {
    for dimension in [Dimension::Overworld, Dimension::Nether] {
        let dir = world("mount-rotation");
        let mut game = prepared(&dir, dimension);
        let _packets = std::array::from_fn::<_, 3, _>(|_| join_probe(&mut game, HERE));
        if dimension == Dimension::Nether {
            for _ in 0..3 {
                game.change_dimension(0, dimension, HERE, None, false);
                game.enter(Dimension::Overworld);
            }
        }
        game.enter(dimension);
        for i in 0..3 {
            pig(&mut game, i + 1, HERE);
            board(&mut game, i as usize, (i + 1) as u128);
        }
        game.save_and_flush();
        for i in 0..3 {
            game.dismount(i);
        }
        for i in 0..3 {
            board(&mut game, i, (i as u128 + 1) % 3 + 1);
        }
        game.save_and_flush();
        for (i, player) in game.players.iter().enumerate() {
            assert_eq!(
                mount_on_disk(&dir, player.uuid),
                Some((i as u32 + 1) % 3 + 1)
            );
        }
        assert!(on_disk(&dir).is_empty());
        assert_eq!(game.world.homes().outstanding(), [0; 3]);
        if dimension == Dimension::Nether {
            game.dismount(0);
            game.save();
            for conn in 1..=3 {
                game.leave(conn, None);
            }
            game.enter(dimension);
            game.unload_chunks();
            drain(&mut game);
            game.enter(Dimension::Overworld);
            game.close_dimensions_empty_for(0);
            assert!(!game.is_open(dimension));
            assert_eq!(on_disk(&dir), [(dimension, FAR, 2)]);
        }
        game.shutdown();
    }
}

#[test]
fn mount_crash_rejoin_reads_the_newest_file_while_a_nether_handover_waits() {
    let dir = world("mount-wait");
    let mut game = prepared(&dir, Dimension::Nether);
    let _packets = join_probe(&mut game, HERE);
    let player = game.players[0].uuid;
    pig(&mut game, 1, HERE);
    board(&mut game, 0, 1);
    game.save_and_flush();
    game.dismount(0);
    cross(&mut game, 1, Dimension::Nether, HERE);
    let resume = game.world.pause_io();
    game.unload_chunks();
    assert!(game.entities.is_empty());
    game.enter(Dimension::Overworld);
    game.leave(1, None);
    game.world.load_player(1, player.as_u128());
    game.world.flush_save().recv().unwrap();
    game.world.tick();
    let read = game.world.players_read().pop().unwrap();
    assert!(
        !read
            .data
            .as_ref()
            .unwrap()
            .as_ref()
            .unwrap()
            .data
            .contains("RootVehicle")
    );
    assert_eq!(mount_on_disk(&dir, player), Some(1));
    let (out, _rx) = crate::net::play_channel();
    game.join(
        crate::game::Joining {
            conn: 1,
            ip: std::net::Ipv4Addr::LOCALHOST.into(),
            uuid: player,
            name: "Rider".into(),
            properties: Vec::new(),
            client: Default::default(),
            out,
        },
        read.data,
    );
    pig(&mut game, 2, HERE);
    board(&mut game, 0, 2);
    game.save();
    game.world.flush_save().recv().unwrap();
    assert_eq!(mount_on_disk(&dir, player), Some(1));
    drop(resume);
    drain(&mut game);
    assert_eq!(mount_on_disk(&dir, player), Some(2));
    assert_eq!(on_disk(&dir), [(Dimension::Nether, FAR, 1)]);
    game.close_dimensions_empty_for(0);
    assert!(!game.is_open(Dimension::Nether));
    game.shutdown();
    assert_eq!(mount_on_disk(&dir, player), Some(2));
}

/// Every completed player or chunk write is a possible kill. The two
/// players swap seats freely, including between the unload and its write.
#[test]
fn mount_crash_no_saved_pig_disappears_between_writes() {
    #[derive(Clone, Copy, Debug)]
    enum Move {
        Mount(usize),
        Dismount,
        Swap,
        Die,
        Logout,
        Rejoin,
        Unload,
        Save,
    }
    use Move::*;
    crate::checks::compare(
        // Seed 77 starts with a swap and a save. Omitting its spare loses a pig.
        77..79,
        |rng| {
            (0..60)
                .map(|_| {
                    let action = match rng.below(9) {
                        0 | 1 => Mount(rng.below(3) as usize),
                        2 => Dismount,
                        3 => Swap,
                        4 => Die,
                        5 => Logout,
                        6 => Rejoin,
                        7 => Unload,
                        _ => Save,
                    };
                    (rng.below(2) as usize, action)
                })
                .collect()
        },
        |_| vec![],
        |steps| {
            let dir = world("mount-order");
            let mut game = open_game(&dir.0);
            let mut readers = [join_probe(&mut game, HERE), join_probe(&mut game, HERE)];
            let owners = [game.players[0].uuid, game.players[1].uuid];
            for i in 1..=3 {
                pig(&mut game, i, HERE);
            }
            board(&mut game, 0, 1);
            board(&mut game, 1, 2);
            game.save_and_flush();
            let mut alive = vec![1, 2, 3];
            let path = dir.0.clone();
            let kills = Arc::new(std::sync::Mutex::new(Vec::new()));
            let record = kills.clone();
            game.world.homes().observe_writes(move || {
                let mut ids = stored_in(&overworld_folder(&path), FAR);
                for uuid in owners {
                    let file = glowberry_anvil::PlayerData::read(&path, uuid.as_u128())
                        .unwrap()
                        .unwrap();
                    ids.extend(
                        crate::world::entity_storage::player_entities(&file)
                            .into_iter()
                            .map(|id| id as u32),
                    );
                }
                record.lock().unwrap().push(ids);
            });
            for &(index, action) in steps {
                let ids = live(&game);
                let rider =
                    |game: &Game, id| game.players.iter().position(|p| p.controls.vehicle == id);
                match action {
                    Mount(pick) if index < game.players.len() && !ids.is_empty() => {
                        let uuid = ids[pick % ids.len()] as u128;
                        let slot = game.entities.find_mob_by_uuid(uuid).unwrap();
                        if rider(&game, game.entities.identity(slot).0).is_none() {
                            game.dismount(index);
                            board(&mut game, index, uuid);
                        }
                    }
                    Dismount if index < game.players.len() => game.dismount(index),
                    Swap if game.players.len() == 2 => {
                        let seats = [
                            game.players[0].controls.vehicle,
                            game.players[1].controls.vehicle,
                        ];
                        game.dismount(0);
                        game.dismount(1);
                        for (i, seat) in seats.into_iter().enumerate() {
                            if seat != 0 {
                                game.board_player(1 - i, seat);
                            }
                        }
                    }
                    Die if !ids.is_empty() => {
                        let uuid = ids[index % ids.len()];
                        let slot = game.entities.find_mob_by_uuid(uuid.into()).unwrap();
                        if let Some(i) = rider(&game, game.entities.identity(slot).0) {
                            game.dismount(i);
                        }
                        remove(&mut game, uuid.into());
                        alive.retain(|&id| id != uuid);
                    }
                    Logout if game.players.len() == 2 => game.leave(2, None),
                    Rejoin if game.players.len() == 1 => {
                        drain(&mut game);
                        let (out, rx) = crate::net::play_channel();
                        readers[1] = rx;
                        let uuid = owners[1];
                        let data =
                            glowberry_anvil::PlayerData::read(&dir.0, uuid.as_u128()).unwrap();
                        game.join(
                            crate::game::Joining {
                                conn: 2,
                                ip: std::net::Ipv4Addr::LOCALHOST.into(),
                                uuid,
                                name: "Rider".into(),
                                properties: Vec::new(),
                                client: Default::default(),
                                out,
                            },
                            Ok(data),
                        );
                    }
                    Unload => game.unload_chunks(),
                    Save => game.save(),
                    _ => (),
                }
                for disk in std::mem::take(&mut *kills.lock().unwrap()) {
                    assert!(
                        alive.iter().all(|id| disk.contains(id)),
                        "{alive:?} missing from {disk:?}"
                    );
                }
            }
            let expected: Vec<_> = game
                .players
                .iter()
                .map(|p| {
                    (
                        p.uuid,
                        game.entities
                            .by_id(p.controls.vehicle)
                            .map(|s| game.entities.identity(s).1 as u32),
                    )
                })
                .collect();
            game.shutdown();
            for disk in kills.lock().unwrap().iter() {
                assert!(
                    alive.iter().all(|id| disk.contains(id)),
                    "{alive:?} missing from {disk:?}"
                );
            }
            for (uuid, mount) in expected {
                assert_eq!(mount_on_disk(&dir, uuid), mount);
            }
            let mut disk = stored(&dir, FAR);
            disk.extend(
                owners
                    .into_iter()
                    .filter_map(|uuid| mount_on_disk(&dir, uuid)),
            );
            disk.sort_unstable();
            assert_eq!(disk, alive);
            Ok(())
        },
    );
}

#[derive(Clone, Copy, Debug)]
enum Transfer {
    Parked,
    Carried,
    Unreadable,
}

/// Each run varies who leaves first and which save finishes the handover.
/// Use real workers so one dimension can be held behind the other.
fn transfer_case(case: Transfer, order: [usize; 3], shutdown: bool, changes: u32) {
    let dir = world("mount-transfer");
    let vary = |bit: u32| changes & (1u32 << bit) != 0;
    let mut game = open(&dir);
    let mut readers = std::array::from_fn::<_, 3, _>(|_| join_probe(&mut game, HERE));
    let owners = std::array::from_fn::<_, 3, _>(|i| game.players[i].uuid);
    let [a, b, c] = order;
    let conn = |i: usize| i as u64 + 1;
    let mut expected = [None; 3];
    match case {
        Transfer::Parked => {
            for i in 0..3 {
                let index = game.locate(conn(i)).unwrap();
                game.change_dimension(index, Dimension::Nether, HERE, None, false);
            }
            for i in 0..3 {
                pig(&mut game, i + 1, HERE);
                board(&mut game, i as usize, (i + 1) as u128);
            }
            game.save_and_flush();
            game.dismount(a);
            game.dismount(b);
            board(&mut game, a, conn(b).into());
            board(&mut game, b, conn(a).into());
            if vary(0) {
                game.leave(conn(c), None);
            }
            game.enter(Dimension::Overworld);
            if shutdown {
                game.shutdown();
            } else {
                game.save_and_flush();
                game.shutdown();
            }
            assert_eq!(mount_on_disk(&dir, owners[a]), Some(conn(b) as u32));
            assert_eq!(mount_on_disk(&dir, owners[b]), Some(conn(a) as u32));
            assert_eq!(mount_on_disk(&dir, owners[c]), Some(conn(c) as u32));
            assert!(on_disk(&dir).is_empty());
            return;
        }
        Transfer::Carried => {
            game.world.add_test_chunk(FAR, 0);
            for id in 1..=3 {
                pig(&mut game, id, HERE);
            }
            board(&mut game, a, 2);
            board(&mut game, b, 3);
            game.save_and_flush();
            assert_eq!(stored(&dir, FAR), [1]);
            game.dismount(a);
            game.dismount(b);
            cross(&mut game, 3, Dimension::Nether, HERE);
            let resume = game.world.pause_io();
            game.enter(Dimension::Overworld);
            board(&mut game, b, 1);
            expected[b] = Some(1);
            game.leave(conn(b), None);
            game.leave(conn(a), None);
            game.world.flush_save().recv().unwrap();
            // The write for pig 2 carried pig 1 over from disk. Its only
            // new home is a player file still waiting for the Nether.
            assert!(game.world.homes().is_writing());
            if vary(0) {
                game.unload_chunks();
            } else {
                game.save();
            }
            game.world.flush_save().recv().unwrap();
            let saved = stored(&dir, FAR);
            let file = mount_on_disk(&dir, owners[b]);
            drop(resume);
            assert_eq!(file, Some(3));
            assert_eq!(saved, [1, 2]);
            game.leave(conn(c), None);
        }
        Transfer::Unreadable => {
            for i in 0..3 {
                pig(&mut game, i + 1, HERE);
                board(&mut game, i as usize, (i + 1) as u128);
            }
            game.save_and_flush();
            game.world.homes().fail(Failures {
                reads: true,
                writes: false,
            });
            for i in order {
                let index = game.locate(conn(i)).unwrap();
                game.dismount(index);
                game.leave(conn(i), None);
                if i != c && vary(1 + i as u32) {
                    game.save();
                }
            }
            drain(&mut game);
            assert_eq!(game.world.homes().outstanding()[2], 1);
            if vary(0) {
                game.world.homes().fail(WRITES);
                drain(&mut game);
                assert_eq!(game.world.homes().outstanding()[2], 1);
            }
            game.world.homes().fail(Failures::default());
            drain(&mut game);
            assert_eq!(stored(&dir, FAR), [1, 2, 3]);
        }
    }
    drain(&mut game);
    let mut rejoin = order;
    if vary(4) {
        rejoin.reverse();
    }
    for i in rejoin {
        if vary(5 + i as u32) {
            game.save();
        }
        game.world.load_player(conn(i), owners[i].as_u128());
        game.world.flush_save().recv().unwrap();
        game.world.tick();
        let file = game.world.players_read().pop().unwrap();
        let (out, rx) = crate::net::play_channel();
        readers[i] = rx;
        game.join(
            crate::game::Joining {
                conn: conn(i),
                ip: std::net::Ipv4Addr::LOCALHOST.into(),
                uuid: owners[i],
                name: format!("Rider{i}"),
                properties: Vec::new(),
                client: Default::default(),
                out,
            },
            file.data,
        );
        let index = game.locate(conn(i)).unwrap();
        let seat = game.players[index].controls.vehicle;
        assert_eq!(
            game.entities
                .by_id(seat)
                .map(|s| game.entities.identity(s).1 as u32),
            expected[i]
        );
    }
    for p in &mut game.players {
        p.view.center = ORIGIN;
    }
    game.unload_chunks();
    drain(&mut game);
    load(&mut game, FAR);
    if vary(8) {
        game.unload_chunks();
        drain(&mut game);
        load(&mut game, FAR);
    }
    if !shutdown {
        game.save_and_flush();
    }
    game.shutdown();
    let mut disk: Vec<_> = on_disk(&dir).into_iter().map(|(_, _, id)| id).collect();
    for (i, uuid) in owners.into_iter().enumerate() {
        assert_eq!(mount_on_disk(&dir, uuid), expected[i]);
        disk.extend(expected[i]);
    }
    disk.sort_unstable();
    assert_eq!(disk, [1, 2, 3]);
}

#[test]
fn mount_crash_parked_nether_swap() {
    transfer_case(Transfer::Parked, [0, 1, 2], true, 0);
}
#[test]
fn mount_crash_carried_copy_is_not_a_handover() {
    transfer_case(Transfer::Carried, [0, 1, 2], false, 0);
}
#[test]
fn mount_crash_an_unreadable_chunk_keeps_each_spare() {
    transfer_case(Transfer::Unreadable, [0, 1, 2], false, 0);
}

#[test]
fn mount_crash_random_transfers() {
    crate::checks::compare(
        77..79,
        |rng| {
            [Transfer::Parked, Transfer::Carried, Transfer::Unreadable]
                .into_iter()
                .map(|case| {
                    let mut order = [0, 1, 2];
                    order.swap(2, rng.below(3) as usize);
                    order.swap(1, rng.below(2) as usize);
                    (case, order, rng.below(2) == 0, rng.below(512))
                })
                .collect()
        },
        |_| vec![],
        |steps| {
            for &(case, order, shutdown, changes) in steps {
                transfer_case(case, order, shutdown, changes);
            }
            Ok(())
        },
    );
}

#[test]
fn a_projectile_waits_at_the_edge_and_resumes_once_after_a_restart() {
    for kind in ["arrow", "snowball", "fireball", "firework_rocket"] {
        let dir = world("shot-edge");
        let mut game = open_game(&dir.0);
        let start = ChunkPos { x: 2, z: 0 };
        let edge = ChunkPos { x: 3, z: 0 };
        load(&mut game, start);
        let _packets = join_probe(&mut game, [8.5, -60., 8.5]);
        game.shared.config.simulation_distance.set(2);
        let tag = Compound::new()
            .with(
                "Motion",
                vec![Tag::Double(3.), Tag::Double(0.), Tag::Double(0.)],
            )
            .with("LifeTime", 200);
        let slot = game
            .summon_command(&format!("minecraft:{kind}"), [47., 100., 8.5], Some(tag))
            .unwrap();
        game.tick_entities();
        let (_, uuid, pos) = game.entities.identity(slot);
        assert!(pos[0] >= 48., "{kind}: {pos:?}");
        let speed = game.entities.velocity(slot);
        for _ in 0..3 {
            game.tick_entities();
            assert_eq!(game.entities.identity(slot).2, pos, "{kind}");
            assert!(!game.entities.removed(slot), "{kind}");
        }
        // The shot is outside entity simulation but inside the server's
        // terrain ticket. Move the viewer away to exercise the disk handover.
        game.unload_chunks();
        assert_eq!(game.entities.len(), 1);
        game.players[0].position[0] = -320.;
        game.update_view_centre(0);
        game.unload_chunks();
        assert_eq!(game.entities.len(), 0);
        game.players[0].position[0] = 8.5;
        game.update_view_centre(0);
        load(&mut game, edge);
        game.players[0].view.radius = 6;
        game.tick_entities();
        assert_eq!(game.entities.len(), 1, "{kind}");
        let restored = game.entities.at(0);
        assert_eq!(game.entities.identity(restored).1, uuid);
        assert_eq!(game.entities.identity(restored).2, pos, "{kind}");
        assert_eq!(game.entities.velocity(restored), speed, "{kind}");
        game.shared.config.simulation_distance.set(3);
        game.tick_entities();
        let resumed = game.entities.identity(restored).2;
        assert!(resumed[0] > pos[0], "{kind}");
        let speed = game.entities.velocity(restored);
        game.shutdown_entities();
        game.world.shutdown();

        let mut game = open_game(&dir.0);
        load(&mut game, start);
        load(&mut game, edge);
        assert_eq!(game.entities.len(), 1, "{kind}");
        let restored = game.entities.at(0);
        assert_eq!(game.entities.identity(restored).1, uuid);
        assert_eq!(game.entities.identity(restored).2, resumed, "{kind}");
        assert_eq!(game.entities.velocity(restored), speed, "{kind}");
        let _viewer = join_probe(&mut game, [49., -60., 8.5]);
        game.tick_entities();
        assert!(game.entities.identity(restored).2[0] > resumed[0], "{kind}");
        game.world.shutdown();
    }
}

#[test]
fn a_fast_fireball_saved_beyond_loaded_terrain_returns_once_at_rest() {
    let dir = world("fast-fireball");
    let mut game = open_game(&dir.0);
    let start = ChunkPos { x: 0, z: 0 };
    let destination = ChunkPos { x: 4, z: 0 };
    load(&mut game, start);
    game.world.forced.set(start, true);
    let slot = game
        .summon_command("minecraft:fireball", [15.5, 120., 14.5], None)
        .unwrap();
    game.entities.set_velocity(slot, 0, 54.);
    game.tick_entities();
    let (_, uuid, pos) = game.entities.identity(slot);
    assert!((pos[0] - 66.895).abs() < 1e-6);
    assert!(!game.world.has_entity_chunk(destination));
    game.tick_entities();
    game.shutdown_entities();
    game.world.shutdown();

    let mut game = open_game(&dir.0);
    load(&mut game, start);
    load(&mut game, destination);
    assert_eq!(game.entities.len(), 1);
    let restored = game.entities.at(0);
    assert_eq!(game.entities.identity(restored).1, uuid);
    assert_eq!(game.entities.identity(restored).2, pos);
    // The disk reader clears motion components above ten blocks per tick.
    assert_eq!(game.entities.velocity(restored), [0.; 3]);
    game.world.shutdown();
}

#[test]
fn client_chunk_ring_keeps_terrain_and_entities_until_the_last_view_leaves() {
    use crate::game::tests::join_reader;
    use glowberry_protocol::packets::play::Serverbound;
    let dir = world("client-ring");
    let mut game = open_game(&dir.0);
    game.shared.config.view_distance.set(10);
    game.shared.config.simulation_distance.set(10);
    let mut alice = join_probe(&mut game, [8., -60., 8.]);
    game.acknowledge_spawn(0);
    game.set_view(
        0,
        View {
            center: ORIGIN,
            radius: 10,
        },
    );
    let mut wait = Wait::new("the outer ring");
    while !game.players[0].chunks.pending.is_empty() {
        wait.on_world(&game.world);
        game.tick();
        while alice.try_recv().is_ok() {}
        game.handle_packet(
            0,
            Serverbound::ChunkBatchReceived {
                chunks_per_tick: 64.,
            },
        );
    }
    let edge = ChunkPos { x: 11, z: 0 };
    let corner = ChunkPos { x: 10, z: 7 };
    assert_eq!(game.players[0].chunks.sent.len(), 473);
    assert!(game.players[0].chunks.on_border(edge));
    assert!(!game.players[0].chunks.on_border(ChunkPos { x: 10, z: 0 }));
    game.unload_chunks();
    assert_eq!(game.world.loaded_chunks(), 473);
    assert!(game.world.ticking_chunk(corner).is_some());
    assert!(!game.world.forced.entities_wait(corner));
    assert!(game.world.ticking_chunk(edge).is_none());
    assert!(game.world.forced.entities_wait(edge));
    assert!(!game.world.forced.still(edge));

    let at = BlockPos::new(177, 100, 8);
    game.world.set_block(at, block::GLOWSTONE);
    pig(&mut game, 27, [178.5, 100., 8.5]);
    console(&mut game, "setblock 176 100 12 water");
    let below = BlockPos::new(176, 99, 12);
    while game.world.block(below) == block::AIR {
        wait.on_world(&game.world);
        game.tick();
    }
    assert_eq!(game.world.block(below).block(), block::WATER.block());
    let support = ChunkPos { x: 12, z: 0 };
    assert!(game.world.loaded(support).is_some());
    assert!(game.world.forced.still(support));
    assert!(!game.players[0].chunks.sent.contains(&support));

    // Stop the flow and let the next unload retire its neighbours
    // while Alice still has the entire sent area.
    console(&mut game, "setblock 176 100 12 stone");
    console(&mut game, "setblock 176 99 12 stone");
    while game.world.loaded(support).is_some() {
        wait.on_world(&game.world);
        game.tick();
    }
    assert_eq!(game.world.loaded_chunks(), 473);

    let _bob = join_reader(&mut game, 2, "Bob");
    game.teleport_player(1, [24., -60., 8.], [0.; 2], [false; 5]);
    game.set_view(
        1,
        View {
            center: EAST,
            radius: 10,
        },
    );
    game.finish_dimension_tick();
    assert!(!game.world.forced.entities_wait(edge));
    game.leave(2, None);
    game.finish_dimension_tick();
    assert!(game.world.forced.entities_wait(edge));
    game.unload_chunks();
    assert!(game.entities.find_mob_by_uuid(27).is_some());
    game.leave(1, None);
    game.finish_dimension_tick();
    game.unload_chunks();
    assert!(game.world.loaded(edge).is_none());
    assert!(game.entities.find_mob_by_uuid(27).is_none());
    game.shutdown();

    let mut game = open_game(&dir.0);
    load(&mut game, edge);
    assert_eq!(game.world.block(at), block::GLOWSTONE);
    assert!(game.entities.find_mob_by_uuid(27).is_some());
    game.shutdown();
}

#[test]
fn departing_chunks_wait_until_unload_or_a_new_ticket() {
    use crate::game::ClientInformation;
    use glowberry_protocol::packets::play::Serverbound;
    for case in [
        "step",
        "old edge",
        "leave",
        "logout",
        "dimension",
        "client",
        "server",
        "teleport",
    ] {
        let dir = world("departing");
        let mut game = open_game(&dir.0);
        game.ticks = 1;
        game.shared.config.view_distance.set(10);
        game.shared.config.simulation_distance.set(10);
        let _alice = join_probe(&mut game, [8., -60., 8.]);
        let view = View {
            center: ORIGIN,
            radius: 10,
        };
        game.set_view(0, view);
        let _bob = (case == "leave").then(|| {
            let bob = crate::game::tests::join_reader(&mut game, 2, "Bob");
            game.set_view(
                1,
                View {
                    center: FAR,
                    radius: 10,
                },
            );
            bob
        });
        let x = match case {
            "old edge" => 10,
            "teleport" => 12,
            _ => 11,
        };
        let pos = ChunkPos { x, z: 0 };
        load(&mut game, pos);
        if matches!(case, "leave" | "logout") {
            load(&mut game, ChunkPos { x: 10, z: 0 });
        }
        if case == "teleport" {
            load(&mut game, ChunkPos { x: 11, z: 0 });
            console(&mut game, "setblock 176 100 12 water");
        }
        game.finish_dimension_tick();
        if case == "teleport" {
            assert!(game.world.forced.holds(pos));
        }
        match case {
            "leave" | "logout" => game.leave(1, None),
            "dimension" => {
                game.change_dimension(0, Dimension::Nether, [8., 80., 8.], None, false);
                game.enter(Dimension::Overworld);
            }
            "client" => game.handle_packet(
                0,
                Serverbound::ClientInformation(ClientInformation {
                    view_distance: 2,
                    ..Default::default()
                }),
            ),
            "server" => {
                game.shared.config.view_distance.set(2);
                game.view_distance_changed();
            }
            "teleport" => {
                game.teleport_player(0, [1608., 80., 8.], [0.; 2], [false; 5]);
                game.retire_old_view();
            }
            _ => {
                game.players[0].position[0] = if case == "step" { -8. } else { -24. };
                game.update_view_centre(0);
            }
        }
        game.finish_dimension_tick();
        if matches!(case, "leave" | "logout") {
            assert!(game.world.ticking_chunk(ChunkPos { x: 10, z: 0 }).is_none());
        }
        game.world.forced.advance_loaded_condition();
        assert!(game.world.loaded(pos).is_some(), "{case}");
        assert!(!game.world.forced.holds(pos), "{case}");
        assert!(game.world.forced.entities_wait(pos), "{case}");
        assert!(game.world.forced.still(pos), "{case}");
        assert!(game.world.ticking_chunk(pos).is_none(), "{case}");
        if case == "step" {
            game.set_view(
                0,
                View {
                    center: EAST,
                    ..view
                },
            );
            game.finish_dimension_tick();
            game.world.forced.advance_loaded_condition();
            assert!(!game.world.forced.entities_wait(pos));
            assert!(game.world.ticking_chunk(pos).is_some());
        }
        game.shutdown();
    }
}

#[test]
fn late_cancellation_after_return_retries_the_unseen_ring() {
    let dir = world("cancelled");
    let mut game = open_game(&dir.0);
    game.shared.config.view_distance.set(3);
    let _packets = join_probe(&mut game, [8., -60., 8.]);
    let extra = ChunkPos { x: 4, z: 0 };
    for center in [ORIGIN, FAR, ORIGIN] {
        game.set_view(0, crate::world::View { center, radius: 2 });
        game.finish_dimension_tick();
        assert!(game.world.is_loading(extra));
    }
    game.world.deliver_cancellation(extra);
    assert!(!game.world.is_loading(extra));
    game.finish_dimension_tick();
    assert!(game.world.is_loading(extra));
    game.shutdown();
}

#[test]
fn hardcore_respawn_preserves_spectator_tickets() {
    let dir = world("hardcore");
    let mut config = flat(&dir.0, false);
    config.hardcore = true;
    let mut game = open_config(config, MobRegistry::vanilla());
    game.enter(Dimension::Nether);
    game.enter(Dimension::Overworld);
    let _packets = join_probe(&mut game, [8., -60., 8.]);
    game.acknowledge_spawn(0);
    game.kill(0);
    for parked in &mut game.parked {
        parked.views_changed = false;
    }
    game.finish_respawn(0, Dimension::Overworld, [8., -60., 8.], [0.; 2]);
    assert!(game.spectators_generate_chunks());
    assert_eq!(game.players[0].game_mode, crate::game::GameMode::Spectator);
    assert!(!game.parked.is_empty() && game.parked.iter().all(|d| !d.views_changed));
    game.shutdown();
}

#[test]
fn teleport_keeps_the_old_loaded_condition_for_the_next_function() {
    let dir = world("move");
    let mut game = open_game(&dir.0);
    game.shared.config.view_distance.set(3);
    game.shared.config.simulation_distance.set(2);
    let _packets = join_probe(&mut game, [8., -60., 8.]);
    let old = ChunkPos { x: -1, z: 0 };
    let new = ChunkPos { x: 4, z: 0 };
    for pos in [old, new] {
        load(&mut game, pos);
    }
    game.set_view(
        0,
        crate::world::View {
            center: ORIGIN,
            radius: 2,
        },
    );
    game.finish_dimension_tick();
    let loaded = |g: &Game| [old, new].map(|p| g.world.ticking_chunk(p).is_some());
    game.teleport_player(0, [56., -60., 8.], [0.; 2], [false; 5]);
    assert_eq!(loaded(&game), [true, false]);
    game.tick();
    assert_eq!(loaded(&game), [true, false]);
    game.tick();
    assert_eq!(loaded(&game), [false, true]);
    game.shutdown();
}

#[test]
fn changing_players_preserves_only_the_movers_previous_ticket() {
    use crate::game::tests::join_reader;
    let mut observed = Vec::new();
    for case in ["leave", "dimension", "replace"] {
        let dir = world("mixed-moves");
        let mut game = open_game(&dir.0);
        game.ticks = 1;
        game.shared.config.view_distance.set(3);
        game.shared.config.simulation_distance.set(2);
        let view = |x| View {
            center: ChunkPos { x, z: 20 },
            radius: 3,
        };
        let _alice = join_reader(&mut game, 1, "Alice");
        game.set_view(0, view(20));
        let _bob = join_reader(&mut game, 2, "Bob");
        game.set_view(1, view(50));
        let edges = [17, 47, 57].map(|x| view(x).center);
        for pos in edges {
            load(&mut game, pos);
        }
        game.finish_dimension_tick();
        game.world.forced.advance_loaded_condition();
        if case == "dimension" {
            game.change_dimension(0, Dimension::Nether, [8., 80., 8.], None, false);
            game.enter(Dimension::Overworld);
        } else {
            game.leave(1, None);
        }
        game.set_view(0, view(54));
        let _carol = (case == "replace").then(|| {
            let packets = join_reader(&mut game, 3, "Carol");
            game.set_view(1, view(80));
            packets
        });
        game.finish_dimension_tick();
        let loaded = |game: &Game| edges.map(|pos| game.world.ticking_chunk(pos).is_some());
        observed.push(loaded(&game));
        game.world.forced.advance_loaded_condition();
        assert_eq!(loaded(&game), [false, false, true]);
        game.shutdown();
    }
    assert_eq!(observed, [[false, true, false]; 3]);
}

#[test]
fn death_keeps_the_ticket_until_the_body_disappears() {
    let dir = world("death-ticket");
    let mut game = open_game(&dir.0);
    game.ticks = 1;
    let _packets = join_probe(&mut game, [8., -60., 8.]);
    game.acknowledge_spawn(0);
    game.set_view(
        0,
        View {
            center: ORIGIN,
            radius: 3,
        },
    );
    load(&mut game, ORIGIN);
    game.finish_dimension_tick();
    game.kill(0);
    for _ in 0..19 {
        game.tick_player_effects(0);
    }
    game.finish_dimension_tick();
    assert!(game.world.ticking_chunk(ORIGIN).is_some());
    game.tick_player_effects(0);
    game.finish_dimension_tick();
    assert!(game.players[0].body_gone());
    assert!(game.world.ticking_chunk(ORIGIN).is_none());
    game.finish_respawn(0, Dimension::Overworld, [8., -60., 8.], [0.; 2]);
    game.finish_dimension_tick();
    assert!(game.world.ticking_chunk(ORIGIN).is_some());
    game.shutdown();
}
