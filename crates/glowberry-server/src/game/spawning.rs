//! Natural spawning runs after scheduled ticks and before random block ticks.
mod jockeys;
mod patrol;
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
            AttackGoal, BABY_AGE, Mob, NaturalSpawn, RegisteredMob, Swimmer,
            vanilla::{aquatic, cube, frostbite},
        },
        physics,
    },
    world::{ChunkHasher, chunk::ChunkPos},
};

const RANGE: f64 = 128.0;
const CAP_RADIUS: i32 = 8;
const FULL_CAP_AREA: u32 = (2 * CAP_RADIUS + 1).pow(2) as u32;
const CREATURE_INTERVAL: i64 = 400;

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

    fn ticks(self, chunk: ChunkPos, simulation: u32) -> bool {
        self.centre.x.abs_diff(chunk.x) < simulation && self.centre.z.abs_diff(chunk.z) < simulation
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
    patrol_delay: u16,
    phantom_wait: u16,
    anchors: Vec<Anchor>,
    centres: Vec<ChunkPos>,
    cap_chunks: HashSet<ChunkPos, BuildHasherDefault<ChunkHasher>>,
    candidates: Vec<ChunkPos>,
    random: CarverRandom,
}

impl Cycle {
    pub(super) fn new() -> Self {
        Self {
            density: Density::default(),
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
        let active = players.iter().filter(|player| !player.credits_pending);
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

    fn count_local(&mut self, chunk: ChunkPos, category: usize, count: u32) {
        for anchor in &mut self.anchors {
            if anchor.in_range(chunk) {
                anchor.counts[category] += count;
            }
        }
    }

    fn count(&mut self, world: &SpawnWorld<'_>) -> Counts {
        self.density.0.clear();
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
            let [x, y, z] = mob.pos.map(|v| v.floor() as i32);
            if let Some(cost) = spawns::cost(mob.type_id, || world.terrain.biome([x, y, z])) {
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
        total
    }
}

impl Game {
    // The special cat pass is independent of biome packs and their caps.
    fn try_cat(&mut self) {
        if self.world.dimension() != crate::world::Dimension::Overworld
            || self.world.game_time().rem_euclid(1200) != 0
        {
            return;
        }
        let mut active = self
            .players
            .iter()
            .filter(|p| p.game_mode != GameMode::Spectator && !p.credits_pending);
        let count = active.clone().count();
        if count == 0 {
            return;
        }
        let [x, y, z] = active
            .nth(self.rng.below(count as u32) as usize)
            .unwrap()
            .position;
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
        use glowberry_data::{EntityTypeId, SyncedRegistry};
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
        cat.set_generated(
            self.world.biome([x, y, z]),
            0,
            self.world.difficulty(),
            &mut FeatureRandom::new(uuid as i64),
        );
        if let Some(variants) = SyncedRegistry::get("minecraft:cat_variant") {
            let full_moon = self.world.day_time().div_euclid(24000).rem_euclid(8) == 0;
            let mut seen = 0;
            for (i, name) in variants.entries.iter().enumerate() {
                if full_moon || *name != "minecraft:all_black" {
                    seen += 1;
                    if self.rng.below(seen) == 0 {
                        cat.variant = i as u8;
                    }
                }
            }
        }
        cat.id = self.next_entity_id;
        self.next_entity_id += 1;
        self.entities.add_mob(cat, self.world.mob_registry());
    }

    pub(super) fn spawn_natural_mobs(&mut self) {
        if self.players.is_empty()
            || !self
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
        self.try_trader();
        // The buffers survive every pass, including ticks with no attempts.
        self.spawning.run(
            &mut SpawnWorld {
                terrain: &self.world,
                entities: &mut self.entities,
                next_id: &mut self.next_entity_id,
                entity_chunks: &self.entity_chunks,
            },
            &self.players,
            u32::from(self.shared.config.simulation_distance),
        );
    }
}

struct SpawnWorld<'a> {
    terrain: &'a crate::world::World,
    entities: &'a mut crate::entity::Entities,
    next_id: &'a mut i32,
    entity_chunks: &'a HashMap<ChunkPos, EntityChunkState>,
}

impl Cycle {
    fn run(&mut self, world: &mut SpawnWorld<'_>, players: &[Player], simulation: u32) {
        // Even a wholly dormant category consumes its pack and walk draws.
        let mut categories = (1u8 << Category::ALL.len()) - 1;
        if world.terrain.game_time().rem_euclid(CREATURE_INTERVAL) != 0 {
            categories &= !(1 << Category::Creature as usize);
        }
        if world.terrain.difficulty() == Difficulty::Peaceful
            || !world
                .terrain
                .game_rules()
                .get_bool("minecraft:spawn_monsters", true)
        {
            categories &= !(1 << Category::Monster as usize);
        }

        self.collect_anchors(
            players,
            world
                .terrain
                .game_rules()
                .get_bool("minecraft:spectators_generate_chunks", true),
        );
        if self.anchors.is_empty() {
            return;
        }
        let mut total = self.count(world);
        let cap = Category::ALL.map(|category| global_cap(category, self.cap_chunks.len()));
        let category_open = |total: &Counts, category: Category| {
            let index = category as usize;
            categories & (1 << index) != 0 && total[index] < cap[index]
        };
        if !Category::ALL
            .iter()
            .any(|&category| category_open(&total, category))
        {
            return;
        }

        self.candidates.clear();
        self.candidates
            .extend(self.cap_chunks.iter().copied().filter(|&chunk| {
                self.anchors
                    .iter()
                    .any(|anchor| anchor.in_range(chunk) && anchor.ticks(chunk, simulation))
                    && world.can_spawn_in(chunk)
            }));
        for i in (1..self.candidates.len()).rev() {
            let j = self.random.below((i + 1) as i32) as usize;
            self.candidates.swap(i, j);
        }

        let shade = current_shade(world.terrain);
        let spawn = world.terrain.spawn().pos.map(|axis| f64::from(axis) + 0.5);
        for i in 0..self.candidates.len() {
            let chunk = self.candidates[i];
            for category in Category::ALL {
                let index = category as usize;
                if !category_open(&total, category)
                    || !self.anchors.iter().any(|anchor| {
                        anchor.in_range(chunk) && anchor.counts[index] < category.cap()
                    })
                {
                    continue;
                }
                let added = self.try_chunk(world, chunk, category, shade, spawn, simulation);
                total[index] += added;
            }
        }
    }

    fn try_chunk(
        &mut self,
        world: &mut SpawnWorld<'_>,
        chunk: ChunkPos,
        category: Category,
        shade: u8,
        spawn: [f64; 3],
        simulation: u32,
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
            let mut coat = None;
            let mut placed = 0;
            let mut baby_group = false;
            let mut school = aquatic::Group::default();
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
                if distance <= 24.0_f64.powi(2) || distance_squared(at, spawn) < 24.0_f64.powi(2) {
                    continue;
                }
                let pos = BlockPos::new(x, y, z);
                let destination = ChunkPos::of_block(pos);
                if destination != chunk
                    && (!self
                        .anchors
                        .iter()
                        .any(|anchor| anchor.ticks(destination, simulation))
                        || !world.can_spawn_in(destination))
                {
                    continue;
                }

                let biome = world.terrain.biome([x, y, z]);
                let list = world
                    .terrain
                    .spawn_override(pos, category)
                    .unwrap_or_else(|| spawns::natural(biome, category));
                let (entry, ty, kind) = match group {
                    Some(group) => group,
                    None => {
                        if list.weight == 0 {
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
                            for _ in step..attempts {
                                walk_step(&mut self.random);
                            }
                            break;
                        };
                        group = Some(registered);
                        registered
                    }
                };
                if !list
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
                    || !world.ground_allows(pos, ty, kind, shade, &mut self.random)
                {
                    continue;
                }

                let (width, height) = ty.dimensions();
                let radius = f64::from(width) * 0.5;
                let area = Aabb {
                    min: [at[0] - radius, at[1], at[2] - radius],
                    max: [at[0] + radius, at[1] + f64::from(height), at[2] + radius],
                };
                if physics::is_stuck(world.terrain, &area) || world.mob_obstructs(&area) {
                    continue;
                }

                let cost = spawns::cost(entry.entity, || biome);
                if cost.is_some_and(|cost| !self.density.allows(pos, cost)) {
                    continue;
                }
                let uuid = crate::host::uuid().as_u128();
                let mut mob = Mob::new(ty, uuid, at);
                mob.id = *world.next_id;
                mob.yaw = self.random.next_f32() * 360.0;
                mob.head_yaw = mob.yaw;
                let mut individual = FeatureRandom::new(uuid as i64);
                match kind {
                    NaturalSpawn::Water(species) => {
                        mob.set_generated(
                            biome,
                            if species.jet { placed } else { 0 },
                            world.terrain.difficulty(),
                            &mut individual,
                        );
                        school.join(&mut mob, placed, &mut individual);
                    }
                    NaturalSpawn::Animal { .. } | NaturalSpawn::Ocelot => mob.set_generated(
                        biome,
                        placed,
                        world.terrain.difficulty(),
                        &mut individual,
                    ),
                    NaturalSpawn::Outpost
                    | NaturalSpawn::AnyLightMonster
                    | NaturalSpawn::Slime
                    | NaturalSpawn::Ghast
                    | NaturalSpawn::LavaCreature => {
                        mob.set_generated(biome, 0, world.terrain.difficulty(), &mut individual)
                    }
                    NaturalSpawn::Monster { baby_chance, .. }
                    | NaturalSpawn::Exposed { baby_chance }
                    | NaturalSpawn::Submerged { baby_chance }
                    | NaturalSpawn::NetherMonster {
                        baby_group_chance: baby_chance,
                    } => {
                        if placed == 0 && baby_chance > 0.0 {
                            baby_group = self.random.next_f32() < baby_chance;
                        }
                        mob.set_generated(biome, 0, world.terrain.difficulty(), &mut individual);
                        if baby_group {
                            mob.set_age(BABY_AGE);
                        }
                    }
                }
                if matches!(mob.ty.hooks.attack, Some(AttackGoal::Hop(_))) {
                    cube::roll_size(
                        &mut mob,
                        world.terrain.spawn_equipment_factor(destination),
                        &mut individual,
                    );
                }
                if matches!(kind, NaturalSpawn::Outpost) {
                    super::mobs::illager::enchant_weapon(
                        &mut mob,
                        world.terrain.spawn_equipment_factor(destination),
                        &mut self.random,
                    );
                }
                if mob.ty.hooks.preferred_weapons.is_some() {
                    let chance = 0.55
                        * world
                            .terrain
                            .spawn_equipment_factor(ChunkPos::of_block(pos));
                    frostbite::set_pickup(&mut mob, individual.next_f32() < chance);
                }
                world.finish_spawn(mob, biome, &mut individual, &mut coat, (uuid >> 64) as i64);
                if let Some(cost) = cost {
                    self.density.add(pos, cost);
                }
                self.count_local(destination, category as usize, 1);
                placed += 1;
                added += 1;
                let limit = match kind {
                    NaturalSpawn::Water(species) => species.cluster,
                    NaturalSpawn::Ghast => 1,
                    _ => 4,
                };
                if added >= u32::from(limit) {
                    return added;
                }
            }
        }
        added
    }
}

impl SpawnWorld<'_> {
    fn finish_spawn(
        &mut self,
        mob: Mob,
        biome: u16,
        individual: &mut FeatureRandom,
        coat: &mut Option<u8>,
        attribute_seed: i64,
    ) -> crate::entity::Slot {
        use crate::entity::mob::vanilla::mounts;
        let kind = mob.ty.hooks.mount;
        *self.next_id += 1;
        let slot = self.entities.add_mob(mob, self.terrain.mob_registry());
        self.jockey(slot, biome, individual);
        if let Some(kind) = kind {
            // The probe seeds the level and the individual separately. The zombie
            // rider consumes ten level draws before the horse rolls its attributes.
            let mut attributes = CarverRandom::new(attribute_seed);
            if kind == mounts::Kind::Zombie {
                for _ in 0..10 {
                    attributes.next_i32();
                }
            }
            mounts::generate(self.entities.mob_mut(slot), coat, &mut attributes);
            mounts::start_pose(self.entities.mob_mut(slot), self.terrain.game_time());
        }
        slot
    }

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
            (
                level(Channel::Sky),
                level(Channel::Block),
                self.terrain.sees_sky(pos),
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
        let permits_powder_snow = matches!(
            kind,
            NaturalSpawn::Monster {
                sky_above_powder_snow: true,
                ..
            }
        );
        let allows_spawn = |pos| {
            let state = self.terrain.block(pos);
            state.allows_spawn_inside()
                || (permits_powder_snow && state == glowberry_data::block::POWDER_SNOW)
        };
        let above = BlockPos::new(pos.x, pos.y + 1, pos.z);
        if matches!(kind, NaturalSpawn::Submerged { .. }) {
            if !below.data().fluid.is_water()
                || !self.terrain.block(pos).data().fluid.is_water()
                || self.terrain.block(above).blocks_spawn_column()
            {
                return false;
            }
        } else {
            // The baked ground check uses zombies. Ocelots and parrots can
            // also stand on leaves if the species' floor rule below allows it.
            let leaf_ground = matches!(kind, NaturalSpawn::Ocelot | NaturalSpawn::Animal { .. })
                && tags::block::LEAVES.contains(below.block().0);
            if !(ty.has_spawn_ground(below) || leaf_ground)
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
                if !ground_tag.contains(below.block().0) {
                    return false;
                }
                // Animal placement uses raw light even at midnight.
                let (sky, block, _, _) = environment();
                sky.max(block) > 8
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
            NaturalSpawn::Ghast => random.below(20) == 0,
            NaturalSpawn::LavaCreature | NaturalSpawn::Water(_) => {
                unreachable!("fluid placement checked above")
            }
            NaturalSpawn::NetherMonster { .. } => below != block::NETHER_WART_BLOCK,
            NaturalSpawn::Monster { .. }
            | NaturalSpawn::Exposed { .. }
            | NaturalSpawn::Submerged { .. } => {
                let (sky, block, exposed, sea_level) = environment();
                monster_light(
                    sky,
                    || block,
                    shade,
                    random,
                    monster_light_rule(self.terrain.dimension()),
                ) && match kind {
                    NaturalSpawn::Exposed { .. } => exposed,
                    NaturalSpawn::Submerged { .. } => drowned_roll(
                        self.terrain.biome([pos.x, pos.y, pos.z]),
                        pos.y - sea_level,
                        random,
                    ),
                    _ => !permits_powder_snow || self.sees_sky_above_powder_snow(pos),
                }
            }
        }
    }

    fn sees_sky_above_powder_snow(&self, mut pos: BlockPos) -> bool {
        use glowberry_data::block::POWDER_SNOW;
        while self.terrain.block(BlockPos::new(pos.x, pos.y + 1, pos.z)) == POWDER_SNOW {
            pos.y += 1;
        }
        self.terrain.sees_sky(pos)
    }

    fn mob_obstructs(&self, area: &Aabb) -> bool {
        let mut obstructed = false;
        self.entities.visit_sections(area, |slot| {
            if slot.is_mob() {
                let mob = self.entities.mob(slot);
                obstructed |= mob.health > 0.0 && intersects(area, &mob.bbox());
            }
        });
        obstructed
    }
}

fn drowned_roll(biome: u16, height: i32, random: &mut CarverRandom) -> bool {
    if tags::worldgen_biome::MORE_FREQUENT_DROWNED_SPAWNS.contains(biome) {
        random.below(15) == 0
    } else {
        random.below(40) == 0 && height < -5
    }
}

fn water_spawn(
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

/// The dimension's block light limit and range of light levels a monster
/// can spawn in.
pub(super) fn monster_light_rule(dimension: crate::world::Dimension) -> (u8, u8, u8) {
    let [overworld, nether, end] = spawns::monster_light();
    let [limit, min, max] = match dimension {
        crate::world::Dimension::Overworld => overworld,
        crate::world::Dimension::Nether => nether,
        crate::world::Dimension::End => end,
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
        sky_darken(world.day_time(), rain, thunder)
    }
}

pub(super) fn sky_darken(time: i64, rain: f32, thunder: f32) -> u8 {
    const DAY: i64 = 24_000;
    let time = time.rem_euclid(DAY);
    let frames = spawns::overworld_sky_light();
    let (first_tick, dawn) = frames[0];
    let (last_tick, night) = frames[frames.len() - 1];
    let time = if time < first_tick { time + DAY } else { time };
    let [(from, start), (to, end)] = frames
        .windows(2)
        .find(|pair| time < pair[1].0)
        .map_or([(last_tick, night), (first_tick + DAY, dawn)], |pair| {
            [pair[0], pair[1]]
        });
    let progress = (time - from) as f32 / (to - from) as f32;
    let sky = start + (end - start) * progress;
    // Rain and thunder cut the daylight contribution above the night floor.
    let weather = (1.0 - rain * 5.0 / 16.0) * (1.0 - thunder * 5.0 / 16.0);
    (11.0 - (15.0 * sky - 4.0) * weather) as u8
}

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

#[cfg(test)]
mod tests;
