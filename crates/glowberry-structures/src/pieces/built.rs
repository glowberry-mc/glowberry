//! Pieces vanilla builds block by block rather than from a template.
//!
//! Each is described here facing south, as boxes and single blocks in
//! coordinates of its own, and a [`Frame`] turns that to the way the piece
//! faces. What `tools/structure-probe place` showed of the turning: north
//! mirrors the south-facing build front to back, west turns it a quarter
//! clockwise, and east does both, which swaps x and z.

use glowberry_data::{BlockState, block};
use glowberry_features::{decoration::Heightmap, random::FeatureRandom};
use glowberry_nbt::{Compound, Tag};

use crate::{
    World, shape,
    start::{Bounds, Built, Facing},
    transform::{Mirror, Rotation},
};

/// A piece's own coordinates laid over the world.
pub struct Frame<'a, W> {
    pub world: &'a mut W,
    /// Only blocks inside are set: the chunk being decorated.
    clip: &'a Bounds,
    /// The piece's box, at its final height.
    bounds: Bounds,
    facing: Facing,
}

impl<'a, W: World> Frame<'a, W> {
    pub fn new(world: &'a mut W, clip: &'a Bounds, bounds: Bounds, built: &Built) -> Self {
        Self {
            world,
            clip,
            bounds,
            facing: built.facing,
        }
    }

    /// Where a block of the piece is in the world.
    pub fn at(&self, [x, y, z]: [i32; 3]) -> [i32; 3] {
        world_position(self.bounds, self.facing, [x, y, z])
    }

    /// A south-facing state turned to the way the piece faces.
    fn turned(&self, state: BlockState) -> BlockState {
        match self.facing {
            Facing::South => state,
            Facing::North => Mirror::LeftRight.state(state),
            Facing::West => Rotation::Quarter.state(state),
            Facing::East => Rotation::Quarter.state(Mirror::LeftRight.state(state)),
        }
    }

    /// Whether a block of the piece falls in the chunk being decorated.
    pub fn holds(&self, pos: [i32; 3]) -> bool {
        self.clip.contains(self.at(pos))
    }

    pub fn get(&self, pos: [i32; 3]) -> BlockState {
        let [x, y, z] = self.at(pos);
        self.world.block(x, y, z)
    }

    pub fn set(&mut self, pos: [i32; 3], state: BlockState) {
        let [x, y, z] = self.at(pos);
        if self.clip.contains([x, y, z]) {
            let state = self.turned(state);
            self.world.set_block(x, y, z, state);
            if refresh_after_decoration(state) {
                self.world.mark_post_processing(x, y, z);
            }
        }
    }

    /// Fills the box between two corners, both included.
    pub fn fill(&mut self, from: [i32; 3], to: [i32; 3], state: BlockState) {
        for y in from[1]..=to[1] {
            for x in from[0]..=to[0] {
                for z in from[2]..=to[2] {
                    self.set([x, y, z], state);
                }
            }
        }
    }

    /// Sets a block as it is, whichever way the piece faces.
    pub fn set_unturned(&mut self, pos: [i32; 3], state: BlockState) {
        let [x, y, z] = self.at(pos);
        if self.clip.contains([x, y, z]) {
            self.world.set_block(x, y, z, state);
        }
    }

    /// Fills a box with `inside`, and its outermost layer with `shell`.
    pub fn hollow(&mut self, from: [i32; 3], to: [i32; 3], shell: BlockState, inside: BlockState) {
        for y in from[1]..=to[1] {
            for x in from[0]..=to[0] {
                for z in from[2]..=to[2] {
                    let pos = [x, y, z];
                    let edge = (0..3).any(|axis| pos[axis] == from[axis] || pos[axis] == to[axis]);
                    self.set(pos, if edge { shell } else { inside });
                }
            }
        }
    }

    /// The middle of the piece's box, as vanilla rounds it.
    pub fn centre(&self) -> [i32; 3] {
        let size = self.bounds.size();
        std::array::from_fn(|axis| self.bounds.min[axis] + size[axis] / 2)
    }

    /// Stands a chest where there isn't one yet, turned away from the
    /// walls round it, with its loot still to be rolled.
    pub fn chest(&mut self, random: &mut FeatureRandom, spot: [i32; 3], loot: &str) {
        if self.holds(spot) && self.get(spot).block() != block::CHEST.block() {
            let at = self.at(spot);
            let state = shape::face_chest(self.world, at, block::CHEST);
            self.set_unturned(spot, state);
            self.world.set_block_entity(
                at,
                "minecraft:chest",
                Compound::new()
                    .with("LootTable", loot)
                    .with("LootTableSeed", random.next_i64()),
            );
        }
    }

    /// Sets a spawner of one mob, as a new spawner saves.
    pub fn spawner(&mut self, spot: [i32; 3], mob: &str) {
        self.set(spot, block::SPAWNER);
        self.world.set_block_entity(
            self.at(spot),
            "minecraft:mob_spawner",
            Compound::new()
                .with("Delay", 20i16)
                .with("MinSpawnDelay", 200i16)
                .with("MaxSpawnDelay", 800i16)
                .with("SpawnCount", 4i16)
                .with("MaxNearbyEntities", 6i16)
                .with("RequiredPlayerRange", 16i16)
                .with("SpawnRange", 4i16)
                .with("SpawnPotentials", Tag::list(Vec::new()))
                .with(
                    "SpawnData",
                    Compound::new().with("entity", Compound::new().with("id", mob)),
                ),
        );
    }

    /// Carries a column on downwards from `pos` through air and fluid
    /// until it stands on something. Over a void it leaves the bottom two
    /// blocks of the world open, as a fortress traced over the probe's
    /// empty Nether did.
    pub fn support(&mut self, [x, mut y, z]: [i32; 3], state: BlockState) {
        let [world_x, _, world_z] = self.at([x, y, z]);
        if !self.clip.contains([world_x, self.clip.min[1], world_z]) {
            return;
        }
        loop {
            let below = self.get([x, y, z]);
            let open = below.data().is_air() || !below.data().fluid.is_empty();
            if !open || self.at([x, y, z])[1] <= self.world.bounds().min_y + 1 {
                return;
            }
            self.set([x, y, z], state);
            y -= 1;
        }
    }
}

/// Blocks in built pieces that are refreshed once neighbouring chunks are decorated.
pub fn refresh_after_decoration(state: BlockState) -> bool {
    [
        block::IRON_BARS,
        block::LADDER,
        block::NETHER_BRICK_FENCE,
        block::OAK_FENCE,
        block::DARK_OAK_FENCE,
        block::TORCH,
        block::WALL_TORCH,
    ]
    .into_iter()
    .any(|marked| state.block() == marked.block())
}

pub(crate) fn world_position(bounds: Bounds, facing: Facing, [x, y, z]: [i32; 3]) -> [i32; 3] {
    let [wx, wz] = match facing {
        Facing::South => [bounds.min[0] + x, bounds.min[2] + z],
        Facing::North => [bounds.min[0] + x, bounds.max[2] - z],
        Facing::West => [bounds.max[0] - z, bounds.min[2] + x],
        Facing::East => [bounds.min[0] + z, bounds.min[2] + x],
    };
    [wx, bounds.min[1] + y, wz]
}

/// Where a piece of a branching layout joins the one before it: the block
/// its doorway starts from, the way it faces and how many pieces lie
/// between it and the first.
#[derive(Clone, Copy)]
pub(super) struct Entry {
    pub at: [i32; 3],
    pub face: Facing,
    pub depth: u8,
}

impl Entry {
    /// The box of a piece entered here, `offset` from the entry in the
    /// piece's own south-facing coordinates.
    pub fn bounds(self, [dx, dy, dz]: [i32; 3], [wide, high, long]: [i32; 3]) -> Bounds {
        let [x, y, z] = self.at;
        let min = match self.face {
            Facing::South => [x + dx, y + dy, z + dz],
            Facing::North => [x + dx, y + dy, z + dz - long + 1],
            Facing::East => [x + dz, y + dy, z + dx],
            Facing::West => [x + dz - long + 1, y + dy, z + dx],
        };
        let (span_x, span_z) = if self.face.sideways() {
            (long, wide)
        } else {
            (wide, long)
        };
        Bounds {
            min,
            max: [min[0] + span_x - 1, min[1] + high - 1, min[2] + span_z - 1],
        }
    }

    /// The way on from the far end of a piece, `across` from its low
    /// corner and `height` above its floor.
    pub fn ahead(bounds: Bounds, face: Facing, depth: u8, across: i32, height: i32) -> Self {
        let [x, y, z] = bounds.min;
        let [far_x, _, far_z] = bounds.max;
        let y = y + height;
        let at = match face {
            Facing::South => [x + across, y, far_z + 1],
            Facing::North => [x + across, y, z - 1],
            Facing::East => [far_x + 1, y, z + across],
            Facing::West => [x - 1, y, z + across],
        };
        Self {
            at,
            face,
            depth: depth + 1,
        }
    }

    /// The way out of a piece's side, `along` from its low corner. Left
    /// and right are west and east, or north and south for a piece that
    /// faces east or west, whichever end it is entered from.
    pub fn beside(
        bounds: Bounds,
        face: Facing,
        depth: u8,
        right: bool,
        height: i32,
        along: i32,
    ) -> Self {
        let [x, y, z] = bounds.min;
        let [far_x, _, far_z] = bounds.max;
        let y = y + height;
        let (at, face) = match (face.sideways(), right) {
            (false, false) => ([x - 1, y, z + along], Facing::West),
            (false, true) => ([far_x + 1, y, z + along], Facing::East),
            (true, false) => ([x + along, y, z - 1], Facing::North),
            (true, true) => ([x + along, y, far_z + 1], Facing::South),
        };
        Self {
            at,
            face,
            depth: depth + 1,
        }
    }
}

/// The ground a piece settles on: the mean height of the columns of its
/// box that fall in the chunk being decorated, found once and kept.
pub fn settle(world: &impl World, clip: &Bounds, bounds: &mut Bounds, built: &mut Built) -> bool {
    if !built.settled() {
        let (mut total, mut columns) = (0, 0);
        for z in bounds.min[2]..=bounds.max[2] {
            for x in bounds.min[0]..=bounds.max[0] {
                if clip.contains([x, clip.min[1], z]) {
                    total += world.height(Heightmap::MotionBlockingNoLeaves, x, z);
                    columns += 1;
                }
            }
        }
        if columns == 0 {
            return false;
        }
        let ground = total / columns;
        built.ground = Some(ground);
        *bounds = bounds.raised(ground - bounds.min[1]);
    }
    true
}

/// A state of `base` with one property set.
pub(super) fn with(base: BlockState, name: &str, value: &str) -> BlockState {
    base.with_str(name, value)
        .unwrap_or_else(|| panic!("{} has no {name}={value}", base.block().name()))
}

/// A swamp hut: a plank cabin on four log stilts with a rim of stairs for
/// a roof, a witch and her cat inside.
pub fn swamp_hut<W: World>(
    world: &mut W,
    clip: &Bounds,
    bounds: &mut Bounds,
    built: &mut Built,
    witch: &mut bool,
    cat: &mut bool,
) {
    if !settle(world, clip, bounds, built) {
        return;
    }
    let mut frame = Frame::new(world, clip, *bounds, built);
    let planks = block::SPRUCE_PLANKS;
    // Floor, roof and porch.
    frame.fill([1, 1, 1], [5, 1, 7], planks);
    frame.fill([1, 4, 2], [5, 4, 7], planks);
    frame.fill([2, 1, 0], [4, 1, 0], planks);
    // Walls: the front leaves a doorway.
    frame.fill([2, 2, 2], [3, 3, 2], planks);
    frame.fill([1, 2, 3], [1, 3, 6], planks);
    frame.fill([5, 2, 3], [5, 3, 6], planks);
    frame.fill([2, 2, 7], [4, 3, 7], planks);
    for [x, z] in [[1, 2], [5, 2], [1, 7], [5, 7]] {
        frame.fill([x, 0, z], [x, 3, z], block::OAK_LOG);
    }
    // Windows and what stands in them.
    frame.set([2, 3, 2], block::OAK_FENCE);
    frame.set([3, 3, 7], block::OAK_FENCE);
    frame.set([1, 3, 4], block::AIR);
    frame.set([5, 3, 4], block::AIR);
    frame.set([5, 3, 5], block::AIR);
    frame.set([1, 3, 5], block::POTTED_RED_MUSHROOM);
    frame.set([3, 2, 6], block::CRAFTING_TABLE);
    frame.set([4, 2, 6], block::CAULDRON);
    frame.set([1, 2, 1], block::OAK_FENCE);
    frame.set([5, 2, 1], block::OAK_FENCE);
    // The roof's rim, with its corners turned.
    let stairs = |facing: &str| with(block::SPRUCE_STAIRS, "facing", facing);
    frame.fill([0, 4, 1], [6, 4, 1], stairs("south"));
    frame.fill([0, 4, 2], [0, 4, 7], stairs("east"));
    frame.fill([6, 4, 2], [6, 4, 7], stairs("west"));
    frame.fill([0, 4, 8], [6, 4, 8], stairs("north"));
    frame.set([0, 4, 1], with(stairs("south"), "shape", "outer_left"));
    frame.set([6, 4, 1], with(stairs("south"), "shape", "outer_right"));
    frame.set([0, 4, 8], with(stairs("north"), "shape", "outer_right"));
    frame.set([6, 4, 8], with(stairs("north"), "shape", "outer_left"));
    for [x, z] in [[1, 2], [5, 2], [1, 7], [5, 7]] {
        frame.support([x, -1, z], block::OAK_LOG);
    }
    // The witch and her cat stand in the same spot, each spawned once.
    let home = [2, 2, 5];
    if frame.holds(home) {
        let [x, y, z] = frame.at(home);
        let entity = |id: &str| {
            glowberry_nbt::Compound::new()
                .with("id", id)
                .with(
                    "Pos",
                    glowberry_nbt::Tag::list(vec![
                        (f64::from(x) + 0.5).into(),
                        f64::from(y).into(),
                        (f64::from(z) + 0.5).into(),
                    ]),
                )
                .with(
                    "Motion",
                    glowberry_nbt::Tag::list(vec![0.0f64.into(), 0.0f64.into(), 0.0f64.into()]),
                )
                .with(
                    "Rotation",
                    glowberry_nbt::Tag::list(vec![0.0f32.into(), 0.0f32.into()]),
                )
                .with("PersistenceRequired", true)
        };
        // On peaceful the hut still counts its witch as spawned.
        if !*witch {
            *witch = true;
            if !frame.world.peaceful() {
                frame.world.add_entity(entity("minecraft:witch"));
            }
        }
        if !*cat {
            *cat = true;
            frame
                .world
                .add_entity(entity("minecraft:cat").with("variant", "minecraft:all_black"));
        }
    }
}
