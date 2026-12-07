//! An ocean monument's start and the sea around it.

use patinamc_features::{decoration::Heightmap, random::CarverRandom};

use crate::{
    Terrain,
    start::{Bounds, Facing, Piece, PieceKind},
};

use super::Begun;

pub(super) fn begin(
    terrain: &impl Terrain,
    random: &mut CarverRandom,
    [x, _, z]: [i32; 3],
) -> Option<Begun> {
    let x = x + 8;
    let z = z + 8;
    let sea = terrain.sea_level();
    let allowed = patinamc_data::tag(
        "minecraft:worldgen/biome",
        "minecraft:required_ocean_monument_surrounding",
    )
    .expect("monument's surrounding biomes");
    let mut last = None;
    for qz in (z - 29) >> 2..=(z + 29) >> 2 {
        for qy in (sea - 29) >> 2..=(sea + 29) >> 2 {
            for qx in (x - 29) >> 2..=(x + 29) >> 2 {
                let id = terrain.biome_with_previous([qx, qy, qz], &mut last);
                if allowed.binary_search(&u32::from(id)).is_err() {
                    return None;
                }
            }
        }
    }
    let facing = Facing::DRAWN[random.below(4) as usize];
    let bounds = Bounds::spanning([x - 37, 39, z - 37], [x + 20, 61, z + 20]);
    Some(Begun {
        reference: [x, terrain.height(Heightmap::OceanFloorWg, x, z) - 1, z],
        pieces: vec![Piece {
            bounds,
            kind: PieceKind::Monument(facing),
        }],
    })
}

mod layout;
mod rooms;
mod shell;

use patinamc_data::{BlockState, block};
use patinamc_features::random::FeatureRandom;

use super::built::{Frame, world_position};
use crate::World;
use crate::start::Built;
use layout::Layout;

const P: BlockState = block::PRISMARINE;
const B: BlockState = block::PRISMARINE_BRICKS;
const D: BlockState = block::DARK_PRISMARINE;
const L: BlockState = block::SEA_LANTERN;

/// Shares one orientation and clipping box across the shell and all the rooms.
struct SeaFrame<'a, W> {
    world: &'a mut W,
    bounds: Bounds,
    facing: Facing,
    clip: &'a Bounds,
    local_clip: Bounds,
    origin: [i32; 3],
}

impl<'a, W: World> SeaFrame<'a, W> {
    fn new(world: &'a mut W, bounds: Bounds, facing: Facing, clip: &'a Bounds) -> Self {
        let [x, y, z] = bounds.min;
        let [east, _, south] = bounds.max;
        let local = |[wx, wy, wz]: [i32; 3]| {
            let [lx, lz] = match facing {
                Facing::South => [wx - x, wz - z],
                Facing::North => [wx - x, south - wz],
                Facing::West => [wz - z, east - wx],
                Facing::East => [wz - z, wx - x],
            };
            [lx, wy.saturating_sub(y), lz]
        };
        Self {
            world,
            bounds,
            facing,
            clip,
            local_clip: Bounds::spanning(local(clip.min), local(clip.max)),
            origin: [0; 3],
        }
    }

    fn at(&self, pos: [i32; 3]) -> [i32; 3] {
        world_position(
            self.bounds,
            self.facing,
            std::array::from_fn(|i| self.origin[i] + pos[i]),
        )
    }

    fn base_y(&self) -> i32 {
        self.bounds.min[1] + self.origin[1]
    }

    fn box_in_clip(&self, from: [i32; 3], to: [i32; 3]) -> Option<Bounds> {
        let min = std::array::from_fn(|i| {
            from[i].max(self.local_clip.min[i].saturating_sub(self.origin[i]))
        });
        let max = std::array::from_fn(|i| {
            to[i].min(self.local_clip.max[i].saturating_sub(self.origin[i]))
        });
        (0..3)
            .all(|i| min[i] <= max[i])
            .then_some(Bounds { min, max })
    }

    fn set(&mut self, pos: [i32; 3], state: BlockState) {
        let [x, y, z] = self.at(pos);
        if self.clip.contains([x, y, z]) {
            self.world.set_block(x, y, z, state);
        }
    }

    fn write(
        &mut self,
        from: [i32; 3],
        to: [i32; 3],
        mut state: impl FnMut(&W, [i32; 3]) -> Option<BlockState>,
    ) {
        let Some(Bounds { min, max }) = self.box_in_clip(from, to) else {
            return;
        };
        for y in min[1]..=max[1] {
            for x in min[0]..=max[0] {
                for z in min[2]..=max[2] {
                    let pos = self.at([x, y, z]);
                    if let Some(state) = state(self.world, pos) {
                        self.world.set_block(pos[0], pos[1], pos[2], state);
                        if state == block::WATER {
                            self.world.schedule_fluid_tick(
                                pos[0],
                                pos[1],
                                pos[2],
                                state.data().fluid.kind(),
                            );
                        }
                    }
                }
            }
        }
    }

    fn fill(&mut self, from: [i32; 3], to: [i32; 3], state: BlockState) {
        self.write(from, to, |_, _| Some(state));
    }

    fn flood(&mut self, from: [i32; 3], to: [i32; 3]) {
        let sea = self.world.sea_level();
        self.write(from, to, |world, [x, y, z]| {
            let old = world.block(x, y, z);
            let keep = [
                block::WATER.block(),
                block::ICE.block(),
                block::PACKED_ICE.block(),
                block::BLUE_ICE.block(),
            ];
            if keep.contains(&old.block()) {
                return None;
            }
            let new = if y >= sea { block::AIR } else { block::WATER };
            (new != old).then_some(new)
        });
    }

    fn rim(&mut self, [x, y, z]: [i32; 3], [right, _, back]: [i32; 3], state: BlockState) {
        for along in [z, back] {
            self.fill([x, y, along], [right, y, along], state);
        }
        for side in [x, right] {
            self.fill([side, y, z + 1], [side, y, back - 1], state);
        }
    }

    fn support(&mut self, pos: [i32; 3]) {
        let built = Built {
            facing: self.facing,
            size: [58, 23, 58],
            ground: None,
        };
        Frame::new(self.world, self.clip, self.bounds, &built).support(pos, B);
    }
}

pub(super) fn place(
    world: &mut impl World,
    random: &mut FeatureRandom,
    clip: &Bounds,
    bounds: Bounds,
    facing: Facing,
) {
    let start = ((bounds.min[0] + 29) >> 4, (bounds.min[2] + 29) >> 4);
    let layout = Layout::new(world.seed(), start);
    let mut site = SeaFrame::new(world, bounds, facing, clip);
    shell::build(&mut site);
    for &(at, room) in layout.rooms() {
        site.origin = Layout::room_origin(at);
        if site
            .box_in_clip([0; 3], {
                let [x, y, z] = room.cells();
                [8 * x - 1, 4 * y - 1, 8 * z - 1]
            })
            .is_some()
        {
            rooms::build(&mut site, random, &layout, at, room);
        }
    }
    for (x, wing) in [(1, layout.left_wing), (34, layout.left_wing ^ 1)] {
        site.origin = [x, 1, 1];
        if site.box_in_clip([0; 3], [22, 7, 20]).is_some() {
            rooms::wing(&mut site, wing);
        }
    }
    site.origin = [22, 13, 22];
    if site.box_in_clip([0; 3], [13, 4, 13]).is_some() {
        rooms::penthouse(&mut site);
    }
}
