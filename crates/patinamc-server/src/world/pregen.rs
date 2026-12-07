//! Offline pregeneration for worlddiff. Uses the normal chunk and lighting pipeline.

use std::{fs, thread, time::Duration};

use super::{ChunkPos, World, entity_storage::EntityWrite};
use crate::config::Config;

pub fn run(config: &Config, args: impl Iterator<Item = String>) -> Result<(), String> {
    let args: Vec<_> = args.collect();
    let usage = "usage: patinamc pregen <min-x> <min-z> <max-x> <max-z> [--reverse]";
    let (coords, reverse) = match args.as_slice() {
        [coords @ .., flag] if coords.len() == 4 && flag == "--reverse" => (coords, true),
        coords if coords.len() == 4 => (coords, false),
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

    // Refuse to open an existing world, even accidentally through the default path.
    fs::create_dir(&config.world)
        .map_err(|e| format!("creating fresh world {}: {e}", config.world.display()))?;
    let mut world = World::open(config)?;
    let positions = (min_z..=max_z).flat_map(|z| (min_x..=max_x).map(move |x| ChunkPos { x, z }));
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
                world.save_entities(
                    pos,
                    EntityWrite {
                        entries: read
                            .entries
                            .into_iter()
                            .enumerate()
                            .map(|(index, entry)| (index as i32, entry))
                            .collect(),
                        extra: read.extra,
                        append: false,
                    },
                );
            }
        }
        thread::sleep(Duration::from_millis(10));
    }
    let failed = world.failed.len();
    world.shutdown();
    if failed > 0 {
        return Err(format!("could not load {failed} chunks"));
    }
    Ok(())
}
