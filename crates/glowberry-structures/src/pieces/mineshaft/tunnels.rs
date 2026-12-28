//! The chambers, shafts and timber supports placed one chunk at a time.

use glowberry_data::{BlockState, block, tags};
use glowberry_features::{
    block::{Direction, supports_on},
    decoration::Heightmap,
    random::FeatureRandom,
};
use glowberry_nbt::{Compound, Tag};

use crate::{
    World,
    start::{Bounds, Built, Facing},
};

use super::{
    super::built::{Frame, with},
    MinePiece, Passage, SpawnerSpots,
};

const AIR: BlockState = block::CAVE_AIR;

struct Timber {
    plank: BlockState,
    fence: BlockState,
    log: BlockState,
}

impl Timber {
    fn new(mesa: bool) -> Self {
        if mesa {
            Self {
                plank: block::DARK_OAK_PLANKS,
                fence: block::DARK_OAK_FENCE,
                log: block::DARK_OAK_LOG,
            }
        } else {
            Self {
                plank: block::OAK_PLANKS,
                fence: block::OAK_FENCE,
                log: block::OAK_LOG,
            }
        }
    }

    fn can_replace(&self, state: BlockState) -> bool {
        ![self.plank, self.fence, self.log, block::IRON_CHAIN]
            .into_iter()
            .any(|kept| kept.block() == state.block())
    }
}

struct Tunnel<'a, W> {
    frame: Frame<'a, W>,
    wood: Timber,
}

impl<W: World> Tunnel<'_, W> {
    fn get(&self, spot: [i32; 3]) -> BlockState {
        if self.frame.holds(spot) {
            self.frame.get(spot)
        } else {
            block::AIR
        }
    }

    fn set(&mut self, spot: [i32; 3], state: BlockState) {
        if self.frame.holds(spot) && self.wood.can_replace(self.frame.get(spot)) {
            self.frame.set(spot, state);
        }
    }

    fn fill(&mut self, from: [i32; 3], to: [i32; 3], state: BlockState) {
        for y in from[1]..=to[1] {
            for x in from[0]..=to[0] {
                for z in from[2]..=to[2] {
                    self.set([x, y, z], state);
                }
            }
        }
    }

    fn underground(&self, spot: [i32; 3]) -> bool {
        let [x, y, z] = self.frame.at(spot);
        self.frame.holds(spot) && y + 1 < self.frame.world.height(Heightmap::OceanFloorWg, x, z)
    }

    fn floor(&mut self, [x, y, z]: [i32; 3]) {
        let spot = [x, y, z];
        if self.underground(spot) && !supports_on(self.get(spot), Direction::Up) {
            // The floor crosses chains and fences from earlier passages.
            self.frame.set(spot, self.wood.plank);
        }
    }
}

pub(in crate::pieces) fn place(
    piece: &mut MinePiece,
    world: &mut impl World,
    random: &mut FeatureRandom,
    clip: &Bounds,
    bounds: Bounds,
) {
    if blocked(world, bounds, *clip) {
        return;
    }
    let face = match piece.passage {
        Passage::Corridor { face, .. } | Passage::Stairs(face) => face,
        _ => Facing::South,
    };
    let mut size = bounds.size();
    if face.sideways() {
        size.swap(0, 2)
    }
    let built = Built {
        facing: face,
        size,
        ground: None,
    };
    let spawner_spots = piece.pending_spawner(bounds);
    let previous_spawner =
        spawner_spots.is_some_and(|spots| world.has_cave_spider_spawner(spots.positions()));
    let mut tunnel = Tunnel {
        frame: Frame::new(world, clip, bounds, &built),
        wood: Timber::new(piece.mesa),
    };
    match &mut piece.passage {
        Passage::Chamber(entrances) => chamber(&mut tunnel, size, bounds.min, entrances),
        Passage::Stairs(_) => stairs(&mut tunnel),
        Passage::Crossway { upper, .. } => crossway(&mut tunnel, *upper),
        Passage::Corridor {
            segments,
            rails,
            spiders,
            spawner,
            ..
        } => {
            *spawner |= previous_spawner;
            corridor(
                &mut tunnel,
                random,
                i32::from(*segments),
                *rails,
                *spiders,
                spawner,
                spawner_spots,
            );
        }
    }
}

/// The border that this chunk will open must stay clear of water and lava.
fn blocked(world: &impl World, bounds: Bounds, clip: Bounds) -> bool {
    let border = bounds.expanded(1);
    let min = std::array::from_fn::<_, 3, _>(|i| border.min[i].max(clip.min[i]));
    let max = std::array::from_fn::<_, 3, _>(|i| border.max[i].min(clip.max[i]));
    // The biome query rounds half blocks towards zero, even at a chunk edge.
    let [x, y, z] = std::array::from_fn(|i| min[i].midpoint(max[i]));
    let biome = world.biome(x, y, z);
    if tags::worldgen_biome::MINESHAFT_BLOCKING.contains(biome) {
        return true;
    }
    let wet = |x, y, z| !world.block(x, y, z).data().fluid.is_empty();
    for x in min[0]..=max[0] {
        for z in min[2]..=max[2] {
            if wet(x, min[1], z) || wet(x, max[1], z) {
                return true;
            }
        }
    }
    for x in min[0]..=max[0] {
        for y in min[1]..=max[1] {
            if wet(x, y, min[2]) || wet(x, y, max[2]) {
                return true;
            }
        }
    }
    for y in min[1]..=max[1] {
        for z in min[2]..=max[2] {
            if wet(min[0], y, z) || wet(max[0], y, z) {
                return true;
            }
        }
    }
    false
}

fn chamber(
    tunnel: &mut Tunnel<'_, impl World>,
    [wide, high, deep]: [i32; 3],
    min: [i32; 3],
    entrances: &[Bounds],
) {
    tunnel.fill([0, 1, 0], [wide - 1, 3, deep - 1], AIR);
    for entrance in entrances {
        let Bounds {
            min: near,
            max: far,
        } = entrance.moved(min.map(|axis| -axis));
        tunnel.fill([near[0], far[1] - 2, near[2]], far, AIR);
    }
    let radii = [wide as f32 / 2.0, (high - 4) as f32, deep as f32 / 2.0];
    for y in 4..high {
        for x in 0..wide {
            for z in 0..deep {
                let dx = (x as f32 - radii[0]) / radii[0];
                let dy = (y - 4) as f32 / radii[1];
                let dz = (z as f32 - radii[2]) / radii[2];
                if dx * dx + dy * dy + dz * dz <= 1.05 {
                    tunnel.set([x, y, z], AIR);
                }
            }
        }
    }
}

fn stairs(tunnel: &mut Tunnel<'_, impl World>) {
    tunnel.fill([0, 5, 0], [2, 7, 1], AIR);
    tunnel.fill([0, 0, 7], [2, 2, 8], AIR);
    for z in 2..=6 {
        tunnel.fill([0, (6 - z).max(1), z], [2, 9 - z, z], AIR);
    }
}

fn crossway(tunnel: &mut Tunnel<'_, impl World>, upper: bool) {
    tunnel.fill([1, 0, 0], [3, 2, 4], AIR);
    tunnel.fill([0, 0, 1], [4, 2, 3], AIR);
    let top = if upper { 6 } else { 2 };
    if upper {
        tunnel.fill([1, 4, 0], [3, 6, 4], AIR);
        tunnel.fill([0, 4, 1], [4, 6, 3], AIR);
        tunnel.fill([1, 3, 1], [3, 3, 3], AIR);
    }
    for x in [1, 3] {
        for z in [1, 3] {
            if !tunnel.get([x, top + 1, z]).data().is_air() {
                tunnel.fill([x, 0, z], [x, top, z], tunnel.wood.plank);
            }
        }
    }
    for x in 0..=4 {
        for z in 0..=4 {
            tunnel.floor([x, -1, z]);
        }
    }
}

fn corridor(
    tunnel: &mut Tunnel<'_, impl World>,
    random: &mut FeatureRandom,
    segments: i32,
    rails: bool,
    spiders: bool,
    spawner: &mut bool,
    spawner_spots: Option<SpawnerSpots>,
) {
    let end = segments * 5 - 1;
    tunnel.fill([0, 0, 0], [2, 1, end], AIR);
    for x in 0..=2 {
        for z in 0..=end {
            if random.next_f32() <= 0.8 {
                tunnel.set([x, 2, z], AIR);
            }
        }
    }
    if spiders {
        for y in 0..=1 {
            for x in 0..=2 {
                for z in 0..=end {
                    let spot = [x, y, z];
                    if random.next_f32() <= 0.6 && tunnel.underground(spot) {
                        tunnel.set(spot, block::COBWEB);
                    }
                }
            }
        }
    }
    for z in (2..=end).step_by(5) {
        support(tunnel, random, z);
        for (offset, chance) in [(-1, 0.1), (1, 0.1), (-2, 0.05), (2, 0.05)] {
            for x in [0, 2] {
                web(tunnel, random, [x, 2, z + offset], chance);
            }
        }
        for [x, z] in [[2, z - 1], [0, z + 1]] {
            if random.below(100) == 0 {
                minecart(tunnel, random, [x, 0, z]);
            }
        }
        if spiders && !*spawner {
            let spot = [1, 0, z + random.below(3) - 1];
            if tunnel.underground(spot) {
                *spawner = true;
                let at = tunnel.frame.at(spot);
                if let Some(spots) = spawner_spots
                    && tunnel
                        .frame
                        .world
                        .claim_cave_spider_spawner(at, spots.positions())
                {
                    cave_spider_spawner(tunnel, spot);
                }
            }
        }
    }
    for x in 0..=2 {
        for z in 0..=end {
            tunnel.floor([x, -1, z]);
        }
    }
    for z in [Some(2), (segments > 1).then_some(end - 2)]
        .into_iter()
        .flatten()
    {
        for x in [0, 2] {
            anchor_platform(tunnel, [x, -1, z]);
        }
    }
    if rails {
        for z in 0..=end {
            let below = tunnel.get([1, -1, z]);
            if !below.data().is_air() && supports_on(below, Direction::Up) {
                let spot = [1, 0, z];
                let chance = if tunnel.underground(spot) { 0.7 } else { 0.9 };
                if random.next_f32() <= chance {
                    tunnel.set(spot, block::RAIL);
                }
            }
        }
    }
}

/// Logs rest on the ground below a timber floor. Where the ceiling is closer,
/// a fence and chains hang the same floor from above.
fn anchor_platform(tunnel: &mut Tunnel<'_, impl World>, [x, y, z]: [i32; 3]) {
    if tunnel.get([x, y, z]).block() != tunnel.wood.plank.block() {
        return;
    }
    let world_y = tunnel.frame.at([x, y, z])[1];
    let bounds = tunnel.frame.world.bounds();
    let mut down = true;
    let mut up = true;
    for distance in 1..=50 {
        // The footing can sit one block below twenty logs.
        if down && distance <= 21 && world_y - distance > bounds.min_y {
            let below = tunnel.get([x, y - distance, z]);
            if supports_on(below, Direction::Up) {
                for at in y - distance + 1..y {
                    tunnel.frame.set([x, at, z], tunnel.wood.log);
                }
                return;
            }
            down = below.data().is_air() || !below.data().fluid.is_empty();
        } else {
            down = false;
        }
        if up && world_y + distance <= bounds.max_y {
            let above = tunnel.get([x, y + distance, z]);
            if above.block() == tunnel.wood.fence.block() || supports_on(above, Direction::Down) {
                // The hanging anchor has no horizontal fence connections.
                tunnel.frame.set_unturned([x, y + 1, z], tunnel.wood.fence);
                for at in y + 2..y + distance {
                    tunnel.frame.set([x, at, z], block::IRON_CHAIN);
                }
                return;
            }
            up = above.data().is_air() || !above.data().fluid.is_empty();
        } else {
            up = false;
        }
        if !down && !up {
            break;
        }
    }
}

fn support(tunnel: &mut Tunnel<'_, impl World>, random: &mut FeatureRandom, z: i32) {
    if (0..=2).any(|x| tunnel.get([x, 3, z]).data().is_air()) {
        return;
    }
    let west = with(tunnel.wood.fence, "west", "true");
    let east = with(tunnel.wood.fence, "east", "true");
    tunnel.fill([0, 0, z], [0, 1, z], west);
    tunnel.fill([2, 0, z], [2, 1, z], east);
    let plank = tunnel.wood.plank;
    if random.below(4) == 0 {
        tunnel.set([0, 2, z], plank);
        tunnel.set([2, 2, z], plank);
    } else {
        tunnel.fill([0, 2, z], [2, 2, z], plank);
        if random.next_f32() < 0.05 {
            tunnel.set([1, 2, z - 1], with(block::WALL_TORCH, "facing", "north"));
        }
        if random.next_f32() < 0.05 {
            tunnel.set([1, 2, z + 1], with(block::WALL_TORCH, "facing", "south"));
        }
    }
}

fn web(
    tunnel: &mut Tunnel<'_, impl World>,
    random: &mut FeatureRandom,
    spot: [i32; 3],
    chance: f32,
) {
    if !tunnel.underground(spot) || random.next_f32() >= chance {
        return;
    }
    let [x, y, z] = spot;
    let mut attached = 0;
    for side in [
        Direction::Down,
        Direction::Up,
        Direction::North,
        Direction::South,
        Direction::West,
        Direction::East,
    ] {
        let [dx, dy, dz] = side.offset();
        let block = tunnel.get([x + dx, y + dy, z + dz]);
        if supports_on(block, side.opposite()) {
            attached += 1;
            if attached == 2 {
                tunnel.set(spot, block::COBWEB);
                break;
            }
        }
    }
}

fn minecart(tunnel: &mut Tunnel<'_, impl World>, random: &mut FeatureRandom, [x, y, z]: [i32; 3]) {
    let spot = [x, y, z];
    if !tunnel.frame.holds(spot)
        || !tunnel.get(spot).data().is_air()
        || tunnel.get([x, y - 1, z]).data().is_air()
    {
        return;
    }
    let rail = if random.next_bool() {
        block::RAIL
    } else {
        with(block::RAIL, "shape", "east_west")
    };
    tunnel.set(spot, rail);
    let pos = tunnel
        .frame
        .at(spot)
        .map(|block| Tag::from(f64::from(block) + 0.5));
    tunnel.frame.world.add_entity(
        Compound::new()
            .with("id", "minecraft:chest_minecart")
            .with("Air", 300i16)
            .with("Fire", 0i16)
            .with("FlippedRotation", false)
            .with("HasTicked", true)
            .with("Invulnerable", false)
            .with("OnGround", false)
            .with("PortalCooldown", 0i32)
            .with("fall_distance", 0.0f64)
            .with("Pos", Tag::list(pos))
            .with("Motion", Tag::list(vec![Tag::from(0.0f64); 3]))
            .with("Rotation", Tag::list(vec![Tag::from(0.0f32); 2]))
            .with("LootTable", "minecraft:chests/abandoned_mineshaft")
            .with("LootTableSeed", random.next_i64()),
    );
}

fn cave_spider_spawner(tunnel: &mut Tunnel<'_, impl World>, spot: [i32; 3]) {
    tunnel.frame.set(spot, block::SPAWNER);
    let pos = tunnel.frame.at(spot);
    let data = Compound::new()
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
            Compound::new().with(
                "entity",
                Compound::new().with("id", "minecraft:cave_spider"),
            ),
        );
    tunnel
        .frame
        .world
        .set_block_entity(pos, "minecraft:mob_spawner", data);
}
