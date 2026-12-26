//! Ruined portals: one template of a broken portal, flipped and turned,
//! standing on the ground, sunk into it or buried under it.
//!
//! The start, from `tools/structure-probe draws` over flat, stepped and
//! flooded ground and from vanilla's own starts over 512 chunks square:
//!
//! - A structure with two ways to stand draws between them first. One
//!   portal in twenty is a giant. Then come the template, the turn and the
//!   flip.
//! - The template's first block stays at the chunk's corner. It is flipped
//!   across its own first column, then turned about the middle of its
//!   footprint.
//! - Its height comes from the terrain's estimate under the middle of its
//!   box: on the surface or the sea floor, sunk a few blocks into the sand,
//!   or somewhere between a floor and the surface when it is buried.
//! - In the Nether half the portals start in the top of the lava sea, and
//!   the rest anywhere up to the cavern roofs ([`NETHER_SEA`],
//!   [`NETHER_CAVERNS`]). Neither range moved when the probe's generator
//!   was given another sea level or depth.
//! - It then sinks until three of its box's four corners have ground under
//!   them, and no further than fifteen blocks above the bottom of the
//!   world.
//! - The biome at the template's first block lets it start and decides
//!   whether it is cold.
//!
//! Placement, from traces of every variant on flat ground, hills, caves,
//! ponds, lava and uneven sea floors, each replayed draw for draw:
//!
//! - The whole portal is placed by the one chunk that holds the middle of
//!   its box, reaching into the chunks beside it.
//! - The template goes through its processors block by block. Each draws
//!   from a random seeded from where the block lands: gold may vanish,
//!   lava and netherrack may harden to magma, and the stonework ages
//!   ([`aged`]). A cold portal has no magma and netherrack for lava. What
//!   vanilla's features may not replace is left alone, and lava stays
//!   wherever the template would put less than a whole block into it.
//! - A Nether portal's stonework then turns to blackstone
//!   ([`blackstone`]), as the probe's `blackstone` command listed for
//!   every block state.
//! - Netherrack then spreads round the portal: over a diamond of columns
//!   about the box's middle, each on a chance that falls with distance
//!   ([`CHANCES`]), it replaces the surface and drips a few blocks down.
//! - The same drips fall from the netherrack on the template's floor.
//! - A portal with vines hangs one on a random side of each of its
//!   blocks whose face there is whole, and an overgrown one puts leaves on
//!   its netherrack, the netherrack of the spread included.

use std::sync::OnceLock;

use glowberry_data::{BlockState, block};
use glowberry_features::{
    block::{Blocks, Direction, covers_face},
    decoration::Heightmap,
    random::{CarverRandom, FeatureRandom},
};
use glowberry_terrain::{
    Estimate,
    random::{Legacy, Rng, hash},
};

use super::Begun;
use crate::{
    World,
    definition::{PortalGround, PortalSetup, PortalSetups},
    placement::Terrain,
    start::{Bounds, Piece, PieceKind, Placed, PortalLook},
    template::{Laying, known},
    transform::{Mirror, Rotation},
};

/// No portal is buried or sinks lower than this above the bottom of the
/// world.
const CLEARANCE: i32 = 15;

/// The heights half the Nether's portals start at, in its lava sea.
const NETHER_SEA: (i32, i32) = (27, 29);
/// The heights the other half start at before they sink.
const NETHER_CAVERNS: (i32, i32) = (29, 100);

/// A portal in a mountain is no lower than this while the mountain is
/// tall enough.
const MOUNTAIN_FLOOR: i32 = 70;

const GIANT: f32 = 0.05;
const GIANTS: i32 = 3;
const PORTALS: i32 = 10;

/// A ruined portal's one piece from its start's draws.
pub(super) fn begin(
    terrain: &impl Terrain,
    random: &mut CarverRandom,
    corner: [i32; 3],
    setups: PortalSetups,
    column_bottom: i32,
) -> Begun {
    let setup = choose(random, setups);
    let name = if random.next_f32() < GIANT {
        format!(
            "minecraft:ruined_portal/giant_portal_{}",
            random.below(GIANTS) + 1
        )
    } else {
        format!(
            "minecraft:ruined_portal/portal_{}",
            random.below(PORTALS) + 1
        )
    };
    let template = known(&name);
    let rotation = Rotation::ALL[random.below(4) as usize];
    let mirror = if random.next_f32() < 0.5 {
        Mirror::None
    } else {
        Mirror::FrontBack
    };
    // Every chance in the data is none or all, and neither takes a draw.
    let air_pocket = setup.air_pocket >= 1.0;

    let size = template.get().size.map(i32::from);
    let pivot = [size[0] / 2, size[2] / 2];
    let flat = [corner[0], 0, corner[2]];
    let footprint = template.get().bounds_flipped(flat, mirror, rotation, pivot);
    let middle = middle(&footprint);
    let heightmap = if setup.ground == PortalGround::OceanFloor {
        Heightmap::OceanFloorWg
    } else {
        Heightmap::WorldSurfaceWg
    };
    let floor = terrain.min_y();
    let lowest = floor + CLEARANCE;
    let top = terrain.height(heightmap, middle[0], middle[1]) - 1;
    let start = match setup.ground {
        PortalGround::Surface | PortalGround::OceanFloor => top,
        PortalGround::PartlyBuried => top - size[1] + 2 + random.below(7),
        PortalGround::Mountain => between(random, MOUNTAIN_FLOOR, top - size[1]),
        PortalGround::Underground => between(random, lowest, top - size[1]),
        PortalGround::Nether => {
            let (low, high) = if random.next_f32() < 0.5 {
                NETHER_SEA
            } else {
                NETHER_CAVERNS
            };
            between(random, low, high)
        }
    };

    let corners = [
        [footprint.min[0], footprint.min[2]],
        [footprint.max[0], footprint.min[2]],
        [footprint.min[0], footprint.max[2]],
        [footprint.max[0], footprint.max[2]],
    ]
    .map(|[x, z]| terrain.column(x, z));
    let grounded = |y: i32| {
        corners
            .iter()
            .filter(|column| {
                let block = usize::try_from(y - column_bottom)
                    .ok()
                    .and_then(|index| column.get(index))
                    .copied()
                    .unwrap_or(Estimate::Air);
                match heightmap {
                    Heightmap::OceanFloorWg => block == Estimate::Solid,
                    _ => block != Estimate::Air,
                }
            })
            .count()
            >= 3
    };
    let mut y = start;
    while y > lowest && !grounded(y) {
        y -= 1;
    }

    let origin = [corner[0], y, corner[2]];
    let bounds = template
        .get()
        .bounds_flipped(origin, mirror, rotation, pivot);
    // The biome that lets the portal start and decides whether it is cold
    // is the one at the template's first block, not under its middle.
    let cell = origin.map(|block| block >> 2);
    let cold = setup.can_be_cold && terrain.is_cold(terrain.biome(cell), origin);
    Begun {
        reference: origin,
        pieces: vec![Piece {
            bounds,
            kind: PieceKind::RuinedPortal {
                placed: Placed {
                    template,
                    rotation,
                    origin,
                },
                mirror,
                ground: setup.ground,
                look: PortalLook {
                    air_pocket,
                    cold,
                    mossiness: setup.mossiness,
                    overgrown: setup.overgrown,
                    vines: setup.vines,
                    blackstone: setup.blackstone,
                },
            },
        }],
    }
}

/// One of a structure's ways to stand, by weight. A structure with one way
/// draws nothing.
fn choose(random: &mut CarverRandom, setups: PortalSetups) -> PortalSetup {
    let mut choices = setups.iter();
    let last = choices
        .next_back()
        .expect("a ruined portal has a way to stand");
    if choices.len() == 0 {
        return last;
    }
    let total: f32 = setups.iter().map(|setup| setup.weight).sum();
    let mut roll = random.next_f32() * total;
    choices
        .find(|setup| {
            roll -= setup.weight;
            roll < 0.0
        })
        .unwrap_or(last)
}

/// A height from `low` to `high`, or `high` without a draw when there is
/// no room between them.
fn between(random: &mut CarverRandom, low: i32, high: i32) -> i32 {
    if low < high {
        low + random.below(high - low + 1)
    } else {
        high
    }
}

/// The middle of a box as vanilla rounds it: the higher of the two middle
/// columns of an even side.
fn middle(bounds: &Bounds) -> [i32; 2] {
    [0, 2].map(|axis| bounds.min[axis] + (bounds.max[axis] - bounds.min[axis] + 1) / 2)
}

/// The chance netherrack reaches a column, by its distance from the middle
/// in steps along x and z plus what the piece drew to shrink the spread.
const CHANCES: [f64; 14] = [
    1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 0.9, 0.9, 0.8, 0.7, 0.6, 0.4, 0.2,
];

/// How far below its first block a drip of netherrack can run.
const DRIP: i32 = 8;

/// The sides a vine is tried on, in the order the draw picks them.
const SIDES: [Direction; 4] = [
    Direction::North,
    Direction::East,
    Direction::South,
    Direction::West,
];

/// What vanilla's features and a portal's netherrack never replace.
fn protected(state: BlockState) -> bool {
    static PROTECTED: OnceLock<Blocks> = OnceLock::new();
    PROTECTED
        .get_or_init(|| Blocks::tag("minecraft:features_cannot_replace"))
        .contains(state)
}

fn whole_block(state: BlockState) -> bool {
    Direction::ALL
        .into_iter()
        .all(|side| covers_face(state.data().collision.boxes(), side))
}

/// `block` with every property of `like` that it has too.
fn alike(block: BlockState, like: BlockState) -> BlockState {
    like.properties().fold(block, |state, (name, value)| {
        state.with_str(name, value).unwrap_or(state)
    })
}

fn stairs(block: BlockState, random: &mut Legacy) -> BlockState {
    let facing = SIDES[random.next_int_below(4) as usize];
    let half = ["top", "bottom"][random.next_int_below(2) as usize];
    block
        .with_str("facing", facing.name())
        .and_then(|stairs| stairs.with_str("half", half))
        .expect("stairs face a side and have a half")
}

/// What age makes of one block of the template, as it lies in the file.
/// Half of the bricks and stairs crumble into stairs and slabs, mossy ones
/// as often as the portal is mossy; slabs and walls only gather moss, and
/// obsidian sometimes weeps. Every draw is made even where its result goes
/// unused, as `tools/structure-probe` recorded them from the processor.
fn aged(state: BlockState, random: &mut Legacy, mossiness: f32) -> BlockState {
    let is = |other: BlockState| state.block() == other.block();
    if is(block::STONE_BRICKS) || is(block::STONE) || is(block::CHISELED_STONE_BRICKS) {
        if random.next_float() >= 0.5 {
            return state;
        }
        let plain = [
            block::CRACKED_STONE_BRICKS,
            stairs(block::STONE_BRICK_STAIRS, random),
        ];
        let mossy = [
            block::MOSSY_STONE_BRICKS,
            stairs(block::MOSSY_STONE_BRICK_STAIRS, random),
        ];
        let choice = if random.next_float() < mossiness {
            mossy
        } else {
            plain
        };
        choice[random.next_int_below(2) as usize]
    } else if is(block::STONE_BRICK_STAIRS) {
        if random.next_float() >= 0.5 {
            return state;
        }
        let choice = if random.next_float() < mossiness {
            [
                alike(block::MOSSY_STONE_BRICK_STAIRS, state),
                block::MOSSY_STONE_BRICK_SLAB,
            ]
        } else {
            [block::STONE_SLAB, block::STONE_BRICK_SLAB]
        };
        choice[random.next_int_below(2) as usize]
    } else if is(block::STONE_BRICK_SLAB) || is(block::STONE_SLAB) || is(block::SMOOTH_STONE_SLAB) {
        if random.next_float() < mossiness {
            alike(block::MOSSY_STONE_BRICK_SLAB, state)
        } else {
            state
        }
    } else if is(block::STONE_BRICK_WALL) {
        if random.next_float() < mossiness {
            alike(block::MOSSY_STONE_BRICK_WALL, state)
        } else {
            state
        }
    } else if is(block::OBSIDIAN) {
        if random.next_float() < 0.15 {
            block::CRYING_OBSIDIAN
        } else {
            state
        }
    } else {
        state
    }
}

/// What a Nether portal's stonework is made of instead: each block's
/// blackstone counterpart, keeping the way stairs face, their half and a
/// slab's type. Walls stand alone until their neighbours join them, and
/// iron bars become a hanging chain.
fn blackstone(state: BlockState) -> BlockState {
    let name = state.block().name();
    let Some(name) = name.strip_prefix("minecraft:") else {
        return state;
    };
    let plain = name.strip_prefix("mossy_").unwrap_or(name);
    let becomes = match plain {
        "stone" => block::POLISHED_BLACKSTONE,
        "cobblestone" => block::BLACKSTONE,
        "stone_bricks" => block::POLISHED_BLACKSTONE_BRICKS,
        "cracked_stone_bricks" => block::CRACKED_POLISHED_BLACKSTONE_BRICKS,
        "chiseled_stone_bricks" => block::CHISELED_POLISHED_BLACKSTONE,
        "cobblestone_stairs" => block::BLACKSTONE_STAIRS,
        "stone_stairs" => block::POLISHED_BLACKSTONE_STAIRS,
        "stone_brick_stairs" => block::POLISHED_BLACKSTONE_BRICK_STAIRS,
        "cobblestone_slab" => block::BLACKSTONE_SLAB,
        "stone_slab" | "smooth_stone_slab" => block::POLISHED_BLACKSTONE_SLAB,
        "stone_brick_slab" => block::POLISHED_BLACKSTONE_BRICK_SLAB,
        "cobblestone_wall" => block::BLACKSTONE_WALL,
        "stone_brick_wall" => block::POLISHED_BLACKSTONE_BRICK_WALL,
        "iron_bars" => block::IRON_CHAIN,
        _ => return state,
    };
    ["facing", "half", "type"]
        .into_iter()
        .fold(becomes, |becomes, property| {
            state
                .get_str(property)
                .and_then(|value| becomes.with_str(property, value))
                .unwrap_or(becomes)
        })
}

/// What a portal's netherrack and its drips are made of, and what they
/// leave alone.
struct Spread {
    cold: bool,
    overgrown: bool,
    /// Whether lava is left alone, as it is everywhere but in the Nether.
    spares_lava: bool,
}

impl Spread {
    /// Whether netherrack leaves a block as it is.
    fn keeps(&self, state: BlockState) -> bool {
        state.data().is_air()
            || state.block() == block::OBSIDIAN.block()
            || self.spares_lava && state.block() == block::LAVA.block()
            || protected(state)
    }

    /// Turns one block to netherrack, or now and then to magma where the
    /// portal isn't cold.
    fn put(&self, world: &mut impl World, random: &mut FeatureRandom, [x, y, z]: [i32; 3]) {
        if self.keeps(world.block(x, y, z)) {
            return;
        }
        let rock = if !self.cold && random.next_f32() < 0.07 {
            block::MAGMA_BLOCK
        } else {
            block::NETHERRACK
        };
        world.set_block(x, y, z, rock);
        if rock != block::MAGMA_BLOCK {
            return;
        }
        let above = world.block(x, y + 1, z).block();
        if above == block::SHORT_GRASS.block() || above == block::TALL_GRASS.block() {
            world.mark_post_processing(x, y + 1, z);
            if above == block::TALL_GRASS.block() {
                world.mark_post_processing(x, y + 2, z);
            }
        }
    }

    /// Netherrack from `top` downwards: one block, then another for each
    /// draw that comes up, at most [`DRIP`] more.
    fn drip(&self, world: &mut impl World, random: &mut FeatureRandom, [x, top, z]: [i32; 3]) {
        self.put(world, random, [x, top, z]);
        for depth in 1..=DRIP {
            if random.next_f32() >= 0.5 {
                break;
            }
            self.put(world, random, [x, top - depth, z]);
        }
    }

    /// Jungle leaves on top of a block of netherrack, half the time.
    fn leaves(&self, world: &mut impl World, random: &mut FeatureRandom, [x, y, z]: [i32; 3]) {
        if !self.overgrown || random.next_f32() >= 0.5 {
            return;
        }
        if world.block(x, y, z).block() == block::NETHERRACK.block()
            && world.block(x, y + 1, z).data().is_air()
        {
            let leaves = block::JUNGLE_LEAVES
                .with_str("persistent", "true")
                .expect("leaves can be persistent");
            world.set_block(x, y + 1, z, leaves);
        }
    }
}

/// Places a whole portal from the chunk that holds the middle of its box.
pub fn place(
    world: &mut impl World,
    random: &mut FeatureRandom,
    clip: &Bounds,
    bounds: &Bounds,
    (placed, mirror): (&Placed, Mirror),
    ground: PortalGround,
    look: &PortalLook,
) {
    let [middle_x, middle_z] = middle(bounds);
    // Shallow ground can leave a buried one mostly below the world, where
    // vanilla leaves it out.
    let middle_y = (bounds.min[1] + bounds.max[1] + 1).div_euclid(2);
    if !clip.contains([middle_x, clip.min[1], middle_z]) || middle_y < world.bounds().min_y {
        return;
    }
    let template = placed.template.get();
    let size = template.size.map(i32::from);
    let laying = Laying {
        origin: placed.origin,
        mirror,
        rotation: placed.rotation,
        pivot: [size[0] / 2, size[2] / 2],
        clip: bounds,
        known_shape: false,
        whole: false,
        keep_jigsaws: false,
        palette: None,
        keep_water: true,
    };
    let sunk = ground == PortalGround::OceanFloor;
    template.place_with(
        world,
        random,
        &laying,
        None,
        |world, [x, y, z], state| {
            if state.data().is_air() && !look.air_pocket {
                return None;
            }
            let seed = hash::block_seed(x, y, z);
            let mut chance = Legacy::new(seed);
            let is = |other: BlockState| state.block() == other.block();
            let state = if is(block::GOLD_BLOCK) {
                if chance.next_float() < 0.3 {
                    block::AIR
                } else {
                    state
                }
            } else if is(block::LAVA) {
                if sunk {
                    block::MAGMA_BLOCK
                } else if look.cold {
                    block::NETHERRACK
                } else if chance.next_float() < 0.2 {
                    block::MAGMA_BLOCK
                } else {
                    state
                }
            } else if is(block::NETHERRACK) && !look.cold && chance.next_float() < 0.07 {
                block::MAGMA_BLOCK
            } else {
                state
            };
            let state = aged(state, &mut Legacy::new(seed), look.mossiness);
            let before = world.block(x, y, z);
            if protected(before) {
                None
            } else if before.block() == block::LAVA.block() && !whole_block(state) {
                Some(block::LAVA)
            } else if look.blackstone {
                Some(blackstone(state))
            } else {
                Some(state)
            }
        },
        |_, _, _, _| {},
    );

    let spread = Spread {
        cold: look.cold,
        overgrown: look.overgrown,
        spares_lava: ground != PortalGround::Nether,
    };
    let [width, _, depth] = bounds.size();
    let shrink = random.below((8 - (width + depth) / 2 / 2).max(1));
    let reach = CHANCES.len() as i32 - 1 - shrink;
    let heightmap = if sunk {
        Heightmap::OceanFloorWg
    } else {
        Heightmap::WorldSurfaceWg
    };
    let floor = bounds.min[1];
    for x in middle_x - reach..=middle_x + reach {
        for z in middle_z - reach..=middle_z + reach {
            let distance = (x - middle_x).abs() + (z - middle_z).abs();
            if distance > reach || random.next_f64() >= CHANCES[(distance + shrink) as usize] {
                continue;
            }
            let surface = world.height(heightmap, x, z) - 1;
            let y = match ground {
                PortalGround::Surface | PortalGround::OceanFloor => surface,
                _ => surface.min(floor),
            };
            if (y - floor).abs() > 3 {
                continue;
            }
            if spread.keeps(world.block(x, y, z)) {
                continue;
            }
            spread.put(world, random, [x, y, z]);
            spread.leaves(world, random, [x, y, z]);
            spread.drip(world, random, [x, y - 1, z]);
        }
    }
    for x in bounds.min[0] + 1..bounds.max[0] {
        for z in bounds.min[2] + 1..bounds.max[2] {
            if world.block(x, floor, z).block() == block::NETHERRACK.block() {
                spread.drip(world, random, [x, floor - 1, z]);
            }
        }
    }
    if !look.vines && !look.overgrown {
        return;
    }
    for z in bounds.min[2]..=bounds.max[2] {
        for y in bounds.min[1]..=bounds.max[1] {
            for x in bounds.min[0]..=bounds.max[0] {
                if look.vines {
                    vine(world, random, [x, y, z]);
                }
                spread.leaves(world, random, [x, y, z]);
            }
        }
    }
}

/// Hangs a vine on one side of a block, drawn at random, if that side is
/// open air and the block's face there is whole.
fn vine(world: &mut impl World, random: &mut FeatureRandom, [x, y, z]: [i32; 3]) {
    let state = world.block(x, y, z);
    if state.data().is_air() || state.block() == block::VINE.block() {
        return;
    }
    let side = SIDES[random.below(4) as usize];
    let [dx, _, dz] = side.offset();
    if world.block(x + dx, y, z + dz).data().is_air()
        && covers_face(state.data().collision.boxes(), side)
    {
        let vine = block::VINE
            .with_str(side.opposite().name(), "true")
            .expect("a vine has every side");
        world.set_block(x + dx, y, z + dz, vine);
    }
}
