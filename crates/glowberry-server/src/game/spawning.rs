//! Natural spawning runs after scheduled ticks and before random block ticks.
mod jockeys;
mod patrol;
mod reinforcements;
mod setup;
mod siege;
mod trader;

use std::collections::{HashMap, HashSet};
use std::hash::BuildHasherDefault;

use glowberry_anvil::Difficulty;
use glowberry_data::{
    Aabb, block,
    spawns::{self, Category, Counts},
    tags,
};
use glowberry_features::random::{CarverRandom, FeatureRandom};
use glowberry_light::{Channel, LitChunk};
use glowberry_protocol::packets::{block::BlockPos, play::GameMode};
#[cfg(test)]
use uuid::Uuid;

use super::{Game, Player, entity_chunks::EntityChunkState};
use crate::{
    entity::{
        intersects,
        mob::{
            BABY_AGE, Comfort, Mob, NaturalSpawn, RegisteredMob, Swimmer,
            vanilla::{aquatic, cube, frostbite},
        },
        physics,
    },
    world::{ChunkHasher, SpawnBoundsCache, World, chunk::ChunkPos},
};

const RANGE: f64 = 128.0;
const CAP_RADIUS: i32 = 8;
const FULL_CAP_AREA: u32 = (2 * CAP_RADIUS + 1).pow(2) as u32;
const CREATURE_INTERVAL: i64 = 400;
/// Animals take to any ground this bright, and monsters to none.
const COMFORTABLE_LIGHT: u8 = 12;

fn global_cap(category: Category, area: usize) -> u32 {
    category.cap() * area as u32 / FULL_CAP_AREA
}

#[derive(Clone, Copy)]
struct Anchor {
    at: [f64; 3],
    centre: ChunkPos,
    counts: Counts,
}

impl Anchor {
    fn in_range(self, chunk: ChunkPos) -> bool {
        let dx = f64::from(chunk.x * 16 + 8) - self.at[0];
        let dz = f64::from(chunk.z * 16 + 8) - self.at[2];
        dx * dx + dz * dz < RANGE * RANGE
    }

    fn ticks(self, chunk: ChunkPos, view_distance: u32) -> bool {
        self.centre.x.abs_diff(chunk.x) <= view_distance
            && self.centre.z.abs_diff(chunk.z) <= view_distance
    }
}

#[derive(Clone, Copy)]
enum AnchorOrder {
    Unsorted,
    X,
    Z,
}

impl AnchorOrder {
    fn prepare(anchors: &mut [Anchor]) -> Self {
        // For small groups a linear scan costs less than two binary searches.
        if anchors.len() < 32 {
            return Self::Unsorted;
        }
        let mut min = anchors[0].centre;
        let mut max = min;
        for anchor in &*anchors {
            let p = anchor.centre;
            min.x = min.x.min(p.x);
            min.z = min.z.min(p.z);
            max.x = max.x.max(p.x);
            max.z = max.z.max(p.z);
        }
        let (x, z) = (max.x.abs_diff(min.x), max.z.abs_diff(min.z));
        if x.max(z) <= 2 * CAP_RADIUS as u32 {
            return Self::Unsorted;
        }
        if x >= z {
            anchors.sort_unstable_by_key(|a| a.centre.x);
            Self::X
        } else {
            anchors.sort_unstable_by_key(|a| a.centre.z);
            Self::Z
        }
    }

    fn nearby(self, anchors: &[Anchor], chunk: ChunkPos) -> Option<Nearby> {
        // A player just inside the circle can be eight chunks away on either
        // side. Keep both endpoints and test the exact distance below.
        let bounds = |key: fn(ChunkPos) -> i32| {
            let c = key(chunk);
            let start = anchors.partition_point(|a| key(a.centre) < c - CAP_RADIUS);
            let len = anchors[start..].partition_point(|a| key(a.centre) <= c + CAP_RADIUS);
            start..start + len
        };
        let mut range = match self {
            Self::Unsorted => 0..anchors.len(),
            Self::X => bounds(|p| p.x),
            Self::Z => bounds(|p| p.z),
        };
        let first = range.find(|&i| anchors[i].in_range(chunk))?;
        Some(Nearby {
            chunk,
            first,
            end: range.end,
        })
    }
}

// The first matching player is often enough for every category. Only look
// for another when that player's cap is full.
struct Nearby {
    chunk: ChunkPos,
    first: usize,
    end: usize,
}

impl Nearby {
    fn open(&self, anchors: &[Anchor], category: Category) -> bool {
        let open = |anchor: &Anchor| anchor.counts[category as usize] < category.cap();
        open(&anchors[self.first])
            || anchors[self.first + 1..self.end]
                .iter()
                .any(|a| open(a) && a.in_range(self.chunk))
    }
}

#[derive(Default)]
struct Density(Vec<(i64, f64)>);

impl Density {
    fn add(&mut self, pos: BlockPos, cost: &spawns::SpawnCost) {
        if cost.charge > 0.0 {
            self.0.push((pos.packed(), cost.charge));
        }
    }

    fn allows(&self, pos: BlockPos, cost: &spawns::SpawnCost) -> bool {
        if cost.charge == 0.0 {
            return true;
        }
        let mut potential = 0.0;
        for &(packed, charge) in &self.0 {
            let other = BlockPos::from_packed(packed);
            let squared = f64::from(pos.x - other.x).powi(2)
                + f64::from(pos.y - other.y).powi(2)
                + f64::from(pos.z - other.z).powi(2);
            potential += charge / squared.sqrt();
            if potential * cost.charge > cost.budget {
                return false;
            }
        }
        true
    }
}

pub(super) struct Cycle {
    density: Density,
    #[cfg(test)]
    trace: Option<Vec<String>>,
    siege: siege::Siege,
    patrol_delay: u16,
    phantom_wait: u16,
    anchors: Vec<Anchor>,
    centres: Vec<ChunkPos>,
    cap_chunks: HashSet<ChunkPos, BuildHasherDefault<ChunkHasher>>,
    candidates: Vec<ChunkPos>,
    pub(super) random: CarverRandom,
}

impl Cycle {
    pub(super) fn new() -> Self {
        Self {
            density: Density::default(),
            #[cfg(test)]
            trace: None,
            siege: siege::Siege::Idle,
            patrol_delay: 0,
            phantom_wait: 0,
            anchors: Vec::new(),
            centres: Vec::new(),
            cap_chunks: HashSet::default(),
            candidates: Vec::new(),
            random: CarverRandom::new(crate::host::entropy().unwrap_or(42) as i64),
        }
    }

    fn collect_anchors(&mut self, players: &[Player], spectators_load_chunks: bool) {
        self.anchors.clear();
        let active = players
            .iter()
            .filter(|player| !player.credits_pending && !player.body_gone());
        self.anchors.extend(active.clone().filter_map(|player| {
            (player.game_mode != GameMode::Spectator).then_some(Anchor {
                at: player.position,
                centre: ChunkPos::containing(player.position[0], player.position[2]),
                counts: [0; Category::ALL.len()],
            })
        }));
        // Spectators can load chunks and contribute to the global cap, but
        // only active players contribute to local caps or spawn attempts.
        let centres = active
            .filter(|player| spectators_load_chunks || player.game_mode != GameMode::Spectator)
            .map(|player| ChunkPos::containing(player.position[0], player.position[2]));
        if centres.clone().eq(self.centres.iter().copied()) {
            return;
        }
        self.centres.clear();
        self.centres.extend(centres);
        self.cap_chunks.clear();
        for centre in &self.centres {
            for x in centre.x - CAP_RADIUS..=centre.x + CAP_RADIUS {
                for z in centre.z - CAP_RADIUS..=centre.z + CAP_RADIUS {
                    self.cap_chunks.insert(ChunkPos { x, z });
                }
            }
        }
    }

    #[cfg(test)]
    fn local_open(&self, chunk: ChunkPos, category: Category) -> bool {
        AnchorOrder::Unsorted
            .nearby(&self.anchors, chunk)
            .is_some_and(|nearby| nearby.open(&self.anchors, category))
    }

    fn count_local(&mut self, chunk: ChunkPos, category: usize, count: u32) {
        for anchor in &mut self.anchors {
            if anchor.in_range(chunk) {
                anchor.counts[category] += count;
            }
        }
    }

    fn count(&mut self, world: &SpawnWorld<'_>) -> Counts {
        self.density.0.clear();
        let charged = world.terrain.dimension().terrain() == crate::world::Dimension::Nether;
        let mut total = [0; Category::ALL.len()];
        for slot in world.entities.mob_slots() {
            let mob = world.entities.mob(slot);
            let Some(category) = spawns::category(mob.type_id) else {
                continue;
            };
            let [x, _, z] = mob.pos;
            let chunk = ChunkPos::containing(x, z);
            if world.entities.excluded_from_spawn_caps(slot)
                || !world.terrain.has_entity_chunk(chunk)
            {
                continue;
            }
            if charged
                && let Some(cost) = spawns::cost(mob.type_id, || {
                    world.terrain.biome(mob.pos.map(|v| v.floor() as i32))
                })
            {
                let [x, y, z] = mob.pos.map(|v| v.floor() as i32);
                self.density.add(BlockPos::new(x, y, z), cost);
            }
            total[category as usize] += 1;
            self.count_local(chunk, category as usize, 1);
        }
        for (&chunk, state) in world.entity_chunks {
            if let Some(counts) = &state.raw_counts {
                for (category, &count) in counts.iter().enumerate().filter(|&(_, &count)| count > 0)
                {
                    total[category] += count;
                    self.count_local(chunk, category, count);
                }
            }
        }
        if self.density.0.is_empty() {
            self.density.0.shrink_to_fit();
        }
        total
    }
}

#[derive(Default, Clone, Copy, PartialEq, Eq)]
pub(super) enum Origin {
    #[default]
    Natural,
    Spawner,
    Reinforcement,
    Siege,
    Egg,
}

// A vanished player is still connected, but no longer in the level's draw.
fn pick_player<'a>(
    players: impl Iterator<Item = &'a Player> + Clone,
    rng: &mut crate::rng::Rng,
) -> Option<&'a Player> {
    let mut present = players.filter(|p| !p.body_gone());
    let count = present.clone().count();
    if count == 0 {
        return None;
    }
    present.nth(rng.below(count as u32) as usize)
}

impl Game {
    pub(super) fn spawn_from_id(
        &mut self,
        ty: RegisteredMob,
        at: [f64; 3],
        yaw: f32,
    ) -> crate::entity::Slot {
        self.spawn_single(ty, at, yaw, Origin::Natural)
    }

    pub(super) fn spawn_single(
        &mut self,
        ty: RegisteredMob,
        at: [f64; 3],
        yaw: f32,
        origin: Origin,
    ) -> crate::entity::Slot {
        let mut group = setup::Group::default();
        group.origin = origin;
        let (at, yaw) = ty
            .hooks()
            .anchored
            .map_or((at, yaw), |anchor| ((anchor.snap)(at), 0.));
        let mut mob = Mob::new(ty, crate::host::uuid().as_u128(), at);
        mob.id = self.next_entity_id;
        mob.yaw = yaw;
        mob.head_yaw = yaw;
        let biome = self.world.biome(at.map(|v| v.floor() as i32));
        group.place(
            &mut SpawnWorld {
                terrain: &self.world,
                entities: &mut self.entities,
                next_id: &mut self.next_entity_id,
                entity_chunks: &self.entity_chunks,
            },
            mob,
            biome,
            0,
            &mut self.spawning.random,
        )
    }

    // The special cat pass is independent of biome packs and their caps.
    fn try_cat(&mut self) {
        if self.world.dimension() != crate::world::Dimension::Overworld
            || self.world.game_time().rem_euclid(1200) != 0
        {
            return;
        }
        let active = self
            .players
            .iter()
            .filter(|p| p.game_mode != GameMode::Spectator && !p.credits_pending);
        let Some(player) = pick_player(active, &mut self.rng) else {
            return;
        };
        let [x, y, z] = player.position;
        let mut offset =
            || self.rng.between(8, 31) as i32 * if self.rng.below(2) == 0 { -1 } else { 1 };
        let pos = BlockPos::new(
            x.floor() as i32 + offset(),
            y.floor() as i32,
            z.floor() as i32 + offset(),
        );
        if self.world.has_entity_chunk(ChunkPos::of_block(pos)) {
            let hut = self.world.inside_structure(pos, "minecraft:swamp_hut");
            self.spawn_local_cat(pos, hut);
        }
    }

    pub(super) fn spawn_local_cat(&mut self, pos: BlockPos, hut: bool) {
        use crate::entity::mob::vanilla::companions::CAT;
        use glowberry_data::EntityTypeId;
        let Some(ty) = self
            .world
            .mob_registry()
            .get(EntityTypeId::from_name(CAT).unwrap())
        else {
            return;
        };
        let BlockPos { x, y, z } = pos;
        if !ty.has_spawn_ground(self.world.block(BlockPos::new(x, y - 1, z)))
            || !self.world.block(pos).allows_spawn_inside()
            || !self
                .world
                .block(BlockPos::new(x, y + 1, z))
                .allows_spawn_inside()
        {
            return;
        }
        // Village claims live on loaded villagers. Count each home once.
        let mut homes = smallvec::SmallVec::<[BlockPos; 5]>::new();
        let mut cats = 0;
        let at = [x as f64 + 0.5, y as f64, z as f64 + 0.5];
        for slot in self.entities.mob_slots() {
            let mob = self.entities.mob(slot);
            if mob.health <= 0. {
                continue;
            }
            if mob.type_id.name() == CAT {
                let radius = if hut { 16. } else { 48. };
                if (mob.pos[0] - at[0]).abs() <= radius
                    && (mob.pos[1] - at[1]).abs() <= 8.
                    && (mob.pos[2] - at[2]).abs() <= radius
                {
                    cats += 1;
                    if hut || cats >= 5 {
                        return;
                    }
                }
            } else if !hut
                && homes.len() < 5
                && let Some(home) = mob.villager().and_then(|v| v.memories.home)
                && home.dimension == 0
                && distance_squared(
                    at,
                    [
                        home.pos.x as f64 + 0.5,
                        home.pos.y as f64,
                        home.pos.z as f64 + 0.5,
                    ],
                ) <= 48. * 48.
                && !homes.contains(&home.pos)
            {
                homes.push(home.pos);
            }
        }
        if !hut && homes.len() < 5 {
            return;
        }
        let uuid = crate::host::uuid().as_u128();
        let mut cat = Mob::new(ty, uuid, at);
        if physics::is_stuck(&self.world, &cat.bbox()) {
            return;
        }
        let difficulty = self.world.difficulty();
        let mut random = FeatureRandom::new(uuid as i64);
        self.world.with_spot([x, y, z], |spot| {
            cat.set_generated(spot, 0, difficulty, &mut random);
            // Its hook takes it for the cat of a hut.
            cat.settle_look(spot, |count| random.below(count as i32) as u32);
        });
        cat.id = self.next_entity_id;
        self.next_entity_id += 1;
        self.entities.add_mob(cat, self.world.mob_registry());
    }

    pub(super) fn spawn_natural_mobs(&mut self) {
        if self.players.is_empty() {
            // A ticking overworld can roll before a player arrives.
            if self
                .world
                .game_rules()
                .get_bool("minecraft:spawn_mobs", true)
            {
                self.try_siege();
            }
            return;
        }
        let view_distance = u32::from(self.shared.config.view_distance.get());
        let cycle = &mut self.spawning;
        cycle.collect_anchors(
            &self.players,
            self.world
                .game_rules()
                .get_bool("minecraft:spectators_generate_chunks", true),
        );
        // Inhabited time follows the union of spawning chunks even when
        // spawning is disabled or every category is full.
        cycle.candidates.clear();
        cycle
            .candidates
            .extend(cycle.cap_chunks.iter().copied().filter(|&chunk| {
                cycle
                    .anchors
                    .iter()
                    .any(|anchor| anchor.in_range(chunk) && anchor.ticks(chunk, view_distance))
                    && self.world.inhabit(chunk)
                    && !self
                        .entity_chunks
                        .get(&chunk)
                        .is_some_and(EntityChunkState::failed)
            }));
        if !self
            .world
            .game_rules()
            .get_bool("minecraft:spawn_mobs", true)
        {
            return;
        }
        // Vanilla's custom spawners run phantoms before patrols and cats.
        self.try_phantoms();
        self.try_cat();
        self.try_patrol();
        self.try_siege();
        self.try_trader();
        // The buffers survive every pass, including ticks with no attempts.
        self.spawning.run(
            &mut SpawnWorld {
                terrain: &self.world,
                entities: &mut self.entities,
                next_id: &mut self.next_entity_id,
                entity_chunks: &self.entity_chunks,
            },
            view_distance,
        );
    }
}

struct SpawnWorld<'a> {
    terrain: &'a crate::world::World,
    entities: &'a mut crate::entity::Entities,
    next_id: &'a mut i32,
    entity_chunks: &'a HashMap<ChunkPos, EntityChunkState>,
}

struct SpawnPass<'a> {
    shade: u8,
    spawn: [f64; 3],
    view_distance: u32,
    bounds: SpawnBoundsCache<'a>,
}

impl Cycle {
    fn run(&mut self, world: &mut SpawnWorld<'_>, view_distance: u32) {
        // Even a wholly dormant category consumes its pack and walk draws.
        let mut categories = (1u8 << Category::ALL.len()) - 1;
        if world.terrain.game_time().rem_euclid(CREATURE_INTERVAL) != 0 {
            categories &= !(1 << Category::Creature as usize);
        }
        if !world.terrain.spawn_monsters() {
            categories &= !(1 << Category::Monster as usize);
        }

        if self.anchors.is_empty() {
            return;
        }
        let mut total = self.count(world);
        let caps = self.limits(categories);
        if total.iter().zip(caps).all(|(&count, limit)| count >= limit) {
            return;
        }

        for i in (1..self.candidates.len()).rev() {
            let j = self.random.below((i + 1) as i32) as usize;
            self.candidates.swap(i, j);
        }

        self.run_candidates(world, view_distance, &mut total, caps);
    }

    fn limits(&self, categories: u8) -> Counts {
        Category::ALL.map(|category| {
            if categories & (1 << category as usize) == 0 {
                0
            } else {
                global_cap(category, self.cap_chunks.len())
            }
        })
    }

    fn run_candidates(
        &mut self,
        world: &mut SpawnWorld<'_>,
        view_distance: u32,
        total: &mut Counts,
        caps: Counts,
    ) {
        let mut pass = SpawnPass {
            shade: current_shade(world.terrain),
            spawn: world.terrain.spawn().pos.map(|axis| f64::from(axis) + 0.5),
            view_distance,
            bounds: SpawnBoundsCache::default(),
        };
        // Only the anchors may move. The cap set and shuffled chunks determine RNG order.
        let order = AnchorOrder::prepare(&mut self.anchors);
        for i in 0..self.candidates.len() {
            let chunk = self.candidates[i];
            // A pack can change counts, but the players stay put throughout this pass.
            let Some(nearby) = order.nearby(&self.anchors, chunk) else {
                continue;
            };
            for category in Category::ALL {
                let index = category as usize;
                if total[index] >= caps[index] || !nearby.open(&self.anchors, category) {
                    continue;
                }
                let added = self.try_chunk(world, chunk, category, &mut pass);
                total[index] += added;
            }
        }
    }

    fn try_chunk<'a>(
        &mut self,
        world: &mut SpawnWorld<'a>,
        chunk: ChunkPos,
        category: Category,
        pass: &mut SpawnPass<'a>,
    ) -> u32 {
        let x = self.random.below(16);
        let z = self.random.below(16);
        let start = world.terrain.loaded(chunk).expect("candidate is loaded");
        let top = start.height(0, x as usize, z as usize);
        let (min_y, ceiling) = (start.min_y(), start.max_y());
        let y = self.random.between(min_y, top);
        if !(min_y + 1..=ceiling).contains(&y)
            || (y < ceiling && start.block(x as usize, y, z as usize).blocks_spawn_column())
        {
            return 0;
        }
        let start_x = chunk.x * 16 + x;
        let start_z = chunk.z * 16 + z;
        let mut added = 0;
        for _ in 0..3 {
            let (mut x, mut z) = (start_x, start_z);
            let mut attempts = (self.random.next_f32() * 4.0).ceil() as u8;
            let mut step = 0;
            let mut group = None;
            let mut group_setup = setup::Group::default();
            let mut placed = 0;
            while step < attempts {
                step += 1;
                let [dx, dz] = walk_step(&mut self.random);
                x += dx;
                z += dz;
                let at = [f64::from(x) + 0.5, f64::from(y), f64::from(z) + 0.5];
                let distance = self
                    .anchors
                    .iter()
                    .map(|anchor| distance_squared(at, anchor.at))
                    .fold(f64::INFINITY, f64::min);
                if distance <= 24.0_f64.powi(2)
                    || distance_squared(at, pass.spawn) < 24.0_f64.powi(2)
                {
                    continue;
                }
                let pos = BlockPos::new(x, y, z);
                let destination = ChunkPos::of_block(pos);
                if destination != chunk
                    && (!self
                        .anchors
                        .iter()
                        .any(|anchor| anchor.ticks(destination, pass.view_distance))
                        || !world.can_spawn_in(destination))
                {
                    continue;
                }

                let biome = world.terrain.biome([x, y, z]);
                let list = world
                    .terrain
                    .spawn_override_cached(pos, category, &mut pass.bounds)
                    .unwrap_or_else(|| spawns::natural(biome, category));
                let (entry, ty, kind) = match group {
                    Some(group) => group,
                    None => {
                        if list.weight == 0
                            || (category == Category::WaterAmbient
                                && tags::worldgen_biome::REDUCE_WATER_AMBIENT_SPAWNS
                                    .contains(biome)
                                && self.random.next_f32() < 0.98)
                        {
                            break;
                        }
                        let entry = list
                            .pick(self.random.below(list.weight as i32) as u32)
                            .unwrap();
                        attempts = if entry.min == entry.max {
                            entry.min
                        } else {
                            self.random
                                .between(i32::from(entry.min), i32::from(entry.max))
                                as u8
                        };
                        let registered = world
                            .terrain
                            .mob_registry()
                            .get(entry.entity)
                            .and_then(|ty| Some((entry, ty, ty.natural_spawn()?)));
                        let Some(registered) = registered else {
                            // A skipped type still uses its weighted draw, count and walk.
                            #[cfg(test)]
                            if let Some(trace) = &mut self.trace {
                                trace.push(format!("dormant {}", entry.entity.name()));
                            }
                            for _ in step..attempts {
                                walk_step(&mut self.random);
                            }
                            break;
                        };
                        group = Some(registered);
                        registered
                    }
                };
                if !ty.can_hatch(world.terrain.difficulty())
                    || !list
                        .entries
                        .iter()
                        .any(|other| other.entity == entry.entity)
                    || (!matches!(
                        kind,
                        NaturalSpawn::Animal { .. }
                            | NaturalSpawn::Ocelot
                            | NaturalSpawn::LavaCreature
                    ) && distance
                        > match kind {
                            NaturalSpawn::Water(species) => species.range.powi(2),
                            _ => RANGE * RANGE,
                        })
                    || !world.ground_allows(pos, ty, kind, pass.shade, &mut self.random)
                {
                    continue;
                }

                let (width, height) = ty.dimensions();
                let radius = f64::from(width) * 0.5;
                let area = Aabb {
                    min: [at[0] - radius, at[1], at[2] - radius],
                    max: [at[0] + radius, at[1] + f64::from(height), at[2] + radius],
                };
                if physics::is_stuck(world.terrain, &area) {
                    continue;
                }

                let cost = spawns::cost(entry.entity, || biome);
                let allowed = cost.is_none_or(|cost| self.density.allows(pos, cost));
                #[cfg(test)]
                if let Some(trace) = &mut self.trace {
                    trace.push(format!(
                        "candidate {} {x} {y} {z} {allowed}",
                        entry.entity.name()
                    ));
                }
                if !allowed {
                    continue;
                }
                let yaw = self.random.next_f32() * 360.;
                if !comforts(world.terrain, pos, ty.comfort(), pass.shade) {
                    continue;
                }
                // Cubes check blocks at their maximum size, but meet other
                // entities at their initial size, before rolling their size.
                let area = ty.initial_box(at);
                if mob_obstructs(world.entities, &area) {
                    continue;
                }
                let uuid = crate::host::uuid().as_u128();
                let mut mob = Mob::new(ty, uuid, at);
                mob.id = *world.next_id;
                mob.yaw = yaw;
                mob.head_yaw = mob.yaw;
                group_setup.place(world, mob, biome, placed, &mut self.random);
                #[cfg(test)]
                if let Some(trace) = &mut self.trace {
                    trace.push(format!(
                        "placed {} {:?} {:?} {:?}",
                        entry.entity.name(),
                        at[0],
                        at[1],
                        at[2]
                    ));
                }
                if let Some(cost) = cost {
                    self.density.add(pos, cost);
                }
                self.count_local(destination, category as usize, 1);
                placed += 1;
                added += 1;
                if added >= u32::from(ty.cluster_limit()) {
                    return added;
                }
                if group_setup.solitary {
                    break;
                }
            }
        }
        added
    }
}

/// Whether a mob that may spawn somewhere is content to.
pub(super) fn comforts(terrain: &World, pos: BlockPos, comfort: Comfort, shade: u8) -> bool {
    let below = || terrain.block(BlockPos::new(pos.x, pos.y - 1, pos.z));
    let bright = || terrain.local_brightness(pos, shade) >= COMFORTABLE_LIGHT;
    match comfort {
        Comfort::Anywhere => true,
        Comfort::Shade => !bright(),
        Comfort::Light => bright(),
        Comfort::Home(ground) => below().block() == ground.block() || bright(),
        Comfort::Canopy => {
            let ground = below().block();
            let grass = ground == block::GRASS_BLOCK.block();
            pos.y >= terrain.sea_level()
                && (grass || tags::block::LEAVES.contains(ground.0) && bright())
        }
        Comfort::Footing => below().is_spawn_ground(),
    }
}

impl SpawnWorld<'_> {
    fn can_spawn_in(&self, pos: ChunkPos) -> bool {
        self.terrain.has_entity_chunk(pos)
            && !self
                .entity_chunks
                .get(&pos)
                .is_some_and(EntityChunkState::failed)
    }

    fn ground_allows(
        &self,
        pos: BlockPos,
        ty: RegisteredMob,
        kind: NaturalSpawn,
        shade: u8,
        random: &mut CarverRandom,
    ) -> bool {
        self.placement_allows(pos, ty, kind, shade, random, || {
            let chunk = self
                .terrain
                .loaded(ChunkPos::of_block(pos))
                .expect("spawn chunk loaded");
            let level = |channel| {
                chunk
                    .light()
                    .level(channel, (pos.x & 15) as usize, pos.y, (pos.z & 15) as usize)
            };
            let exposed = if matches!(kind, NaturalSpawn::Guardian) {
                self.exposed_water(pos, self.terrain.sea_level())
            } else {
                self.terrain.sees_sky(pos)
            };
            (
                level(Channel::Sky),
                level(Channel::Block),
                exposed,
                self.terrain.sea_level(),
            )
        })
    }

    fn placement_allows(
        &self,
        pos: BlockPos,
        ty: RegisteredMob,
        kind: NaturalSpawn,
        shade: u8,
        random: &mut CarverRandom,
        environment: impl FnOnce() -> (u8, u8, bool, i32),
    ) -> bool {
        if let NaturalSpawn::Water(species) = kind {
            let column =
                [-1, 0, 1].map(|dy| self.terrain.block(BlockPos::new(pos.x, pos.y + dy, pos.z)));
            return water_spawn(
                species,
                pos.y - self.terrain.sea_level(),
                column,
                || self.terrain.brightness(pos),
                || self.terrain.biome([pos.x, pos.y, pos.z]),
            );
        }
        if matches!(kind, NaturalSpawn::LavaCreature) {
            return physics::is_lava(self.terrain.block(pos))
                && crate::entity::mob::vanilla::strider::has_open_column(
                    self.terrain,
                    pos,
                    self.terrain.max_y(),
                );
        }
        let below = self.terrain.block(BlockPos::new(pos.x, pos.y - 1, pos.z));
        let other_ground = ty.hooks().other_ground.and_then(|(ground, biomes)| {
            let here = self.terrain.biome([pos.x, pos.y, pos.z]);
            biomes.contains(here).then_some(ground)
        });
        let permits_powder_snow = matches!(
            kind,
            NaturalSpawn::Monster {
                sky_above_powder_snow: true,
                ..
            }
        );
        let allows_spawn = |pos| {
            let state = self.terrain.block(pos);
            let hooks = ty.hooks();
            state.allows_spawn_inside()
                || (hooks.spawns_in).is_some_and(|tag| tag.contains(state.block().0))
                || (permits_powder_snow && state == glowberry_data::block::POWDER_SNOW)
        };
        let above = BlockPos::new(pos.x, pos.y + 1, pos.z);
        if matches!(
            kind,
            NaturalSpawn::Submerged { .. } | NaturalSpawn::Guardian
        ) {
            if !below.data().fluid.is_water()
                || !self.terrain.block(pos).data().fluid.is_water()
                || self.terrain.block(above).blocks_spawn_column()
            {
                return false;
            }
        } else if !ty.hooks().spawns_anywhere {
            let special = other_ground.is_some_and(|tag| tag.contains(below.block().0));
            // The baked ground check uses zombies. Ocelots and parrots can
            // also stand on leaves if the species' floor rule below allows it.
            let leaf_ground = matches!(kind, NaturalSpawn::Ocelot | NaturalSpawn::Animal { .. })
                && tags::block::LEAVES.contains(below.block().0);
            if !(ty.has_spawn_ground(below) || leaf_ground || special)
                || !allows_spawn(pos)
                || !allows_spawn(above)
            {
                return false;
            }
        }
        match kind {
            NaturalSpawn::Ocelot => {
                random.below(3) != 0
                    && pos.y >= environment().3
                    && (below.block() == block::GRASS_BLOCK.block()
                        || tags::block::LEAVES.contains(below.block().0))
            }
            NaturalSpawn::Animal { ground_tag } => {
                if !other_ground.unwrap_or(ground_tag).contains(below.block().0)
                    || (ty.hooks().beach && !on_beach(pos.y, self.terrain.sea_level()))
                {
                    return false;
                }
                let (sky, block, _, _) = environment();
                animal_light_allows(sky, block)
            }
            NaturalSpawn::Guardian => {
                self.terrain.difficulty() != Difficulty::Peaceful
                    && (random.below(20) == 0 || !environment().2)
            }
            NaturalSpawn::AnyLightMonster => true,
            NaturalSpawn::Outpost => patrol::light_allows(self.terrain.block_light(pos)),
            NaturalSpawn::Slime => slime_spawn(
                self.terrain.seed(),
                pos,
                self.terrain.biome([pos.x, pos.y, pos.z]),
                self.terrain.day_time(),
                || self.terrain.local_brightness(pos, shade),
                random,
            ),
            NaturalSpawn::Bat => bat_spawn(self.terrain, pos, shade, random),
            NaturalSpawn::Ghast => random.below(20) == 0,
            NaturalSpawn::LavaCreature | NaturalSpawn::Water(_) => {
                unreachable!("fluid placement checked above")
            }
            NaturalSpawn::NetherMonster { .. } => below != block::NETHER_WART_BLOCK,
            NaturalSpawn::Monster { .. }
            | NaturalSpawn::Exposed { .. }
            | NaturalSpawn::Submerged { .. } => {
                let (sky, block, exposed, sea_level) = environment();
                let dark = monster_light(
                    sky,
                    || block,
                    shade,
                    random,
                    monster_light_rule(self.terrain.dimension()),
                );
                match kind {
                    NaturalSpawn::Exposed { .. } => dark && exposed,
                    // A failed light check still consumes the biome roll.
                    NaturalSpawn::Submerged { .. } => {
                        drowned_roll(
                            self.terrain.biome([pos.x, pos.y, pos.z]),
                            pos.y - sea_level,
                            random,
                        ) && dark
                    }
                    _ => dark && (!permits_powder_snow || self.sees_sky_above_powder_snow(pos)),
                }
            }
        }
    }

    // Water attenuates skylight. Check the sky at sea level, then look for a
    // non-liquid light-blocking roof between there and the spawn.
    fn exposed_water(&self, pos: BlockPos, sea_level: i32) -> bool {
        if pos.y >= sea_level {
            return self.terrain.sees_sky(pos);
        }
        self.terrain
            .sees_sky(BlockPos::new(pos.x, sea_level, pos.z))
            && (pos.y + 1..sea_level).all(|y| {
                let state = self.terrain.block(BlockPos::new(pos.x, y, pos.z)).data();
                state.light_block == 0
                    || state.block == block::WATER.block()
                    || state.block == block::BUBBLE_COLUMN.block()
                    || state.block == block::LAVA.block()
            })
    }

    fn sees_sky_above_powder_snow(&self, mut pos: BlockPos) -> bool {
        use glowberry_data::block::POWDER_SNOW;
        while self.terrain.block(BlockPos::new(pos.x, pos.y + 1, pos.z)) == POWDER_SNOW {
            pos.y += 1;
        }
        self.terrain.sees_sky(pos)
    }
}

pub(super) fn mob_obstructs(entities: &crate::entity::Entities, area: &Aabb) -> bool {
    let mut obstructed = false;
    entities.visit_sections(area, |slot| {
        if slot.is_mob() {
            let mob = entities.mob(slot);
            obstructed |= mob.health > 0.0 && intersects(area, &mob.bbox());
        }
    });
    obstructed
}

fn drowned_roll(biome: u16, height: i32, random: &mut CarverRandom) -> bool {
    if tags::worldgen_biome::MORE_FREQUENT_DROWNED_SPAWNS.contains(biome) {
        random.below(15) == 0
    } else {
        random.below(40) == 0 && height < -5
    }
}

pub(super) fn water_spawn(
    species: &Swimmer,
    relative_y: i32,
    [below, at, above]: [glowberry_data::BlockState; 3],
    brightness: impl Fn() -> u8,
    biome: impl Fn() -> u16,
) -> bool {
    if !at.data().fluid.is_water() || above.blocks_spawn_column() {
        return false;
    }
    species.spawn.is_some_and(|allowed| {
        allowed(&aquatic::WaterColumn {
            relative_y,
            blocks: [below, at, above],
            brightness: &brightness,
            biome: &biome,
        })
    })
}

/// The original seed mix overflows at 32 bits before widening, except for
/// the multiplier on z squared. Keep it independent of the pack's random.
fn slime_chunk(seed: i64, ChunkPos { x, z }: ChunkPos) -> bool {
    let salt = seed
        .wrapping_add(i64::from(x.wrapping_mul(x).wrapping_mul(4_987_142)))
        .wrapping_add(i64::from(x.wrapping_mul(5_947_611)))
        .wrapping_add(i64::from(z.wrapping_mul(z)) * 4_392_871)
        .wrapping_add(i64::from(z.wrapping_mul(389_711)));
    CarverRandom::new(salt ^ 987_234_911).below(10) == 0
}

/// Bats roll against darkened light before checking the floor, even at spawners.
pub(super) fn bat_spawn(
    world: &crate::world::World,
    pos: BlockPos,
    shade: u8,
    random: &mut CarverRandom,
) -> bool {
    let Some(chunk) = world.loaded(ChunkPos::of_block(pos)) else {
        return false;
    };
    let surface = chunk.height(0, (pos.x & 15) as usize, (pos.z & 15) as usize);
    bat_roll(
        pos.y,
        surface,
        || world.local_brightness(pos, shade),
        random,
    ) && tags::block::BATS_SPAWNABLE_ON.contains(
        world
            .block(BlockPos::new(pos.x, pos.y - 1, pos.z))
            .block()
            .0,
    )
}

fn bat_roll(y: i32, surface: i32, light: impl FnOnce() -> u8, random: &mut CarverRandom) -> bool {
    y < surface && !random.next_bool() && i32::from(light()) <= random.below(4)
}

fn slime_spawn(
    seed: i64,
    pos: BlockPos,
    biome: u16,
    day_time: i64,
    light: impl FnOnce() -> u8,
    random: &mut CarverRandom,
) -> bool {
    if (51..70).contains(&pos.y)
        && tags::worldgen_biome::ALLOWS_SURFACE_SLIME_SPAWNS.contains(biome)
        && random.next_f32() < spawns::surface_slime_chance(day_time)
        && i32::from(light()) <= random.below(8)
    {
        return true;
    }
    random.below(10) == 0 && pos.y < 40 && slime_chunk(seed, ChunkPos::of_block(pos))
}

/// What the monster light test draws, so a spawner can use the game's own
/// random where natural spawning uses its carver one.
pub(super) trait LightDraws {
    fn below(&mut self, bound: i32) -> i32;
    fn between(&mut self, min: i32, max: i32) -> i32;
}

impl LightDraws for CarverRandom {
    fn below(&mut self, bound: i32) -> i32 {
        CarverRandom::below(self, bound)
    }

    fn between(&mut self, min: i32, max: i32) -> i32 {
        CarverRandom::between(self, min, max)
    }
}

impl LightDraws for crate::rng::Rng {
    fn below(&mut self, bound: i32) -> i32 {
        crate::rng::Rng::below(self, bound as u32) as i32
    }

    fn between(&mut self, min: i32, max: i32) -> i32 {
        crate::rng::Rng::between(self, i64::from(min), i64::from(max)) as i32
    }
}

/// Minimum raw light level (`max(sky, block)`) that allows natural animal
/// spawning, animal spawners and chunk population.
pub(crate) const ANIMAL_MIN_LIGHT: u8 = 9;

/// Animal placement uses raw sky and block light (before sky darkening), so
/// midnight under an open sky still counts as bright.
pub(crate) fn animal_light_allows(sky: u8, block: u8) -> bool {
    sky.max(block) >= ANIMAL_MIN_LIGHT
}

/// Turtles come up no more than three blocks above the sea.
pub(crate) fn on_beach(y: i32, sea_level: i32) -> bool {
    y < sea_level + 4
}

/// Floor tag and raw-light check for [`NaturalSpawn::Animal`], used by monster
/// spawners (natural spawning checks the floor tag separately and calls
/// [`animal_light_allows`]).
pub(crate) fn animal_allows(
    ground_tag: glowberry_data::TagKey,
    below: glowberry_data::BlockState,
    sky: u8,
    block: u8,
) -> bool {
    ground_tag.contains(below.block().0) && animal_light_allows(sky, block)
}

/// The dimension's block light limit and range of light levels a monster
/// can spawn in.
pub(super) fn monster_light_rule(dimension: crate::world::Dimension) -> (u8, u8, u8) {
    let [overworld, nether, end] = spawns::monster_light();
    let [limit, min, max] = match dimension.environment() {
        crate::world::Dimension::Overworld => overworld,
        crate::world::Dimension::Nether => nether,
        crate::world::Dimension::End => end,
        _ => unreachable!(),
    };
    (limit, min, max)
}

pub(super) fn monster_light(
    sky: u8,
    block: impl FnOnce() -> u8,
    shade: u8,
    random: &mut impl LightDraws,
    (block_limit, min, max): (u8, u8, u8),
) -> bool {
    if i32::from(sky) > random.below(32) {
        return false;
    }
    let block = block();
    block <= block_limit
        && i32::from(block.max(sky.saturating_sub(shade)))
            <= random.between(i32::from(min), i32::from(max))
}

/// How much the sky is darkened for monster light tests right now.
pub(super) fn current_shade(world: &crate::world::World) -> u8 {
    if world.dimension().has_fixed_time() {
        return world.sky_darken();
    }
    let rain = world.rain_level();
    let thunder = world.thunder_level() * rain;
    if thunder > 0.9 {
        // Vanilla's thunderstorm check uses a fixed sky darkening of ten.
        10
    } else {
        world.live_shade()
    }
}

#[cfg(test)]
use crate::world::timelines::sky_darken;

fn walk_step(random: &mut CarverRandom) -> [i32; 2] {
    [
        random.below(6) - random.below(6),
        random.below(6) - random.below(6),
    ]
}

fn distance_squared(a: [f64; 3], b: [f64; 3]) -> f64 {
    (a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)
}

fn phantom_pack(
    random: &mut CarverRandom,
    rest: i32,
    local: f32,
    difficulty: Difficulty,
    origin: BlockPos,
) -> Option<(BlockPos, i32)> {
    if random.next_f32() * 3. >= local || random.below(rest.max(1)) < 72000 {
        return None;
    }
    let y = origin.y + random.between(20, 34);
    let pos = BlockPos::new(
        origin.x + random.between(-10, 10),
        y,
        origin.z + random.between(-10, 10),
    );
    Some((pos, random.between(1, 1 + difficulty as i32)))
}

impl Game {
    fn try_phantoms(&mut self) {
        let rules = self.world.game_rules();
        let difficulty = self.world.difficulty();
        if self.world.dimension() != crate::world::Dimension::Overworld
            || difficulty == Difficulty::Peaceful
            || !rules.get_bool("minecraft:spawn_monsters", true)
            || !rules.get_bool("minecraft:spawn_phantoms", true)
        {
            return;
        }
        self.spawning.phantom_wait = self.spawning.phantom_wait.saturating_sub(1);
        if self.spawning.phantom_wait != 0 {
            return;
        }
        self.spawning.phantom_wait = self.spawning.random.between(60, 119) as u16 * 20;
        if self.world.sky_darken() < 5 {
            return;
        }
        for index in 0..self.players.len() {
            let player = &self.players[index];
            let at = crate::entity::mob::block_at(player.position);
            if player.game_mode == GameMode::Spectator
                || player.credits_pending
                || player.body_gone()
                || at.y < self.world.sea_level()
                || !self.world.sees_sky(at)
            {
                continue;
            }
            let rest = player.statistics.get(
                glowberry_data::stat_type::CUSTOM,
                glowberry_data::custom_stat::TIME_SINCE_REST,
            );
            let Some((pos, count)) = phantom_pack(
                &mut self.spawning.random,
                rest,
                self.world.regional_difficulty(ChunkPos::of_block(at)),
                difficulty,
                at,
            ) else {
                continue;
            };
            if pos.y >= self.world.max_y()
                || !self.world.has_entity_chunk(ChunkPos::of_block(pos))
                || !self.world.block(pos).data().is_air()
            {
                continue;
            }
            for _ in 0..count {
                let _ = self.summon(
                    crate::entity::mob::vanilla::phantom::NAME,
                    [pos.x as f64 + 0.5, pos.y as f64, pos.z as f64 + 0.5],
                    glowberry_nbt::Compound::new(),
                );
            }
        }
    }
}

#[test]
fn nearby_caps_match_a_full_scan_as_counts_change() {
    for swap in [false, true] {
        let mut anchors = (0..64)
            .map(|i| {
                let x = f64::from((i * 23 % 64 - 32) * 80) + 7.75;
                let z = f64::from(i % 3 * 16 - 24);
                let (x, z) = if swap { (z, x) } else { (x, z) };
                Anchor {
                    at: [x, 64.0, z],
                    centre: ChunkPos::containing(x, z),
                    counts: [0; Category::ALL.len()],
                }
            })
            .collect::<Vec<_>>();
        let order = AnchorOrder::prepare(&mut anchors);
        for x in -170..=170 {
            let chunk = if swap {
                ChunkPos { x: -1, z: x }
            } else {
                ChunkPos { x, z: -1 }
            };
            let nearby = order.nearby(&anchors, chunk);
            let category = Category::Monster;
            let index = category as usize;
            for anchor in &mut anchors {
                anchor.counts[index] = 0;
            }
            loop {
                let expected = anchors
                    .iter()
                    .position(|a| a.in_range(chunk) && a.counts[index] < category.cap());
                assert_eq!(
                    nearby.as_ref().is_some_and(|n| n.open(&anchors, category)),
                    expected.is_some(),
                    "{chunk:?}"
                );
                let Some(i) = expected else { break };
                anchors[i].counts[index] = category.cap();
            }
        }
    }
}

#[cfg(test)]
pub(super) mod tests;
