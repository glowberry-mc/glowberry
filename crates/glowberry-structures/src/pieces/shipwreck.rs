//! Shipwrecks: one template of a ship, whole or in part, any way up.

//!
//! Placement, from `tools/structure-probe place` traces over sloping sea
//! floors and beaches: the first chunk to place a ship settles its height
//! from the terrain under the template's footprint before it is turned,
//! whichever way the ship ends up lying. At sea that is the mean height of
//! the sea floor. On a beach it is the lowest point of the surface, less
//! half the template's height and up to two blocks more, which leaves the
//! ship half buried. Each data marker names the loot of the chest under it.

use glowberry_features::{
    decoration::Heightmap,
    random::{CarverRandom, FeatureRandom},
};
use glowberry_nbt::Compound;

use super::placed;
use crate::{
    World,
    start::{Bounds, Piece, PieceKind, Placed},
    template::Laying,
    transform::{Mirror, Rotation},
};

/// Every ship turns about the same point.
const PIVOT: [i32; 2] = [4, 15];

/// The ships found at sea, in the order a start draws among them.
const AT_SEA: [&str; 20] = [
    "with_mast",
    "upsidedown_full",
    "upsidedown_fronthalf",
    "upsidedown_backhalf",
    "sideways_full",
    "sideways_fronthalf",
    "sideways_backhalf",
    "rightsideup_full",
    "rightsideup_fronthalf",
    "rightsideup_backhalf",
    "with_mast_degraded",
    "upsidedown_full_degraded",
    "upsidedown_fronthalf_degraded",
    "upsidedown_backhalf_degraded",
    "sideways_full_degraded",
    "sideways_fronthalf_degraded",
    "sideways_backhalf_degraded",
    "rightsideup_full_degraded",
    "rightsideup_fronthalf_degraded",
    "rightsideup_backhalf_degraded",
];

/// The ships found on beaches: none of them upside down.
const BEACHED: [&str; 11] = [
    "with_mast",
    "sideways_full",
    "sideways_fronthalf",
    "sideways_backhalf",
    "rightsideup_full",
    "rightsideup_fronthalf",
    "rightsideup_backhalf",
    "with_mast_degraded",
    "rightsideup_full_degraded",
    "rightsideup_fronthalf_degraded",
    "rightsideup_backhalf_degraded",
];

/// A shipwreck's one piece from its start's draws.
pub fn piece(random: &mut CarverRandom, corner: [i32; 3], beached: bool) -> Piece {
    let rotation = Rotation::ALL[random.below(4) as usize];
    let ships: &[&str] = if beached { &BEACHED } else { &AT_SEA };
    let ship = ships[random.below(ships.len() as i32) as usize];
    let (placed, bounds) = placed(
        &format!("minecraft:shipwreck/{ship}"),
        rotation,
        corner,
        PIVOT,
    );
    Piece {
        bounds,
        kind: PieceKind::Shipwreck {
            placed,
            beached,
            settled: false,
        },
    }
}

/// Places the part of a ship inside `clip`, settling its height first if
/// no chunk has yet.
pub fn place(
    world: &mut impl World,
    random: &mut FeatureRandom,
    clip: &Bounds,
    bounds: &mut Bounds,
    placed: &mut Placed,
    beached: bool,
    settled: &mut bool,
) {
    let template = placed.template.get();
    if !*settled {
        let [width, height, depth] = template.size.map(i32::from);
        let heightmap = if beached {
            Heightmap::WorldSurfaceWg
        } else {
            Heightmap::OceanFloorWg
        };
        let [x, _, z] = placed.origin;
        let heights = (0..depth)
            .flat_map(|dz| (0..width).map(move |dx| (x + dx, z + dz)))
            .map(|(x, z)| world.height(heightmap, x, z));
        placed.origin[1] = if beached {
            let lowest = heights.min().expect("a template covers a column");
            lowest - height / 2 - random.below(3)
        } else {
            heights.sum::<i32>() / (width * depth)
        };
        *settled = true;
        *bounds = template.bounds(placed.origin, placed.rotation, PIVOT);
    }
    let laying = Laying {
        origin: placed.origin,
        mirror: Mirror::None,
        rotation: placed.rotation,
        pivot: PIVOT,
        clip,
        known_shape: false,
        whole: false,
        keep_jigsaws: false,
        palette: None,
        keep_water: true,
    };
    template.place(
        world,
        random,
        &laying,
        None,
        |world, random, name, [x, y, z]| {
            let loot = match name {
                "map_chest" => "minecraft:chests/shipwreck_map",
                "treasure_chest" => "minecraft:chests/shipwreck_treasure",
                "supply_chest" => "minecraft:chests/shipwreck_supply",
                _ => return,
            };
            let chest = Compound::new()
                .with("LootTable", loot)
                .with("LootTableSeed", random.next_i64());
            world.set_block_entity([x, y - 1, z], "minecraft:chest", chest);
        },
    );
}

/// /place loads the chunks under the turned hull. Vanilla samples the
/// unturned floor, so a shorter wreck or a different pivot could need more.
#[test]
fn every_ground_sample_is_in_a_chunk_under_the_turned_ship() {
    for ship in AT_SEA.iter().chain(&BEACHED) {
        for rotation in Rotation::ALL {
            let (ship, hull) = placed(
                &format!("minecraft:shipwreck/{ship}"),
                rotation,
                [0; 3],
                PIVOT,
            );
            let [width, _, depth] = ship.template.get().size.map(i32::from);
            for x in 0..width {
                for z in 0..depth {
                    assert!(
                        hull.touches(&Bounds::of_chunk((x >> 4, z >> 4))),
                        "{ship:?} at {x},{z}"
                    );
                }
            }
        }
    }
}
