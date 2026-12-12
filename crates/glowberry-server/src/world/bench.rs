//! Repeatable in-memory Overworld generation benchmark and golden-hash verifier.
//!
//! Runs the server's real generation stages (terrain, carvers, structures,
//! features, post-processing shapes, light and chunk-generation animal
//! population) without disk saves, networking or rendering. Content images
//! are opened before timing starts.

use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    sync::{Arc, mpsc::channel},
    time::Instant,
};

use glowberry_light::Channel;
use glowberry_nbt::{Compound, Tag};
use sha2::{Digest, Sha256};

use super::{
    Chunk, ChunkPos, Loaded, View, World,
    generation::{Overworld, Pool, Staged},
    io::Request,
    pipeline::{Pipeline, Stored, around},
    storage,
};
use crate::config::Config;

const USAGE: &str = "usage: glowberry worldgen-bench [--seed N] [--radius N] [--mode single|multi] [--threads N] [--no-structures] [--stages] [--hash] [--verify-hash HEX] [--json]";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Single,
    Multi,
}

struct Options {
    seed: i64,
    radius: i32,
    mode: Mode,
    threads: usize,
    structures: bool,
    stages: bool,
    hash: bool,
    verify_hash: Option<String>,
    json: bool,
}

#[derive(Default)]
struct StageTimers {
    terrain_ns: u64,
    terrain_chunks: usize,
    begin_structures_ns: u64,
    decorate_ns: u64,
    decorate_chunks: usize,
    shapes_ns: u64,
    light_ns: u64,
    populate_ns: u64,
}

struct Hashes {
    blocks: String,
    biomes: String,
    heightmaps: String,
    block_entities: String,
    light: String,
    all: String,
}

pub fn run(config: &Config, mut args: impl Iterator<Item = String>) -> Result<(), String> {
    let mut opts = Options {
        seed: 42,
        radius: 7,
        mode: Mode::Single,
        threads: config.worldgen_threads,
        structures: true,
        stages: false,
        hash: false,
        verify_hash: None,
        json: false,
    };
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--seed" => {
                opts.seed = args
                    .next()
                    .ok_or("--seed needs an integer")?
                    .parse()
                    .map_err(|e| format!("invalid --seed: {e}"))?;
            }
            "--radius" => {
                opts.radius = args
                    .next()
                    .ok_or("--radius needs an integer")?
                    .parse()
                    .map_err(|e| format!("invalid --radius: {e}"))?;
                if !(0..=32).contains(&opts.radius) {
                    return Err("--radius must be between 0 and 32".into());
                }
            }
            "--mode" => {
                opts.mode = match args.next().as_deref() {
                    Some("single") => Mode::Single,
                    Some("multi") => Mode::Multi,
                    _ => return Err("--mode needs single or multi".into()),
                };
            }
            "--threads" => {
                opts.threads = args
                    .next()
                    .ok_or("--threads needs an integer")?
                    .parse()
                    .map_err(|e| format!("invalid --threads: {e}"))?;
                if opts.threads == 0 {
                    return Err("--threads must be at least 1".into());
                }
            }
            "--no-structures" => opts.structures = false,
            "--stages" => opts.stages = true,
            "--hash" => opts.hash = true,
            "--verify-hash" => {
                opts.verify_hash = Some(args.next().ok_or("--verify-hash needs a hex hash")?);
                opts.hash = true;
            }
            "--json" => opts.json = true,
            "-h" | "--help" => {
                println!("{USAGE}");
                return Ok(());
            }
            other => return Err(format!("unknown option {other}\n{USAGE}")),
        }
    }

    let order = from_centre(opts.radius);
    let first_radius = opts.radius.min(2);
    let first_count = ((2 * first_radius + 1) * (2 * first_radius + 1)) as usize;

    let init_started = Instant::now();
    let overworld = Arc::new(Overworld::new(opts.seed, opts.structures));
    let mut world = World::in_memory_overworld(overworld.clone(), opts.seed, opts.structures);
    let init_ms = init_started.elapsed().as_secs_f64() * 1e3;

    let (first_ms, all_ms, stages, partial_heap_bytes) = match opts.mode {
        Mode::Single => run_single(&overworld, &mut world, &order, first_count),
        Mode::Multi => run_multi(
            &overworld,
            &mut world,
            &order,
            opts.radius,
            first_radius,
            opts.threads,
        ),
    };

    let chunk_heap_bytes: usize = order.iter().map(|pos| world.chunks[pos].heap_bytes()).sum();
    let rss_bytes = crate::rss_bytes().unwrap_or(0);
    let peak_rss_bytes = peak_rss_bytes().unwrap_or(rss_bytes);

    let hashes = opts.hash.then(|| hash_world(&world, opts.radius));
    if let (Some(expected), Some(actual)) = (&opts.verify_hash, &hashes)
        && actual.all != *expected
    {
        return Err(format!(
            "golden hash mismatch: expected {expected}, got {} (blocks={} biomes={} heightmaps={} block_entities={} light={})",
            actual.all,
            actual.blocks,
            actual.biomes,
            actual.heightmaps,
            actual.block_entities,
            actual.light
        ));
    }

    if opts.json {
        let mut out = serde_json::json!({
            "mode": match opts.mode { Mode::Single => "single", Mode::Multi => "multi" },
            "threads": match opts.mode { Mode::Single => 1, Mode::Multi => opts.threads },
            "seed": opts.seed,
            "radius": opts.radius,
            "chunks": order.len(),
            "first_chunks": first_count,
            "structures": opts.structures,
            "init_ms": init_ms,
            "first_ms": first_ms,
            "all_ms": all_ms,
            "rss_bytes": rss_bytes,
            "peak_rss_bytes": peak_rss_bytes,
            "chunk_heap_bytes": chunk_heap_bytes,
            "partial_heap_bytes": partial_heap_bytes,
        });
        if opts.stages {
            out["stages"] = serde_json::json!({
                "terrain_ms": stages.terrain_ns as f64 / 1e6,
                "terrain_chunks": stages.terrain_chunks,
                "begin_structures_ms": stages.begin_structures_ns as f64 / 1e6,
                "decorate_ms": stages.decorate_ns as f64 / 1e6,
                "decorate_chunks": stages.decorate_chunks,
                "shapes_ms": stages.shapes_ns as f64 / 1e6,
                "light_ms": stages.light_ns as f64 / 1e6,
                "populate_ms": stages.populate_ns as f64 / 1e6,
            });
        }
        if let Some(hashes) = &hashes {
            out["hashes"] = serde_json::json!({
                "all": hashes.all,
                "blocks": hashes.blocks,
                "biomes": hashes.biomes,
                "heightmaps": hashes.heightmaps,
                "block_entities": hashes.block_entities,
                "light": hashes.light,
            });
        }
        println!("{out}");
    } else {
        println!(
            "mode={} threads={} seed={} chunks={} init={init_ms:.2}ms first_{first_count}={first_ms:.2}ms all_{}={all_ms:.2}ms rss={:.1}MiB peak_rss={:.1}MiB chunk_heap={:.1}MiB",
            match opts.mode {
                Mode::Single => "single",
                Mode::Multi => "multi",
            },
            match opts.mode {
                Mode::Single => 1,
                Mode::Multi => opts.threads,
            },
            opts.seed,
            order.len(),
            order.len(),
            rss_bytes as f64 / (1024.0 * 1024.0),
            peak_rss_bytes as f64 / (1024.0 * 1024.0),
            chunk_heap_bytes as f64 / (1024.0 * 1024.0),
        );
        if opts.stages {
            println!(
                "stages: terrain={:.2}ms ({} chunks) begin_structures={:.2}ms decorate={:.2}ms ({} chunks) shapes={:.2}ms light={:.2}ms populate={:.2}ms",
                stages.terrain_ns as f64 / 1e6,
                stages.terrain_chunks,
                stages.begin_structures_ns as f64 / 1e6,
                stages.decorate_ns as f64 / 1e6,
                stages.decorate_chunks,
                stages.shapes_ns as f64 / 1e6,
                stages.light_ns as f64 / 1e6,
                stages.populate_ns as f64 / 1e6,
            );
        }
        if let Some(hashes) = &hashes {
            println!(
                "hash: all={} blocks={} biomes={} heightmaps={} block_entities={} light={}",
                hashes.all,
                hashes.blocks,
                hashes.biomes,
                hashes.heightmaps,
                hashes.block_entities,
                hashes.light,
            );
        }
    }
    Ok(())
}

/// Concentric squares from `(0, 0)` outward, matching `fromCentre(radius)`.
fn from_centre(radius: i32) -> Vec<ChunkPos> {
    let side = (2 * radius + 1) as usize;
    let mut out = Vec::with_capacity(side * side);
    for r in 0..=radius {
        for z in -r..=r {
            for x in -r..=r {
                if x.abs().max(z.abs()) == r {
                    out.push(ChunkPos { x, z });
                }
            }
        }
    }
    out
}

fn run_single(
    overworld: &Overworld,
    world: &mut World,
    order: &[ChunkPos],
    first_count: usize,
) -> (f64, f64, StageTimers, usize) {
    let mut partials: HashMap<ChunkPos, Box<Chunk>> = HashMap::new();
    let mut decorated: HashSet<ChunkPos> = HashSet::new();
    let spawners: RefCell<HashSet<[i32; 3]>> = RefCell::new(HashSet::new());
    let mut scratch = glowberry_terrain::Scratch::default();
    let mut stages = StageTimers::default();

    let started = Instant::now();
    let mut first_ms = 0.0;

    for (index, &at) in order.iter().enumerate() {
        for centre in around(at, 1) {
            if world.chunks.contains_key(&centre) || !decorated.insert(centre) {
                continue;
            }
            let mut neighbours = around(centre, 1);
            let mut region = std::array::from_fn(|_| {
                let pos = neighbours.next().unwrap();
                if world.chunks.contains_key(&pos) {
                    return None;
                }
                Some(partials.remove(&pos).unwrap_or_else(|| {
                    let t0 = Instant::now();
                    let mut chunk = overworld.terrain(&mut scratch, pos);
                    stages.terrain_ns += t0.elapsed().as_nanos() as u64;
                    stages.terrain_chunks += 1;

                    let t1 = Instant::now();
                    overworld.begin_structures(pos, &mut chunk);
                    stages.begin_structures_ns += t1.elapsed().as_nanos() as u64;
                    Box::new(chunk)
                }))
            });
            let t2 = Instant::now();
            let decoration = overworld.decorate(centre, &mut region, &|spots, claim| {
                let mut spawners = spawners.borrow_mut();
                if spots.iter().any(|p| spawners.contains(p)) {
                    return true;
                }
                spawners.extend(claim);
                false
            });
            stages.decorate_ns += t2.elapsed().as_nanos() as u64;
            stages.decorate_chunks += 1;
            spawners.borrow_mut().extend(decoration.cave_spawners);
            for (pos, chunk) in around(centre, 1).zip(region) {
                if let Some(chunk) = chunk {
                    partials.insert(pos, chunk);
                }
            }
        }
        decorated.remove(&at);
        let chunk = partials.remove(&at).expect("requested terrain generated");
        promote_chunk(world, at, chunk, &mut stages);
        if index + 1 == first_count {
            first_ms = started.elapsed().as_secs_f64() * 1e3;
        }
    }

    let all_ms = started.elapsed().as_secs_f64() * 1e3;
    let partial_heap_bytes = partials.values().map(|c| c.heap_bytes()).sum();
    (first_ms, all_ms, stages, partial_heap_bytes)
}

fn run_multi(
    overworld: &Arc<Overworld>,
    world: &mut World,
    order: &[ChunkPos],
    radius: i32,
    first_radius: i32,
    threads: usize,
) -> (f64, f64, StageTimers, usize) {
    let first_target = ((2 * first_radius + 1) * (2 * first_radius + 1)) as usize;
    let staged: Arc<dyn Staged> = overworld.clone();
    let (tx, rx) = channel();
    let pool = Pool::start(staged, threads, tx);
    let mut pipeline = Pipeline::new(pool);
    pipeline.set_views(
        vec![View {
            center: ChunkPos { x: 0, z: 0 },
            radius,
        }],
        |_| {},
    );

    let mut cave_spawners: HashMap<ChunkPos, Vec<[i32; 3]>> = HashMap::new();
    let mut stages = StageTimers::default();
    let mut finished_total = 0usize;
    let mut finished_first = 0usize;
    let mut first_ms = 0.0;

    let started = Instant::now();
    for &pos in order {
        pipeline.want(pos, Stored::Absent);
    }
    let ready = pipeline.pump(&mut |_| Stored::Absent);
    for (pos, chunk) in ready {
        promote_chunk(world, pos, chunk, &mut stages);
        pipeline.full_saved(pos);
        finished_total += 1;
        if pos.x.abs().max(pos.z.abs()) <= first_radius {
            finished_first += 1;
            if finished_first == first_target && first_ms == 0.0 {
                first_ms = started.elapsed().as_secs_f64() * 1e3;
            }
        }
    }

    while finished_total < order.len() {
        let request = rx.recv().expect("worldgen pool stayed open");
        let mut handle = |req: Request| match req {
            Request::Generated(done) => {
                if let super::generation::Done::Decorated {
                    centre,
                    ref decoration,
                    ..
                } = done
                    && !decoration.cave_spawners.is_empty()
                {
                    cave_spawners.insert(centre, decoration.cave_spawners.clone());
                }
                pipeline.done(done);
            }
            Request::FindCaveSpider(spots, claim, reply) => {
                let found = spots.into_iter().any(|at| {
                    let pos = storage::spawner_chunk(at);
                    cave_spawners
                        .get(&pos)
                        .is_some_and(|list| list.contains(&at))
                        || world
                            .chunks
                            .get(&pos)
                            .is_some_and(|chunk| storage::cave_spider_spawner(chunk, at))
                });
                if !found && let Some(at) = claim {
                    cave_spawners
                        .entry(storage::spawner_chunk(at))
                        .or_default()
                        .push(at);
                }
                let _ = reply.send(found);
            }
            _ => {}
        };
        handle(request);
        while let Ok(more) = rx.try_recv() {
            handle(more);
        }
        let ready = pipeline.pump(&mut |_| Stored::Absent);
        let _ = pipeline.sweep();
        for (pos, chunk) in ready {
            promote_chunk(world, pos, chunk, &mut stages);
            pipeline.full_saved(pos);
            finished_total += 1;
            if pos.x.abs().max(pos.z.abs()) <= first_radius {
                finished_first += 1;
                if finished_first == first_target && first_ms == 0.0 {
                    first_ms = started.elapsed().as_secs_f64() * 1e3;
                }
            }
        }
    }

    let all_ms = started.elapsed().as_secs_f64() * 1e3;
    drop(pipeline);
    (first_ms, all_ms, stages, 0)
}

fn promote_chunk(
    world: &mut World,
    pos: ChunkPos,
    mut chunk: Box<Chunk>,
    stages: &mut StageTimers,
) {
    if let Some(ticks) = &mut chunk.ticks {
        ticks.activate(world.time);
    }
    world.chunks.insert(pos, chunk);

    let t_shapes = Instant::now();
    world.finish_generated_shapes(pos);
    stages.shapes_ns += t_shapes.elapsed().as_nanos() as u64;

    let t_light = Instant::now();
    world.light.chunk_loaded(pos.x, pos.z);
    world.light.drain(&mut Loaded(&mut world.chunks));
    stages.light_ns += t_light.elapsed().as_nanos() as u64;

    let t_pop = Instant::now();
    let chunk = world.chunks.get_mut(&pos).unwrap();
    let spawned = storage::has_spawned(chunk);
    let _ = storage::proto_entities(chunk, &world.mobs);
    if !spawned && world.overworld.is_some() {
        let _ = world.generated_mobs(pos);
    }
    storage::finish_generating(world.chunks.get_mut(&pos).unwrap());
    stages.populate_ns += t_pop.elapsed().as_nanos() as u64;
}

fn hash_world(world: &World, radius: i32) -> Hashes {
    let mut blocks = Sha256::new();
    let mut biomes = Sha256::new();
    let mut heightmaps = Sha256::new();
    let mut block_entities = Sha256::new();
    let mut light = Sha256::new();

    for cz in -radius..=radius {
        for cx in -radius..=radius {
            let pos = ChunkPos { x: cx, z: cz };
            let chunk = &world.chunks[&pos];
            let min_y = chunk.min_y();
            let max_y = chunk.max_y();

            for y in min_y..max_y {
                for z in 0..16 {
                    for x in 0..16 {
                        blocks.update(chunk.block(x, y, z).0.to_le_bytes());
                        biomes.update(chunk.biome(x, y, z).to_le_bytes());
                        let sky = chunk.light.level(Channel::Sky, x, y, z);
                        let blk = chunk.light.level(Channel::Block, x, y, z);
                        light.update([(sky << 4) | (blk & 0x0F)]);
                    }
                }
            }

            for hm in &chunk.heightmaps {
                for word in hm.0 {
                    heightmaps.update(word.to_le_bytes());
                }
            }

            block_entities.update((chunk.block_entities.len() as u32).to_le_bytes());
            for entry in &chunk.block_entities {
                let wp = entry.pos.world_pos(pos);
                block_entities.update(wp.x.to_le_bytes());
                block_entities.update(wp.y.to_le_bytes());
                block_entities.update(wp.z.to_le_bytes());
                let nbt = entry.data.save_nbt(wp, 0);
                hash_compound(&mut block_entities, &nbt);
            }
        }
    }

    let blocks_hex = hex(&blocks.finalize());
    let biomes_hex = hex(&biomes.finalize());
    let heightmaps_hex = hex(&heightmaps.finalize());
    let block_entities_hex = hex(&block_entities.finalize());
    let light_hex = hex(&light.finalize());

    let mut all = Sha256::new();
    for part in [
        &blocks_hex,
        &biomes_hex,
        &heightmaps_hex,
        &block_entities_hex,
        &light_hex,
    ] {
        all.update(part.as_bytes());
    }
    Hashes {
        blocks: blocks_hex,
        biomes: biomes_hex,
        heightmaps: heightmaps_hex,
        block_entities: block_entities_hex,
        light: light_hex,
        all: hex(&all.finalize()),
    }
}

fn hash_compound(h: &mut Sha256, compound: &Compound) {
    let mut entries: Vec<(&str, &Tag)> = compound.iter().collect();
    entries.sort_by_key(|(k, _)| *k);
    h.update((entries.len() as u32).to_le_bytes());
    for (key, tag) in entries {
        h.update((key.len() as u32).to_le_bytes());
        h.update(key.as_bytes());
        hash_tag(h, tag);
    }
}

fn hash_tag(h: &mut Sha256, tag: &Tag) {
    match tag {
        Tag::Byte(v) => {
            h.update([1]);
            h.update(v.to_le_bytes());
        }
        Tag::Short(v) => {
            h.update([2]);
            h.update(v.to_le_bytes());
        }
        Tag::Int(v) => {
            h.update([3]);
            h.update(v.to_le_bytes());
        }
        Tag::Long(v) => {
            h.update([4]);
            h.update(v.to_le_bytes());
        }
        Tag::Float(v) => {
            h.update([5]);
            h.update(v.to_bits().to_le_bytes());
        }
        Tag::Double(v) => {
            h.update([6]);
            h.update(v.to_bits().to_le_bytes());
        }
        Tag::ByteArray(v) => {
            h.update([7]);
            h.update((v.len() as u32).to_le_bytes());
            for b in v {
                h.update(b.to_le_bytes());
            }
        }
        Tag::String(v) => {
            h.update([8]);
            h.update((v.len() as u32).to_le_bytes());
            h.update(v.as_bytes());
        }
        Tag::List(v) => {
            h.update([9]);
            h.update((v.len() as u32).to_le_bytes());
            for item in v {
                hash_tag(h, item);
            }
        }
        Tag::Compound(c) => {
            h.update([10]);
            hash_compound(h, c);
        }
        Tag::IntArray(v) => {
            h.update([11]);
            h.update((v.len() as u32).to_le_bytes());
            for n in v {
                h.update(n.to_le_bytes());
            }
        }
        Tag::LongArray(v) => {
            h.update([12]);
            h.update((v.len() as u32).to_le_bytes());
            for n in v {
                h.update(n.to_le_bytes());
            }
        }
    }
}

fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

/// Peak resident set size from Linux `/proc/self/status` (`VmHWM`).
fn peak_rss_bytes() -> Option<u64> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    for line in status.lines() {
        if let Some(rest) = line.strip_prefix("VmHWM:") {
            let kib: u64 = rest.split_whitespace().next()?.parse().ok()?;
            return Some(kib * 1024);
        }
    }
    None
}
