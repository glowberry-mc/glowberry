//! Woodland mansions assemble template walls, rooms and roofs around a
//! floor plan that the start draws.

mod assembly;
mod plan;

use glowberry_data::block;
use glowberry_features::{
    decoration::Heightmap,
    random::{CarverRandom, FeatureRandom},
};
use glowberry_nbt::Compound;
use glowberry_terrain::random::Rng;

use crate::{
    Terrain, World,
    start::{Bounds, Piece, Placed},
    template::Laying,
    transform::{Mirror, Rotation},
};

use super::Begun;

pub(super) fn begin(
    terrain: &impl Terrain,
    random: &mut CarverRandom,
    [x, _, z]: [i32; 3],
    allows: impl FnOnce([i32; 3]) -> bool,
) -> Option<Begun> {
    let rotation = Rotation::ALL[random.below(4) as usize];
    let [dx, dz] = rotation.turn([5, 5], [0; 2]);
    let (x, z) = (x + 7, z + 7);
    let y = [[0, 0], [0, dz], [dx, 0], [dx, dz]]
        .into_iter()
        .map(|[dx, dz]| terrain.height(Heightmap::WorldSurfaceWg, x + dx, z + dz) - 1)
        .min()?;
    if y < 60 {
        return None;
    }
    let reference = [x, y, z];
    if !allows(reference) {
        return None;
    }
    Some(Begun {
        reference,
        pieces: assembly::build(reference, rotation, random),
    })
}

pub(super) fn place(
    world: &mut impl World,
    random: &mut FeatureRandom,
    clip: &Bounds,
    placed: &Placed,
    mirror: Mirror,
) {
    let laying = Laying {
        origin: placed.origin,
        mirror,
        rotation: placed.rotation,
        pivot: [0; 2],
        clip,
        known_shape: false,
        whole: false,
        keep_jigsaws: false,
        palette: None,
        keep_water: true,
    };
    placed.template.get().place(
        world,
        random,
        &laying,
        None,
        |world, random, marker, pos| {
            let [x, y, z] = pos;
            match marker {
                "ChestNorth" | "ChestEast" | "ChestSouth" | "ChestWest" => {
                    let direction = match marker {
                        "ChestNorth" => "north",
                        "ChestEast" => "east",
                        "ChestSouth" => "south",
                        _ => "west",
                    };
                    let chest = placed.rotation.state(
                        block::CHEST
                            .with_str("facing", direction)
                            .expect("a chest faces horizontally"),
                    );
                    world.set_block(x, y, z, chest);
                    world.set_block_entity(
                        pos,
                        "minecraft:chest",
                        Compound::new()
                            .with("LootTable", "minecraft:chests/woodland_mansion")
                            .with("LootTableSeed", random.next_i64()),
                    );
                }
                "Warrior" | "Mage" | "Group of Allays" => {
                    let (id, count) = match marker {
                        "Warrior" => ("minecraft:vindicator", 1),
                        "Mage" => ("minecraft:evoker", 1),
                        _ => ("minecraft:allay", 1 + world.random().next_int_below(3)),
                    };
                    for _ in 0..count {
                        crate::spawn::mansion_mob(world, pos, id);
                    }
                    world.set_block(x, y, z, block::AIR);
                }
                _ => {}
            }
        },
    );
}

pub(crate) fn foundation(world: &mut impl World, clip: &Bounds, house: Bounds, pieces: &[Piece]) {
    let y = house.min[1];
    for piece in pieces {
        let bounds = piece.bounds;
        if !(bounds.min[1]..=bounds.max[1]).contains(&y) || !bounds.touches(clip) {
            continue;
        }
        // Overlapping templates share their supports. A column already
        // carried down meets cobblestone at the first block below it.
        for x in clip.min[0].max(bounds.min[0])..=clip.max[0].min(bounds.max[0]) {
            for z in clip.min[2].max(bounds.min[2])..=clip.max[2].min(bounds.max[2]) {
                if world.block(x, y, z).data().is_air() {
                    continue;
                }
                for under in (-63..y).rev() {
                    let state = world.block(x, under, z);
                    if !state.data().is_air() && state.data().fluid.is_empty() {
                        break;
                    }
                    world.set_block(x, under, z, block::COBBLESTONE);
                }
            }
        }
    }
}
