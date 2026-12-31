//! A save shows one tick of the world, never writes over a chunk that
//! failed to load, never holds the game thread up for the disk unless it
//! is a flush, copies a chunk early only when it changes, and can't undo a
//! later write of the level's files.

use glowberry_block_updates::scheduled::TickStorage;
use std::{
    fs,
    os::unix::fs::FileExt,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use glowberry_anvil::{
    ChunkData, Compression, GameRules, RegionStorage, RuleValue, WeatherData, WorldClocks,
    gamerules::find_rule,
};
use glowberry_data::{ItemId, block, property::SulfurVentPhase};
use glowberry_protocol::{item::ItemStack, packets::block::BlockPos};

use super::{
    Dimension, InventoryTick, World,
    chunk::ChunkPos,
    chunks::SAVE_BACKLOG,
    io::COPY_BYTES,
    portals::Portals,
    scheduled::Kind,
    tests::{load_all, temp_world},
    wait::Wait,
};
use crate::{
    block_entity::{
        BlockEntityData, StorageBlockEntity, StorageKind, TickerKind,
        furnace::{Furnace, FurnaceKind},
    },
    config::{Config, LevelType},
};

const ORIGIN: ChunkPos = ChunkPos { x: 0, z: 0 };

fn flat(dir: &Path) -> Config {
    Config {
        world: dir.to_owned(),
        level_type: LevelType::Flat,
        generate_structures: false,
        ..Config::default()
    }
}

/// A row of chunks, each a save's worth of changes once it has generated.
fn row(count: usize) -> Vec<ChunkPos> {
    (0..count as i32).map(|x| ChunkPos { x, z: 0 }).collect()
}

/// Two spots in the air above a flat chunk.
fn here(pos: ChunkPos) -> BlockPos {
    BlockPos::new(pos.x * 16 + 3, -50, 3)
}

fn there(pos: ChunkPos) -> BlockPos {
    BlockPos::new(pos.x * 16 + 9, -50, 9)
}

#[track_caller]
fn wait_for(what: &str, mut done: impl FnMut() -> bool) {
    let wait = Wait::new(what);
    while !done() {
        wait.on_thread();
    }
}

/// Runs the save under way to its end and waits for its copies to be written.
fn finish_save(world: &mut World) {
    wait_for("the save never finished", || {
        world.continue_save();
        !world.chunks.is_saving() && world.io.copies() == 0
    });
}

/// Stops the world as a crash would, except that the IO thread finishes
/// what it was given: the loaded chunks are thrown away unsaved.
fn crash(world: World) {
    let World { io, time, .. } = world;
    io.finish(time);
}

/// Begins a save with the IO thread held up, hands over the first tick's
/// copies, then moves a diamond block from every chunk to the next.
/// Returns what lets the IO thread go.
fn save_then_move_blocks(world: &mut World, positions: &[ChunkPos]) -> std::sync::mpsc::Sender<()> {
    for &pos in positions {
        world.set_block(here(pos), block::DIAMOND_BLOCK);
    }
    let resume = world.io.pause();
    world.begin_save();
    world.save_level_files();
    world.continue_save();
    assert!(world.chunks.is_saving(), "a chunk is still to be copied");
    for (index, &pos) in positions.iter().enumerate() {
        world.set_block(here(pos), block::AIR);
        let next = positions[(index + 1) % positions.len()];
        world.set_block(there(next), block::DIAMOND_BLOCK);
    }
    resume
}

/// Every block is where it was when the save began, whichever chunks had
/// been copied by the time it moved.
fn assert_blocks_never_moved(world: &World, positions: &[ChunkPos]) {
    for &pos in positions {
        assert_eq!(world.block(here(pos)), block::DIAMOND_BLOCK, "{pos:?}");
        assert_eq!(world.block(there(pos)), block::AIR, "{pos:?}");
    }
}

#[test]
fn a_save_shows_one_tick_though_blocks_move_between_chunks_during_it() {
    let dir = temp_world("save-one-tick");
    let config = flat(&dir);
    let mut world = World::open(&config).unwrap();
    let positions = row(SAVE_BACKLOG + 1);
    load_all(&mut world, &positions);

    let resume = save_then_move_blocks(&mut world, &positions);
    drop(resume);
    finish_save(&mut world);
    crash(world);

    let mut world = World::open(&config).unwrap();
    load_all(&mut world, &positions);
    assert_blocks_never_moved(&world, &positions);
    world.shutdown();
    let _ = fs::remove_dir_all(&dir);
}

/// Where a region file keeps its first chunk, once it has one.
fn stored_origin(region: &Path) -> Option<u32> {
    let mut location = [0; 4];
    fs::File::open(region)
        .ok()?
        .read_exact_at(&mut location, 0)
        .ok()?;
    Some(u32::from_be_bytes(location)).filter(|&location| location != 0)
}

/// The byte naming the compression of a region file's stored chunk.
fn compression_byte(location: u32) -> u64 {
    u64::from(location >> 8) * 4096 + 4
}

#[test]
fn a_save_under_way_never_writes_over_a_chunk_that_then_fails_to_load() {
    const UNKNOWN_COMPRESSION: u8 = 0x7f;
    let dir = temp_world("save-failed-load");
    let mut world = World::open(&flat(&dir)).unwrap();
    load_all(&mut world, &[ORIGIN]);
    world.set_block(here(ORIGIN), block::GLASS);
    world.begin_save();

    // The chunk leaves before its turn in the save, which saves it, and
    // its stored copy is then damaged.
    world.unload_unless(|_| false);
    let region = Dimension::Overworld.folder(&dir).join("region/r.0.0.mca");
    wait_for("the chunk was never written", || {
        stored_origin(&region).is_some()
    });
    let location = stored_origin(&region).unwrap();
    let file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(&region)
        .unwrap();
    file.write_all_at(&[UNKNOWN_COMPRESSION], compression_byte(location))
        .unwrap();

    // It comes back as an empty stand-in, which a player then builds on.
    load_all(&mut world, &[ORIGIN]);
    assert!(world.chunks.is_failed(&ORIGIN));
    world.set_block(there(ORIGIN), block::DIAMOND_BLOCK);
    finish_save(&mut world);
    world.shutdown();

    assert_eq!(stored_origin(&region), Some(location));
    let mut stored = [0];
    file.read_exact_at(&mut stored, compression_byte(location))
        .unwrap();
    assert_eq!(
        stored,
        [UNKNOWN_COMPRESSION],
        "the stored chunk was replaced"
    );
    let _ = fs::remove_dir_all(&dir);
}

/// The pace leaves a stalled IO thread a few copies and no more. A chunk
/// that changes before its turn is copied all the same, past the limit too:
/// the game thread never waits for the disk.
#[test]
fn a_stalled_io_thread_never_holds_the_game_up() {
    let dir = temp_world("save-stalled");
    let config = flat(&dir);
    let mut world = World::open(&config).unwrap();
    let positions = row(96);
    load_all(&mut world, &positions);

    let resume = world.io.pause();
    world.begin_save();
    for _ in 0..3 {
        world.continue_save();
    }
    // The copies in the request channel count, not only those in its queue.
    assert_eq!(world.io.copies(), SAVE_BACKLOG);

    for &pos in &positions {
        world.set_block(here(pos), block::GLASS);
    }
    assert_eq!(world.io.copies(), positions.len());
    assert!(world.io.copy_bytes() > COPY_BYTES);
    assert_eq!(world.chunks.early_copies(), positions.len() - SAVE_BACKLOG);
    drop(resume);
    world.shutdown();

    let mut world = World::open(&config).unwrap();
    load_all(&mut world, &positions);
    for &pos in &positions {
        assert_eq!(world.block(here(pos)), block::GLASS, "{pos:?}");
    }
    world.shutdown();
    let _ = fs::remove_dir_all(&dir);
}

#[cfg(any(test, feature = "embedded"))]
#[test]
fn embedded_flush_pumps_copies_past_the_byte_limit() {
    use super::embedded::Files;
    let mut world = World::embedded(
        &Config {
            seed: Some(42),
            level_type: LevelType::Flat,
            ..Config::local_defaults()
        },
        Files::default(),
        GameRules::new(glowberry_data::WORLD_VERSION),
    )
    .unwrap();
    let positions = row(96);
    for &pos in &positions {
        world.chunk(pos);
    }
    load_all(&mut world, &positions);
    world.begin_save();
    // Force an early copy for most chunks, leaving some marked. A flush
    // that waits for another thread to free room here would never return.
    for &pos in &positions[..80] {
        world.set_block(here(pos), block::GLASS);
    }
    assert!(world.io.copy_bytes() > COPY_BYTES);
    world.flush_save().try_recv().unwrap();
    assert_eq!(world.io.copies(), 0);
    assert!(!world.chunks.is_saving());
    world.shutdown();
}

/// A flush stands still until the save is on disk, so it can wait for the
/// IO thread, and copies the world a limit's worth at a time.
#[test]
fn a_flush_never_holds_much_more_than_the_limit_in_copies() {
    let dir = temp_world("save-flush-bound");
    let mut world = World::open(&flat(&dir)).unwrap();
    let positions = row(96);
    load_all(&mut world, &positions);
    let chunk = world.chunks[&ORIGIN].heap_bytes();
    assert!(chunk * positions.len() > 2 * COPY_BYTES);

    world.begin_save();
    let progress = world.chunks.finish_save().expect("the save has chunks");
    assert_eq!(progress.copied, positions.len());
    // The copy that passes the limit is made, and the next one waits.
    assert!(
        progress.most_waiting < COPY_BYTES + 2 * chunk,
        "{} bytes of copies were waiting",
        progress.most_waiting
    );
    world.io.flush().recv().unwrap();
    assert_eq!(world.io.copies(), 0);
    world.shutdown();
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_queued_save_cannot_undo_a_later_command() {
    let dir = temp_world("save-then-command");
    let mut world = World::open(&flat(&dir)).unwrap();
    let rule = find_rule("random_tick_speed").unwrap();

    let resume = world.io.pause();
    world.begin_save();
    world.save_level_files();
    assert!(world.set_game_rule(rule, RuleValue::Int(17)));
    world.set_weather(0, 6000, true, false);
    drop(resume);
    // Held up again once it has written everything queued above.
    drop(world.io.pause());

    let rules = GameRules::read(&dir).unwrap().unwrap();
    assert_eq!(rules.get(rule), RuleValue::Int(17));
    assert!(WeatherData::read(&dir).unwrap().unwrap().raining);
    world.shutdown();
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_queued_save_cannot_undo_the_shutdown_save() {
    let dir = temp_world("save-then-shutdown");
    let mut world = World::open(&flat(&dir)).unwrap();

    let resume = world.io.pause();
    world.set_day_time(1234);
    world.begin_save();
    world.save_level_files();
    world.set_day_time(5678);
    let stopping = std::thread::spawn(move || world.shutdown());
    // Long enough for a shutdown that wrote the files itself to have done so.
    std::thread::sleep(Duration::from_millis(200));
    drop(resume);
    stopping.join().unwrap();

    let clocks = WorldClocks::read(&dir).unwrap().unwrap();
    assert_eq!(clocks.overworld_ticks(), 5678);
    let _ = fs::remove_dir_all(&dir);
}

/// Writing the list of portal blocks waits for the disk, so a save hands it
/// to the IO thread and goes on. The list the shutdown sends after it is the
/// one that stays.
#[test]
fn a_save_leaves_the_portal_list_to_the_io_thread() {
    let dir = temp_world("save-portals");
    let mut world = World::open(&flat(&dir)).unwrap();
    load_all(&mut world, &[ORIGIN]);
    let file = Dimension::Overworld
        .folder(&dir)
        .join("data/glowberry/portals.dat");

    let resume = world.io.pause();
    world.set_block(here(ORIGIN), block::NETHER_PORTAL);
    world.begin_save();
    assert!(!file.exists(), "the game thread wrote the list itself");
    world.set_block(there(ORIGIN), block::NETHER_PORTAL);
    let stopping = std::thread::spawn(move || world.shutdown());
    // Long enough for a shutdown that wrote the list itself to have done so.
    std::thread::sleep(Duration::from_millis(200));
    drop(resume);
    stopping.join().unwrap();

    let portals = Portals::read(&dir, Dimension::Overworld, |_| {});
    for pos in [here(ORIGIN), there(ORIGIN)] {
        assert_eq!(portals.nearest(pos, 0), Some(pos));
    }
    let _ = fs::remove_dir_all(&dir);
}

/// A server killed part-way through a save has whole files: the level's
/// files and the chunks already written are new, the rest are as they were.
/// Killed after the save, it has the one tick the save began at, though
/// blocks moved between chunks while it ran.
#[test]
fn a_killed_save_leaves_whole_files_and_a_finished_one_shows_one_tick() {
    const DIR: &str = "GLOWBERRY_SAVE_KILL_DIR";
    const FINISH: &str = "GLOWBERRY_SAVE_KILL_FINISH";
    let positions = row(SAVE_BACKLOG + 1);

    if let Some(dir) = std::env::var_os(DIR).map(PathBuf::from) {
        // The server to be killed.
        let mut world = World::open(&flat(&dir)).unwrap();
        load_all(&mut world, &positions);
        world.set_day_time(9999);
        if std::env::var_os(FINISH).is_some() {
            let resume = save_then_move_blocks(&mut world, &positions);
            drop(resume);
            finish_save(&mut world);
        } else {
            for &pos in &positions {
                world.set_block(here(pos), block::DIAMOND_BLOCK);
            }
            let resume = world.io.pause();
            world.begin_save();
            world.save_level_files();
            world.continue_save();
            assert!(world.chunks.is_saving());
            drop(resume);
            wait_for("the first copies were never written", || {
                world.io.copies() == 0
            });
        }
        fs::write(dir.join("ready"), "").unwrap();
        // The world stays open, as a running server's would.
        loop {
            std::thread::park();
        }
    }

    for finish in [false, true] {
        let dir = temp_world(if finish {
            "save-killed-after"
        } else {
            "save-killed"
        });
        let config = flat(&dir);
        let mut world = World::open(&config).unwrap();
        world.set_day_time(1000);
        world.shutdown();

        let mut server = std::process::Command::new(std::env::current_exe().unwrap());
        server
            .args(["--exact", "--nocapture"])
            .arg("world::save_test::a_killed_save_leaves_whole_files_and_a_finished_one_shows_one_tick")
            .env(DIR, &dir);
        if finish {
            server.env(FINISH, "1");
        }
        let mut server = server.spawn().unwrap();
        wait_for("the server never got as far as its save", || {
            assert!(server.try_wait().unwrap().is_none(), "the server stopped");
            dir.join("ready").exists()
        });
        server.kill().unwrap();
        server.wait().unwrap();

        let mut world = World::open(&config).unwrap();
        load_all(&mut world, &positions);
        assert_eq!(world.chunks.failed(), 0);
        assert_eq!(world.day_time(), 9999);
        if finish {
            assert_blocks_never_moved(&world, &positions);
        } else {
            let saved = positions
                .iter()
                .filter(|&&pos| world.block(here(pos)) == block::DIAMOND_BLOCK)
                .count();
            assert_eq!(saved, SAVE_BACKLOG);
            let unsaved = positions
                .iter()
                .filter(|&&pos| world.block(here(pos)) == block::AIR)
                .count();
            assert_eq!(unsaved, 1);
        }
        world.shutdown();
        let _ = fs::remove_dir_all(&dir);
    }
}

/// A chunk as the overworld's region files hold it.
fn stored_chunk(dir: &Path, pos: ChunkPos) -> ChunkData {
    let mut regions = RegionStorage::new(
        Dimension::Overworld.folder(dir).join("region"),
        Compression::default(),
        1,
    );
    ChunkData::from_bytes(&regions.read(pos.x, pos.z).unwrap().unwrap()).unwrap()
}

/// A chunk that leaves before the save reaches it is still the save's
/// chunk. Its pending ticks are saved as delays from the save's time, the
/// one the level's files hold: counted from the time it left, they would
/// come due that much too early in a world reopened after a crash.
#[test]
fn a_chunk_that_leaves_before_its_turn_is_saved_on_the_saves_clock() {
    let dir = temp_world("save-unload-clock");
    let mut world = World::open(&flat(&dir)).unwrap();
    load_all(&mut world, &[ORIGIN]);
    world.schedule_tick(Kind::Block, here(ORIGIN), block::STONE.block().0, 100, 0);
    let save_time = world.game_time();
    world.begin_save();
    world.save_level_files();

    world.tick_at(save_time + 40);
    world.unload_unless(|_| false);
    finish_save(&mut world);
    crash(world);

    let chunk = stored_chunk(&dir, ORIGIN);
    let delay = chunk.extra.list("block_ticks").unwrap()[0]
        .as_compound()
        .unwrap()
        .int("t")
        .unwrap();
    assert_eq!((chunk.last_update, delay), (save_time, 100));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn only_a_campfire_with_changing_progress_copies_its_chunk() {
    use glowberry_data::{
        property::LIT,
        recipes::{CookingKind, find_cooking_recipe},
    };
    let dir = temp_world("save-campfires");
    let mut world = World::open(&flat(&dir)).unwrap();
    let positions = row(3);
    load_all(&mut world, &positions);
    let beef = ItemId::from_name("beef").unwrap();
    let recipe = find_cooking_recipe(CookingKind::Campfire, beef).unwrap();
    for (index, at) in positions.into_iter().enumerate() {
        let pos = here(at);
        let mut fire = crate::block_entity::campfire::Campfire::default();
        if index != 0 {
            fire.insert(0, &ItemStack::new(beef, 1, None), recipe);
        }
        world.set_block(pos, block::CAMPFIRE.with(LIT, index != 1).unwrap());
        world.set_block_entity(pos, BlockEntityData::Campfire(Box::new(fire)));
    }
    world.begin_save();
    assert_eq!(world.begin_inventory_ticks(), 3);
    for index in 0..3 {
        let pos = world.inventory_ticker(index);
        let tick = world
            .tick_inventory(pos, &mut crate::rng::Rng::seeded(1))
            .unwrap();
        assert_eq!(matches!(tick, InventoryTick::Campfire(_)), index == 2);
    }
    world.finish_inventory_ticks();
    assert_eq!(world.chunks.early_copies(), 1);
    world.shutdown();
    let _ = fs::remove_dir_all(&dir);
}

fn place_furnace(world: &mut World, pos: BlockPos) {
    world.set_block(pos, block::FURNACE);
    world.set_block_entity(
        pos,
        BlockEntityData::Furnace(Box::new(Furnace::new(FurnaceKind::Furnace))),
    );
}

/// Ticks every furnace via the world's inventory ticker pass and returns how
/// many furnaces changed state.
fn tick_furnaces(world: &mut World) -> usize {
    let mut changed = 0;
    for index in 0..world.begin_inventory_ticks() {
        let pos = world.inventory_ticker(index);
        if let Some(InventoryTick::Furnace(effect)) =
            world.tick_inventory(pos, &mut crate::rng::Rng::seeded(1))
            && effect.changed
        {
            changed += 1;
        }
    }
    world.finish_inventory_ticks();
    changed
}

/// Only the furnace that burns changes its chunk. The others are looked at
/// and left, so the save copies their chunks in its own time.
#[test]
fn a_furnace_at_rest_leaves_its_chunk_for_the_saves_turn() {
    let dir = temp_world("save-furnaces");
    let mut world = World::open(&flat(&dir)).unwrap();
    let positions = row(SAVE_BACKLOG);
    load_all(&mut world, &positions);
    for &pos in &positions {
        place_furnace(&mut world, here(pos));
    }
    let lit = here(positions[0]);
    let furnace = world
        .block_entity_mut(lit)
        .unwrap()
        .as_furnace_mut()
        .unwrap();
    for (slot, name) in [(0, "raw_iron"), (1, "coal")] {
        let item = ItemId::from_name(name).unwrap();
        furnace.set_slot(slot, ItemStack::new(item, 1, None));
    }

    let resume = world.io.pause();
    world.begin_save();
    let mut lit_furnaces = 0;
    for index in 0..world.begin_inventory_ticks() {
        let pos = world.inventory_ticker(index);
        if let Some(InventoryTick::Furnace(effect)) =
            world.tick_inventory(pos, &mut crate::rng::Rng::seeded(1))
            && effect.lit == Some(true)
        {
            lit_furnaces += 1;
        }
    }
    world.finish_inventory_ticks();
    assert_eq!(lit_furnaces, 1, "the fuelled furnace lights");
    assert_eq!(world.chunks.early_copies(), 1);
    assert_eq!(world.io.copies(), 1);
    drop(resume);
    world.shutdown();
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn occupied_hives_and_playing_jukeboxes_keep_the_paced_save_clock() {
    use glowberry_nbt::{Compound, Tag};
    let dir = temp_world("save-hives");
    let mut world = World::open(&flat(&dir)).unwrap();
    let positions = row(SAVE_BACKLOG);
    load_all(&mut world, &positions);
    world.finish_inventory_ticks();
    for &at in &positions {
        let pos = here(at);
        world.set_block(pos, block::BEE_NEST);
        let resident = Compound::new().with("ticks_in_hive", 50);
        let nbt = Compound::new()
            .with("id", "minecraft:beehive")
            .with("x", pos.x)
            .with("y", pos.y)
            .with("z", pos.z)
            .with("bees", vec![Tag::compound(resident)]);
        world.set_block_entity(pos, BlockEntityData::from_nbt(Box::new(nbt)));
        let player = there(at);
        world.set_block(player, block::JUKEBOX);
        let record = Compound::new()
            .with("id", "minecraft:music_disc_cat")
            .with("count", 1);
        let jukebox = Compound::new()
            .with("id", "minecraft:jukebox")
            .with("RecordItem", record)
            .with("ticks_since_song_started", 24i64);
        world.set_block_entity(player, BlockEntityData::from_nbt(Box::new(jukebox)));
    }
    world.tick();
    world.finish_inventory_ticks();
    world.begin_save();
    for _ in 0..8 {
        world.tick();
        let count = world.begin_inventory_ticks();
        assert_eq!(count, 2 * positions.len());
        for i in 0..count {
            let pos = world.inventory_ticker(i);
            assert!(matches!(
                world.tick_inventory(pos, &mut crate::rng::Rng::seeded(1)),
                Some(InventoryTick::Idle)
            ));
        }
        world.finish_inventory_ticks();
    }
    assert_eq!(world.chunks.early_copies(), 0);
    let clocks = || {
        let chunk = stored_chunk(&dir, ORIGIN);
        let entities = chunk.extra.list("block_entities").unwrap();
        let entity = |id| {
            entities
                .iter()
                .filter_map(Tag::as_compound)
                .find(|data| data.str("id") == Some(id))
                .unwrap()
        };
        let bee = entity("minecraft:beehive").list("bees").unwrap()[0]
            .as_compound()
            .unwrap()
            .int("ticks_in_hive")
            .unwrap();
        let song = entity("minecraft:jukebox")
            .long("ticks_since_song_started")
            .unwrap();
        (bee, song)
    };
    finish_save(&mut world);
    assert_eq!(clocks(), (51, 25));
    world.begin_save();
    finish_save(&mut world);
    assert_eq!(clocks(), (59, 33));
    world.shutdown();
    let _ = fs::remove_dir_all(&dir);
}

/// The seconds left go by without touching the chunk, but the next save still
/// has to write them.
#[test]
fn a_springs_clock_is_saved_each_time() {
    for spring in [SulfurVentPhase::Dormant, SulfurVentPhase::Erupting] {
        let dir = temp_world("save-spring");
        let mut world = World::open(&flat(&dir)).unwrap();
        load_all(&mut world, &[ORIGIN]);
        let pos = here(ORIGIN);
        world.set_block(pos, block::POTENT_SULFUR);
        while world.game_time() % 20 != 0 {
            world.tick();
        }
        assert!(!world.count_down(pos, spring, Some(4)));
        let left = |world: &World| {
            let data = &world.block_entity(pos).unwrap().data;
            (data.save_nbt(pos, world.game_time())).int("countdown")
        };
        let start = left(&world).unwrap();
        world.begin_save();
        finish_save(&mut world);
        assert!(!world.chunks[&ORIGIN].is_unsaved(world.game_time()));
        for second in 1..=2 {
            for _ in 0..20 {
                world.tick();
            }
            assert!(!world.count_down(pos, spring, Some(4)));
            assert_eq!(left(&world), Some(start - second));
        }
        world.shutdown();

        let mut world = World::open(&flat(&dir)).unwrap();
        load_all(&mut world, &[ORIGIN]);
        assert_eq!(left(&world), Some(start - 2));
        world.shutdown();
        let _ = fs::remove_dir_all(&dir);
    }
}

/// A waiting cooldown advances with the game clock. A paced save still
/// writes the remaining delay as it was at the start of the save.
#[test]
fn idle_hoppers_leave_their_chunks_for_the_saves_turn() {
    let dir = temp_world("save-hoppers");
    let mut world = World::open(&flat(&dir)).unwrap();
    let positions = row(SAVE_BACKLOG);
    load_all(&mut world, &positions);
    for &at in &positions {
        let pos = here(at);
        world.set_block(pos, block::HOPPER);
        world.set_block_entity(
            pos,
            BlockEntityData::Storage(StorageBlockEntity::new(StorageKind::Hopper)),
        );
    }
    world.tick();
    world.finish_inventory_ticks();
    let save_time = world.game_time();
    world
        .block_entity_mut(here(ORIGIN))
        .unwrap()
        .as_storage_mut()
        .unwrap()
        .set_cooldown(save_time, 8);
    world.begin_save();

    for elapsed in 1..=8 {
        world.tick();
        for index in 0..world.begin_inventory_ticks() {
            let pos = world.inventory_ticker(index);
            let ready = matches!(
                world.tick_inventory(pos, &mut crate::rng::Rng::seeded(1)),
                Some(InventoryTick::Hopper(_))
            );
            assert_eq!(ready, pos != here(ORIGIN) || elapsed == 8);
        }
        world.finish_inventory_ticks();
    }
    assert_eq!(world.chunks.early_copies(), 0);
    assert_eq!(world.io.copies(), 0);
    finish_save(&mut world);
    let cooldown_on_disk = || {
        stored_chunk(&dir, ORIGIN)
            .extra
            .list("block_entities")
            .unwrap()[0]
            .as_compound()
            .unwrap()
            .int("TransferCooldown")
            .unwrap()
    };
    assert_eq!(cooldown_on_disk(), 8);

    world.begin_save();
    finish_save(&mut world);
    assert_eq!(cooldown_on_disk(), 0);
    world.shutdown();
    let _ = fs::remove_dir_all(&dir);
}

/// The light engine notes which sections to send for every chunk within
/// two of an arrival, and none of that is saved. A chunk it only makes
/// notes on, or whose shared face already matches, waits for its turn.
/// Only an arrival whose light actually changes the neighbour copies it
/// before its turn, and that copy keeps the neighbour's old light and
/// unsettled face mask.
#[test]
fn an_arriving_chunk_only_copies_the_neighbours_it_changes() {
    let dir = temp_world("save-arrivals");
    let config = flat(&dir);
    let east = ChunkPos { x: 1, z: 0 };

    // Build `east` on its own with a glowstone on the border so its light
    // hasn't spread into `ORIGIN` yet.
    let mut setup = World::open(&config).unwrap();
    load_all(&mut setup, &[east]);
    setup.set_block(BlockPos::new(16, -60, 3), block::GLOWSTONE);
    setup.tick();
    setup.shutdown();

    let mut world = World::open(&config).unwrap();
    load_all(&mut world, &[ORIGIN]);
    world.set_block(here(ORIGIN), block::STONE);
    world.tick();
    world.begin_save();

    // Two chunks away: only section status notes, no light change.
    load_all(&mut world, &[ChunkPos { x: 2, z: 0 }]);
    assert_eq!(world.chunks.early_copies(), 0);

    // Adjacent with matching flat light: face settles in memory, no copy.
    load_all(&mut world, &[ChunkPos { x: -1, z: 0 }]);
    assert_eq!(world.chunks.early_copies(), 0);

    // Adjacent with glowstone on the border: spreads into ORIGIN, so ORIGIN
    // is copied before its light changes.
    load_all(&mut world, &[east]);
    assert_eq!(world.chunks.early_copies(), 1);
    assert_eq!(
        world.chunks[&ORIGIN]
            .light
            .level(glowberry_light::Channel::Block, 15, -60, 3),
        14
    );
    world.shutdown();
    let _ = fs::remove_dir_all(&dir);
}

fn region_file(dir: &Path, dim: Dimension) -> PathBuf {
    dim.folder(dir).join("region/r.0.0.mca")
}

/// Loads saved chunks, ticks with nothing changing, runs both an autosave
/// and a shutdown, and checks the region file wasn't touched. Covers normal
/// Glowberry saves, vanilla-like saves without `glowberry:settled_light_faces`,
/// rebuilt missing heightmaps, no-op block edits, resting furnaces and
/// pending-queue reloads.
#[test]
fn idle_loaded_world_does_not_rewrite_region_files() {
    let dir = temp_world("save-idle-clean");
    let config = flat(&dir);
    let positions: Vec<_> = (0..3)
        .flat_map(|z| (0..3).map(move |x| ChunkPos { x, z }))
        .collect();

    let mut world = World::open(&config).unwrap();
    load_all(&mut world, &positions);
    place_furnace(&mut world, here(ORIGIN));
    world.tick();
    world.shutdown();

    // Strip Glowberry's settled-faces tag and one heightmap from a chunk, as
    // a vanilla or edited save would look on disk, and give a border chunk an
    // already-due tick waiting on an unloaded neighbour.
    let mut regions = RegionStorage::new(
        Dimension::Overworld.folder(&dir).join("region"),
        Compression::default(),
        1,
    );
    let border = ChunkPos { x: 2, z: 2 };
    for &pos in &positions {
        let mut data =
            ChunkData::from_bytes(&regions.read(pos.x, pos.z).unwrap().unwrap()).unwrap();
        data.extra.remove("glowberry:settled_light_faces");
        if pos == ORIGIN {
            data.heightmaps.retain(|(name, _)| &**name != "OCEAN_FLOOR");
        }
        if pos == border {
            let at = here(border);
            data.extra.insert(
                "fluid_ticks",
                glowberry_nbt::Tag::list(vec![
                    glowberry_nbt::Compound::new()
                        .with("i", "minecraft:water")
                        .with("x", at.x)
                        .with("y", at.y)
                        .with("z", at.z)
                        .with("t", 0)
                        .with("p", 0)
                        .into(),
                ]),
            );
        }
        regions
            .write(pos.x, pos.z, &data.to_bytes().unwrap())
            .unwrap();
    }
    drop(regions);

    let region = region_file(&dir, Dimension::Overworld);
    let bytes_before = fs::read(&region).unwrap();
    let mtime_before = fs::metadata(&region).unwrap().modified().unwrap();
    // Ensure any rewrite would produce a visibly later timestamp even on
    // coarse filesystems.
    std::thread::sleep(Duration::from_millis(20));

    let mut world = World::open(&config).unwrap();
    load_all(&mut world, &positions);
    // No-op edits and idle ticks must leave every chunk clean.
    assert_eq!(
        world.set_block(here(ORIGIN), block::FURNACE),
        Some(block::FURNACE)
    );
    assert!(world.block_entity_mut(there(ORIGIN)).is_none());
    assert!(world.remove_block_entity(there(ORIGIN)).is_none());
    for _ in 0..40 {
        world.tick();
        assert!(world.due_ticks(Kind::Fluid).is_empty());
        assert_eq!(tick_furnaces(&mut world), 0);
    }
    assert_eq!(world.chunks.begin_save(world.game_time()), 0);
    finish_save(&mut world);
    world.io.flush().recv().unwrap();

    assert_eq!(
        fs::metadata(&region).unwrap().modified().unwrap(),
        mtime_before
    );
    assert_eq!(fs::read(&region).unwrap(), bytes_before);

    world.shutdown();
    assert_eq!(
        fs::metadata(&region).unwrap().modified().unwrap(),
        mtime_before
    );
    assert_eq!(fs::read(&region).unwrap(), bytes_before);
    let _ = fs::remove_dir_all(&dir);
}

/// Every real kind of change on a clean loaded chunk still gets saved:
/// blocks, block entities (isolated add, inventory edit, light-up tick,
/// burn-only tick, and remove), light changes on load (unlit chunk and
/// repaired seam), and scheduled ticks (newly scheduled, elapsed delay,
/// and drained).
#[test]
fn real_changes_on_clean_loaded_chunks_are_saved() {
    let dir = temp_world("save-real-changes");
    let config = flat(&dir);
    let east = ChunkPos { x: 1, z: 0 };
    let far = ChunkPos { x: 2, z: 0 };

    // Initial world with ORIGIN (furnace block only, no block entity yet),
    // east (glowstone seam), and far (unlit).
    let mut setup = World::open(&config).unwrap();
    load_all(&mut setup, &[ORIGIN, far]);
    setup.set_block(here(ORIGIN), block::FURNACE);
    setup.shutdown();

    let mut setup_east = World::open(&config).unwrap();
    load_all(&mut setup_east, &[east]);
    setup_east.set_block(BlockPos::new(16, -60, 3), block::GLOWSTONE);
    setup_east.tick();
    setup_east.shutdown();

    // Mark `far` unlit on disk.
    {
        let mut regions = RegionStorage::new(
            Dimension::Overworld.folder(&dir).join("region"),
            Compression::default(),
            1,
        );
        let mut far_data =
            ChunkData::from_bytes(&regions.read(far.x, far.z).unwrap().unwrap()).unwrap();
        far_data.light_on = false;
        for section in &mut far_data.sections {
            section.sky_light = None;
            section.block_light = None;
        }
        regions
            .write(far.x, far.z, &far_data.to_bytes().unwrap())
            .unwrap();
    }

    // 1. Light changes on load: `far` relights and `ORIGIN` receives glowstone
    // light across the seam from `east`, while `east` itself stays clean.
    let mut world = World::open(&config).unwrap();
    load_all(&mut world, &[ORIGIN, east, far]);
    assert!(world.chunks[&ORIGIN].is_unsaved(world.game_time()));
    assert!(!world.chunks[&east].is_unsaved(world.game_time()));
    assert!(world.chunks[&far].is_unsaved(world.game_time()));
    world.shutdown();

    let saved_origin = stored_chunk(&dir, ORIGIN);
    let saved_far = stored_chunk(&dir, far);
    assert!(saved_far.light_on);
    let loaded_origin =
        super::storage::load(saved_origin, glowberry_light::Height::OVERWORLD).unwrap();
    assert_eq!(
        loaded_origin
            .light
            .level(glowberry_light::Channel::Block, 15, -60, 3),
        14
    );

    // 2. Block entity insertion on a clean reloaded chunk, plus block edit in
    // `east` and scheduled ticks in `far`.
    let mut world = World::open(&config).unwrap();
    load_all(&mut world, &[ORIGIN, east, far]);
    assert_eq!(world.chunks.begin_save(world.game_time()), 0);
    assert!(world.block_entity(here(ORIGIN)).is_none());

    world.set_block_entity(
        here(ORIGIN),
        BlockEntityData::Furnace(Box::new(Furnace::new(FurnaceKind::Furnace))),
    );
    world.set_block(here(east), block::DIAMOND_BLOCK);
    world.schedule_tick(Kind::Block, here(far), block::STONE.block().0, 100, 0);
    world.schedule_tick(
        Kind::Fluid,
        there(far),
        block::WATER.data().fluid.kind().0,
        80,
        0,
    );
    world.shutdown();

    // 3. Reopen cleanly: verify inserted furnace, block edit and ticks saved.
    // Mutate only the furnace inventory (no tick) on a clean chunk.
    let mut world = World::open(&config).unwrap();
    load_all(&mut world, &[ORIGIN, east, far]);
    assert_eq!(world.chunks.begin_save(world.game_time()), 0);
    assert_eq!(world.block(here(east)), block::DIAMOND_BLOCK);
    let furnace = world
        .block_entity_mut(here(ORIGIN))
        .unwrap()
        .as_furnace_mut()
        .unwrap();
    furnace.set_slot(
        0,
        ItemStack::new(ItemId::from_name("raw_iron").unwrap(), 1, None),
    );
    furnace.set_slot(
        1,
        ItemStack::new(ItemId::from_name("coal").unwrap(), 1, None),
    );
    world.shutdown();

    // 4. Reopen cleanly: confirm inventory persisted without burning yet, then
    // light the furnace with one tick on a clean chunk.
    let mut world = World::open(&config).unwrap();
    load_all(&mut world, &[ORIGIN]);
    assert_eq!(world.chunks.begin_save(world.game_time()), 0);
    {
        let furnace = world
            .block_entity(here(ORIGIN))
            .unwrap()
            .as_furnace()
            .unwrap();
        assert_eq!(furnace.items[0].item().name(), "minecraft:raw_iron");
        assert_eq!(furnace.items[1].item().name(), "minecraft:coal");
        assert_eq!(furnace.properties()[0], 0);
    }
    assert_eq!(tick_furnaces(&mut world), 1);
    let burn_after_light = world
        .block_entity(here(ORIGIN))
        .unwrap()
        .as_furnace()
        .unwrap()
        .properties()[0];
    assert!(burn_after_light > 0);
    world.shutdown();

    // 5. Reopen cleanly: run a burn-only furnace tick (no inventory edit) and
    // advance time on `far` so its pending delays elapse without firing.
    let mut world = World::open(&config).unwrap();
    load_all(&mut world, &[ORIGIN, far]);
    assert_eq!(world.chunks.begin_save(world.game_time()), 0);
    let burn_before = world
        .block_entity(here(ORIGIN))
        .unwrap()
        .as_furnace()
        .unwrap()
        .properties()[0];
    assert_eq!(burn_before, burn_after_light);
    world.tick_at(world.game_time() + 30);
    assert_eq!(tick_furnaces(&mut world), 1);
    let burn_after_tick = world
        .block_entity(here(ORIGIN))
        .unwrap()
        .as_furnace()
        .unwrap()
        .properties()[0];
    assert!(burn_after_tick < burn_before);
    assert!(world.chunks[&far].is_unsaved(world.game_time()));
    world.shutdown();

    // Confirm both the burn-only timer and elapsed tick delays reached disk.
    let mut world = World::open(&config).unwrap();
    load_all(&mut world, &[ORIGIN]);
    assert_eq!(
        world
            .block_entity(here(ORIGIN))
            .unwrap()
            .as_furnace()
            .unwrap()
            .properties()[0],
        burn_after_tick
    );
    world.shutdown();

    let far_after_elapsed = stored_chunk(&dir, far);
    let block_delay = far_after_elapsed.extra.list("block_ticks").unwrap()[0]
        .as_compound()
        .unwrap()
        .int("t")
        .unwrap();
    let fluid_delay = far_after_elapsed.extra.list("fluid_ticks").unwrap()[0]
        .as_compound()
        .unwrap()
        .int("t")
        .unwrap();
    assert_eq!(block_delay, 70);
    assert_eq!(fluid_delay, 50);

    // 6. Remove the block entity and drain the remaining ticks on clean chunks.
    let mut world = World::open(&config).unwrap();
    let ring: Vec<_> = (1..=3)
        .flat_map(|x| (-1..=1).map(move |z| ChunkPos { x, z }))
        .collect();
    load_all(&mut world, &[ORIGIN]);
    load_all(&mut world, &ring);
    world.begin_save();
    finish_save(&mut world);
    assert_eq!(world.chunks.begin_save(world.game_time()), 0);
    assert!(world.remove_block_entity(here(ORIGIN)).is_some());
    world.tick_at(world.game_time() + 100);
    assert_eq!(world.due_ticks(Kind::Block).len(), 1);
    assert_eq!(world.due_ticks(Kind::Fluid).len(), 1);
    world.shutdown();

    let mut world = World::open(&config).unwrap();
    load_all(&mut world, &[ORIGIN, far]);
    assert!(world.block_entity(here(ORIGIN)).is_none());
    let saved_far = stored_chunk(&dir, far);
    assert!(saved_far.extra.list("block_ticks").unwrap().is_empty());
    assert!(saved_far.extra.list("fluid_ticks").unwrap().is_empty());
    world.shutdown();
    let _ = fs::remove_dir_all(&dir);
}

/// A clean reloaded chunk marked for a paced save solely because a positive
/// pending tick delay elapsed still saves against the original save clock if
/// it unloads before its turn.
#[test]
fn reloaded_chunk_with_elapsed_tick_leaving_before_its_turn_uses_saves_clock() {
    let dir = temp_world("save-reloaded-elapsed-unload");
    let config = flat(&dir);

    let mut setup = World::open(&config).unwrap();
    load_all(&mut setup, &[ORIGIN]);
    setup.schedule_tick(Kind::Block, here(ORIGIN), block::STONE.block().0, 100, 0);
    setup.shutdown();

    let mut world = World::open(&config).unwrap();
    load_all(&mut world, &[ORIGIN]);
    assert_eq!(world.chunks.begin_save(world.game_time()), 0);

    // Advance time without firing or adding ticks so only the elapsed delay
    // makes the chunk unsaved.
    let save_time = world.game_time() + 20;
    world.tick_at(save_time);
    assert!(world.chunks[&ORIGIN].is_unsaved(save_time));
    world.begin_save();
    world.save_level_files();

    // Advance further, then unload before `continue_save` reaches ORIGIN.
    world.tick_at(save_time + 30);
    world.unload_unless(|_| false);
    finish_save(&mut world);
    crash(world);

    let chunk = stored_chunk(&dir, ORIGIN);
    let delay = chunk.extra.list("block_ticks").unwrap()[0]
        .as_compound()
        .unwrap()
        .int("t")
        .unwrap();
    assert_eq!((chunk.last_update, delay), (save_time, 80));
    let _ = fs::remove_dir_all(&dir);
}

/// A paced save of chunk A while neighbour B arrives with stale dark light
/// must not persist a settled face bit that makes a later reopen skip
/// repairing B when B wasn't saved.
#[test]
fn paced_save_does_not_skip_light_repair_across_asymmetric_seam() {
    let dir = temp_world("save-asymmetric-light-seam");
    let config = flat(&dir);
    let east = ChunkPos { x: 1, z: 0 };

    // Save A alone with a glowstone at its east border, and B alone dark.
    let mut setup_a = World::open(&config).unwrap();
    load_all(&mut setup_a, &[ORIGIN]);
    setup_a.set_block(BlockPos::new(15, -60, 3), block::GLOWSTONE);
    setup_a.tick();
    setup_a.shutdown();

    let mut setup_b = World::open(&config).unwrap();
    load_all(&mut setup_b, &[east]);
    setup_b.shutdown();

    // Simulate an earlier save where B had its west face bit set on disk while
    // A's east bit was clear.
    {
        let mut regions = RegionStorage::new(
            Dimension::Overworld.folder(&dir).join("region"),
            Compression::default(),
            1,
        );
        let mut a_data = ChunkData::from_bytes(&regions.read(0, 0).unwrap().unwrap()).unwrap();
        a_data.extra.remove("glowberry:settled_light_faces");
        regions.write(0, 0, &a_data.to_bytes().unwrap()).unwrap();

        let mut b_data = ChunkData::from_bytes(&regions.read(1, 0).unwrap().unwrap()).unwrap();
        b_data.extra.insert(
            "glowberry:settled_light_faces",
            glowberry_nbt::Tag::Byte(0b0100),
        );
        regions.write(1, 0, &b_data.to_bytes().unwrap()).unwrap();
    }

    // Load only A, dirty it, and begin a paced save leaving A marked.
    let mut world = World::open(&config).unwrap();
    load_all(&mut world, &[ORIGIN]);
    world.set_block(here(ORIGIN), block::STONE);
    world.tick();
    world.begin_save();

    // Load B: spreading lights B alone, leaving A marked while A records the
    // seam in memory. Finish the paced save (writing A, not B) and crash so B
    // stays dark on disk.
    load_all(&mut world, &[east]);
    assert_eq!(world.chunks.early_copies(), 0);
    assert_eq!(
        world.chunks[&east]
            .light
            .level(glowberry_light::Channel::Block, 0, -60, 3),
        14
    );
    finish_save(&mut world);
    crash(world);

    // Reopen without saving B: B must still be repaired from A's glowstone.
    let mut reopened = World::open(&config).unwrap();
    load_all(&mut reopened, &[ORIGIN, east]);
    assert_eq!(
        reopened.chunks[&east]
            .light
            .level(glowberry_light::Channel::Block, 0, -60, 3),
        14
    );
    reopened.shutdown();
    let _ = fs::remove_dir_all(&dir);
}

/// Reloading a full chunk straight from the IO thread's pending write queue
/// keeps it marked changed so the next save writes it even if the queued write
/// failed.
#[test]
fn chunk_reloaded_from_pending_write_queue_is_saved_by_next_save() {
    let dir = temp_world("save-pending-dirty");
    let config = flat(&dir);
    let target = ChunkPos { x: 32, z: 0 };
    let target_region = Dimension::Overworld.folder(&dir).join("region/r.1.0.mca");

    let mut world = World::open(&config).unwrap();
    load_all(&mut world, &[target]);
    world.set_block(here(target), block::DIAMOND_BLOCK);

    // Block creation of r.1.0.mca with a directory so the queued write fails
    // with EISDIR regardless of user permissions.
    fs::create_dir_all(&target_region).unwrap();

    let resume = world.io.pause();
    world.unload_unless(|_| false);
    // Re-request while paused so the reload is served from `pending`.
    let _ = world.chunk(target);
    drop(resume);
    load_all(&mut world, &[target]);

    // Wait for the queued write to run and fail.
    world.io.flush().recv().unwrap();

    // Recover the disk; the reloaded chunk is still marked changed and saved.
    fs::remove_dir(&target_region).unwrap();
    assert_eq!(world.chunks.begin_save(world.game_time()), 1);
    finish_save(&mut world);
    world.io.flush().recv().unwrap();
    world.shutdown();

    let mut reopened = World::open(&config).unwrap();
    load_all(&mut reopened, &[target]);
    assert_eq!(reopened.block(here(target)), block::DIAMOND_BLOCK);
    assert_eq!(reopened.chunks.begin_save(reopened.game_time()), 0);
    reopened.shutdown();
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn full_outage_reloads_the_build_and_saves_the_latest_edit() {
    let dir = tempfile::tempdir().unwrap();
    let config = flat(dir.path());
    let mut world = World::open(&config).unwrap();
    let other = ChunkPos { x: 32, z: 0 };
    load_all(&mut world, &[ORIGIN, other]);
    let lamp = here(ORIGIN);
    let furnace = there(ORIGIN);
    world.set_block(lamp, block::GLOWSTONE);
    place_furnace(&mut world, furnace);
    world.set_block(here(other), block::DIAMOND_BLOCK);
    world.tick();
    world.schedule_tick(Kind::Block, lamp, block::GLOWSTONE.block().0, 100, 0);
    let blocked = Dimension::Overworld
        .folder(dir.path())
        .join("region/r.0.0.mca");
    fs::create_dir_all(&blocked).unwrap();
    world.unload_unless(|_| false);
    world.flush_save().recv().unwrap();
    assert!(stored_chunk(dir.path(), other).light_on);
    load_all(&mut world, &[ORIGIN]);
    assert_eq!(world.block(lamp), block::GLOWSTONE);
    assert_eq!(world.block_light(lamp), 15);
    assert!(matches!(
        world.block_entity(furnace).map(|b| &b.data),
        Some(BlockEntityData::Furnace(_))
    ));
    world.set_block(BlockPos::new(5, -50, 3), block::DIAMOND_BLOCK);
    world.begin_save();
    finish_save(&mut world);
    world.flush_save().recv().unwrap();
    world.unload_unless(|_| false);
    fs::remove_dir(&blocked).unwrap();
    world.flush_save().recv().unwrap();
    world.shutdown();
    let saved = stored_chunk(dir.path(), ORIGIN);
    assert_eq!(saved.extra.list("block_ticks").unwrap().len(), 1);
    let mut reopened = World::open(&config).unwrap();
    load_all(&mut reopened, &[ORIGIN]);
    assert_eq!(
        reopened.block(BlockPos::new(5, -50, 3)),
        block::DIAMOND_BLOCK
    );
    assert_eq!(reopened.block_light(lamp), 15);
    assert!(reopened.block_entity(furnace).is_some());
    reopened.shutdown();
}

#[test]
fn full_outage_shutdown_retries_without_a_returning_player() {
    for recover in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let config = flat(dir.path());
        let mut world = World::open(&config).unwrap();
        load_all(&mut world, &[ORIGIN]);
        world.set_block(here(ORIGIN), block::DIAMOND_BLOCK);
        let blocked = Dimension::Overworld
            .folder(dir.path())
            .join("region/r.0.0.mca");
        fs::create_dir_all(&blocked).unwrap();
        world.unload_unless(|_| false);
        world.flush_save().recv().unwrap();
        if recover {
            fs::remove_dir(&blocked).unwrap();
        }
        let ok = world.shutdown_checked();
        if recover {
            let mut reopened = World::open(&config).unwrap();
            load_all(&mut reopened, &[ORIGIN]);
            assert_eq!(reopened.block(here(ORIGIN)), block::DIAMOND_BLOCK);
            reopened.shutdown();
        } else {
            assert!(!ok);
        }
    }
}

#[test]
fn a_failed_nether_unload_survives_until_its_own_region_recovers() {
    let dir = tempfile::tempdir().unwrap();
    let mut overworld = World::open(&Config {
        seed: Some(42),
        ..flat(dir.path())
    })
    .unwrap();
    let mut nether = overworld.open_dimension(Dimension::Nether);
    overworld.hand_over(&mut nether);
    nether.set_views(vec![super::View {
        center: ORIGIN,
        radius: 4,
    }]);
    load_all(&mut nether, &[ORIGIN]);
    let at = BlockPos::new(3, 80, 3);
    nether.set_block(at, block::DIAMOND_BLOCK);
    let blocked = Dimension::Nether
        .folder(dir.path())
        .join("region/r.0.0.mca");
    fs::create_dir_all(&blocked).unwrap();
    nether.unload_unless(|_| false);
    nether.flush_save().recv().unwrap();
    assert!(!nether.is_idle());
    nether.hand_over(&mut overworld);
    load_all(&mut overworld, &[ORIGIN]);
    overworld.set_block(at, block::GLASS);
    overworld.unload_unless(|_| false);
    overworld.flush_save().recv().unwrap();
    assert!(overworld.is_idle());
    overworld.hand_over(&mut nether);
    load_all(&mut nether, &[ORIGIN]);
    assert_eq!(nether.block(at), block::DIAMOND_BLOCK);
    nether.unload_unless(|_| false);
    nether.set_views(Vec::new());
    nether.flush_save().recv().unwrap();
    fs::remove_dir(blocked).unwrap();
    nether.flush_save().recv().unwrap();
    assert!(nether.is_idle());
    nether.hand_over(&mut overworld);
    nether.shutdown();
    load_all(&mut overworld, &[ORIGIN]);
    assert_eq!(overworld.block(at), block::GLASS);
    overworld.shutdown();
}

#[test]
fn empty_nether_waits_for_partial_writes_before_reopening() {
    let dir = tempfile::tempdir().unwrap();
    let mut overworld = World::open(&Config {
        seed: Some(42),
        ..flat(dir.path())
    })
    .unwrap();
    let mut nether = overworld.open_dimension(Dimension::Nether);
    overworld.hand_over(&mut nether);
    nether.set_views(vec![super::View {
        center: ORIGIN,
        radius: 4,
    }]);
    load_all(&mut nether, &[ORIGIN]);
    let region = Dimension::Nether.folder(dir.path()).join("region");
    let blocked = region.join("r.-1.-1.mca");
    fs::create_dir_all(&blocked).unwrap();
    nether.set_views(Vec::new());
    nether.unload_unless(|_| false);
    assert!(!nether.is_idle());
    nether.flush_save().recv().unwrap();
    assert!(!nether.is_idle());
    fs::remove_dir(blocked).unwrap();
    nether.flush_save().recv().unwrap();
    assert!(nether.is_idle());
    nether.hand_over(&mut overworld);
    nether.shutdown();
    let mut regions = RegionStorage::new(region, Compression::default(), 1);
    let saved = ChunkData::from_bytes(&regions.read(-1, -1).unwrap().unwrap()).unwrap();
    assert_eq!(&*saved.status, "minecraft:features");
    drop(regions);
    let mut nether = overworld.open_dimension(Dimension::Nether);
    overworld.hand_over(&mut nether);
    load_all(&mut nether, &[ChunkPos { x: -1, z: -1 }]);
    assert_eq!(nether.chunks.failed(), 0);
    nether.hand_over(&mut overworld);
    nether.shutdown();
    overworld.shutdown();
}

/// An unlit Nether chunk with no light sources still saves `isLightOn: true`
/// once the light engine finishes lighting it.
#[test]
fn unlit_dark_nether_chunk_is_saved_once_lit() {
    let dir = temp_world("save-dark-nether");
    let mut overworld = World::open(&flat(&dir)).unwrap();
    let mut nether = overworld.open_dimension(Dimension::Nether);
    overworld.hand_over(&mut nether);
    // Write a bare all-air, unlit Nether chunk straight to disk.
    {
        let mut regions = RegionStorage::new(
            Dimension::Nether.folder(&dir).join("region"),
            Compression::default(),
            1,
        );
        let empty = super::chunk::Chunk::empty_in(Dimension::Nether.height());
        let data = super::storage::save(ORIGIN, &empty, 0);
        assert!(!data.light_on);
        regions.write(0, 0, &data.to_bytes().unwrap()).unwrap();
    }
    load_all(&mut nether, &[ORIGIN]);
    assert!(nether.chunks[&ORIGIN].light.is_lit());
    assert!(nether.chunks[&ORIGIN].is_unsaved(nether.game_time()));
    nether.hand_over(&mut overworld);
    nether.shutdown();
    overworld.shutdown();

    let mut regions = RegionStorage::new(
        Dimension::Nether.folder(&dir).join("region"),
        Compression::default(),
        1,
    );
    let saved = ChunkData::from_bytes(&regions.read(0, 0).unwrap().unwrap()).unwrap();
    assert!(saved.light_on);
    let _ = fs::remove_dir_all(&dir);
}

/// Blocks ask for a tick they already have waiting all the time. That
/// changes nothing, so it copies nothing; a new tick does.
#[test]
fn a_tick_that_is_already_queued_copies_nothing() {
    let dir = temp_world("save-duplicate-tick");
    let mut world = World::open(&flat(&dir)).unwrap();
    load_all(&mut world, &[ORIGIN]);
    world.schedule_block_tick(here(ORIGIN), block::STONE.block(), 20);
    world.begin_save();

    world.schedule_block_tick(here(ORIGIN), block::STONE.block(), 5);
    assert_eq!(world.chunks.early_copies(), 0);

    world.schedule_block_tick(there(ORIGIN), block::STONE.block(), 5);
    assert_eq!(world.chunks.early_copies(), 1);
    world.shutdown();
    let _ = fs::remove_dir_all(&dir);
}

/// A block set against a chunk border makes the light engine look at the
/// chunk across it. Under an open sky that chunk's light stays as it is,
/// so only the chunk with the block in it is copied before its turn.
#[test]
fn light_that_only_looks_across_a_border_copies_nothing_there() {
    let dir = temp_world("save-border");
    let mut world = World::open(&flat(&dir)).unwrap();
    let east = ChunkPos { x: 1, z: 0 };
    load_all(&mut world, &[ORIGIN, east]);
    world.begin_save();

    world.set_block(BlockPos::new(15, -50, 3), block::STONE);
    world.light.drain(&mut super::Loaded(&mut world.chunks));
    assert_eq!(world.sky_light(BlockPos::new(15, -51, 3)), 14, "the shade");
    assert_eq!(world.sky_light(BlockPos::new(16, -51, 3)), 15);
    assert_eq!(world.chunks.early_copies(), 1);
    world.shutdown();
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn map_previews_and_takes_use_the_overworld_queue() {
    use crate::{
        container::{ContainerKind, OpenContainer},
        crafting::maps,
        inventory::Inventory,
    };
    use glowberry_nbt::{Compound, Tag, write_gzip_file};
    use glowberry_protocol::{
        item::HashedStack,
        packets::inventory::{ContainerClick, ContainerInput},
    };

    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join(super::maps::DIRECTORY);
    fs::create_dir_all(&folder).unwrap();
    let data = Compound::new()
        .with("dimension", "minecraft:overworld")
        .with("xCenter", 0)
        .with("zCenter", 0);
    let root = Tag::compound(Compound::new().with("data", data));
    write_gzip_file(folder.join("7.dat"), "", &root).unwrap();
    let mut world = World::open(&flat(dir.path())).unwrap();
    let mut nether = world.open_dimension(Dimension::Nether);
    let mut inv = Inventory::new();
    inv.set_creative_mode(true);
    let mut table = OpenContainer::open_crafting_table(1, here(ORIGIN), &inv, &nether, &mut |_| {});
    let ContainerKind::CraftingTable { grid, .. } = &mut table.kind else {
        unreachable!()
    };
    grid.fill(ItemStack::new(ItemId::from_name("paper").unwrap(), 1, None));
    grid[4] = ItemStack::EMPTY;
    table.carried = ItemStack::from_nbt(
        &Compound::new()
            .with("id", "minecraft:filled_map")
            .with("count", 1)
            .with("components", Compound::new().with("minecraft:map_id", 7)),
    )
    .unwrap();
    let click = |table: &mut OpenContainer, inv: &mut Inventory, world: &mut World, slot, input| {
        let click = ContainerClick {
            container_id: 1,
            state_id: table.sync.state_id,
            slot,
            input,
            button: 0,
            changed_slots: Default::default(),
            carried_item: HashedStack::Empty,
        };
        assert!(table.click(inv, world, &click, &mut |_| {}).handled);
    };
    let resume = world.io.pause();
    world.hand_over(&mut nether);
    click(&mut table, &mut inv, &mut nether, 5, ContainerInput::Pickup);
    assert!(matches!(
        table.kind,
        ContainerKind::CraftingTable { result: None, .. }
    ));
    nether.hand_over(&mut world);
    drop(resume);
    world.flush_save().recv().unwrap();
    world.tick();

    let resume = world.io.pause();
    world.hand_over(&mut nether);
    table.refresh_map(&inv, &mut nether);
    let mut packets = Vec::new();
    table.send_changes(&inv, &nether, &mut |packet| packets.push(packet));
    assert_eq!(packets.len(), 1);
    // A partial creative copy cannot merge with the newly allocated id.
    click(&mut table, &mut inv, &mut nether, 0, ContainerInput::Clone);
    assert_eq!(maps::id(&table.carried), Some(7));
    table.carried = table.carried.with_count(1);
    click(&mut table, &mut inv, &mut nether, 0, ContainerInput::Pickup);
    assert_eq!(table.carried.count(), 1);
    table.carried = ItemStack::EMPTY;
    click(&mut table, &mut inv, &mut nether, 0, ContainerInput::Pickup);
    assert_eq!(maps::id(&table.carried), Some(8));
    assert_eq!(nether.maps().extend(8, false), Some(9));
    assert!(!folder.join("8.dat").exists());
    nether.hand_over(&mut world);
    drop(resume);
    world.flush_save().recv().unwrap();
    assert!(folder.join("8.dat").exists() && folder.join("9.dat").exists());
    assert!(folder.join("last_id.dat").exists());
    nether.shutdown();
    world.shutdown();
}

#[test]
fn villager_map_reserves_a_start_before_terrain_and_skips_it_after_restart() {
    use glowberry_data::villagers::MapTarget;
    use std::task::Poll;

    let dir = tempfile::tempdir().unwrap();
    let config = Config {
        seed: Some(42),
        generate_structures: true,
        ..flat(dir.path())
    };
    let target = MapTarget {
        structures: &["minecraft:village_plains"],
        decoration: "minecraft:village_plains",
        radius: 100,
        zoom: 2,
        skip_known: true,
    };
    let first = ChunkPos { x: 9, z: 11 };
    let second = ChunkPos { x: -29, z: -21 };
    let mut world = World::open(&config).unwrap();
    for (id, pos) in [(0, first), (1, second)] {
        let pause = world.io.pause();
        let mut search = world.search_map(BlockPos::new(8, -60, 8), target);
        assert!(world.poll_map(&mut search).is_pending());
        drop(pause);
        wait_for("cartographer did not finish", || {
            world.tick();
            let Poll::Ready(map) = world.poll_map(&mut search) else {
                return false;
            };
            let map = map.unwrap();
            assert_eq!(map.int("minecraft:map_id"), Some(id));
            let marker = map
                .compound("minecraft:map_decorations")
                .unwrap()
                .compound("+")
                .unwrap();
            assert_eq!(marker.double("x"), Some(f64::from(pos.x * 16)));
            assert_eq!(marker.double("z"), Some(f64::from(pos.z * 16)));
            true
        });
        assert_eq!(world.loaded_chunks(), 0);
        world.shutdown();
        let saved = stored_chunk(dir.path(), pos);
        assert_eq!(&*saved.status, "minecraft:structure_starts");
        let start = saved
            .extra
            .compound("structures")
            .unwrap()
            .compound("starts")
            .unwrap()
            .compound("minecraft:village_plains")
            .unwrap();
        assert_eq!(start.int("references"), Some(1));
        world = World::open(&config).unwrap();
    }
    load_all(&mut world, &[first]);
    let chunk = world.loaded(first).unwrap();
    assert_eq!(
        super::storage::structure_start(chunk, "minecraft:village_plains")
            .unwrap()
            .int("references"),
        Some(1)
    );
    assert!((0..16).any(|x| (0..16).any(|z| chunk.height(0, x, z) > -60)));
    world.shutdown();
}

#[test]
fn villager_sequences_survive_a_broken_file_without_overwriting_it() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(super::sequences::FILE);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, b"broken").unwrap();
    let mut world = World::open(&flat(dir.path())).unwrap();
    let name = "minecraft:trade_set/farmer/level_1";
    let mut draws = world.sequence(name);
    use glowberry_terrain::random::Rng;
    draws.next_long();
    world.store_sequence(name, draws);
    assert_eq!(world.sequence(name).state(), draws.state());
    world.shutdown();
    assert_eq!(fs::read(path).unwrap(), b"broken");
}

/// Time repeated purchases from one origin, including the IO thread's
/// reference checks. Each purchase starts at ring zero as a player would.
#[test]
#[ignore = "times exploration searches on fresh normal worlds"]
fn exploration_search_cost() {
    use glowberry_data::villagers::{Modifier, trade_sets};
    let sets = trade_sets("minecraft:cartographer").unwrap();
    let mut targets = std::collections::BTreeMap::new();
    for trade in sets.iter().flat_map(|set| set.trades) {
        if let Modifier::ExplorationMap(target) = trade.modifier {
            targets.insert(target.decoration, target);
        }
    }
    let seeds = std::env::var("GLOWBERRY_MAP_SEEDS").unwrap_or_else(|_| "42".into());
    for seed in seeds.split(',').map(|value| value.parse::<i64>().unwrap()) {
        let dir = tempfile::tempdir().unwrap();
        let mut world = World::open(&Config {
            world: dir.path().to_owned(),
            seed: Some(seed),
            level_type: LevelType::Normal,
            generate_structures: true,
            ..Config::default()
        })
        .unwrap();
        for (&name, &target) in &targets {
            let mut seen = std::collections::HashSet::new();
            let mut times = [0; 40];
            for time in &mut times {
                let start = Instant::now();
                let mut search = world.search_map(here(ORIGIN), target);
                let map = loop {
                    if let std::task::Poll::Ready(map) = world.poll_map(&mut search) {
                        break map.expect("destination within the trade radius");
                    }
                    std::thread::sleep(Duration::from_micros(100));
                };
                *time = start.elapsed().as_micros();
                let marker = map
                    .compound("minecraft:map_decorations")
                    .unwrap()
                    .compound("+")
                    .unwrap();
                let pos = (
                    marker.double("x").unwrap() as i32,
                    marker.double("z").unwrap() as i32,
                );
                assert!(seen.insert(pos), "{seed} {name} repeated {pos:?}");
            }
            eprintln!("seed {seed} {name} us {times:?}");
        }
        world.shutdown();
    }
}

#[test]
fn lodestones_survive_unload_and_a_removal_replaces_the_saved_list() {
    let dir = tempfile::tempdir().unwrap();
    let config = flat(dir.path());
    let (a, b) = (here(ORIGIN), there(ORIGIN));
    let mut world = World::open(&config).unwrap();
    load_all(&mut world, &[ORIGIN]);
    world.set_block(a, block::LODESTONE);
    world.set_block(b, block::LODESTONE);
    world.shutdown();

    let mut world = World::open(&config).unwrap();
    assert!(world.loaded(ORIGIN).is_none());
    assert!(world.lodestones.contains(a) && world.lodestones.contains(b));
    load_all(&mut world, &[ORIGIN]);
    world.set_block(a, block::AIR);
    world.shutdown();

    let world = World::open(&config).unwrap();
    assert!(world.loaded(ORIGIN).is_none());
    assert!(!world.lodestones.contains(a));
    assert!(world.lodestones.contains(b));
    world.shutdown();
}

#[test]
fn imported_lodestones_are_checked_without_loading_the_chunk() {
    let dir = tempfile::tempdir().unwrap();
    let config = flat(dir.path());
    let (a, b) = (here(ORIGIN), there(ORIGIN));
    let mut world = World::open(&config).unwrap();
    load_all(&mut world, &[ORIGIN]);
    world.set_block(a, block::LODESTONE);
    world.shutdown();
    // An imported dimension has vanilla points of interest but no index yet.
    let dimension = Dimension::Overworld.folder(dir.path());
    fs::remove_file(dimension.join(super::lodestones::FILE)).unwrap();
    fs::create_dir_all(dimension.join("poi")).unwrap();
    let mut world = World::open(&config).unwrap();
    for (pos, missing) in [(a, false), (b, true)] {
        assert!(!world.missing_lodestone(pos));
        world.flush_save().recv().unwrap();
        world.tick();
        assert_eq!(world.missing_lodestone(pos), missing);
        assert_eq!(world.lodestones.contains(pos), !missing);
        assert_eq!(world.loaded_chunks(), 0);
    }
    world.shutdown();
}

/// A spawner, a trial spawner and a vault in one chunk, by position.
fn place_tickers(world: &mut World) -> [(BlockPos, TickerKind); 3] {
    let placed = [
        (block::SPAWNER, TickerKind::Spawner),
        (block::TRIAL_SPAWNER, TickerKind::TrialSpawner),
        (block::VAULT, TickerKind::Vault),
    ];
    let mut x = 3;
    placed.map(|(state, kind)| {
        x += 2;
        let pos = BlockPos::new(x, -50, 3);
        world.set_block(pos, state);
        if kind == TickerKind::Spawner {
            let nbt = glowberry_nbt::Compound::new().with("id", "minecraft:mob_spawner");
            world.set_block_entity(pos, BlockEntityData::from_nbt(Box::new(nbt)));
        }
        (pos, kind)
    })
}

#[test]
fn a_chunk_back_before_the_next_tick_lists_its_spawners_and_vaults_once() {
    let dir = temp_world("save-tickers");
    let mut world = World::open(&flat(&dir)).unwrap();
    load_all(&mut world, &[ORIGIN]);
    let placed = place_tickers(&mut world);
    world.unload_unless(|_| false);
    load_all(&mut world, &[ORIGIN]);
    let mut listed = world.nbt_ticker_positions();
    listed.sort_by_key(|(pos, _)| pos.x);
    assert_eq!(listed, placed);
    world.shutdown();
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn quiet_ticker_notes_neither_copy_nor_dirty_a_chunk() {
    let dir = temp_world("save-quiet-notes");
    let mut world = World::open(&flat(&dir)).unwrap();
    load_all(&mut world, &[ORIGIN]);
    let [.., (vault, kind)] = place_tickers(&mut world);
    world.begin_save();
    assert!(world.ticker_nbt_quietly(vault, kind).is_none());
    assert_eq!(world.chunks.early_copies(), 0);
    finish_save(&mut world);
    world
        .ticker_nbt_quietly(vault, kind)
        .unwrap()
        .insert("note", 1);
    assert!(!world.chunks[&ORIGIN].is_unsaved(world.game_time()));
    world.shutdown();
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn closing_releases_a_lock_even_if_a_child_inherited_the_file() {
    let dir = tempfile::tempdir().unwrap();
    let lock = super::lock(dir.path()).unwrap();
    let _child = lock.0.try_clone().unwrap();
    drop(lock);
    super::lock(dir.path()).unwrap();
}

#[test]
fn unreadable_world_files_are_copied_once_at_first_replacement() {
    let dir = tempfile::tempdir().unwrap();
    let config = Config {
        inline_io: true,
        ..flat(dir.path())
    };
    World::open(&config).unwrap().shutdown();
    let folder = Dimension::Overworld.folder(dir.path());
    let paths = [
        dir.path().join("data/minecraft/game_rules.dat"),
        dir.path().join("data/minecraft/world_clocks.dat"),
        dir.path().join("data/minecraft/weather.dat"),
        folder.join("data/glowberry/portals.dat"),
        folder.join(super::claims::FILE),
        folder.join(super::lodestones::FILE),
    ];
    for path in &paths {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, b"damaged").unwrap();
    }
    let mut world = World::open(&config).unwrap();
    for path in &paths {
        assert!(!path.with_extension("dat.unreadable-1").exists());
    }
    world.add_test_chunk(ORIGIN, 0);
    world.set_block(here(ORIGIN), block::NETHER_PORTAL);
    world.set_block(there(ORIGIN), block::LODESTONE);
    world.save_claims(vec![[1, 2]]);
    world.begin_save();
    world.save_level_files();
    world.shutdown();
    for path in &paths {
        assert_ne!(fs::read(path).unwrap(), b"damaged");
        assert_eq!(
            fs::read(path.with_extension("dat.unreadable-1")).unwrap(),
            b"damaged",
            "{path:?}"
        );
        assert!(!path.with_extension("dat.unreadable-2").exists());
    }
}

#[test]
fn a_failed_copy_keeps_the_unreadable_weather_file_guarded() {
    let dir = tempfile::tempdir().unwrap();
    let config = Config {
        inline_io: true,
        ..flat(dir.path())
    };
    World::open(&config).unwrap().shutdown();
    let path = dir.path().join("data/minecraft/weather.dat");
    let target = dir.path().join("broken");
    fs::create_dir(&target).unwrap();
    fs::remove_file(&path).unwrap();
    std::os::unix::fs::symlink(&target, &path).unwrap();
    let mut world = World::open(&config).unwrap();
    world.save_level_files();
    world.flush_save().recv().unwrap();
    assert_eq!(fs::read_link(&path).unwrap(), target);
    fs::remove_dir(&target).unwrap();
    fs::write(&target, b"original").unwrap();
    world.shutdown();
    assert_eq!(
        fs::read(path.with_added_extension("unreadable-1")).unwrap(),
        b"original"
    );
    assert!(WeatherData::read(dir.path()).unwrap().is_some());
}

#[test]
fn invalid_portal_data_is_kept_even_when_the_nbt_decodes() {
    use glowberry_nbt::{Compound, Tag};
    for root in [
        Tag::string("invalid"),
        Tag::compound(Compound::new()),
        Tag::compound(Compound::new().with("blocks", 3)),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let config = Config {
            inline_io: true,
            ..flat(dir.path())
        };
        World::open(&config).unwrap().shutdown();
        let path = Dimension::Overworld
            .folder(dir.path())
            .join(super::portals::FILE);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut bytes = Vec::new();
        glowberry_nbt::write_disk_gzip(&mut bytes, "", &root).unwrap();
        fs::write(&path, &bytes).unwrap();
        let mut world = World::open(&config).unwrap();
        world.add_test_chunk(ORIGIN, 0);
        world.set_block(here(ORIGIN), block::NETHER_PORTAL);
        world.shutdown();
        assert_eq!(
            fs::read(path.with_added_extension("unreadable-1")).unwrap(),
            bytes
        );
        assert_ne!(fs::read(path).unwrap(), bytes);
    }
}

#[test]
fn unreadable_tickets_and_raids_wait_for_the_first_change() {
    let dir = tempfile::tempdir().unwrap();
    let config = Config {
        inline_io: true,
        ..flat(dir.path())
    };
    World::open(&config).unwrap().shutdown();
    let folder = Dimension::Overworld.folder(dir.path());
    let paths = [
        folder.join(super::forced::FILE),
        folder.join(super::raids::FILE),
    ];
    for path in &paths {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, b"damaged").unwrap();
    }
    let mut world = World::open(&config).unwrap();
    world.begin_save();
    world.flush_save().recv().unwrap();
    for path in &paths {
        assert!(!path.with_added_extension("unreadable-1").exists());
        assert_eq!(fs::read(path).unwrap(), b"damaged");
    }
    world.forced.set(ORIGIN, true);
    world.raids.tick();
    world.shutdown();
    for path in &paths {
        assert_eq!(
            fs::read(path.with_added_extension("unreadable-1")).unwrap(),
            b"damaged"
        );
        assert_ne!(fs::read(path).unwrap(), b"damaged");
    }
}

#[test]
fn inhabited_time_is_saved_only_with_other_changes_at_the_snapshot_tick() {
    let dir = temp_world("inhabited-save");
    let config = Config {
        inline_io: true,
        ..flat(&dir)
    };
    let mut world = World::open(&config).unwrap();
    let positions = row(3);
    load_all(&mut world, &positions);
    for &pos in &positions {
        world.set_block(here(pos), block::STONE);
        world.set_test_inhabited(pos, 41);
    }
    world.begin_save();
    for &pos in &positions {
        assert!(world.inhabit(pos));
    }
    assert_eq!(world.chunks.early_copies(), 0);
    world.unload_unless(|pos| pos != positions[1]);
    world.set_block(there(positions[2]), block::GLASS);
    assert_eq!(world.chunks.early_copies(), 1);
    world.flush_save().recv().unwrap();
    assert_eq!(world.loaded(ORIGIN).unwrap().inhabited_time, 42);
    assert_eq!(world.chunks.begin_save(world.game_time()), 1);
    world.shutdown();

    let mut reopened = World::open(&config).unwrap();
    load_all(&mut reopened, &positions);
    for (pos, expected) in positions.into_iter().zip([41, 41, 42]) {
        assert_eq!(reopened.loaded(pos).unwrap().inhabited_time, expected);
    }
    reopened.shutdown();
    let _ = fs::remove_dir_all(&dir);
}
