//! A save shows one tick of the world, never writes over a chunk that
//! failed to load, never holds the game thread up for the disk unless it
//! is a flush, copies a chunk early only when it changes, and can't undo a
//! later write of the level's files.

use std::{
    fs,
    os::unix::fs::FileExt,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use patinamc_anvil::{
    ChunkData, Compression, GameRules, RegionStorage, RuleValue, WeatherData, WorldClocks,
    gamerules::find_rule,
};
use patinamc_data::{ItemId, block};
use patinamc_protocol::{item::ItemStack, packets::block::BlockPos};

use super::{
    Dimension, InventoryTick, World,
    chunk::ChunkPos,
    chunks::SAVE_BACKLOG,
    io::COPY_BYTES,
    portals::Portals,
    scheduled::Kind,
    tests::{load_all, temp_world},
};
use crate::{
    block_entity::{
        BlockEntityData, StorageBlockEntity, StorageKind,
        furnace::{Furnace, FurnaceKind},
    },
    config::{Config, LevelType},
};

const ORIGIN: ChunkPos = ChunkPos { x: 0, z: 0 };

fn flat(dir: &Path) -> Config {
    Config {
        world: dir.to_owned(),
        level_type: LevelType::Flat,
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

fn wait_for(what: &str, mut done: impl FnMut() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < Duration::from_secs(60), "{what}");
        std::thread::sleep(Duration::from_millis(2));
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
        .join("data/patinamc/portals.dat");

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

    let portals = Portals::read(&dir, Dimension::Overworld);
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
    const DIR: &str = "PATINAMC_SAVE_KILL_DIR";
    const FINISH: &str = "PATINAMC_SAVE_KILL_FINISH";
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

fn place_furnace(world: &mut World, pos: BlockPos) {
    world.set_block(pos, block::FURNACE);
    world.set_block_entity(
        pos,
        BlockEntityData::Furnace(Box::new(Furnace::new(FurnaceKind::Furnace))),
    );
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
        if let Some(InventoryTick::Furnace(effect)) = world.tick_inventory(pos)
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
            let ready = matches!(world.tick_inventory(pos), Some(InventoryTick::Hopper(_)));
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
/// notes on waits for its turn. One that gains a neighbour has a face
/// settled against it, which is saved, so that chunk is copied first.
#[test]
fn an_arriving_chunk_only_copies_the_neighbours_it_changes() {
    let dir = temp_world("save-arrivals");
    let mut world = World::open(&flat(&dir)).unwrap();
    load_all(&mut world, &[ORIGIN]);
    world.begin_save();

    load_all(&mut world, &[ChunkPos { x: 2, z: 0 }]);
    assert_eq!(world.chunks.early_copies(), 0);

    load_all(&mut world, &[ChunkPos { x: -1, z: 0 }]);
    assert_eq!(world.chunks.early_copies(), 1);
    world.shutdown();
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
