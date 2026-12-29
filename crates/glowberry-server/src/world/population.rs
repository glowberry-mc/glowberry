//! One-off creature population, after the chunk's features and light.

use std::sync::Arc;

use glowberry_data::spawns::Spot;
use glowberry_data::{Aabb, EntityTypeId, TagKey, spawns, tags};
use glowberry_features::block::{Direction, supports_on};
use glowberry_features::random::{CarverRandom, FeatureRandom};
use glowberry_light::{BorderFaces, Channel, LitChunk};
use glowberry_protocol::packets::block::BlockPos;
#[cfg(test)]
use uuid::Uuid;

use super::chunk::{Chunk, ChunkPos, HEIGHT, MIN_Y};
use crate::entity::{
    mob::{Mob, MobRegistry, NaturalSpawn, vanilla::mounts},
    physics::{self, Terrain},
    saved::StoredEntity,
};

const TOP: i32 = MIN_Y + HEIGHT - 1;

/// Neighbour-supplied surface animal-light (`max(sky, block) > 8`), sampled
/// during `prelight_region` before all nine chunks are restored to isolated light.
///
/// Only columns that are dark (`<= 8`) in isolation and lit (`> 8`) by the
/// 3x3 region have their bit set, so `live_lit || pop_light` on the game
/// thread honours both game-thread darkening edits in the centre and light
/// from unloaded neighbours.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub(super) struct PopulationLight {
    /// `(x, height(map, x, z), z)` for `MOTION_BLOCKING` (0) and
    /// `MOTION_BLOCKING_NO_LEAVES` (1).
    surface: [[u64; 4]; 2],
    /// The 60 perimeter columns (`x in {0, 15}` or `z in {0, 15}`) queried at
    /// `(x.clamp(1, 14), height(map, x, z), z.clamp(1, 14))` for wide animals
    /// (`1.0 < width < 2.0`, e.g. horses, donkeys, camels, polar bears).
    inset: [u64; 2],
}

fn perimeter_bit(x: usize, z: usize) -> Option<usize> {
    if z == 0 {
        Some(x)
    } else if z == 15 {
        Some(16 + x)
    } else if x == 0 {
        Some(32 + (z - 1))
    } else if x == 15 {
        Some(46 + (z - 1))
    } else {
        None
    }
}

/// One bit per boundary block for growth, plus the light of the departing
/// neighbour. Only outstanding loads can own these, never the live world.
pub(super) struct DepartedFace {
    pub(super) wall: ChunkPos,
    support: Box<[u16]>,
    light: Arc<BorderFaces>,
}

impl super::World {
    pub(super) fn keep_departing_faces(&mut self, wall: ChunkPos) {
        if self.staged.is_none() || self.loading.is_empty() || self.chunks.is_failed(&wall) {
            return;
        }
        let chunk = &self.chunks[&wall];
        let mut light = None;
        for face in Direction::HORIZONTAL {
            let [dx, _, dz] = face.offset();
            let target = ChunkPos {
                x: wall.x + dx,
                z: wall.z + dz,
            };
            if !self.is_loading(target) {
                continue;
            }
            let support = (chunk.min_y()..chunk.max_y())
                .map(|y| {
                    let mut row = 0;
                    for along in 0..16 {
                        let edge = |d| match d {
                            -1 => 0,
                            1 => 15,
                            _ => along,
                        };
                        if supports_on(chunk.block(edge(dx), y, edge(dz)), face) {
                            row |= 1 << along;
                        }
                    }
                    row
                })
                .collect();
            let light = light.get_or_insert_with(|| {
                Arc::new(BorderFaces::saved(chunk, self.height, i32::MIN..=i32::MAX))
            });
            let edges = self.departing.entry(target).or_default();
            edges.retain(|edge| edge.wall != wall);
            edges.push(DepartedFace {
                wall,
                support,
                light: Arc::clone(light),
            });
        }
    }
}

impl Chunk {
    pub(super) fn apply_departed_faces(&mut self, at: ChunkPos, faces: &[DepartedFace]) {
        let mut answers = Vec::new();
        self.unresolved_faces(at, |pos, _| {
            let wall = ChunkPos::of_block(pos);
            if let Some(face) = faces.iter().find(|f| f.wall == wall) {
                let along = if wall.x == at.x { pos.x } else { pos.z };
                let row = face.support[(pos.y - self.min_y()) as usize];
                answers.push((pos, row & (1 << (along & 15)) != 0));
            }
        });
        if let Some(proto) = self.generation.as_mut() {
            proto.edge_support.extend(answers);
        }
        let mut borders = [None; 9];
        for face in faces {
            let (dx, dz) = (face.wall.x - at.x, face.wall.z - at.z);
            if PopulationLight::needs_border(self, dx, dz) {
                borders[(4 + dx + 3 * dz) as usize] = Some(face.light.as_ref());
            }
        }
        if borders.iter().all(Option::is_none) {
            return;
        }
        // The worker may already have sampled other, still partial neighbours.
        // Add only the light that arrived too late for that pass.
        let isolated = PopulationLight::sample(self);
        let range = PopulationLight::surface_y_range(self);
        let mut engine = glowberry_light::Relighter::new(self.light.height());
        let mut region: [Option<&mut Chunk>; 9] = Default::default();
        region[4] = Some(self);
        let (_, settled) = engine.prelight_region(
            &mut region,
            &borders,
            crate::game::ANIMAL_MIN_LIGHT,
            Some(range),
            PopulationLight::sample,
        );
        if let Some(extra) = settled.without(isolated)
            && let Some(proto) = self.generation.as_mut()
        {
            let bits = proto.population_light.get_or_insert_default();
            for i in 0..2 {
                bits.inset[i] |= extra.inset[i];
                for j in 0..4 {
                    bits.surface[i][j] |= extra.surface[i][j];
                }
            }
        }
    }
}

pub(super) type Diagonal = (ChunkPos, Arc<BorderFaces>);

impl super::World {
    /// A diagonal can shine through either unfinished side. Send unsaved
    /// edits with the load request, before IO lends out that side.
    pub(super) fn live_diagonals(
        &self,
        pos: ChunkPos,
        recent: &mut [Option<Diagonal>],
    ) -> Vec<Diagonal> {
        if self.staged.is_none() || !self.height.sky {
            return Vec::new();
        }
        let loaded = |x, z| self.chunks.contains_key(&ChunkPos { x, z });
        [(-1, -1), (1, -1), (-1, 1), (1, 1)]
            .into_iter()
            .filter_map(|(dx, dz)| {
                let (x, z) = (pos.x + dx, pos.z + dz);
                let corner = ChunkPos { x, z };
                let chunk = self.chunks.get(&corner)?;
                if self.chunks.is_failed(&corner)
                    || !(chunk.dirty || chunk.light.is_unsaved())
                    || (loaded(x, pos.z) && loaded(pos.x, z))
                {
                    return None;
                }
                if let Some(hit) = recent.iter().flatten().find(|(at, _)| *at == corner) {
                    return Some(hit.clone());
                }
                let faces = BorderFaces::saved(chunk, self.height, i32::MIN..=i32::MAX);
                let diagonal = (corner, Arc::new(faces));
                if !recent.is_empty() {
                    recent.rotate_right(1);
                    recent[0] = Some(diagonal.clone());
                }
                Some(diagonal)
            })
            .collect()
    }
}

impl PopulationLight {
    /// A saved neighbour can only change a spawn check within six steps
    /// of its edge and below the open sky. Include the inset for wide mobs.
    pub(super) fn needs_border(chunk: &Chunk, dx: i32, dz: i32) -> bool {
        if !chunk.light.height().sky || chunk.light.is_lit() {
            return false;
        }
        let distance = |offset, local| match offset {
            -1 => local + 1,
            1 => 16 - local,
            _ => 0,
        };
        let shaded = |x, y, z| {
            let light = if chunk.light.is_prelit() {
                chunk
                    .light
                    .level(Channel::Sky, x, y, z)
                    .max(chunk.light.level(Channel::Block, x, y, z))
            } else {
                let top = chunk.height(0, x, z);
                if y >= top {
                    return false;
                }
                glowberry_light::direct_sky((y..top).rev().map(|h| chunk.block(x, h, z)))
            };
            light < crate::game::ANIMAL_MIN_LIGHT
        };
        let reach = usize::from(15 - crate::game::ANIMAL_MIN_LIGHT);
        for z in 0usize..16 {
            for x in 0usize..16 {
                if distance(dx, x) + distance(dz, z) > reach {
                    continue;
                }
                // The inset can be under an overhang at either height.
                let low = chunk.height(3, x, z);
                let high = chunk.height(2, x, z);
                let dark = |y| {
                    shaded(x, y, z)
                        || (perimeter_bit(x, z).is_some()
                            && shaded(x.clamp(1, 14), y, z.clamp(1, 14)))
                };
                if dark(low) || (low != high && dark(high)) {
                    return true;
                }
            }
        }
        false
    }

    pub(super) fn border_sections(chunk: &Chunk) -> std::ops::RangeInclusive<i32> {
        let (min, max) = Self::surface_y_range(chunk);
        let reach = i32::from(15 - crate::game::ANIMAL_MIN_LIGHT);
        ((min - reach) >> 4)..=((max + reach) >> 4)
    }

    pub(super) fn surface_y_range(chunk: &Chunk) -> (i32, i32) {
        let mut min_y = i32::MAX;
        let mut max_y = i32::MIN;
        for z in 0..16 {
            for x in 0..16 {
                let y2 = chunk.height(2, x, z);
                let y3 = chunk.height(3, x, z);
                min_y = min_y.min(y2).min(y3);
                max_y = max_y.max(y2).max(y3);
            }
        }
        (min_y, max_y)
    }

    pub(super) fn sample(chunk: &Chunk) -> Self {
        let light = chunk.light();
        let lit_at = |x: usize, y: i32, z: usize| {
            crate::game::animal_light_allows(
                light.level(Channel::Sky, x, y, z),
                light.level(Channel::Block, x, y, z),
            )
        };
        let mut out = Self::default();
        for z in 0..16 {
            for x in 0..16 {
                let idx = (z << 4) | x;
                let word = idx >> 6;
                let bit = 1u64 << (idx & 63);
                let y2 = chunk.height(2, x, z);
                let y3 = chunk.height(3, x, z);
                let s2 = lit_at(x, y2, z);
                let s3 = if y3 == y2 { s2 } else { lit_at(x, y3, z) };
                if s2 {
                    out.surface[0][word] |= bit;
                }
                if s3 {
                    out.surface[1][word] |= bit;
                }
                if let Some(pbit) = perimeter_bit(x, z) {
                    let (ix, iz) = (x.clamp(1, 14), z.clamp(1, 14));
                    let i2 = lit_at(ix, y2, iz);
                    let i3 = if y3 == y2 { i2 } else { lit_at(ix, y3, iz) };
                    if i2 {
                        out.inset[0] |= 1u64 << pbit;
                    }
                    if i3 {
                        out.inset[1] |= 1u64 << pbit;
                    }
                }
            }
        }
        out
    }

    /// Keeps only bits set in `self` and unset in `isolated`, returning `None`
    /// when isolated light already covers every surface column.
    pub(super) fn without(self, isolated: Self) -> Option<Self> {
        let mut out = Self::default();
        let mut any = 0u64;
        for kind in 0..2 {
            for w in 0..4 {
                let v = self.surface[kind][w] & !isolated.surface[kind][w];
                out.surface[kind][w] = v;
                any |= v;
            }
            let v = self.inset[kind] & !isolated.inset[kind];
            out.inset[kind] = v;
            any |= v;
        }
        (any != 0).then_some(out)
    }

    pub(super) fn allows(&self, map: usize, x: usize, z: usize, cx: usize, cz: usize) -> bool {
        let kind = match map {
            2 => 0,
            3 => 1,
            _ => return false,
        };
        if cx == x && cz == z {
            let idx = (z << 4) | x;
            return (self.surface[kind][idx >> 6] >> (idx & 63)) & 1 != 0;
        }
        if cx == x.clamp(1, 14)
            && cz == z.clamp(1, 14)
            && let Some(pbit) = perimeter_bit(x, z)
        {
            return (self.inset[kind] >> pbit) & 1 != 0;
        }
        false
    }

    #[cfg(any(test, feature = "embedded"))]
    pub(super) fn write(&self, out: &mut Vec<u8>) {
        use bytes::BufMut;
        for kind in 0..2 {
            for word in self.surface[kind] {
                out.put_u64(word);
            }
            out.put_u64(self.inset[kind]);
        }
    }

    #[cfg(any(test, feature = "embedded"))]
    pub(super) fn read(input: &mut &[u8]) -> Option<Self> {
        use bytes::Buf;
        let mut out = Self::default();
        for kind in 0..2 {
            for word in &mut out.surface[kind] {
                *word = input.try_get_u64().ok()?;
            }
            out.inset[kind] = input.try_get_u64().ok()?;
        }
        Some(out)
    }
}

#[cfg(test)]
pub(super) fn surface_animal_light(chunk: &Chunk) -> [bool; 256] {
    let light = chunk.light();
    std::array::from_fn(|i| {
        let (x, z) = (i & 15, i >> 4);
        let y = chunk.height(3, x, z);
        crate::game::animal_light_allows(
            light.level(Channel::Sky, x, y, z),
            light.level(Channel::Block, x, y, z),
        ) || chunk.population_light_allows(3, x, z, x, z)
    })
}

pub(super) fn populate(
    seed: i64,
    pos: ChunkPos,
    chunk: &Chunk,
    mobs: &MobRegistry,
    biome: impl Fn([i32; 3]) -> u16,
) -> Vec<StoredEntity> {
    let mut entries = Vec::new();
    let mut individual = None;
    let mut coat = None;
    let x = pos.x * 16;
    let z = pos.z * 16;
    positions(
        seed,
        pos,
        chunk,
        mobs,
        || biome([x, TOP, z]),
        |id, at, yaw, ordinal| {
            let Some(ty) = mobs.get(id) else { return };
            let uuid = crate::host::uuid().as_u128();
            let random = individual.get_or_insert_with(|| FeatureRandom::new(uuid as i64));
            let mut mob = Mob::new(ty, uuid, at);
            mob.yaw = yaw;
            mob.head_yaw = yaw;
            let biome = biome(at.map(|axis| axis.floor() as i32));
            if ordinal == 0 {
                coat = None;
            }
            if let Some(litter) = mob.ty.hooks.generated_litter {
                litter(&mut mob, biome, &mut coat, random);
                mob.roll_spawn_traits(random);
            } else {
                mob.set_generated(
                    &Spot::of(biome),
                    ordinal,
                    glowberry_anvil::Difficulty::Normal,
                    random,
                );
                mounts::generate(&mut mob, &mut coat, random);
            }
            entries.push(StoredEntity::Mob(mob));
        },
    );
    entries
}

fn positions(
    seed: i64,
    pos: ChunkPos,
    chunk: &Chunk,
    mobs: &MobRegistry,
    biome: impl FnOnce() -> u16,
    mut place: impl FnMut(EntityTypeId, [f64; 3], f32, u8),
) {
    let mut random = CarverRandom::default();
    let [min_x, min_z] = [pos.x * 16, pos.z * 16];
    random.decoration_seed(seed, min_x, min_z);
    let mut chance = random.next_f32();
    if chance >= spawns::max_creature_probability() {
        return;
    }
    let biome = biome();
    let spawns = spawns::creatures(biome);
    if spawns.entries.is_empty() {
        return;
    }
    let size: i32 = spawns
        .entries
        .iter()
        .map(|entry| i32::from(entry.weight))
        .sum();
    while chance < spawns.probability {
        let mut choice = random.below(size);
        let group = spawns
            .entries
            .iter()
            .find(|entry| {
                choice -= i32::from(entry.weight);
                choice < 0
            })
            .unwrap();
        let count = if group.min == group.max {
            group.min
        } else {
            random.between(i32::from(group.min), i32::from(group.max)) as u8
        };
        let origin = [random.below(16), random.below(16)];
        let mut sample = origin;
        let placement = Placement::for_type(mobs, group.entity);
        let mut ordinal = 0;
        'group: for _ in 0..count {
            for _ in 0..4 {
                let placed = match placement.position(chunk, [min_x, min_z], sample, biome) {
                    Attempt::Place(at) => {
                        place(group.entity, at, random.next_f32() * 360.0, ordinal);
                        ordinal += 1;
                        true
                    }
                    Attempt::Step => false,
                    // The remaining attempts repeat these checks at the
                    // same location without consuming any random draws.
                    Attempt::Stop => break 'group,
                };
                let mut step = || {
                    [
                        random.below(5) - random.below(5),
                        random.below(5) - random.below(5),
                    ]
                };
                let [dx, dz] = step();
                sample = [sample[0] + dx, sample[1] + dz];
                while !sample.iter().all(|axis| (0..16).contains(axis)) {
                    let [dx, dz] = step();
                    sample = [origin[0] + dx, origin[1] + dz];
                }
                if placed {
                    break;
                }
            }
        }
        chance = random.next_f32();
    }
}

/// Unsupported species still need placement rules: a successful attempt
/// consumes a yaw draw and ends that member's retries.
struct Placement {
    width: f32,
    height: f32,
    floor: TagKey,
    /// The ground it wants instead in some biomes.
    other_floor: Option<(TagKey, TagKey)>,
    /// Blocks it fits inside where others don't.
    inside: Option<TagKey>,
    motion_blocking: bool,
    animal_light: bool,
    /// Skips the basic ground placement.
    anywhere: bool,
}

enum Attempt {
    /// Basic ground placement failed, so the next attempt moves.
    Step,
    /// The species rejected the ground, light or its box struck a block.
    Stop,
    Place([f64; 3]),
}

impl Placement {
    fn ground(width: f32, height: f32, floor: TagKey) -> Self {
        Self {
            width,
            height,
            floor,
            other_floor: None,
            inside: None,
            motion_blocking: false,
            animal_light: true,
            anywhere: false,
        }
    }

    fn for_type(mobs: &MobRegistry, entity: EntityTypeId) -> Self {
        const ANIMALS: TagKey = tags::block::ANIMALS_SPAWNABLE_ON;
        if let Some(mob) = mobs.get(entity) {
            let (width, height) = mob.dimensions();
            return match mob.natural_spawn() {
                Some(NaturalSpawn::Animal { ground_tag }) => Self {
                    width,
                    height,
                    floor: ground_tag,
                    other_floor: mob.hooks().other_ground,
                    inside: mob.hooks().spawns_in,
                    motion_blocking: mob.hooks().treetops,
                    animal_light: true,
                    anywhere: mob.hooks().spawns_anywhere,
                },
                _ => Self {
                    animal_light: false,
                    ..Self::ground(width, height, ANIMALS)
                },
            };
        }
        Self::ground(0.9, 1.0, ANIMALS)
    }

    fn position(&self, chunk: &Chunk, origin: [i32; 2], [x, z]: [i32; 2], biome: u16) -> Attempt {
        let map = if self.motion_blocking { 2 } else { 3 };
        let f = |value: i32| {
            f64::from(value).clamp(f64::from(self.width), 16.0 - f64::from(self.width))
        };
        let [centre_x, centre_z] = [f(x), f(z)];
        let (cx, cz) = (centre_x.floor() as usize, centre_z.floor() as usize);
        let y = chunk.height(map, x as usize, z as usize);
        let raw_below = chunk.block(x as usize, y - 1, z as usize);
        if y <= MIN_Y || !(self.anywhere || physics::is_full_block(raw_below)) {
            return Attempt::Step;
        }
        let below = chunk.block(cx, y - 1, cz);
        let block = |tag: TagKey| tag.contains(below.block().0);
        let ground = block(match self.other_floor {
            Some((floor, biomes)) if biomes.contains(biome) => floor,
            _ => self.floor,
        });
        for dy in 0..if self.anywhere { 0 } else { 2 } {
            let state = chunk.block(x as usize, y + dy, z as usize);
            let data = state.data();
            if (self.inside).is_some_and(|tag| tag.contains(state.block().0)) {
                continue;
            }
            if !data.fluid.is_empty()
                || physics::is_full_block(state)
                || tags::block::PREVENT_MOB_SPAWNING_INSIDE.contains(state.block().0)
                || tags::block::INVALID_SPAWN_INSIDE.contains(state.block().0)
            {
                return Attempt::Step;
            }
        }
        let light = chunk.light();
        let lit = !self.animal_light
            || crate::game::animal_light_allows(
                light.level(Channel::Sky, cx, y, cz),
                light.level(Channel::Block, cx, y, cz),
            )
            || chunk.population_light_allows(map, x as usize, z as usize, cx, cz);
        if !ground || !lit || (self.floor == tags::block::SAND && y >= 67) {
            return Attempt::Stop;
        }
        let radius = f64::from(self.width) / 2.0;
        let area = Aabb {
            min: [centre_x - radius, f64::from(y), centre_z - radius],
            max: [
                centre_x + radius,
                f64::from(y) + f64::from(self.height),
                centre_z + radius,
            ],
        };
        if physics::is_stuck(&ChunkTerrain(chunk), &area) {
            return Attempt::Stop;
        }
        Attempt::Place([
            f64::from(origin[0]) + centre_x,
            f64::from(y),
            f64::from(origin[1]) + centre_z,
        ])
    }
}

struct ChunkTerrain<'a>(&'a Chunk);

impl Terrain for ChunkTerrain<'_> {
    fn block(&self, pos: BlockPos) -> glowberry_data::BlockState {
        if (0..16).contains(&pos.x) && (0..16).contains(&pos.z) {
            self.0.block(pos.x as usize, pos.y, pos.z as usize)
        } else {
            glowberry_data::BlockState::AIR
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{collections::HashMap, thread, time::Duration};

    use glowberry_data::{SyncedRegistry, block};

    use super::*;
    use crate::{
        config::{Config, LevelType},
        world::World,
    };

    const EXAMPLE: ChunkPos = ChunkPos { x: 1, z: -3 };

    fn biome_id(name: &str) -> u16 {
        SyncedRegistry::get("minecraft:worldgen/biome")
            .unwrap()
            .id_of(name)
            .unwrap() as u16
    }

    #[test]
    fn live_diagonals_share_faces_only_within_a_chunk_batch() {
        let dir = tempfile::tempdir().unwrap();
        let mut world = World::open(&Config {
            world: dir.path().to_owned(),
            level_type: LevelType::Normal,
            generate_structures: false,
            seed: Some(42),
            inline_io: true,
            ..Config::default()
        })
        .unwrap();
        let corner = ChunkPos { x: 0, z: 0 };
        world.add_test_chunk(corner, biome_id("minecraft:plains"));
        let edge = BlockPos::new(0, 64, 0);
        let snapshot = |world: &mut World, z| {
            let mut batch = world.chunk_batch(true);
            for x in [-1, 1] {
                assert!(batch.chunk(ChunkPos { x, z }).is_none());
            }
            let (at, faces) = batch.diagonals.into_iter().flatten().next().unwrap();
            assert_eq!(at, corner);
            // Inline IO has not run yet. Both queued loads must own this same snapshot.
            assert_eq!(Arc::strong_count(&faces), 3);
            let mut bytes = Vec::new();
            faces.write(&mut bytes);
            let mut expected = Vec::new();
            BorderFaces::saved(
                world.loaded(corner).unwrap(),
                world.height,
                i32::MIN..=i32::MAX,
            )
            .write(&mut expected);
            assert_eq!(bytes, expected);
            bytes
        };
        world.set_block(edge, block::STONE);
        world.settle_test_light();
        let before = snapshot(&mut world, -1);
        world.set_block(edge, block::AIR);
        world.settle_test_light();
        assert_ne!(snapshot(&mut world, 1), before);
        world.shutdown();
    }

    fn flat(stripes: bool, ground: glowberry_data::BlockState) -> Chunk {
        let mut chunk = Chunk::empty();
        for x in 0..16 {
            for z in 0..16 {
                let state = if stripes && x % 2 == 0 {
                    block::STONE
                } else {
                    ground
                };
                chunk.set_block(x, 63, z, state);
            }
        }
        glowberry_light::Relighter::new(glowberry_light::Height::OVERWORLD).prelight(&mut chunk);
        chunk
    }

    #[derive(Debug, PartialEq)]
    struct Animal<'a> {
        kind: &'a str,
        pos: [f64; 3],
        yaw: f32,
        variant: Option<&'a str>,
        rabbit_age: Option<i32>,
    }

    #[test]
    fn plains_herds_keep_vanilla_order_across_retries_and_mixed_spawns() {
        let mobs = MobRegistry::vanilla();
        let biome = biome_id("minecraft:plains");
        for (seed, stripes, expected) in [
            (
                42,
                false,
                &[
                    ("minecraft:pig", [22.0, 64.0, -45.0], 302.66537),
                    ("minecraft:pig", [23.0, 64.0, -46.0], 139.73438),
                    ("minecraft:pig", [21.0, 64.0, -45.0], 181.94142),
                    ("minecraft:pig", [22.0, 64.0, -47.0], 168.87027),
                ][..],
            ),
            (
                765,
                true,
                &[
                    ("minecraft:chicken", [29.0, 64.0, -44.0], 242.71994),
                    ("minecraft:donkey", [25.0, 64.0, -38.0], 4.383931),
                    ("minecraft:chicken", [29.0, 64.0, -45.0], 64.84672),
                    ("minecraft:chicken", [31.0, 64.0, -44.0], 257.0854),
                    ("minecraft:chicken", [29.0, 64.0, -44.0], 37.867405),
                ][..],
            ),
        ] {
            let entries = populate(
                seed,
                EXAMPLE,
                &flat(stripes, block::GRASS_BLOCK),
                &mobs,
                |_| biome,
            );
            let actual = summaries(entries);
            assert_eq!(
                actual
                    .into_iter()
                    .map(|animal| (animal.kind, animal.pos, animal.yaw))
                    .collect::<Vec<_>>(),
                expected,
                "seed {seed}"
            );
        }
    }

    #[test]
    fn original_animals_survive_an_offline_pregen_and_reload() {
        let path =
            std::env::temp_dir().join(format!("glowberry-population-save-{}", Uuid::new_v4()));
        let config = Config {
            world: path.clone(),
            level_type: LevelType::Normal,
            seed: Some(42),
            worldgen_threads: 2,
            ..Config::default()
        };
        super::super::pregen::run(
            &config,
            ["4", "-1", "4", "-1"].map(String::from).into_iter(),
            |_| Ok(()),
        )
        .unwrap();
        let load = || {
            let mut world = World::open(&config).unwrap();
            let pos = ChunkPos { x: 4, z: -1 };
            world.chunk(pos);
            world.wait_for_chunks();
            let entries: Vec<_> = world
                .entity_reads()
                .into_iter()
                .flat_map(|(_, read)| {
                    read.unwrap()
                        .entries
                        .into_iter()
                        .filter_map(|entry| match entry {
                            StoredEntity::Mob(mob) => Some((mob.uuid, mob.type_id, mob.pos)),
                            _ => None,
                        })
                })
                .collect();
            world.shutdown();
            entries
        };
        let first = load();
        assert!(
            first
                .iter()
                .any(|(_, ty, pos)| ty.name() == "minecraft:cow" && *pos == [72.0, 68.0, -1.0])
        );
        assert_eq!(load(), first);
        std::fs::remove_dir_all(path).unwrap();
    }

    #[test]
    fn population_matches_vanilla_probe() {
        let Some(paths) = std::env::var_os("GLOWBERRY_MOB_TRACE") else {
            return;
        };
        let mob_types = MobRegistry::vanilla();
        let mut normal = HashMap::<i64, HashMap<_, _>>::new();
        let mut mismatches = 0;
        let mut compared = 0;
        let mut animals = 0;
        let mut matches = 0;
        let mut produced = 0;
        let mut skipped = HashMap::<String, usize>::new();
        let mut check = |title: &str, expected: &[Animal<'_>], actual: &[Animal<'_>]| {
            compared += 1;
            animals += expected.len();
            produced += actual.len();
            matches += expected
                .iter()
                .filter(|animal| actual.contains(animal))
                .count();
            if expected != actual {
                mismatches += 1;
                if mismatches <= 20 {
                    eprintln!("{title}\n  expected: {expected:?}\n    actual: {actual:?}");
                }
            }
        };
        let dumps: Vec<_> = std::env::split_paths(&paths)
            .map(|path| {
                let dump = std::fs::read_to_string(&path).unwrap();
                (path, dump)
            })
            .collect();
        let mut snapshots = Vec::new();
        let mut synthetic = Vec::new();
        for (path, dump) in &dumps {
            let mut lines = dump
                .lines()
                .filter(|l| {
                    l.starts_with("entity ") || l.starts_with("normal ") || l.starts_with("flat ")
                })
                .peekable();
            while let Some(header) = lines.next() {
                let mut fields = header.split_whitespace();
                let mode = fields.next().unwrap();
                let seed = fields.next().unwrap().parse().unwrap();
                let pos = ChunkPos {
                    x: fields.next().unwrap().parse().unwrap(),
                    z: fields.next().unwrap().parse().unwrap(),
                };
                let biome = fields.next().unwrap();
                let expected =
                    std::iter::from_fn(|| lines.next_if(|line| line.starts_with("entity ")))
                        .filter_map(|line| {
                            let mut fields = line.split_whitespace().skip(1);
                            let kind = fields.next().unwrap();
                            if EntityTypeId::from_name(kind)
                                .and_then(|id| mob_types.get(id))
                                .is_none()
                            {
                                *skipped.entry(kind.into()).or_default() += 1;
                                return None;
                            }
                            let pos =
                                std::array::from_fn(|_| fields.next().unwrap().parse().unwrap());
                            let yaw = fields.next().unwrap().parse().unwrap();
                            assert_eq!(fields.next().unwrap().parse::<f32>().unwrap(), 0.0);
                            let variant = fields.next().filter(|value| *value != "-");
                            Some(Animal {
                                kind,
                                pos,
                                yaw,
                                variant,
                                rabbit_age: (kind == "minecraft:rabbit")
                                    .then(|| fields.nth(1).unwrap().parse().unwrap()),
                            })
                        })
                        .collect::<Vec<_>>();
                if mode == "normal" {
                    if let Some(snapshot) = fields.next().filter(|field| *field != "-") {
                        snapshots.push((seed, pos, biome, path.with_file_name(snapshot), expected));
                    } else {
                        normal.entry(seed).or_default().insert(pos, expected);
                    }
                } else {
                    let mut fields = fields.peekable();
                    let stripes = fields.next_if_eq(&"striped").is_some();
                    let ground = fields.next().map_or(block::GRASS_BLOCK, |name| {
                        glowberry_data::BlockId::from_name(name)
                            .unwrap()
                            .default_state()
                    });
                    synthetic.push((seed, pos, biome, stripes, ground, expected));
                }
            }
        }
        for (seed, pos, biome, stripes, ground, expected) in synthetic {
            let biome = biome_id(&format!(
                "minecraft:{}",
                biome.trim_start_matches("minecraft:")
            ));
            let chunk = flat(stripes, ground);
            let entries = populate(seed, pos, &chunk, &mob_types, |_| biome);
            let actual = summaries(entries);
            check(&format!("flat {seed} {pos:?}"), &expected, &actual);
        }
        let mut generators = HashMap::new();
        for (seed, pos, biome, snapshot, expected) in snapshots {
            let data =
                glowberry_anvil::ChunkData::from_bytes(&std::fs::read(&snapshot).unwrap()).unwrap();
            let chunk =
                super::super::storage::load(data, glowberry_light::Height::OVERWORLD).unwrap();
            let generator = generators
                .entry(seed)
                .or_insert_with(|| glowberry_terrain::Generator::new(seed));
            let corner = [pos.x * 16, TOP, pos.z * 16];
            let entries = populate(seed, pos, &chunk, &mob_types, |at| {
                if at == corner {
                    return biome_id(biome);
                }
                if at[0] >> 4 == pos.x && at[2] >> 4 == pos.z {
                    return chunk.biome((at[0] & 15) as usize, at[1], (at[2] & 15) as usize);
                }
                let [x, y, z] = generator.biome_cell(at[0], at[1], at[2]);
                generator.biome_at_quart(x, y.clamp(MIN_Y >> 2, TOP >> 2), z)
            });
            check(
                &format!("vanilla terrain {seed} {pos:?}"),
                &expected,
                &summaries(entries),
            );
        }
        for (seed, expected) in normal {
            let path =
                std::env::temp_dir().join(format!("glowberry-population-{}", Uuid::new_v4()));
            let mut world = World::open(&Config {
                world: path.clone(),
                level_type: LevelType::Normal,
                worldgen_threads: 2,
                seed: Some(seed),
                ..Config::default()
            })
            .unwrap();
            let mut positions: Vec<_> = expected
                .keys()
                .flat_map(|&pos| super::super::pipeline::around(pos, 1))
                .collect::<std::collections::HashSet<_>>()
                .into_iter()
                .collect();
            positions.sort_unstable_by_key(|pos| (pos.z, pos.x));
            for pos in positions {
                world.chunk(pos);
            }
            let mut actual = HashMap::<ChunkPos, Vec<Animal<'static>>>::new();
            while world.waiting_chunks() > 0 {
                world.tick();
                for (pos, read) in world.entity_reads() {
                    actual
                        .entry(pos)
                        .or_default()
                        .extend(summaries(read.unwrap().entries));
                }
                thread::sleep(Duration::from_millis(1));
            }
            for (pos, expected) in expected {
                check(
                    &format!("normal {seed} {pos:?}"),
                    &expected,
                    actual.get(&pos).map_or(&[], Vec::as_slice),
                );
            }
            world.shutdown();
            std::fs::remove_dir_all(path).unwrap();
        }
        eprintln!(
            "{compared} chunks, {matches}/{animals} matching vanilla animals, {produced} placed, {skipped:?} skipped"
        );
        assert_eq!(mismatches, 0);
    }

    fn summaries(entries: Vec<StoredEntity>) -> Vec<Animal<'static>> {
        entries
            .into_iter()
            .filter_map(|entry| {
                let StoredEntity::Mob(mob) = entry else {
                    return None;
                };
                Some(Animal {
                    kind: mob.type_id.name(),
                    pos: mob.pos,
                    yaw: mob.yaw,
                    variant: mob.ty.variant_name(mob.variant, false),
                    rabbit_age: (mob.type_id.name() == "minecraft:rabbit").then_some(mob.age),
                })
            })
            .collect()
    }

    #[test]
    fn animal_population_light_matches_vanilla() {
        use glowberry_light::{Channel, Height, LitChunk, Relighter};
        let Some(path) = std::env::var_os("GLOWBERRY_ANIMAL_LIGHT_TRACE") else {
            return;
        };
        let trace = std::fs::read_to_string(path).unwrap();
        let mobs = MobRegistry::vanilla();
        let mut relighter = Relighter::new(Height::OVERWORLD);
        let mut cases = 0;
        let mut striped_cases = 0;
        let mut half_lit_cases = 0;
        let mut half_lit_chunk: Option<Chunk> = None;
        for row in trace.lines() {
            if let Some(rest) = row.strip_prefix("population ") {
                let [biome, floor, _time, sky, block_light, _darken, expected] = rest
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .try_into()
                    .unwrap();
                let sky: u8 = sky.parse().unwrap();
                let block_light: u8 = block_light.parse().unwrap();
                let expected: usize = expected.parse().unwrap();
                let floor_state = glowberry_data::BlockId::from_name(floor)
                    .unwrap()
                    .default_state();
                let mut chunk = Chunk::empty();
                let leaf_y = if sky == 15 {
                    None
                } else {
                    Some(64 + 14 - i32::from(sky))
                };
                let at_y64 = if block_light == 15 {
                    block::LIGHT.with_str("level", "15").unwrap()
                } else {
                    block::AIR
                };
                let at_y66 = if block_light == 8 || block_light == 9 {
                    block::LIGHT
                        .with_str("level", &(block_light + 2).to_string())
                        .unwrap()
                } else {
                    block::AIR
                };
                for x in 0..16 {
                    for z in 0..16 {
                        chunk.set_block(x, 63, z, floor_state);
                        chunk.set_block(x, 64, z, at_y64);
                        chunk.set_block(x, 66, z, at_y66);
                        if let Some(y) = leaf_y {
                            chunk.set_block(x, y, z, block::OAK_LEAVES);
                        }
                    }
                }
                relighter.prelight(&mut chunk);
                assert_eq!(chunk.light().level(Channel::Sky, 6, 64, 3), sky, "{row}");
                assert_eq!(
                    chunk.light().level(Channel::Block, 6, 64, 3),
                    block_light,
                    "{row}"
                );
                let biome = biome_id(biome);
                let entries = populate(42, EXAMPLE, &chunk, &mobs, |_| biome);
                assert_eq!(entries.len(), expected, "{row}");
                cases += 1;
            } else if let Some(rest) = row.strip_prefix("population-striped ") {
                let [dark_sky, dark_block, lit_sky, lit_block, expected] = rest
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .try_into()
                    .unwrap();
                let mut chunk = Chunk::empty();
                for x in 0..16 {
                    for z in 0..16 {
                        chunk.set_block(x, 63, z, block::GRASS_BLOCK);
                        chunk.set_block(x, 64 + 14, z, block::OAK_LEAVES);
                    }
                }
                chunk.set_block(7, 66, 2, block::LIGHT.with_str("level", "11").unwrap());
                relighter.prelight(&mut chunk);
                assert_eq!(
                    chunk.light().level(Channel::Sky, 6, 64, 3),
                    dark_sky.parse::<u8>().unwrap(),
                    "{row}"
                );
                assert_eq!(
                    chunk.light().level(Channel::Block, 6, 64, 3),
                    dark_block.parse::<u8>().unwrap(),
                    "{row}"
                );
                assert_eq!(
                    chunk.light().level(Channel::Sky, 7, 64, 2),
                    lit_sky.parse::<u8>().unwrap(),
                    "{row}"
                );
                assert_eq!(
                    chunk.light().level(Channel::Block, 7, 64, 2),
                    lit_block.parse::<u8>().unwrap(),
                    "{row}"
                );
                let plains = biome_id("minecraft:plains");
                let entries = populate(42, EXAMPLE, &chunk, &mobs, |_| plains);
                assert_eq!(entries.len(), expected.parse::<usize>().unwrap(), "{row}");
                striped_cases += 1;
            } else if let Some(rest) = row.strip_prefix("population-half-lit ") {
                let [seed, expected] = rest
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .try_into()
                    .unwrap();
                let seed: i64 = seed.parse().unwrap();
                let expected: usize = expected.parse().unwrap();
                let chunk = half_lit_chunk.get_or_insert_with(|| {
                    let mut chunk = Chunk::empty();
                    let light15 = block::LIGHT.with_str("level", "15").unwrap();
                    for x in 0..16 {
                        for z in 0..16 {
                            chunk.set_block(x, 63, z, block::GRASS_BLOCK);
                            chunk.set_block(x, 64 + 14, z, block::OAK_LEAVES);
                            if x >= 11 {
                                chunk.set_block(x, 66, z, light15);
                            }
                        }
                    }
                    relighter.prelight(&mut chunk);
                    assert_eq!(chunk.light().level(Channel::Sky, 6, 64, 3), 0);
                    assert_eq!(chunk.light().level(Channel::Block, 6, 64, 3), 8);
                    assert_eq!(chunk.light().level(Channel::Sky, 7, 64, 3), 0);
                    assert_eq!(chunk.light().level(Channel::Block, 7, 64, 3), 9);
                    chunk
                });
                let plains = biome_id("minecraft:plains");
                let entries = populate(seed, EXAMPLE, chunk, &mobs, |_| plains);
                assert_eq!(entries.len(), expected, "{row}");
                half_lit_cases += 1;
            }
        }
        assert!(cases > 0);
        assert!(striped_cases > 0);
        assert!(half_lit_cases > 0);
    }

    #[test]
    fn grass_and_flowers_do_not_need_saved_light() {
        let mut chunk = Chunk::empty();
        for x in 0..16 {
            for z in 0..16 {
                chunk.set_block(x, 63, z, block::GRASS_BLOCK);
                chunk.set_block(
                    x,
                    64,
                    z,
                    if x % 2 == 0 {
                        block::SHORT_GRASS
                    } else {
                        block::POPPY
                    },
                );
            }
        }
        assert!(!PopulationLight::needs_border(&chunk, -1, 0));
        chunk.set_block(2, 73, 8, block::OAK_LEAVES);
        assert!(PopulationLight::needs_border(&chunk, -1, 0));
        assert!(!PopulationLight::needs_border(&chunk, 1, 0));
    }

    #[test]
    fn open_surface_leaves_neighbours_unlit() {
        let mut region = std::array::from_fn(|_| Some(Box::new(Chunk::empty())));
        crate::world::generation::prelight_region(&mut region, &Default::default(), &mut None);
        for (slot, chunk) in region.iter().enumerate() {
            assert_eq!(chunk.as_ref().unwrap().light.has_levels(), slot == 4);
        }
    }

    #[test]
    fn population_sees_saved_neighbour_after_restart() {
        use crate::world::{
            pipeline::around,
            tests::{load_all, temp_world},
        };

        let west = ChunkPos { x: 3, z: -1 };
        let target = ChunkPos { x: 4, z: -1 };
        let config = Config {
            world: temp_world("population-restart"),
            level_type: LevelType::Normal,
            generate_structures: false,
            seed: Some(42),
            inline_io: true,
            ..Config::default()
        };
        let mut world = World::open(&config).unwrap();
        load_all(&mut world, &[west]);
        world.shutdown();

        let mut world = World::open(&config).unwrap();
        load_all(&mut world, &[target]);
        assert!(!world.chunks.contains_key(&west));
        let before = *world.population_surface_lit(target).unwrap();
        load_all(&mut world, &around(target, 1).collect::<Vec<_>>());
        let settled = surface_animal_light(&world.chunks[&target]);
        world.shutdown();
        std::fs::remove_dir_all(config.world).unwrap();
        let changed: Vec<_> = (0..256)
            .filter(|&i| before[i] != settled[i])
            .map(|i| (i & 15, i >> 4))
            .collect();
        assert!(changed.is_empty(), "changed surface light at {changed:?}");
    }

    #[test]
    fn population_keeps_light_when_the_wall_leaves_before_installation() {
        use crate::world::{tests::load_all, wait::Wait};

        let dir = tempfile::tempdir().unwrap();
        let config = Config {
            world: dir.path().to_owned(),
            level_type: LevelType::Normal,
            generate_structures: false,
            seed: Some(42),
            inline_io: true,
            ..Config::default()
        };
        let west = ChunkPos { x: 3, z: -1 };
        let target = ChunkPos { x: 4, z: -1 };
        let mut world = World::open(&config).unwrap();
        load_all(&mut world, &[west]);
        world.set_views(Vec::new());
        world.io.flush().try_recv().unwrap();
        assert!(world.chunk(target).is_none());
        let mut wait = Wait::new("the shaded chunk");
        let mut reply = world.io.next_loaded();
        while reply.is_none() {
            wait.on_world(&world);
            world.io.drive();
            reply = world.io.next_loaded();
        }
        world.unload_unless(|_| false);
        assert!(!world.chunks.contains_key(&west));
        world.install_chunks(|_| reply.take());
        assert!(world.departing.is_empty());
        let before = *world.population_surface_lit(target).unwrap();
        let neighbours = crate::world::pipeline::around(target, 1).collect::<Vec<_>>();
        load_all(&mut world, &neighbours);
        assert_eq!(before, surface_animal_light(&world.chunks[&target]));
        world.shutdown();
    }

    #[test]
    fn isolated_chunk_populates_with_settled_border_light_and_saves_full() {
        for threads in [1, 2] {
            let path = std::env::temp_dir().join(format!(
                "glowberry-pop-isolated-{threads}-{}",
                Uuid::new_v4()
            ));
            let config = Config {
                world: path.clone(),
                level_type: LevelType::Normal,
                generate_structures: false,
                seed: Some(42),
                worldgen_threads: threads,
                ..Config::default()
            };
            let target = ChunkPos { x: 4, z: -1 };
            let first = {
                let mut world = World::open(&config).unwrap();
                world.chunk(target);
                let mut got = Vec::new();
                world.wait_for_chunks();
                for (pos, read) in world.entity_reads() {
                    if pos == target {
                        got.extend(summaries(read.unwrap().entries));
                    }
                }
                assert!(
                    got.iter()
                        .any(|a| a.kind == "minecraft:cow" && a.pos == [72.0, 68.0, -1.0]),
                    "threads={threads}: prelight against decorated neighbours should allow vanilla's cow at (72, 68, -1): {got:?}"
                );
                // Loading the eight neighbours afterwards must not change what population produces.
                for pos in super::super::pipeline::around(target, 1) {
                    if pos != target {
                        world.chunk(pos);
                    }
                }
                world.wait_for_chunks();
                assert_eq!(
                    got,
                    summaries(world.generated_mobs(target)),
                    "threads={threads}: isolated chunk population differed from settled 3x3 light"
                );
                world.shutdown();
                got
            };
            let mut regions = glowberry_anvil::RegionStorage::new(
                path.join("dimensions/minecraft/overworld/region"),
                glowberry_anvil::Compression::default(),
                4,
            );
            let saved = glowberry_anvil::ChunkData::from_bytes(
                &regions.read(target.x, target.z).unwrap().unwrap(),
            )
            .unwrap();
            assert_eq!(
                &*saved.status, "minecraft:full",
                "threads={threads}: isolated chunk should save full after promotion"
            );
            drop(regions);

            // Reopening must not repopulate an already-populated chunk.
            let mut world = World::open(&config).unwrap();
            world.chunk(target);
            world.wait_for_chunks();
            assert!(
                world.entity_reads().is_empty(),
                "threads={threads}: reopened chunk should not repopulate"
            );
            assert!(!first.is_empty());
            world.shutdown();
            std::fs::remove_dir_all(path).unwrap();
        }
    }

    #[test]
    fn animal_population_real_worldgen_matches_vanilla() {
        let Some(paths) = std::env::var_os("GLOWBERRY_MOB_TRACE") else {
            return;
        };
        let mob_types = MobRegistry::vanilla();
        let mut recordings = HashMap::<i64, Vec<HashMap<ChunkPos, Vec<Animal<'_>>>>>::new();
        let dumps: Vec<_> = std::env::split_paths(&paths)
            .map(|path| std::fs::read_to_string(&path).unwrap())
            .collect();
        for dump in &dumps {
            let mut per_seed = HashMap::<i64, HashMap<ChunkPos, Vec<Animal<'_>>>>::new();
            let mut lines = dump
                .lines()
                .filter(|l| l.starts_with("entity ") || l.starts_with("normal "))
                .peekable();
            while let Some(header) = lines.next() {
                let mut fields = header.split_whitespace();
                if fields.next() != Some("normal") {
                    continue;
                }
                let seed: i64 = fields.next().unwrap().parse().unwrap();
                let pos = ChunkPos {
                    x: fields.next().unwrap().parse().unwrap(),
                    z: fields.next().unwrap().parse().unwrap(),
                };
                let _biome = fields.next().unwrap();
                let expected =
                    std::iter::from_fn(|| lines.next_if(|line| line.starts_with("entity ")))
                        .filter_map(|line| {
                            let mut fields = line.split_whitespace().skip(1);
                            let kind = fields.next().unwrap();
                            EntityTypeId::from_name(kind).and_then(|id| mob_types.get(id))?;
                            let pos =
                                std::array::from_fn(|_| fields.next().unwrap().parse().unwrap());
                            let yaw = fields.next().unwrap().parse().unwrap();
                            assert_eq!(fields.next().unwrap().parse::<f32>().unwrap(), 0.0);
                            let variant = fields.next().filter(|value| *value != "-");
                            Some(Animal {
                                kind,
                                pos,
                                yaw,
                                variant,
                                rabbit_age: (kind == "minecraft:rabbit")
                                    .then(|| fields.nth(1).unwrap().parse().unwrap()),
                            })
                        })
                        .collect::<Vec<_>>();
                if fields.next().filter(|field| *field != "-").is_none() {
                    per_seed.entry(seed).or_default().insert(pos, expected);
                }
            }
            for (seed, chunks) in per_seed {
                recordings.entry(seed).or_default().push(chunks);
            }
        }
        assert!(
            !recordings.is_empty(),
            "GLOWBERRY_MOB_TRACE had no non-snapshot normal chunks"
        );
        for (seed, seed_recordings) in recordings {
            let mut box_set = std::collections::HashSet::new();
            for rec in &seed_recordings {
                box_set.extend(rec.keys().copied());
            }
            let mut box_chunks: Vec<_> = box_set.iter().copied().collect();
            box_chunks.sort_unstable_by_key(|pos| (pos.z, pos.x));
            let mut halo: Vec<_> = box_chunks
                .iter()
                .flat_map(|&pos| super::super::pipeline::around(pos, 1))
                .filter(|pos| !box_set.contains(pos))
                .collect::<std::collections::HashSet<_>>()
                .into_iter()
                .collect();
            halo.sort_unstable_by_key(|pos| (pos.z, pos.x));

            let rec_counts: Vec<usize> = seed_recordings
                .iter()
                .map(|rec| rec.values().map(Vec::len).sum())
                .collect();
            let min_rec = *rec_counts.iter().min().unwrap();
            let max_rec = *rec_counts.iter().max().unwrap();

            // Test both parities first (1 thread odd-first, 2 threads even-first)
            // so every chunk in the box, interior and perimeter alike, is tested
            // populating before any of its cardinal neighbours enters `World`.
            for (threads, first_parity) in [(1, 1), (2, 0)] {
                let path = std::env::temp_dir().join(format!(
                    "glowberry-pop-real-{seed}-{threads}-p{first_parity}-{}",
                    Uuid::new_v4()
                ));
                let mut world = World::open(&Config {
                    world: path.clone(),
                    level_type: LevelType::Normal,
                    generate_structures: false,
                    worldgen_threads: threads,
                    seed: Some(seed),
                    ..Config::default()
                })
                .unwrap();
                let mut actual = HashMap::<ChunkPos, Vec<Animal<'static>>>::new();
                let mut drain = |world: &mut World| {
                    while world.waiting_chunks() > 0 {
                        world.tick();
                        for (pos, read) in world.entity_reads() {
                            actual
                                .entry(pos)
                                .or_default()
                                .extend(summaries(read.unwrap().entries));
                        }
                        thread::sleep(Duration::from_millis(1));
                    }
                };
                // Load ONLY the recorded box first (no halo loaded into World)
                // in checkerboard order so every chunk of `first_parity` populates
                // with none of its cardinal neighbours loaded in `World`.
                let mut first_parity_lit = HashMap::<ChunkPos, [bool; 256]>::new();
                for parity in [first_parity, 1 - first_parity] {
                    for &pos in &box_chunks {
                        if (pos.x + pos.z).rem_euclid(2) == parity {
                            world.chunk(pos);
                        }
                    }
                    drain(&mut world);
                    if parity == first_parity {
                        for &pos in &box_chunks {
                            if (pos.x + pos.z).rem_euclid(2) == first_parity {
                                let cols = *world
                                    .population_surface_lit(pos)
                                    .expect("promoted chunk recorded population light");
                                first_parity_lit.insert(pos, cols);
                            }
                        }
                    }
                }
                // Now load the 1-chunk halo so every chunk in the box has all
                // eight neighbours loaded and light-drained for comparison.
                for &pos in &halo {
                    world.chunk(pos);
                }
                drain(&mut world);

                let mut light_diffs = 0;
                let mut unsettled_cols = 0;
                let mut placed = 0;
                for &pos in &box_chunks {
                    let got = actual.get(&pos).map_or(&[][..], Vec::as_slice);
                    placed += got.len();
                    let chunk = world.chunk(pos).unwrap();
                    if let Some(before) = first_parity_lit.get(&pos) {
                        let light = chunk.light();
                        for (i, &was_lit) in before.iter().enumerate() {
                            let (x, z) = (i & 15, i >> 4);
                            let y = chunk.height(3, x, z);
                            let now_lit = crate::game::animal_light_allows(
                                light.level(Channel::Sky, x, y, z),
                                light.level(Channel::Block, x, y, z),
                            );
                            if was_lit != now_lit {
                                unsettled_cols += 1;
                            }
                        }
                    }
                    for animal in got {
                        let id = EntityTypeId::from_name(animal.kind).unwrap();
                        if Placement::for_type(&mob_types, id).animal_light {
                            let x = (animal.pos[0].floor() as i32 & 15) as usize;
                            let y = animal.pos[1].floor() as i32;
                            let z = (animal.pos[2].floor() as i32 & 15) as usize;
                            let sky = chunk.light().level(Channel::Sky, x, y, z);
                            let block = chunk.light().level(Channel::Block, x, y, z);
                            assert!(
                                crate::game::animal_light_allows(sky, block),
                                "animal {animal:?} placed at unsettled/dark settled column (sky={sky}, block={block})"
                            );
                        }
                    }
                    let settled = summaries(world.generated_mobs(pos));
                    if got != settled.as_slice() {
                        light_diffs += 1;
                        eprintln!(
                            "unsettled light diff (seed={seed} threads={threads} first_parity={first_parity}) {pos:?}\n  during:  {got:?}\n  settled: {settled:?}"
                        );
                    }
                }
                let best_match = seed_recordings
                    .iter()
                    .map(|rec| {
                        let matched: usize = rec
                            .iter()
                            .map(|(pos, expected)| {
                                let got = actual.get(pos).map_or(&[][..], Vec::as_slice);
                                expected.iter().filter(|a| got.contains(a)).count()
                            })
                            .sum();
                        let total: usize = rec.values().map(Vec::len).sum();
                        (matched, total)
                    })
                    .max_by_key(|&(m, _)| m)
                    .unwrap();
                eprintln!(
                    "real worldgen seed={seed} threads={threads} first_parity={first_parity}: placed={placed} vanilla={min_rec}..={max_rec} best={}/{} unsettled_diffs={light_diffs} unsettled_cols={unsettled_cols}",
                    best_match.0, best_match.1
                );
                assert_eq!(
                    light_diffs, 0,
                    "population read unsettled border light (seed={seed}, threads={threads}, first_parity={first_parity})"
                );
                assert_eq!(
                    unsettled_cols, 0,
                    "surface animal-light predicate changed after neighbours loaded (seed={seed}, threads={threads}, first_parity={first_parity})"
                );
                if max_rec == 0 {
                    assert_eq!(placed, 0, "seed={seed}: expected no animals");
                } else {
                    let lo = min_rec / 2;
                    let hi = max_rec * 3 / 2 + 4;
                    assert!(
                        (lo..=hi).contains(&placed),
                        "seed={seed} threads={threads} first_parity={first_parity}: placed {placed} outside {lo}..={hi} (vanilla recordings: {rec_counts:?})"
                    );
                }
                world.shutdown();
                std::fs::remove_dir_all(path).unwrap();
            }
        }
    }
}
