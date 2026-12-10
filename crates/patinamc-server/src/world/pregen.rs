//! Offline pregeneration for worlddiff through tickets or a recorded decoration order.

use std::{
    collections::{HashMap, HashSet},
    fs,
    path::Path,
    thread,
    time::Duration,
};

use super::{
    ChunkPos, Dimension, Loaded, World, entity_storage::EntityWrite, pipeline::around, storage,
};
use crate::config::Config;

pub fn run(config: &Config, args: impl Iterator<Item = String>) -> Result<(), String> {
    let mut args: Vec<_> = args.collect();
    let usage = "usage: patinamc pregen <min-x> <min-z> <max-x> <max-z> [--reverse | --decoration-order FILE] [--dimension ID]";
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
    let failed = world.failed.len();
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
    let mut scratch = patinamc_terrain::Scratch::default();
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
                .or_else(|| world.chunks.get(&room.chunk()).map(Box::as_ref))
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
    for pos in finished.clone() {
        world.drop_bright_mushrooms(pos);
    }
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
    extra: Option<std::sync::Arc<patinamc_nbt::Compound>>,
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
