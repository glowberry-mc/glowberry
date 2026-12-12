//! Offline pregeneration for worlddiff through tickets or a recorded decoration order.

use std::{
    collections::{HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};

use super::{
    ChunkPos, Dimension, Loaded, World, bench, entity_storage::EntityWrite, pipeline::around,
    storage,
};
use crate::config::Config;

pub fn run(config: &Config, args: impl Iterator<Item = String>) -> Result<(), String> {
    let mut args: Vec<_> = args.collect();
    let usage = "usage: glowberry pregen <min-x> <min-z> <max-x> <max-z> [--reverse | --decoration-order FILE] [--dimension ID]";
    let dimension = match args.iter().position(|arg| arg == "--dimension") {
        Some(index) if index + 1 < args.len() => {
            let id: Vec<_> = args.drain(index..index + 2).collect();
            Dimension::from_id(&id[1]).ok_or_else(|| format!("unknown dimension {}", id[1]))?
        }
        Some(_) => return Err(usage.into()),
        None => Dimension::Overworld,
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
    let mut world = World::open(config)?;
    // The overworld keeps the level's files, so it stays open and stops last.
    let mut overworld = None;
    if dimension != Dimension::Overworld {
        let mut other = world.open_dimension(dimension);
        world.hand_over(&mut other);
        overworld = Some(std::mem::replace(&mut world, other));
    }
    let shutdown = |mut world: World| {
        if let Some(mut overworld) = overworld {
            world.hand_over(&mut overworld);
            world.shutdown();
            overworld.shutdown();
        } else {
            world.shutdown();
        }
    };
    if let Some(order) = order {
        generate_in_order(&mut world, positions, order)?;
        shutdown(world);
        return Ok(());
    }
    if reverse {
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
    shutdown(world);
    if failed > 0 {
        return Err(format!("could not load {failed} chunks"));
    }
    Ok(())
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
        .ok_or("ordered pregeneration requires a normal world")?;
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
        storage::finish_generating(world.chunks.get_mut(&pos).unwrap());
    }
    Ok(())
}

fn save_entities(
    world: &World,
    pos: ChunkPos,
    entries: Vec<crate::entity::saved::StoredEntity>,
    extra: Option<std::sync::Arc<glowberry_nbt::Compound>>,
) {
    world.save_entities(
        pos,
        EntityWrite {
            entries: entries
                .into_iter()
                .enumerate()
                .map(|(index, entry)| (index as i32, entry))
                .collect(),
            extra,
            append: false,
        },
    );
}

const PREGEN_BENCH_USAGE: &str = "usage: glowberry pregen-bench [--seed N] [--threads N] [--warmup-blocks N] [--centre-x N] [--centre-z N] [--radius-blocks N] [--world DIR] [--keep-world] [--json]";

/// Full-server pregeneration benchmark (terrain, decoration, light, entity
/// saves, region compression and disk flush) following the published
/// warm-up + off-origin square methodology.
pub fn run_bench(
    base_config: &Config,
    mut args: impl Iterator<Item = String>,
) -> Result<(), String> {
    let mut seed: i64 = 114_862_964_781_274_189;
    let mut threads: usize = base_config.worldgen_threads;
    let mut warmup_blocks: i32 = 512;
    let mut centre_x: i32 = 1_000_000;
    let mut centre_z: i32 = 1_000_000;
    let mut radius_blocks: i32 = 1024;
    let mut world_dir: Option<PathBuf> = None;
    let mut keep_world = false;
    let mut json = false;

    while let Some(arg) = args.next() {
        match arg.as_str() {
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
                if threads == 0 {
                    return Err("--threads must be at least 1".into());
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
            "-h" | "--help" => {
                println!("{PREGEN_BENCH_USAGE}");
                return Ok(());
            }
            other => return Err(format!("unknown option {other}\n{PREGEN_BENCH_USAGE}")),
        }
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

    let result = (|| -> Result<(), String> {
        let mut world = World::open(&config)?;

        let warmup_chunks = if warmup_blocks > 0 {
            let r = warmup_blocks.div_euclid(16).max(1);
            let count = pregen_square(&mut world, -r, -r, r, r)?;
            world.unload_unless(|_| false);
            let _ = world.flush_save().recv();
            count
        } else {
            0
        };

        let bytes_before = dir_size(&temp_dir);
        let cx = centre_x.div_euclid(16);
        let cz = centre_z.div_euclid(16);
        let r = radius_blocks.div_euclid(16).max(1);

        let cpu_before = bench::process_cpu_ms().unwrap_or(0.0);
        let started = Instant::now();
        let chunks = pregen_square(&mut world, cx - r, cz - r, cx + r, cz + r)?;
        world.unload_unless(|_| false);
        let _ = world.flush_save().recv();
        let elapsed_ms = started.elapsed().as_secs_f64() * 1e3;
        let cpu_ms = (bench::process_cpu_ms().unwrap_or(cpu_before) - cpu_before).max(0.0);

        let failed = world.chunks.failed();
        let rss_bytes = crate::rss_bytes().unwrap_or(0);
        let peak_rss_bytes = bench::peak_rss_bytes().unwrap_or(rss_bytes);
        world.shutdown();
        crate::memory::trim();
        let settled_rss_bytes = crate::rss_bytes().unwrap_or(rss_bytes);
        let bytes_written = dir_size(&temp_dir).saturating_sub(bytes_before);

        if failed > 0 {
            return Err(format!("could not load {failed} chunks"));
        }

        let chunks_per_sec = chunks as f64 / (elapsed_ms / 1e3);
        if json {
            let out = serde_json::json!({
                "seed": seed,
                "threads": threads,
                "warmup_blocks": warmup_blocks,
                "warmup_chunks": warmup_chunks,
                "centre_x": centre_x,
                "centre_z": centre_z,
                "radius_blocks": radius_blocks,
                "chunks": chunks,
                "elapsed_ms": elapsed_ms,
                "chunks_per_sec": chunks_per_sec,
                "cpu_ms": cpu_ms,
                "rss_bytes": rss_bytes,
                "peak_rss_bytes": peak_rss_bytes,
                "settled_rss_bytes": settled_rss_bytes,
                "bytes_written": bytes_written,
            });
            println!("{out}");
        } else {
            println!(
                "pregen-bench threads={threads} seed={seed} warmup={warmup_chunks}ch chunks={chunks} elapsed={elapsed_ms:.1}ms rate={chunks_per_sec:.1}ch/s cpu={cpu_ms:.1}ms peak_rss={:.1}MiB settled_rss={:.1}MiB written={:.2}MiB",
                peak_rss_bytes as f64 / (1024.0 * 1024.0),
                settled_rss_bytes as f64 / (1024.0 * 1024.0),
                bytes_written as f64 / (1024.0 * 1024.0),
            );
        }
        Ok(())
    })();

    if !keep_world {
        let _ = fs::remove_dir_all(&temp_dir);
    }
    result
}

/// Generates `[min_x..max_x) x [min_z..max_z)` in horizontal strips, unloading
/// finished rows once their southern neighbours have arrived so large squares
/// stay bounded in RAM while saving and compressing in parallel.
fn pregen_square(
    world: &mut World,
    min_x: i32,
    min_z: i32,
    max_x: i32,
    max_z: i32,
) -> Result<usize, String> {
    const STRIP_ROWS: i32 = 8;
    let total = ((max_x - min_x) as usize) * ((max_z - min_z) as usize);
    let mut z = min_z;
    while z < max_z {
        let z_end = (z + STRIP_ROWS).min(max_z);
        for cz in z..z_end {
            for cx in min_x..max_x {
                world.chunk(ChunkPos { x: cx, z: cz });
            }
        }
        while world.waiting_chunks() > 0 {
            let before = world.arrived_chunks();
            world.tick();
            for (pos, read) in world.entity_reads() {
                if let Ok(read) = read {
                    save_entities(world, pos, read.entries, read.extra);
                }
            }
            if world.waiting_chunks() > 0 && world.arrived_chunks() == before {
                thread::sleep(Duration::from_millis(1));
            }
        }
        // Keep the last row of this strip loaded while the next strip lights
        // across the shared border, and unload everything north of it to save.
        let keep_from = z_end - 1;
        world.unload_unless(|pos| pos.z >= keep_from);
        z = z_end;
    }
    Ok(total)
}

fn dir_size(path: &Path) -> u64 {
    let Ok(entries) = fs::read_dir(path) else {
        return 0;
    };
    let mut total = 0u64;
    for entry in entries.flatten() {
        let p = entry.path();
        if let Ok(meta) = entry.metadata() {
            if meta.is_dir() {
                total += dir_size(&p);
            } else {
                total += meta.len();
            }
        }
    }
    total
}
