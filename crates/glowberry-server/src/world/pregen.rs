//! Offline pregeneration for worlddiff through tickets or a recorded decoration order.

use std::{
    collections::{HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};

use super::{
    ChunkPos, Dimension, Loaded, World, bench,
    entity_storage::{EntityWrite, WriteMode},
    io,
    pipeline::around,
    storage, timing,
};
use crate::{
    config::{Config, LevelType},
    entity::mob::MobRegistry,
};

mod fingerprint;

pub fn run(
    config: &Config,
    args: impl Iterator<Item = String>,
    open: impl FnOnce(Option<crate::content::Overlay>) -> Result<(), String>,
) -> Result<(), String> {
    let mut args: Vec<_> = args.collect();
    let usage = "usage: glowberry pregen <min-x> <min-z> <max-x> <max-z> [--reverse | --decoration-order FILE] [--dimension ID]";
    let requested = match args.iter().position(|arg| arg == "--dimension") {
        Some(index) if index + 1 < args.len() => {
            args.remove(index);
            Some(args.remove(index))
        }
        Some(_) => return Err(usage.into()),
        None => None,
    };
    let (coords, reverse, order) = match args.as_slice() {
        [coords @ .., flag, file] if coords.len() == 4 && flag == "--decoration-order" => {
            (coords, false, Some(Path::new(file)))
        }
        [coords @ .., flag] if coords.len() == 4 && flag == "--reverse" => (coords, true, None),
        coords if coords.len() == 4 => (coords, false, None),
        _ => return Err(usage.into()),
    };
    let [min_x, min_z, max_x, max_z] =
        std::array::from_fn(|i| coords[i].parse::<i32>().unwrap_or(i32::MAX));
    if [min_x, min_z, max_x, max_z]
        .into_iter()
        .any(|c| !(-1_874_980..=1_874_979).contains(&c))
        || min_x > max_x
        || min_z > max_z
    {
        return Err("pregen requires ordered chunk bounds within the world border".into());
    }

    let positions = (min_z..=max_z).flat_map(|z| (min_x..=max_x).map(move |x| ChunkPos { x, z }));
    let order = order
        .map(|path| read_order(path, positions.clone()))
        .transpose()?;
    // Refuse to open an existing world, even accidentally through the default path.
    fs::create_dir(&config.world)
        .map_err(|e| format!("creating fresh world {}: {e}", config.world.display()))?;
    let mut world = World::open_with_content(
        config,
        MobRegistry::vanilla(),
        Path::new(crate::packs::MODS_DIR),
        open,
    )?;
    let id = requested.as_deref().unwrap_or(Dimension::Overworld.id());
    let dimension = Dimension::from_id(id).ok_or_else(|| format!("unknown dimension {id}"))?;
    let shutdown = select_dimension(&mut world, dimension);
    world.io.send(io::Request::Offline);
    // Chunks made whole, with nothing to decorate, have no order to follow.
    if let Some(order) = order.filter(|_| world.staged.is_some()) {
        generate_in_order(&mut world, positions, order)?;
    } else if reverse {
        for pos in positions.rev() {
            world.chunk(pos);
        }
    } else {
        for pos in positions {
            world.chunk(pos);
        }
    }
    while world.waiting_chunks() > 0 {
        world.tick();
        // Offline pregeneration has no game thread simulation to install and
        // save the newly promoted animals.
        for (pos, read) in world.entity_reads() {
            if let Ok(read) = read {
                save_entities(&world, pos, read.entries, read.extra);
            }
        }
        thread::sleep(Duration::from_millis(10));
    }
    let failed = world.chunks.failed();
    let saved = shutdown(world);
    if failed > 0 {
        return Err(format!("could not load {failed} chunks"));
    }
    saved
        .then_some(())
        .ok_or_else(|| "could not save pregenerated world".into())
}

/// Keep the overworld open for the level files and always stop it last.
fn select_dimension(world: &mut World, dimension: Dimension) -> impl FnOnce(World) -> bool + use<> {
    let overworld = (dimension != Dimension::Overworld).then(|| {
        let mut other = world.open_dimension(dimension);
        world.hand_over(&mut other);
        std::mem::replace(world, other)
    });
    move |mut world| {
        if let Some(mut overworld) = overworld {
            world.hand_over(&mut overworld);
            let saved = world.shutdown_checked();
            overworld.shutdown_checked() && saved
        } else {
            world.shutdown_checked()
        }
    }
}

fn read_order(
    path: &Path,
    finished: impl Iterator<Item = ChunkPos>,
) -> Result<Vec<ChunkPos>, String> {
    let mut missing: HashSet<_> = finished.flat_map(|pos| around(pos, 1)).collect();
    let file = fs::read_to_string(path).map_err(|e| format!("reading {}: {e}", path.display()))?;
    let mut order = Vec::with_capacity(missing.len());
    for (index, line) in file.lines().enumerate() {
        let position = line.split_once(' ').and_then(|(x, z)| {
            Some(ChunkPos {
                x: x.parse().ok()?,
                z: z.parse().ok()?,
            })
        });
        let Some(pos) = position.filter(|pos| missing.remove(pos)) else {
            return Err(format!(
                "invalid or repeated chunk in {} at line {}",
                path.display(),
                index + 1
            ));
        };
        order.push(pos);
    }
    if !missing.is_empty() {
        return Err(format!(
            "{} is missing {} decoration steps",
            path.display(),
            missing.len()
        ));
    }
    Ok(order)
}

fn generate_in_order(
    world: &mut World,
    finished: impl Iterator<Item = ChunkPos> + Clone,
    order: Vec<ChunkPos>,
) -> Result<(), String> {
    let generator = world
        .staged
        .clone()
        .ok_or("ordered pregeneration requires a decorated world")?;
    let mut terrain = HashMap::new();
    let mut scratch = glowberry_terrain::Scratch::default();
    for &centre in &order {
        let mut neighbours = around(centre, 1);
        let mut region = std::array::from_fn(|_| {
            let pos = neighbours.next().unwrap();
            Some(terrain.remove(&pos).unwrap_or_else(|| {
                let mut chunk = generator.terrain(&mut scratch, pos);
                generator.begin_structures(pos, &mut chunk);
                Box::new(chunk)
            }))
        });
        generator.decorate(centre, &mut region, &|spots, _| {
            spots.into_iter().any(|at| {
                terrain
                    .get(&storage::spawner_chunk(at))
                    .is_some_and(|chunk| storage::cave_spider_spawner(chunk, at))
            })
        });
        terrain.extend(around(centre, 1).zip(region.into_iter().flatten()));
    }
    for pos in finished.clone() {
        let mut chunk = terrain
            .remove(&pos)
            .expect("the decoration order covers the sample");
        chunk.remember_support(pos, |other| terrain.get(&other).map(Box::as_ref));
        if let Some(saved) = &mut chunk.retained {
            storage::finish_ruins(pos, &mut saved.extra, |at, index| {
                let placed = terrain
                    .get(&at)
                    .map(Box::as_ref)
                    .or_else(|| world.chunks.get(&at))?;
                storage::ruin_height(&placed.retained.as_ref()?.extra, pos, index)
            });
        }
        storage::finish_generated_rooms(&mut chunk, |room, _| match room {
            storage::Room::Flagged { chunk, .. } => order.contains(&chunk),
            storage::Room::Mineshaft { at, .. } => terrain
                .get(&room.chunk())
                .map(Box::as_ref)
                .or_else(|| world.chunks.get(&room.chunk()))
                .is_some_and(|chunk| storage::cave_spider_spawner(chunk, at)),
        });
        if let Some(ticks) = &mut chunk.ticks {
            ticks.activate(world.time);
        }
        world.chunks.insert(pos, chunk);
        world.light.chunk_loaded(pos.x, pos.z);
    }
    drop(terrain);
    for pos in finished.clone() {
        world.finish_generated_shapes(pos);
    }
    world.light.drain(&mut Loaded(&mut world.chunks));
    world.light.drain(&mut Loaded(&mut world.chunks));
    for pos in finished {
        let chunk = world.chunks.get_mut(&pos).unwrap();
        let (mut entries, _) = storage::proto_entities(chunk, &world.mobs);
        if world.overworld.is_some() {
            entries.extend(world.generated_mobs(pos));
        }
        if !entries.is_empty() {
            save_entities(world, pos, entries, None);
        }
        world.finish_generated_chunk(pos);
    }
    // There is no next tick to settle light from the bonus chest's torches.
    world.light.drain(&mut Loaded(&mut world.chunks));
    Ok(())
}

fn save_entities(
    world: &World,
    pos: ChunkPos,
    entries: Vec<crate::entity::saved::StoredEntity>,
    extra: Option<std::sync::Arc<glowberry_nbt::Compound>>,
) {
    let write = EntityWrite {
        entries: entries
            .into_iter()
            .enumerate()
            .map(|(index, entry)| (index as i32, entry))
            .collect(),
        extra,
        mode: WriteMode::Whole,
    };
    // Nothing is simulated, so no entity can be in two places.
    world.save_entities(vec![(pos, write)], Vec::new());
}

const PREGEN_BENCH_USAGE: &str = "usage: glowberry pregen-bench [--dimension ID] [--seed N] [--threads N] [--warmup-blocks N] [--centre-x N] [--centre-z N] [--radius-blocks N] [--world DIR] [--keep-world] [--json] [--fingerprint | --record-reference FILE | --check-reference FILE]";

/// Full-server pregeneration benchmark (terrain, decoration, light, entity
/// saves, region compression, disk flush and shutdown). Verify both squares
/// after stopping the clock.
pub fn run_bench(
    base_config: &Config,
    mut args: impl Iterator<Item = String>,
) -> Result<(), String> {
    let mut dimension = Dimension::Overworld;
    let mut seed: i64 = 114_862_964_781_274_189;
    let mut threads: usize = base_config.worldgen_threads;
    let mut warmup_blocks: i32 = 512;
    let mut centre_x: i32 = 1_000_000;
    let mut centre_z: i32 = 1_000_000;
    let mut radius_blocks: i32 = 1024;
    let mut world_dir: Option<PathBuf> = None;
    let mut keep_world = false;
    let mut json = false;
    let mut gate = None;

    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--dimension" => {
                let id = args.next().ok_or("--dimension needs a dimension id")?;
                // Benchmarks only create temporary worlds and never read server settings.
                dimension = Dimension::ALL
                    .into_iter()
                    .find(|d| d.id() == id)
                    .ok_or_else(|| format!("unknown dimension {id}"))?;
            }
            "--seed" => {
                seed = args
                    .next()
                    .ok_or("--seed needs an integer")?
                    .parse()
                    .map_err(|e| format!("invalid --seed: {e}"))?;
            }
            "--threads" => {
                threads = args
                    .next()
                    .ok_or("--threads needs an integer")?
                    .parse()
                    .map_err(|e| format!("invalid --threads: {e}"))?;
                if !(1..=64).contains(&threads) {
                    return Err("--threads must be between 1 and 64".into());
                }
            }
            "--warmup-blocks" => {
                warmup_blocks = args
                    .next()
                    .ok_or("--warmup-blocks needs an integer")?
                    .parse()
                    .map_err(|e| format!("invalid --warmup-blocks: {e}"))?;
                if warmup_blocks < 0 {
                    return Err("--warmup-blocks must be >= 0".into());
                }
            }
            "--centre-x" => {
                centre_x = args
                    .next()
                    .ok_or("--centre-x needs an integer")?
                    .parse()
                    .map_err(|e| format!("invalid --centre-x: {e}"))?;
            }
            "--centre-z" => {
                centre_z = args
                    .next()
                    .ok_or("--centre-z needs an integer")?
                    .parse()
                    .map_err(|e| format!("invalid --centre-z: {e}"))?;
            }
            "--radius-blocks" => {
                radius_blocks = args
                    .next()
                    .ok_or("--radius-blocks needs an integer")?
                    .parse()
                    .map_err(|e| format!("invalid --radius-blocks: {e}"))?;
                if radius_blocks <= 0 {
                    return Err("--radius-blocks must be > 0".into());
                }
            }
            "--world" => {
                world_dir = Some(PathBuf::from(args.next().ok_or("--world needs a path")?));
            }
            "--keep-world" => keep_world = true,
            "--json" => json = true,
            "--fingerprint" | "--record-reference" | "--check-reference" => {
                if gate.is_some() {
                    return Err("choose only one fingerprint option".into());
                }
                gate = Some(fingerprint::Gate::parse(&arg, &mut args)?);
            }
            "-h" | "--help" => {
                println!("{PREGEN_BENCH_USAGE}");
                return Ok(());
            }
            other => return Err(format!("unknown option {other}\n{PREGEN_BENCH_USAGE}")),
        }
    }

    let mut workload = serde_json::json!({
        "seed": seed, "warmup_blocks": warmup_blocks,
        "centre_x": centre_x, "centre_z": centre_z,
        "radius_blocks": radius_blocks, "structures": true,
    });
    if dimension != Dimension::Overworld {
        workload["dimension"] = dimension.id().into();
    }
    if let Some(gate) = &gate {
        gate.validate(&workload)?;
    }
    let temp_dir = world_dir.unwrap_or_else(|| {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        std::env::temp_dir().join(format!(
            "glowberry-pregen-bench-{}-{nanos}",
            std::process::id()
        ))
    });
    fs::create_dir(&temp_dir)
        .map_err(|e| format!("creating fresh world {}: {e}", temp_dir.display()))?;

    let mut config = base_config.clone();
    config.world = temp_dir.clone();
    config.seed = Some(seed);
    config.worldgen_threads = threads;
    config.level_type = LevelType::Normal;
    config.generate_structures = true;

    let result = (|| -> Result<(), String> {
        let mut world =
            World::open_with_packs(&config, MobRegistry::vanilla(), &temp_dir.join("mods"))?;
        let shutdown = select_dimension(&mut world, dimension);
        let structures = world.state().generate_structures;
        let warmup = (warmup_blocks > 0).then(|| Square::new(dimension, 0, 0, warmup_blocks));
        let timed = Square::new(dimension, centre_x, centre_z, radius_blocks);

        // Always join the worker, including on an early load or flush error.
        // Otherwise it can keep writing while the trial directory is removed.
        let measurement = (|| -> Result<_, String> {
            if let Some(square) = warmup {
                square.generate(&mut world, Schedule::Live)?;
            }
            let bytes_before = dir_size(&temp_dir).map_err(|e| e.to_string())?;
            let writes_before = bytes_written();
            let cpu_before = bench::process_cpu_ms();
            let started = Instant::now();
            timing::start(started);
            timed.generate(&mut world, Schedule::Live)?;
            if timing::PROMOTION.depth() != 0
                || timing::WRITES.depth() != 0
                || timing::SAVES.depth() != 0
            {
                return Err("chunk queues did not drain at the timed flush".into());
            }
            Ok((bytes_before, writes_before, cpu_before, started))
        })();
        let rss_bytes = crate::rss_bytes().unwrap_or(0);
        let saved = shutdown(world);
        let end = Instant::now();
        let (bytes_before, writes_before, cpu_before, started) = measurement?;
        timing::stop(end);
        let elapsed_ms = (end - started).as_secs_f64() * 1e3;
        let cpu_ms = cpu_before
            .zip(bench::process_cpu_ms())
            .map(|(start, end)| (end - start).max(0.0));
        let written = writes_before
            .zip(bytes_written())
            .map(|(a, b)| b.saturating_sub(a));
        let peak_rss_bytes = bench::peak_rss_bytes().unwrap_or(rss_bytes);
        let stages = timing::report();
        let peaks = timing::peaks();
        if !saved {
            return Err("pregeneration IO failed, see the server log".into());
        }
        crate::memory::trim();
        let settled_rss_bytes = crate::rss_bytes().unwrap_or(rss_bytes);
        let growth = dir_size(&temp_dir)
            .map_err(|e| e.to_string())?
            .saturating_sub(bytes_before);
        let warmup_chunks = warmup.map_or(0, Square::chunks);
        let chunks = timed.chunks();
        let squares = warmup.into_iter().chain([timed]);
        let (hashes, check) = if let Some(gate) = &gate {
            // Both checks run even on a mismatch, so a broken build reports
            // which faults were visible in the measured world itself.
            let saved = fingerprint::verify(&temp_dir, threads, squares.clone());
            let ordered = verify_ordered(&config, squares);
            gate.compare(&workload, saved, ordered)
        } else {
            for square in squares {
                square.verify(&temp_dir, |_| Ok(()))?;
            }
            (serde_json::Value::Null, Ok(()))
        };
        let chunks_per_sec = chunks as f64 / (elapsed_ms / 1e3);
        if json {
            let out = serde_json::json!({
                "commit": option_env!("GLOWBERRY_REVISION"),
                "bytes_written": written,
                "stages": stages,
                "queue_peaks": peaks,
                "fingerprint": hashes,
                "correct": gate.as_ref().map(|_| check.is_ok()),
                "verification_error": check.as_ref().err(),
                "seed": seed,
                "threads": threads,
                "level_type": "minecraft:normal",
                "dimension": dimension.id(),
                "structures": structures,
                "warmup_blocks": warmup_blocks,
                "warmup_chunks": warmup_chunks,
                "centre_x": centre_x,
                "centre_z": centre_z,
                "radius_blocks": radius_blocks,
                "chunks": chunks,
                "elapsed_ms": elapsed_ms,
                "chunks_per_sec": chunks_per_sec,
                "timed_cpu_ms": cpu_ms,
                "rss_bytes": rss_bytes,
                "peak_rss_bytes": peak_rss_bytes,
                "settled_rss_bytes": settled_rss_bytes,
                "directory_growth_bytes": growth,
            });
            println!("{out}");
        } else {
            let cpu = cpu_ms.map_or_else(|| "unavailable".to_string(), |ms| format!("{ms:.1}ms"));
            println!(
                "pregen-bench level=minecraft:normal dimension={} structures={structures} threads={threads} seed={seed} warmup={warmup_chunks}ch chunks={chunks} elapsed={elapsed_ms:.1}ms rate={chunks_per_sec:.1}ch/s timed_cpu={cpu} peak_rss={:.1}MiB settled_rss={:.1}MiB directory_growth={:.2}MiB",
                dimension.id(),
                peak_rss_bytes as f64 / (1024.0 * 1024.0),
                settled_rss_bytes as f64 / (1024.0 * 1024.0),
                growth as f64 / (1024.0 * 1024.0),
            );
            println!("stages: {stages}");
            println!("peak queues: {peaks}");
            if gate.is_some() {
                println!("fingerprint: {hashes}");
            }
        }
        check
    })();

    if !keep_world {
        let _ = fs::remove_dir_all(&temp_dir);
    }
    result
}

fn verify_ordered(
    config: &Config,
    squares: impl Iterator<Item = Square> + Clone,
) -> Result<serde_json::Value, String> {
    let dir = tempfile::tempdir_in(&config.world).map_err(|e| e.to_string())?;
    let mut config = config.clone();
    config.world = dir.path().to_owned();
    let mut world =
        World::open_with_packs(&config, MobRegistry::vanilla(), &dir.path().join("mods"))?;
    let dimension = squares.clone().next().expect("the timed square").dimension;
    let shutdown = select_dimension(&mut world, dimension);
    let generated = squares
        .clone()
        .try_for_each(|square| square.generate(&mut world, Schedule::Ordered));
    let saved = shutdown(world);
    generated?;
    if !saved {
        return Err("ordered pregeneration IO failed, see the server log".into());
    }
    fingerprint::verify(dir.path(), config.worldgen_threads, squares)
}

enum Schedule {
    Live,
    Ordered,
}

#[derive(Clone, Copy)]
struct Square {
    dimension: Dimension,
    min_x: i32,
    min_z: i32,
    max_x: i32,
    max_z: i32,
}

impl Square {
    fn new(dimension: Dimension, x: i32, z: i32, radius: i32) -> Self {
        let (x, z, r) = (
            x.div_euclid(16),
            z.div_euclid(16),
            radius.div_euclid(16).max(1),
        );
        Self {
            dimension,
            min_x: x - r,
            min_z: z - r,
            max_x: x + r,
            max_z: z + r,
        }
    }

    /// Generate in a bounded row window, retaining the latest completed row
    /// until the next row finishes so lighting settles across every shared edge.
    fn generate(self, world: &mut World, schedule: Schedule) -> Result<(), String> {
        world.io.send(io::Request::Offline);
        const STRIP_ROWS: i32 = 8;
        let Self {
            min_x,
            min_z,
            max_x,
            max_z,
            ..
        } = self;
        match schedule {
            Schedule::Live => {
                world.io.send(io::Request::BenchmarkRows);
                world.chunks.limit_unloads(true);
                let mut next_z = min_z;
                let mut done_z = min_z;
                let mut unloaded_z = min_z;
                loop {
                    let end = (unloaded_z + STRIP_ROWS).min(max_z);
                    for z in next_z..end {
                        for x in min_x..max_x {
                            world.chunk(ChunkPos { x, z });
                        }
                    }
                    next_z = end;
                    if next_z == max_z && world.waiting_chunks() == 0 {
                        break;
                    }
                    let before = world.arrived_chunks();
                    let mut first = world.io.next_loaded();
                    if first.is_none() && world.waiting_chunks() > 0 {
                        first = timing::WAIT.measure(|| world.io.wait_loaded());
                    }
                    // Arrival bursts must not age scheduled work.
                    world.tick_with(world.time, |io| first.take().or_else(|| io.next_loaded()));
                    Self::save_arrivals(world)?;
                    // No player requests or view cancellations can interrupt a
                    // benchmark, so a working IO thread must deliver a chunk.
                    if world.waiting_chunks() > 0 && world.arrived_chunks() == before {
                        return Err("chunk IO stopped during pregeneration".into());
                    }
                    done_z = self.first_incomplete(done_z, next_z, &world.loading);
                    // Keep row `done_z - 1` loaded until row `done_z` is also
                    // promoted so lighting across every shared north/south face
                    // settles before unloading.
                    if done_z >= unloaded_z + 2 {
                        let keep_from = done_z - 1;
                        world.unload_unless(|pos| pos.z >= keep_from);
                        unloaded_z = keep_from;
                    }
                }
            }
            Schedule::Ordered => {
                let mut z = min_z;
                while z < max_z {
                    let z_end = (z + STRIP_ROWS).min(max_z);
                    // Bound the reorder buffer even when an early dependency
                    // finishes last. The whole strip shares one live world.
                    const WIDTH: i32 = 8;
                    for x in (min_x..max_x).step_by(WIDTH as usize) {
                        let end = (x + WIDTH).min(max_x);
                        let batch =
                            (z..z_end).flat_map(|z| (x..end).map(move |x| ChunkPos { x, z }));
                        Self::ordered_batch(world, batch)?;
                    }
                    // Keep the last row of this strip loaded while the next strip lights
                    // across the shared border, and unload everything north of it to save.
                    let keep_from = z_end - 1;
                    world.unload_unless(|pos| pos.z >= keep_from);
                    z = z_end;
                }
            }
        }
        world.unload_unless(|_| false);
        world.chunks.limit_unloads(false);
        timing::FLUSH
            .measure(|| world.flush_save().recv())
            .map_err(|_| "chunk IO stopped before flush".to_string())?
            .then_some(())
            .ok_or_else(|| "could not flush generated chunks".to_string())
    }

    /// Later rows can arrive first. Only advance past a contiguous prefix.
    fn first_incomplete(self, from: i32, end: i32, waiting: &HashSet<ChunkPos>) -> i32 {
        (from..end)
            .find(|&z| (self.min_x..self.max_x).any(|x| waiting.contains(&ChunkPos { x, z })))
            .unwrap_or(end)
    }

    fn ordered_batch(
        world: &mut World,
        mut order: impl DoubleEndedIterator<Item = ChunkPos> + Clone,
    ) -> Result<(), String> {
        // The pipeline pops pending centres from the back.
        world.loading.extend(order.clone());
        world
            .io
            .send(io::Request::OrderedBatch(order.clone().rev().collect()));
        let mut ready = HashMap::new();
        while world.waiting_chunks() > 0 {
            let before = world.arrived_chunks();
            // Keep tick delays fixed while waiting for the next position.
            world.tick_with(world.time, |io| {
                let wanted = order.next()?;
                while !ready.contains_key(&wanted) {
                    let loaded = io.wait_loaded()?;
                    let pos = match &loaded {
                        io::Loaded::Chunk { pos, .. } | io::Loaded::Failed(pos) => *pos,
                        _ => unreachable!("only chunk requests during pregeneration"),
                    };
                    ready.insert(pos, loaded);
                }
                take_ordered(&mut ready, wanted)
            });
            if world.arrived_chunks() == before {
                return Err("chunk IO stopped before ordered promotion".into());
            }
            Self::save_arrivals(world)?;
        }
        Ok(())
    }

    fn save_arrivals(world: &mut World) -> Result<(), String> {
        if world.chunks.failed() != 0 {
            return Err("could not load a pregeneration chunk".into());
        }
        for (pos, read) in world.entity_reads() {
            let read = read.map_err(|()| format!("could not load entities at {pos:?}"))?;
            save_entities(world, pos, read.entries, read.extra);
        }
        Ok(())
    }

    fn chunks(self) -> usize {
        (self.max_x - self.min_x) as usize * (self.max_z - self.min_z) as usize
    }

    fn verify(
        self,
        world: &Path,
        mut visit: impl FnMut(glowberry_anvil::ChunkData) -> Result<(), String>,
    ) -> Result<(), String> {
        let mut regions = glowberry_anvil::RegionStorage::new(
            self.dimension.folder(world).join("region"),
            glowberry_anvil::Compression::default(),
            4,
        );
        for z in self.min_z..self.max_z {
            for x in self.min_x..self.max_x {
                let bytes = regions
                    .read(x, z)
                    .map_err(|e| format!("reading ({x}, {z}): {e}"))?
                    .ok_or_else(|| format!("missing saved chunk ({x}, {z})"))?;
                let data = storage::read_data(&bytes)?;
                if (data.x, data.z) != (x, z) || &*data.status != "minecraft:full" {
                    return Err(format!(
                        "expected a full chunk at ({x}, {z}), got {} at ({}, {})",
                        data.status, data.x, data.z
                    ));
                }
                if !data.light_on || data.sections.iter().any(|s| s.noise_biomes.is_some()) {
                    return Err(format!(
                        "unfinished lighting or leftover noise_biomes at ({}, {})",
                        data.x, data.z
                    ));
                }
                if data.extra.contains("entities") {
                    return Err(format!(
                        "leftover protochunk entities at ({}, {})",
                        data.x, data.z
                    ));
                }
                visit(data)?;
            }
        }
        Ok(())
    }
}

// Bytes accepted by write syscalls, including rewrites and cached writes.
fn bytes_written() -> Option<u64> {
    fs::read_to_string("/proc/self/io")
        .ok()?
        .lines()
        .find_map(|line| line.strip_prefix("wchar: ")?.parse().ok())
}

fn dir_size(path: &Path) -> std::io::Result<u64> {
    let mut total = 0;
    for entry in fs::read_dir(path)? {
        let entry = entry?;
        let meta = entry.metadata()?;
        total += if meta.is_dir() {
            dir_size(&entry.path())?
        } else {
            meta.len()
        };
    }
    Ok(total)
}

/// The game normally receives chunks in handoff order. The ordered pass can
/// promote one ahead of a neighbour the pipeline already handed to us.
fn take_ordered(ready: &mut HashMap<ChunkPos, io::Loaded>, at: ChunkPos) -> Option<io::Loaded> {
    let mut arrival = ready.remove(&at)?;
    if !ready.is_empty()
        && let io::Loaded::Chunk { chunk, .. } = &mut arrival
    {
        chunk.remember_support(at, |other| match ready.get(&other) {
            Some(io::Loaded::Chunk { chunk, .. }) => Some(chunk),
            _ => None,
        });
    }
    Some(arrival)
}

#[cfg(test)]
mod tests {
    use super::*;
    use glowberry_block_updates::scheduled::TickStorage;

    #[test]
    fn ordered_spawn_has_a_lit_bonus_chest() {
        use glowberry_data::block;

        let root = tempfile::tempdir().unwrap();
        let mut world = World::open(&Config {
            world: root.path().to_owned(),
            seed: Some(42),
            level_type: LevelType::Flat,
            generate_structures: true,
            bonus_chest: true,
            inline_io: true,
            ..Config::default()
        })
        .unwrap();
        let pos = world.state().bonus_chest.unwrap();
        generate_in_order(&mut world, std::iter::once(pos), around(pos, 1).collect()).unwrap();
        let chunk = &world.chunks[&pos];
        let mut chests = Vec::new();
        chunk.block_positions(pos, block::CHEST.block(), |at| chests.push(at));
        assert_eq!(chests.len(), 1);
        assert_eq!(world.block_light(chests[0]), 13);
        world.shutdown();
    }

    #[test]
    fn generated_tick_queues_match_vanilla() {
        check_tick_queues(
            "GLOWBERRY_GENERATED_TICKS",
            -7201781277196754223,
            false,
            ChunkPos { x: 0, z: 0 },
        );
    }

    #[test]
    fn ruin_tick_queues_match_vanilla() {
        check_tick_queues("GLOWBERRY_RUIN_TICKS", 42, true, ChunkPos { x: 31, z: -79 });
    }

    fn check_tick_queues(variable: &str, seed: i64, generate_structures: bool, centre: ChunkPos) {
        let Some(dir) = std::env::var_os(variable) else {
            return;
        };
        let dir = Path::new(&dir);
        let root = tempfile::tempdir().unwrap();
        let mut world = World::open(&Config {
            world: root.path().to_owned(),
            seed: Some(seed),
            generate_structures,
            inline_io: true,
            ..Config::default()
        })
        .unwrap();
        let positions = around(centre, 6);
        let order = read_order(&dir.join("decoration-order.txt"), positions.clone()).unwrap();
        generate_in_order(&mut world, positions, order).unwrap();

        let mut regions = glowberry_anvil::RegionStorage::new(
            dir.join("world/dimensions/minecraft/overworld/region"),
            glowberry_anvil::Compression::default(),
            4,
        );
        // One ring for shape updates and one for their neighbours.
        for pos in around(centre, 4) {
            let bytes = regions.read(pos.x, pos.z).unwrap().unwrap();
            let expected = storage::read_data(&bytes).unwrap();
            let actual = storage::save(pos, &world.chunks[&pos], world.time);
            for key in ["block_ticks", "fluid_ticks"] {
                assert_eq!(
                    actual.extra.list(key).unwrap_or_default(),
                    expected.extra.list(key).unwrap_or_default(),
                    "{key} at {pos:?}"
                );
            }
        }
    }

    #[test]
    fn a_delayed_first_row_holds_back_the_window() {
        let square = Square::new(Dimension::Overworld, 0, 0, 80);
        let mut waiting = HashSet::from([ChunkPos { x: 4, z: -5 }, ChunkPos { x: -5, z: 1 }]);
        assert_eq!(square.first_incomplete(-5, 3, &waiting), -5);
        waiting.remove(&ChunkPos { x: 4, z: -5 });
        assert_eq!(square.first_incomplete(-5, 3, &waiting), 1);
        waiting.clear();
        assert_eq!(square.first_incomplete(1, 5, &waiting), 5);
    }

    #[test]
    fn arrivals_do_not_age_ticks_on_either_side_of_the_window_size() {
        use crate::world::scheduled::Kind;
        use glowberry_data::block;
        use glowberry_protocol::packets::block::BlockPos;

        for radius in [48, 80] {
            let root = tempfile::tempdir().unwrap();
            let config = Config {
                level_type: LevelType::Flat,
                world: root.path().to_owned(),
                ..Config::default()
            };
            let mut world =
                World::open_with_packs(&config, MobRegistry::vanilla(), &root.path().join("mods"))
                    .unwrap();
            let square = Square::new(Dimension::Overworld, 0, 0, radius);
            let at = ChunkPos {
                x: square.min_x,
                z: square.min_z,
            };
            world.chunk(at);
            world.wait_for_chunks();
            let pos = BlockPos::new(at.x * 16, 0, at.z * 16);
            world.schedule_block_tick(pos, block::STONE.block(), 37);
            world.schedule_tick(Kind::Fluid, pos, block::WATER.data().fluid.kind().0, 19, 0);
            let start = world.time;
            square.generate(&mut world, Schedule::Live).unwrap();
            assert_eq!(world.time, start);
            assert_eq!(world.io.copy_bytes(), 0);
            assert!(world.shutdown_checked());
            square
                .verify(root.path(), |chunk| {
                    if (chunk.x, chunk.z) == (at.x, at.z) {
                        for (key, delay) in [("block_ticks", 37), ("fluid_ticks", 19)] {
                            let tick = chunk.extra.list(key).unwrap()[0].as_compound().unwrap();
                            assert_eq!(tick.int("t"), Some(delay));
                        }
                    }
                    Ok(())
                })
                .unwrap();
        }
    }

    #[test]
    fn saved_generation_matches_across_worker_counts() {
        compare_workers(Dimension::Overworld);
    }

    #[test]
    fn saved_end_matches_across_worker_counts() {
        compare_workers(Dimension::End);
    }

    fn compare_workers(dimension: Dimension) {
        let squares = [
            Square::new(dimension, 0, 0, 16),
            Square::new(dimension, 1_000_000, 1_000_000, 16),
        ];
        let generate = |threads| {
            let root =
                std::env::temp_dir().join(format!("glowberry-pregen-{}", uuid::Uuid::new_v4()));
            let config = Config {
                level_type: LevelType::Normal,
                seed: Some(114_862_964_781_274_189),
                generate_structures: true,
                worldgen_threads: threads,
                world: root.clone(),
                ..Config::default()
            };
            let mut world =
                World::open_with_packs(&config, MobRegistry::vanilla(), &root.join("mods"))
                    .unwrap();
            let shutdown = select_dimension(&mut world, dimension);
            for square in squares {
                square.generate(&mut world, Schedule::Live).unwrap();
            }
            // A flush must include the dirty margin as well as the full square.
            let regions = || {
                fs::read_dir(dimension.folder(&root).join("region"))
                    .unwrap()
                    .map(|entry| {
                        let file = entry.unwrap().path();
                        // Closing a region pads its last sector with zeroes.
                        let mut bytes = fs::read(&file).unwrap();
                        bytes.resize(
                            bytes
                                .len()
                                .next_multiple_of(glowberry_anvil::region::SECTOR),
                            0,
                        );
                        (file, bytes)
                    })
                    .collect::<HashMap<_, _>>()
            };
            let flushed = regions();
            assert!(shutdown(world));
            assert!(
                regions() == flushed,
                "shutdown rewrote a region after flush"
            );
            let saved = fingerprint::verify(&root, threads, squares.into_iter());
            let ordered = verify_ordered(&config, squares.into_iter());
            let (hashes, check) =
                fingerprint::Gate::Report.compare(&serde_json::Value::Null, saved, ordered);
            check.unwrap();
            fs::remove_dir_all(root).unwrap();
            hashes
        };
        assert_eq!(generate(1), generate(4));
    }

    #[test]
    fn failed_region_write_survives_unload_and_flush() {
        let root = std::env::temp_dir().join(format!("glowberry-pregen-{}", uuid::Uuid::new_v4()));
        let config = Config {
            level_type: LevelType::Flat,
            // No neighbouring starts may write the region before we block it.
            generate_structures: false,
            world: root.clone(),
            ..Config::default()
        };
        let mut world =
            World::open_with_packs(&config, MobRegistry::vanilla(), &root.join("mods")).unwrap();
        world.chunk(ChunkPos { x: 0, z: 0 });
        world.wait_for_chunks();
        // The read succeeded. Block only the region file the save must create.
        let region = Dimension::Overworld.folder(&root).join("region");
        fs::create_dir_all(region.join("r.0.0.mca")).unwrap();
        world.unload_unless(|_| false);
        world.flush_save().recv().unwrap();
        assert!(!world.shutdown_checked());
        assert!(
            Square::new(Dimension::Overworld, 0, 0, 16)
                .verify(&root, |_| Ok(()))
                .is_err()
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn ordered_promotion_finds_a_wall_still_in_the_arrival_queue() {
        use crate::{block_entity::LocalPos, world::chunk::Chunk};
        use glowberry_data::block;
        use glowberry_protocol::packets::block::BlockPos;

        // On seed -7201781277196754223 the east wall can arrive first.
        let pos = BlockPos::new(-17, -14, -80);
        let at = ChunkPos::of_block(pos);
        let east = ChunkPos { x: at.x + 1, ..at };
        let vein = block::SCULK_VEIN.with_str("east", "true").unwrap();
        let mut growth = Chunk::empty();
        growth.freeze_worldgen_heightmaps();
        growth.set_block(15, pos.y, 0, vein);
        growth
            .generation
            .as_mut()
            .unwrap()
            .post_processing
            .push(LocalPos::from_block(pos).unwrap());
        let mut wall = Chunk::empty();
        wall.set_block(0, pos.y, 0, block::DEEPSLATE);
        let mut ready = [(at, growth), (east, wall)]
            .map(|(pos, chunk)| {
                (
                    pos,
                    io::Loaded::Chunk {
                        pos,
                        chunk: Box::new(chunk),
                        entities: Ok(None),
                        arrival: io::Arrival::Decorated,
                    },
                )
            })
            .into();
        let Some(io::Loaded::Chunk { chunk, .. }) = take_ordered(&mut ready, at) else {
            panic!("missing marked chunk");
        };
        crate::world::tests::scratch_world("ordered-wall", |world| {
            world.chunks.insert(at, chunk);
            world.finish_generated_shapes(at);
            assert_eq!(world.block(pos), vein);
        });
    }
}
