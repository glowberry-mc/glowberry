//! Nether fossils: one bone template set into the floor of a cavern.
//!
//! The start, from `tools/structure-probe draws` over layered ground and
//! from vanilla's own starts over three seeds:
//!
//! - It draws a column of the chunk and a height from the structure's
//!   range, then goes down that column of the terrain's estimate until an
//!   open block has solid ground under it. That ground block is where the
//!   template's first block goes, so the lowest bones replace the floor.
//! - A column with no such floor above the lava sea has no fossil.
//! - The turn and the template are drawn last.
//!
//! Placement is the template without its air, turned about its first
//! block. Half the fossils then try for a dried ghast, as traces over
//! uneven floors and a real vanilla world showed: a random the world seed
//! makes at the middle of the fossil's box draws the chance, a column of
//! the box and the way the ghast faces, and the ghast goes on the box's
//! lowest layer if that block is air. Every chunk the fossil reaches works
//! this out again, and the one holding the block sets it.

use glowberry_data::block;
use glowberry_features::{
    block::Direction,
    random::{CarverRandom, FeatureRandom},
};
use glowberry_terrain::{
    Estimate,
    random::{Legacy, Rng},
};

use super::{Begun, placed};
use crate::{
    World,
    placement::Terrain,
    start::{Bounds, Piece, PieceKind, Placed},
    template::Laying,
    transform::{Mirror, Rotation},
};

/// How many templates there are to draw from.
const FOSSILS: i32 = 14;

/// The ways a dried ghast faces, in the order the draw picks them.
const FACINGS: [Direction; 4] = [
    Direction::North,
    Direction::East,
    Direction::South,
    Direction::West,
];

/// A fossil's one piece from its start's draws. `lowest` and `below_top`
/// are the ends of the structure's height range.
pub fn begin(
    terrain: &impl Terrain,
    random: &mut CarverRandom,
    corner: [i32; 3],
    lowest: i32,
    below_top: i32,
) -> Option<Begun> {
    let x = corner[0] + random.below(16);
    let z = corner[2] + random.below(16);
    let highest = terrain.top_y() - below_top;
    let mut y = if highest < lowest {
        lowest
    } else {
        random.between(lowest, highest)
    };
    let column = terrain.column(x, z);
    let bottom = terrain.column_bottom();
    let at = |y: i32| {
        usize::try_from(y - bottom)
            .ok()
            .and_then(|index| column.get(index))
            .copied()
            .unwrap_or(Estimate::Air)
    };
    let sea = terrain.sea_level();
    while y > sea {
        let open = at(y) == Estimate::Air;
        y -= 1;
        if open && at(y) == Estimate::Solid {
            break;
        }
    }
    if y <= sea {
        return None;
    }
    let rotation = Rotation::ALL[random.below(4) as usize];
    let name = format!(
        "minecraft:nether_fossils/fossil_{}",
        random.below(FOSSILS) + 1
    );
    let (placed, bounds) = placed(&name, rotation, [x, y, z], [0, 0]);
    Some(Begun {
        reference: [x, y, z],
        pieces: vec![Piece {
            bounds,
            kind: PieceKind::NetherFossil(placed),
        }],
    })
}

/// Places the part of a fossil inside `clip`.
pub fn place(
    world: &mut impl World,
    random: &mut FeatureRandom,
    placed: &Placed,
    bounds: &Bounds,
    clip: &Bounds,
) {
    let laying = Laying {
        origin: placed.origin,
        mirror: Mirror::None,
        rotation: placed.rotation,
        pivot: [0, 0],
        clip,
        known_shape: false,
        whole: false,
        keep_jigsaws: false,
        palette: None,
        keep_water: true,
    };
    placed
        .template
        .get()
        .place(world, random, &laying, None, |_, _, _, _| {});

    let size = bounds.size();
    let [x, y, z] = std::array::from_fn(|axis| bounds.min[axis] + size[axis] / 2);
    let mut random = Legacy::new(world.seed()).draw_position_seeder().at(x, y, z);
    if random.next_float() >= 0.5 {
        return;
    }
    let x = bounds.min[0] + random.next_int_below(size[0]);
    let z = bounds.min[2] + random.next_int_below(size[2]);
    let y = bounds.min[1];
    if clip.contains([x, y, z]) && world.block(x, y, z).data().is_air() {
        let facing = FACINGS[random.next_int_below(4) as usize];
        let ghast = block::DRIED_GHAST
            .with_str("facing", facing.name())
            .expect("a dried ghast faces a side");
        world.set_block(x, y, z, ghast);
    }
}
