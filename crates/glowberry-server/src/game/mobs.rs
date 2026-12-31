//! Entity ticking, mob interactions and client tracking on the game thread.

pub(crate) mod allay;
mod aquatic;
mod bat;
mod breeding;
#[cfg(test)]
mod chase;
mod companions;
mod company;
pub(crate) mod nether;
mod neutral;
pub(super) mod utility;
use crate::enchantments::{self as enchanting, Context as EnchantContext};
use crate::entity::mob::Noise;
use crate::game::tables::{Cast, Stage, Who};
use glowberry_data::enchantments::ValueKind;
pub(super) mod hostile;
pub(super) use hostile::mob_damage;
pub(crate) mod armadillo;
pub(super) mod bees;
mod blaze;
pub(crate) mod breeze;
mod copper;
mod creaking;
mod cube;
mod dolphin;
mod doors;
mod dragon;
mod eggs;
mod enderman;
mod farm;
mod feud;
pub(crate) mod fox;
mod frog;
mod frostbite;
#[cfg(test)]
mod gear_tests;
mod ghast;
pub(crate) mod goat;
mod guardian;
pub(crate) mod happy_ghast;
pub(super) mod illager;
mod leap;
pub(crate) mod mannequin;
mod mounts;
mod nautilus;
pub(crate) mod panda;
mod phantom;
pub(super) mod pickup;
pub(crate) mod polar_bear;
mod rabbit;
mod ranged;
#[cfg(test)]
mod replay;
#[cfg(test)]
pub(super) use replay::shown;
pub(crate) mod shulker;
mod silverfish;
mod sniffer;
#[cfg(test)]
mod special_tests;
mod spider;
pub(crate) mod sulfur;
#[cfg(test)]
mod tuning;
mod turtle;
#[cfg(test)]
mod variants;
mod village;
mod wander;
pub(crate) mod warden;
mod witch;
mod wither;

use bytes::Bytes;
use glowberry_data::{Aabb, BlockState, EntityTypeId, StaticRegistry, SyncedRegistry, tags};
use glowberry_nbt::Compound;
use glowberry_protocol::{
    Text, encode,
    item::{Component, ComponentType, ComponentValue, ItemStack},
    packets::{
        block::{BlockPos, Hand},
        play::{self, EntityData, GameMode, pack_angle},
        scoreboard::{BossChange, BossEvent},
    },
};
use smallvec::SmallVec;

pub(crate) use dolphin::Guide;

use super::{Game, Player, projectiles::HitSource};
use crate::{
    entity::{
        ARROWS, BOBBERS, CLOUDS, EYES, Entities, FALLING_BLOCKS, FIREBALLS, ICE_BALLS, ITEMS,
        LARGE_FIREBALLS, ORBS, Slot, TNT, WIND_CHARGES, falling_block,
        item::BLOCK_DROP_DELAY,
        mob::{
            AttackGoal, Blow, FlightGoal, Hazard, ItemUse, Metadata, Mob, MobAction, MobSound,
            Pursuit, Swimmer, Target,
            vanilla::{self, copper::Golem, cube as cubes, storm, strider},
        },
        physics, projectile,
        riding::Vehicle,
        saved::{self, StoredEntity},
        tnt,
    },
    loot,
    vitals::DamageKind,
    world::{chunk::ChunkPos, vibrations::Cause},
};

#[derive(Debug)]
pub(crate) enum SummonError {
    InvalidData,
    DuplicateUuid,
}

impl Game {
    /// Wear continues even when NoAI suppresses travel.
    fn tick_glider(&mut self, slot: Slot) {
        let mob = self.entities.mob(slot);
        let wings = mob.equipped().find(|(index, _, stack)| {
            crate::inventory::equipment_slot(stack).is_some_and(|expected| {
                expected as u8 == *index && crate::inventory::equipment::glides(stack, expected)
            })
        });
        if !mob.on_ground
            && mob.vehicle == 0
            && mob.effects.level("minecraft:levitation") == 0
            && let Some((index, name, _)) = wings
        {
            let second = mob.ticks % 20;
            if second % 10 == 9 {
                self.mob_event(slot, glowberry_data::game_event::ELYTRA_GLIDE, mob.pos);
                if second == 19 {
                    self.wear_mob_armour(slot, index, name, 1);
                }
            }
        } else {
            self.entities.mob_mut(slot).stop_gliding();
        }
    }

    pub(crate) fn summonable_types(&self) -> impl Iterator<Item = &'static str> + '_ {
        self.world
            .mob_registry()
            .names()
            .chain([
                saved::ITEM,
                saved::ORB,
                falling_block::NAME,
                tnt::NAME,
                crate::entity::cloud::NAME,
                crate::entity::ominous::NAME,
                "minecraft:evoker_fangs",
                crate::entity::painting::NAME,
                crate::entity::crystal::NAME,
                crate::entity::eye::NAME,
                "minecraft:item_frame",
                "minecraft:glow_item_frame",
                crate::entity::stand::NAME,
                crate::entity::cushion::NAME,
            ])
            .chain(crate::entity::prop::NAMES)
            .chain(crate::entity::boat::Kind::names())
            .chain(crate::entity::cart::KINDS.map(|k| k.name()))
            .chain(projectile::TYPES.iter().map(|ty| ty.name))
    }

    pub(crate) fn summonable_name(&self, name: &str) -> Option<&'static str> {
        let id = EntityTypeId::from_name(name)?;
        let name = id.name();
        (matches!(
            name,
            saved::ITEM
                | saved::ORB
                | falling_block::NAME
                | tnt::NAME
                | crate::entity::cloud::NAME
                | crate::entity::ominous::NAME
                | "minecraft:evoker_fangs"
                | crate::entity::painting::NAME
                | crate::entity::crystal::NAME
                | crate::entity::eye::NAME
                | "minecraft:item_frame"
                | "minecraft:glow_item_frame"
                | crate::entity::stand::NAME
                | crate::entity::cushion::NAME
        ) || crate::entity::prop::NAMES.contains(&name)
            || crate::entity::cart::Kind::parse(name).is_some()
            || crate::entity::boat::Kind::parse(name).is_some()
            || projectile::TYPES.iter().any(|ty| ty.name == name)
            || self.world.mob_registry().get(id).is_some())
        .then_some(name)
    }

    pub(crate) fn summon(
        &mut self,
        kind: &str,
        pos: [f64; 3],
        nbt: Compound,
    ) -> Result<Slot, SummonError> {
        self.summon_as(kind, pos, Some(nbt), false)
    }

    pub(crate) fn summon_command(
        &mut self,
        kind: &str,
        pos: [f64; 3],
        tag: Option<Compound>,
    ) -> Result<Slot, SummonError> {
        self.summon_as(kind, pos, tag, true)
    }

    fn summon_as(
        &mut self,
        kind: &str,
        pos: [f64; 3],
        tag: Option<Compound>,
        command: bool,
    ) -> Result<Slot, SummonError> {
        // An explicit empty compound also skips vanilla spawn finalisation.
        let roll = tag.is_none();
        let literal = command && !roll;
        let mut nbt = tag.unwrap_or_default();
        let new = crate::host::uuid().as_u128();
        let mut entry = saved::summoned(kind, pos, new, &mut nbt, self.world.mob_registry())
            .ok_or(SummonError::InvalidData)?;
        if let StoredEntity::Tree(tree) = &entry {
            if !self.tree_uuids_available(tree) {
                return Err(SummonError::DuplicateUuid);
            }
        } else {
            // Looking through everything for one just made up would only make
            // a structure full of entities slow to load.
            let uuid = entry.uuid().ok_or(SummonError::InvalidData)?;
            if uuid != new && !self.uuid_available(uuid) {
                return Err(SummonError::DuplicateUuid);
            }
        }
        let root = match &mut entry {
            StoredEntity::Tree(tree) => &mut tree.entity,
            other => other,
        };
        if let StoredEntity::Item(item) = root
            && item.stack.is_empty()
        {
            if !command {
                return Err(SummonError::InvalidData);
            }
            item.removed = true;
        }
        let id = self.next_entity_id;
        self.next_entity_id += 1;
        if let StoredEntity::Tree(mut tree) = entry {
            self.prepare_summon_tree(&mut tree, &nbt, literal);
            // Commands in this tick see the summon position. The vehicle
            // moves its passengers to their seats on its first tick.
            let root = self.install_entity(tree.entity, id);
            self.install_passengers(root, tree.passengers, false);
            self.forget_nonsense(id);
            return Ok(root);
        }
        if let StoredEntity::Mob(mob) = &mut entry {
            if roll {
                let mut random =
                    glowberry_features::random::FeatureRandom::new(mob.uuid.as_u128() as i64);
                mob.roll_spawn_traits(&mut random);
            }
            self.prepare_summon(mob, &nbt, literal, roll);
            if roll && mob.ty.appearance.is_some() {
                self.world.with_spot(pos.map(|v| v.floor() as i32), |spot| {
                    mob.settle_look(spot, |count| self.rng.below(count));
                });
            }
            if roll && let Some(litter) = mob.ty.hooks.generated_litter {
                let biome = self.world.biome(pos.map(|v| v.floor() as i32));
                let mut random =
                    glowberry_features::random::FeatureRandom::new(self.rng.next_u64() as i64);
                litter(mob, biome, &mut None, &mut random);
            }
            if roll && mob.ty.hooks.mount.is_some() {
                let mut random =
                    glowberry_features::random::FeatureRandom::new(self.rng.next_u64() as i64);
                vanilla::mounts::generate(mob, &mut None, &mut random);
            }
            // A command loads entity data even when it also rolls a litter.
            if mob.ty.hooks.pickup_on_spawn && !nbt.contains("CanPickUpLoot") {
                mob.flags.set_pickup(!command);
            }
        }
        let slot = self.install_entity(entry, id);
        self.forget_nonsense(id);
        Ok(slot)
    }

    pub(super) fn uuid_available(&self, uuid: u128) -> bool {
        !self.players.iter().any(|p| p.uuid.as_u128() == uuid)
            && !self.entities.live_uuids().any(|id| id == uuid)
    }

    pub(super) fn tree_uuids_available(&self, tree: &saved::EntityTree) -> bool {
        let mut seen = std::collections::HashSet::new();
        let mut stack = vec![tree];
        while let Some(node) = stack.pop() {
            let Some(id) = node.entity.uuid() else {
                return false;
            };
            if !seen.insert(id) || !self.uuid_available(id) {
                return false;
            }
            stack.extend(&node.passengers);
        }
        true
    }

    fn prepare_summon_tree(&mut self, tree: &mut saved::EntityTree, nbt: &Compound, literal: bool) {
        if let StoredEntity::Mob(mob) = &mut tree.entity {
            self.prepare_summon(mob, nbt, literal, false);
        }
        // The decoder has checked every child and kept the original order.
        for (child, tag) in tree
            .passengers
            .iter_mut()
            .zip(nbt.list("Passengers").unwrap_or_default())
        {
            self.prepare_summon_tree(child, tag.as_compound().unwrap(), literal);
        }
    }

    /// A `literal` summon has a command's data, taken as it stands.
    fn prepare_summon(&mut self, mob: &mut Mob, nbt: &Compound, literal: bool, roll: bool) {
        let pos = mob.pos;
        if !literal
            && let Some(AttackGoal::Hop(hop)) = mob.ty.hooks.attack
            && !nbt.contains("Size")
        {
            if hop.random_size {
                let difficulty = self
                    .world
                    .spawn_equipment_factor(ChunkPos::containing(pos[0], pos[2]));
                let mut random =
                    glowberry_features::random::FeatureRandom::new(mob.uuid.as_u128() as i64);
                cubes::roll_size(mob, difficulty, &mut random);
            } else {
                cubes::set_size(mob, mob.ty.initial_state[0].into());
                if let Some(health) = nbt.float("Health") {
                    mob.health = health.clamp(0., mob.max_health());
                }
            }
        }
        if !literal
            && !nbt.contains("equipment")
            && let Some(equip) = mob.ty.hooks.spawn_gear
        {
            if roll && let Some(generate) = mob.ty.hooks.generated {
                let biome = self.world.biome(pos.map(|v| v.floor() as i32));
                let mut rng =
                    glowberry_features::random::FeatureRandom::new(self.rng.next_u64() as i64);
                generate(mob, biome, self.world.difficulty(), &mut rng);
            } else {
                equip(mob, &mut self.rng);
            }
        }
        if let Some(summoned) = mob.ty.hooks.summoned {
            summoned(mob, nbt, &mut self.rng, literal);
        }
        if mob.type_id.name() == crate::entity::mob::nether::BRUTE {
            nether::set_brute_home(mob, self.world.dimension().id());
        }
        if mob.type_id.name() == vanilla::zombie::INFECTED {
            let biome = self.world.biome(pos.map(|v| v.floor() as i32));
            vanilla::zombie::settle_infected(mob, biome, |len| self.rng.below(len as u32) as usize);
        }
        if let Some(villager) = mob.villager_mut() {
            let biome = self.world.biome(pos.map(|v| v.floor() as i32));
            villager.settle_kind(crate::entity::mob::villager::biome_name(biome));
        }
    }

    /// The entities the players are on, which carry on in a frozen world with
    /// whatever else is aboard.
    pub(super) fn player_mounts(&self) -> SmallVec<[Slot; 2]> {
        let mut roots = SmallVec::new();
        for player in &self.players {
            let vehicle = self.entities.links.vehicle(player.entity_id);
            if let Some(slot) = vehicle.and_then(|id| self.entities.by_id(id)) {
                let root = self.entities.root(slot);
                if !roots.contains(&root) {
                    roots.push(root);
                }
            }
        }
        roots
    }

    /// [`Self::tick_entities`] while the world stands still.
    pub(super) fn tick_player_mounts(&mut self) {
        self.tick_shoulders();
        for player in &mut self.players {
            player.update_attack_item(self.ticks);
        }
        let shade = self.mob_shade();
        self.entities.begin_pass();
        for root in self.player_mounts() {
            self.tick_tree(root, shade, None);
        }
        self.entities.end_pass();
        self.world.blame(Cause::default());
    }

    /// The light the sky has lost, as mobs see it.
    fn mob_shade(&self) -> u8 {
        self.world.live_shade()
    }

    /// The client may have terrain beyond the last simulated chunk.
    /// A shot keeps its position and momentum there until a ticket reaches it.
    pub(super) fn projectile_ticks(&self, pos: ChunkPos) -> bool {
        if !self.world.has_entity_chunk(pos) {
            return false;
        }
        let radius = u32::from(self.shared.config.simulation_distance.get());
        self.players.iter().any(|player| {
            let centre = player.view.center;
            centre.x.abs_diff(pos.x).max(centre.z.abs_diff(pos.z)) <= radius
                && player.loads_chunks(self.spectators_generate_chunks())
        }) || self.world.forced.contains(pos)
            || self.entities.held_by_pearl(pos)
            || self.entities.exit_views().any(|view| view.contains(pos))
            || self.fight_view().is_some_and(|view| view.contains(pos))
    }

    pub(super) fn tick_entities(&mut self) {
        self.tick_shoulders();
        self.world.raids.has_hero = false;
        for player in &mut self.players {
            self.world.raids.has_hero |= player.game_mode != GameMode::Spectator
                && !player.vitals.is_dead()
                && player.effects.level("minecraft:hero_of_the_village") != 0;
            player.update_attack_item(self.ticks);
        }
        let shade = self.mob_shade();
        let prev_cramming = self.cramming_limit;
        if prev_cramming.is_none() {
            self.cramming_limit = Some(
                self.world
                    .game_rules()
                    .get_int("minecraft:max_entity_cramming", 24),
            );
        }
        // Drops appended during this pass get their first tick next time.
        self.entities.begin_pass();
        while let Some(slot) = self.entities.next_turn() {
            if self.entities.parent(slot).is_none() {
                let [x, _, z] = self.entities.identity(slot).2;
                if !self.world.forced.entities_wait(ChunkPos::containing(x, z)) {
                    self.tick_tree(slot, shade, None);
                }
            }
        }
        self.world.blame(Cause::default());
        self.entities.end_pass();
        // A mount in a waiting chunk had no passenger turn.
        for index in 0..self.players.len() {
            let controls = &self.players[index].controls;
            if controls.vehicle != 0 && controls.input.shift() {
                self.dismount(index);
            }
        }
        self.cramming_limit = prev_cramming;
    }

    pub(super) fn tick_tree(&mut self, slot: Slot, shade: u8, parent: Option<(Vehicle, i32)>) {
        if slot.is_projectile() && self.entities.tracking(slot).check_range() {
            self.check_projectile_viewers(slot);
        }
        // A player pearl prepares its own ticket, even outside loaded terrain.
        // Gate the whole turn, including portal contacts and guided rotation.
        if slot.is_projectile()
            && !(slot.pool() == crate::entity::PEARLS && self.entities.fireball(slot).player_pearl)
        {
            let [x, _, z] = self.entities.identity(slot).2;
            if !self.projectile_ticks(ChunkPos::containing(x, z)) {
                return;
            }
        }
        // A delayed gateway trip sets a fresh cooldown before movement.
        // Only a timer carried over from the last turn loses a tick.
        self.tick_portal_cooldown(slot);
        if !self.crossings.is_empty() && self.waiting_for_crossing(slot) {
            return;
        }
        if self.world.listening() {
            let cause = self.entity_cause(slot);
            self.world.blame(cause);
        }
        let mut before = match slot.pool() {
            TNT | crate::entity::BOATS | crate::entity::CARTS => {
                Some(self.entities.identity(slot).2)
            }
            FIREBALLS | LARGE_FIREBALLS | ICE_BALLS..=WIND_CHARGES => {
                let shot = self.entities.fireball(slot);
                shot.checks_contacts().then_some(shot.pos)
            }
            _ => None,
        };
        match slot.pool() {
            // A command killed it earlier in the pass.
            _ if self.entities.removed(slot) => {}
            EYES
            | CLOUDS
            | crate::entity::FANGS
            | crate::entity::FRAMES
            | crate::entity::PAINTINGS
                if self.entities.identity(slot).2[1] < f64::from(self.world.min_y() - 64) =>
            {
                if slot.pool() == crate::entity::FRAMES {
                    self.world.maps().remove_frame(self.entities.frame(slot));
                }
                self.entities.discard(slot);
            }
            ITEMS => self.tick_item(slot),
            ORBS => self.tick_orb(slot),
            ARROWS => self.tick_arrow(slot),
            FALLING_BLOCKS => self.tick_falling_block(slot),
            crate::entity::CARTS => self.tick_cart(slot),
            crate::entity::BOATS => self.tick_boat(slot),
            TNT => self.tick_tnt(slot),
            FIREBALLS | LARGE_FIREBALLS | ICE_BALLS..=WIND_CHARGES => {
                if !self.tick_fireball(slot) {
                    before = None;
                }
            }
            CLOUDS => self.tick_cloud(slot),
            BOBBERS => self.tick_bobber(slot),
            crate::entity::PAINTINGS => self.tick_painting(slot),
            crate::entity::FRAMES => self.tick_frame(slot),
            crate::entity::CRYSTALS => self.tick_crystal(slot),
            EYES => self.tick_eye(slot),
            crate::entity::OMINOUS_ITEMS => self.tick_ominous_item(slot),
            crate::entity::FANGS => self.tick_fangs(slot),
            crate::entity::STANDS => self.tick_armor_stand(slot),
            crate::entity::PROPS => self.tick_prop(slot),
            crate::entity::CUSHIONS => self.tick_cushion(slot),
            _ => self.tick_mob(slot, shade),
        }
        if let Some(before) = before
            && !self.entities.removed(slot)
        {
            let crossing = self.tick_moving_portal(slot, before);
            if !crossing && self.entities.is_guided(slot) {
                self.turn_guided(slot);
            }
        }
        // Seat an entity rider after its own tick so it pushes from where it
        // was before the vehicle moved, then position its own riders below.
        if let Some((vehicle, parent_id)) = parent
            && !self.entities.removed(slot)
            && self.entities.parent(slot) == Some(parent_id)
            && (!matches!(vehicle, Vehicle::Root(_)) || !self.entities.removed(vehicle.slot()))
        {
            self.entities.position_rider(vehicle, slot, false);
        }
        if !self.entities.links.may_have_riders(slot) {
            return;
        }
        let Some(vehicle) = Vehicle::of(slot) else {
            return;
        };
        if matches!(vehicle, Vehicle::Root(_)) && self.entities.removed(slot) {
            self.release_root(slot);
            return;
        }
        let id = self.entities.identity(slot).0;
        let riders: SmallVec<[_; 2]> = self.entities.links.riders(id).collect();
        for rider in riders {
            // It went on its own turn. What has its id now is new here.
            if self.entities.has_left(slot)
                || (matches!(vehicle, Vehicle::Root(_)) && self.entities.removed(slot))
            {
                break;
            }
            // An earlier passenger can dismount or teleport a later one.
            if let Some(child) = self.entities.by_id(rider) {
                if self.entities.parent(child) == Some(id) {
                    self.tick_tree(child, shade, Some((vehicle, id)));
                }
            } else if let Some(index) = self
                .players
                .iter()
                .position(|p| p.entity_id == rider && p.controls.vehicle == id)
            {
                if self.players[index].controls.input.shift() || self.player_goes_under(index, slot)
                {
                    self.dismount(index);
                } else {
                    self.position_player(index, vehicle);
                }
            }
        }
    }

    fn encounter_block(&mut self, pos: BlockPos, state: BlockState) {
        let mut level = blocks!(self);
        level.set_block(pos, state, crate::block::flags::DEFAULT);
        let effects = level.effects;
        self.apply_effects(effects);
    }

    pub(super) fn tick_mob(&mut self, slot: Slot, shade: u8) {
        let mob = self.entities.mob(slot);
        let [x, _, z] = mob.pos;
        // A passenger can leave its seat and enter a hive on its mount's
        // turn, before the outer loop reaches its own slot.
        if mob.death_ticks >= 20 || !self.world.has_entity_chunk(ChunkPos::containing(x, z)) {
            return;
        }
        if mob.effects.previous_gear().is_some() {
            self.entities.mob_mut(slot).effects.apply_gear();
        }
        if self.entities.mob(slot).effects.has_removed_gear() {
            self.finish_gear_edit(super::effects::Living::Mob(slot));
        }
        let mob = self.entities.mob(slot);
        if let Some(turn) = mob.ty.hooks.turn {
            return turn(self, slot);
        }
        let lifeless = mob.ty.hooks.lifeless;
        let started = (mob.pos, mob.vel);
        if lifeless && mob.undisturbed(&self.world) {
            let mob = self.entities.mob_mut(slot);
            mob.ticks = mob.ticks.wrapping_add(1);
            self.push_mob_entities(slot);
            return;
        }
        if mob.type_id.name() == vanilla::creaking::NAME && self.unlink_creaking(slot) {
            return;
        }
        if self.check_despawn(slot, shade) {
            return;
        }
        if !self.entities.links.leads.is_empty() {
            self.tick_lead(slot);
        }
        if self.entities.mob(slot).type_id.name() == storm::HORSE && self.tick_trap(slot) {
            return;
        }
        if let Some(kind) = self.entities.mob(slot).ty.hooks.mount {
            self.tick_mount(slot, kind);
            if self.entities.removed(slot) {
                return;
            }
        }
        if self.entities.mob(slot).ty.riding.swims() {
            self.tick_swimming_mount(slot);
        }
        self.tick_mob_effects(slot);
        if self.entities.mob(slot).gliding() {
            self.tick_glider(slot);
        }
        if self.entities.mob(slot).ty.hooks.attack == Some(AttackGoal::Vex) {
            self.tick_vex_life(slot);
        }
        if self.tick_zombification(slot) {
            return;
        }
        let golem = self.entities.mob(slot).data::<Golem>().is_some();
        if golem && self.weather_golem(slot) {
            return;
        }
        self.tick_villager(slot);
        if self.entities.mob(slot).type_id.name() == vanilla::mounts::WANDERER {
            self.trader_drink(slot);
        }
        if self.entities.mob(slot).type_id.name() == vanilla::zombie::INFECTED
            && self.tick_cure(slot)
        {
            return;
        }
        let mob = self.entities.mob(slot);
        // Burns use the position and damage cooldown from before the move.
        if mob.fire > 0
            || mob.ty.hostile.is_some()
            || mob.ty.hooks.sunshade.is_some()
            || mob.ty.hooks.before_tick.is_some()
        {
            if mob.health > 0.0
                && let Some(before_tick) = mob.ty.hooks.before_tick
            {
                let mob = self.entities.mob_mut(slot);
                let action = before_tick(mob);
                if matches!(action, Some(MobAction::Discard)) {
                    mob.death_ticks = 20;
                    return;
                }
                if matches!(
                    action,
                    Some(
                        MobAction::PrimeFuse
                            | MobAction::Explode {
                                just_primed: true,
                                ..
                            }
                    )
                ) && !mob.flags.silent()
                {
                    let pos = mob.pos;
                    self.entity_sound_from("minecraft:entity.creeper.primed", pos, 1.0, 0.5, 5);
                }
                if let Some(MobAction::Explode { power, .. }) = action {
                    let mob = self.entities.mob_mut(slot);
                    let explosion = super::explosion::Explosion::mob(mob, power);
                    // Keep the source addressable for death messages until the entity sweep.
                    mob.death_ticks = 20;
                    self.explode(explosion);
                    self.creeper_cloud(slot);
                    return;
                }
            }
            self.tick_exposed_fire(slot);
        }
        let mob = self.entities.mob(slot);
        if mob.type_id.name() == "minecraft:silverfish"
            && !mob.no_ai
            && mob.health > 0.
            && self.tick_silverfish(slot)
        {
            return;
        }
        let mob = self.entities.mob(slot);
        // Mobs count down their damage cooldown later, in their movement tick.
        let [width, _, eyes] = mob.dimensions();
        let [x, y, z] = mob.pos;
        if mob.health > 0.0
            && mob.ty.hooks.flight != Some(FlightGoal::Charge)
            && physics::eyes_in_wall(
                &self.world,
                [x, y + f64::from(eyes as f32), z],
                width as f32,
            )
        {
            self.damage_mob(
                slot,
                1.0,
                DamageKind::InWall.registry_name(),
                None,
                0,
                false,
            );
        }
        let mob = self.entities.mob(slot);
        if !mob.no_ai && mob.health > 0.0 && mob.ty.hooks.neutral.is_some() {
            self.tick_neutral_anger(slot);
        }
        let mob = self.entities.mob(slot);
        let target = if let Some(hostile) = &mob.ty.hostile {
            if !mob.no_ai && mob.health > 0.0 {
                self.tick_zombified_alert(slot);
                let looks = company::looks(self.entities.mob(slot));
                let admire = self.piglin_items(slot, looks);
                let away = self.company_goal(slot, looks);
                if let Some(first) = admire.or(away) {
                    Some(first)
                } else if let Some(avoid) = self.hoglin_avoidance(slot) {
                    avoid
                } else if self.world.difficulty() != glowberry_anvil::Difficulty::Peaceful {
                    self.hostile_goal(slot, hostile)
                        .or_else(|| self.feast_goal(slot))
                        .or_else(|| self.piglin_avoidance(slot))
                        .or_else(|| self.brute_guard(slot))
                } else {
                    None
                }
            } else {
                None
            }
        } else if !mob.no_ai
            && mob.health > 0.0
            && mob.ty.hooks.flight != Some(FlightGoal::Roost)
            && mob
                .ty
                .hooks
                .swimmer
                .is_none_or(|kind| kind.goal == vanilla::aquatic::SwimGoal::Hunt || kind.ashore)
        {
            find_target(mob, &self.players)
        } else {
            None
        };
        let mob = self.entities.mob(slot);
        let target = if mob.ty.breeding.is_some()
            && (mob.age < 0
                || mob.goals.in_love() > 0
                || (mob.goal_target != 0
                    && mob.ty.hooks.swimmer.is_none()
                    && mob.ty.hooks.mount.is_none()
                    && crate::entity::mob::anger(mob).is_none()))
            && (mob.ty.hostile.is_none() || (target.is_none() && !nether::hoglin_pacified(mob)))
        {
            self.animal_goal(slot, target).or(target)
        } else {
            target
        };
        // Villagers go where their day takes them instead.
        let target = if golem {
            self.golem_goal(slot)
        } else if matches!(
            self.entities.mob(slot).type_id.name(),
            "minecraft:iron_golem" | "minecraft:snow_golem"
        ) {
            self.defender_goal(slot)
        } else if self.entities.mob(slot).type_id.name() == vanilla::mounts::WANDERER {
            self.trader_goal(slot)
        } else if self.entities.mob(slot).villager().is_some() {
            self.villager_goal(slot)
        } else {
            target
        };
        self.voice_mood(slot);
        let hooks = &self.entities.mob(slot).ty.hooks;
        let target = hooks.goal.map_or(target, |goal| goal(self, slot, target));
        // The goal can be the end of it.
        if hooks.goal.is_some() && self.entities.removed(slot) {
            return;
        }
        let target = self.companion_goal(slot, target);
        let target = self.mount_goal(slot, target);
        let swimmer = self.entities.mob(slot).ty.hooks.swimmer;
        let target = if let Some(kind) = swimmer {
            self.swimmer_goal(slot, kind, target)
        } else {
            target
        };
        let flight = self.entities.mob(slot).ty.hooks.flight;
        match flight {
            Some(FlightGoal::Roost) => self.fly_bat(slot),
            Some(FlightGoal::Wither) => self.fly_wither(slot),
            Some(FlightGoal::Drift) => self.fly_ghast(slot),
            Some(FlightGoal::Swoop) => self.fly_phantom(slot),
            Some(FlightGoal::Perch) if self.fly_parrot(slot, target) => return,
            Some(FlightGoal::Fetch) => self.fly_allay(slot),
            Some(FlightGoal::Balloon) => self.fly_happy_ghast(slot),
            Some(FlightGoal::Pollinate) if self.fly_bee(slot, target) => return,
            _ => {}
        }
        // Anything that moved the mob before this, such as a teleport, has
        // already refiled it.
        let mut before = self.entities.mob(slot).pos;
        if self.entities.mob(slot).ty.hooks.lava_walker {
            let mob = self.entities.mob_mut(slot);
            strider::update_temperature(mob, &self.world);
        }
        let target = self
            .lead_target(slot)
            .or_else(|| self.jockey_target(slot))
            .or(target)
            .or_else(|| self.door_break_target(self.entities.mob(slot)));
        let busy = target.is_some_and(|t| t.pursuit.is_some());
        let target = self.egg_raid(slot, busy).or(target);
        let drive = self.drive(slot);
        let grazing = self.graze(
            slot,
            drive.is_some() || target.is_some_and(|t| t.pursuit.is_some()),
        );
        let target = if grazing { None } else { target };
        let mob = self.entities.mob_mut(slot);
        let step = if grazing
            || hooks.anchored.is_some()
            || flight.is_some()
            || lifeless
            || mob.vehicle != 0
            || drive.is_some()
            || vanilla::aquatic::playing_dead(mob)
        {
            None
        } else {
            mob.navigate(
                &self.world,
                &mut self.pathfinder,
                target.as_ref(),
                &mut self.rng,
            )
        };
        let step = hooks
            .prepare_step
            .map_or(step, |prepare| prepare(self, slot, step));
        self.tick_door_break(slot);
        let mob = self.entities.mob_mut(slot);
        let mut around = crate::entity::current::Immersion::of(&self.world, mob.bbox());
        if let Some(speed) = mob.wade_in(around.water().is_some()) {
            self.mob_splash(slot, before, speed);
        }
        let mob = self.entities.mob_mut(slot);
        if let Some(kind) = mob.breathe(&self.world, &around) {
            if kind == DamageKind::Drown {
                let id = mob.id;
                self.broadcast_entity(
                    id,
                    encode(&play::EntityEvent {
                        entity_id: id,
                        event: 67,
                    }),
                );
            }
            self.damage_mob(slot, 2., kind.registry_name(), None, 0, false);
            // A teleport has already moved the section entry.
            let mob = self.entities.mob(slot);
            if mob.pos != before {
                before = mob.pos;
                around = crate::entity::current::Immersion::of(&self.world, mob.bbox());
            }
        }
        let mob = self.entities.mob_mut(slot);
        let mut result = mob.travel(
            &self.world,
            around,
            target.as_ref(),
            step,
            drive,
            &mut self.rng,
        );
        if flight == Some(FlightGoal::Roost) {
            bat::finish_motion(mob);
            if mob.vehicle != 0 {
                mob.pos = before;
            }
        }
        if result.horizontal_collision
            && let Some(collide) = hooks.on_horizontal_collision
        {
            collide(self, slot);
        }
        if self.entities.mob(slot).health <= 0.0 && self.entities.mob(slot).death_ticks == 20 {
            self.release_effects(super::effects::Living::Mob(slot));
            // Clients puff smoke where the body was.
            let entity_id = self.entities.mob(slot).id;
            let puff = play::EntityEvent {
                entity_id,
                event: 60,
            };
            self.broadcast_entity(entity_id, encode(&puff));
        }
        let mob = self.entities.mob(slot);
        if let Some(AttackGoal::Hop(hop)) = mob.ty.hooks.attack {
            self.cube_landing(slot, hop);
        }
        self.entities.refile(slot, before);
        if result.bounced {
            let pos = self.entities.mob(slot).pos;
            self.mob_event(slot, glowberry_data::game_event::BOUNCE, pos);
        }
        if let Some(tread) = result.tread.filter(|_| !self.entities.removed(slot)) {
            self.mob_tread(slot, tread, before);
        }
        let impact = self.entities.mob(slot).pos;
        let hurt = result.damage.is_some() || result.lava || result.below_void;
        if result.below_void {
            self.damage_mob(slot, 4., "minecraft:out_of_world", None, 0, true);
        }
        if result.lava && self.damage_mob(slot, 4., "minecraft:lava", None, 0, false) {
            let mob = self.entities.mob(slot);
            if !mob.flags.silent() {
                self.lava_sound(mob.pos, mob.sound_source());
            }
        }
        // Fire and other block contacts precede the landing, even if the
        // second blow only deals the excess over the first.
        if result.landing.is_some() {
            self.tick_mob_contact(slot, before);
        }
        let mut thud = result
            .landing
            .and_then(|landing| self.mob_lands(slot, landing, before, impact, &mut result.damage));
        if result.damage.is_none() {
            self.mob_thuds(slot, thud.take(), before);
        }
        let mob = self.entities.mob(slot);
        let powder = super::effects::in_powder_snow(&self.world, mob.bbox());
        self.tick_mob_freezing(slot, powder);
        if self.tick_environment_conversion(slot, powder) || self.grow_up(slot) {
            return;
        }
        let mob = self.entities.mob(slot);
        if mob.on_ground && mob.health > 0.0 {
            self.step_on_block(mob.pos, super::effects::Living::Mob(slot));
        }
        if let Some((kind, amount)) = result.damage {
            let source = match kind {
                Hazard::Fall => "minecraft:fall",
                Hazard::Stalagmite => "minecraft:stalagmite",
            };
            self.mob_crash(slot, amount);
            self.damage_mob(slot, amount, source, None, 0, false);
        }
        self.mob_thuds(slot, thud, before);
        if hurt {
            self.entities
                .mob_mut(slot)
                .advance_life(&mut self.rng, &mut result);
        }
        if self.entities.mob(slot).villager().is_some() {
            self.pick_up_villager_items(slot);
        }
        self.pick_up_equipment(slot);
        if result.flop {
            self.flop(slot);
        }
        if swimmer.is_some_and(|s| s.appearance == vanilla::aquatic::Appearance::Inflation) {
            self.sting_contacts(slot);
        }
        if let Some(frost) = hooks.frost {
            let radius = frost(self.entities.mob_mut(slot), before);
            self.frost_walk(before, radius);
        }
        self.mob_boots(slot, before);
        if result.landing.is_none() {
            self.tick_mob_contact(slot, before);
        }
        // Wet damage and biome heat share the same cooldown. Straddling
        // the clock update makes a submerged snow golem lose health a tick early.
        self.tick_water_sensitivity(slot);
        if let Some(moved) = hooks.after_move {
            moved(self, slot);
        }
        if lifeless {
            self.entities.mob_mut(slot).settle(&self.world, started);
        }
        self.push_mob_entities(slot);
        if result.rise_in_lava {
            self.entities.mob_mut(slot).rise_in_lava();
        }
        self.bubble_particles(result.bubble_surfaces);
        if result.growth_particle {
            self.send_growth_particle(slot);
        }
        if result.lock_particle {
            let particle = if self.entities.mob(slot).flags.age_locked() {
                "minecraft:pause_mob_growth"
            } else {
                "minecraft:reset_mob_growth"
            };
            self.growth_particle(slot, particle);
        }
        if let Some(drop) = result.drop {
            let mob = self.entities.mob(slot);
            let allowed = !drop.ruled || {
                let rules = self.world.game_rules();
                rules.get_bool("minecraft:mob_drops", true)
            };
            if mob.health > 0.0 && allowed {
                let (pos, silent) = (mob.pos, mob.flags.silent());
                let stage = Stage::mob(&self.players, &self.entities, slot);
                for stack in loot::entity_roll(&mut self.world, drop.table, mob, stage) {
                    self.mob_drop(pos, stack);
                }
                if let Some(sound) = drop.sound.filter(|_| !silent) {
                    let pitch = 1.0 + (self.rng.next_f32() - self.rng.next_f32()) * 0.2;
                    self.entity_sound(sound, pos, 1.0, pitch);
                }
            }
        }
        if result.ambient && !hooks.cry.is_some_and(|cry| cry(self, slot)) {
            self.mob_sound(slot, MobSound::Ambient, 1.0);
        }
    }

    fn reachable_mob(&self, player_index: usize, id: i32) -> Option<Slot> {
        let player = &self.players[player_index];
        if player.vitals.is_dead()
            || player.game_mode == GameMode::Spectator
            || !player.tracking.contains(&id)
        {
            return None;
        }
        let slot = self.entities.by_id(id)?;
        if !Entities::is_mob(slot) {
            return None;
        }
        let mob = self.entities.mob(slot);
        (mob.health > 0.0 && player.reaches(mob.bbox())).then_some(slot)
    }

    pub(super) fn damage_mob(
        &mut self,
        slot: Slot,
        amount: f32,
        source: &'static str,
        attacker: Option<(i32, [f64; 3])>,
        looting: u8,
        bypass: bool,
    ) -> bool {
        self.damage_mob_from(
            slot,
            amount,
            source,
            HitSource::melee(attacker),
            looting,
            bypass,
        )
    }

    pub(super) fn damage_mob_from(
        &mut self,
        slot: Slot,
        amount: f32,
        source: &'static str,
        attack: HitSource,
        looting: u8,
        bypass: bool,
    ) -> bool {
        let mob = self.entities.mob(slot);
        if mob.fall_damage_immune() && enchanting::damage_tag(source, tags::damage_type::IS_FALL) {
            return false;
        }
        if let Some(suffer) = mob.ty.hooks.suffer {
            return suffer(self, slot, amount, source, attack, looting, bypass);
        }
        if self.world.raids.list.is_empty() || self.entities.mob(slot).health <= 0. {
            return self.hurt_mob_from(slot, amount, source, attack, looting, bypass);
        }
        self.raider_hit(slot);
        let hurt = self.hurt_mob_from(slot, amount, source, attack, looting, bypass);
        if self.entities.mob(slot).health <= 0. {
            self.raider_killed(slot, attack.cause.map(|(id, _)| id));
        }
        hurt
    }

    pub(super) fn mob_kill_hook(&mut self, killer: Option<Slot>, pos: [f64; 3]) {
        if let Some(on_kill) = killer.and_then(|s| self.entities.mob(s).ty.hooks.on_kill) {
            on_kill(self, pos);
        }
    }

    pub(super) fn hurt_mob_from(
        &mut self,
        slot: Slot,
        amount: f32,
        source: &'static str,
        attack: HitSource,
        looting: u8,
        bypass: bool,
    ) -> bool {
        // At the edge of a splash, damage can round to zero and still credit the thrower.
        if amount == 0.0
            && !matches!(source, "minecraft:thrown" | "minecraft:indirect_magic")
            && !attack.ordered
        {
            return false;
        }
        self.apply_mob_hit(slot, amount, source, attack, looting, bypass)
    }

    /// A registered hit, including one that deals no damage.
    pub(super) fn apply_mob_hit(
        &mut self,
        slot: Slot,
        amount: f32,
        source: &'static str,
        attack: HitSource,
        looting: u8,
        bypass: bool,
    ) -> bool {
        let kind = DamageKind::named(source).expect("registered damage type");
        let blow = Blow {
            source: attack,
            damage: amount,
            extra: 0.,
        };
        if let Some(kindled) = self.entities.mob(slot).ty.hooks.kindled
            && self.entities.mob(slot).health > 0.
            && kindled(self, slot, kind)
        {
            return false;
        }
        let mob = self.entities.mob(slot);
        if let Some(shrugs_off) = mob.ty.hooks.shrugs_off
            && mob.health > 0.
            && !mob.flags.invulnerable()
            && shrugs_off(mob, kind)
        {
            if !kind.has(tags::damage_type::NO_KNOCKBACK) && !self.launch_mob(slot, &blow) {
                self.knock_mob(slot, &attack);
            }
            return attack.cause.is_some();
        }
        let amount = (mob.ty.hooks.braced).map_or(amount, |braced| braced(mob, amount));
        let armed = attack.melee_weapon.is_some();
        let arrow = !armed && matches!(source, "minecraft:arrow" | "minecraft:trident");
        let melee = enchanting::damage_tag(source, tags::damage_type::IS_PLAYER_ATTACK);
        let thrown = !armed
            && matches!(
                source,
                "minecraft:thrown" | "minecraft:wind_charge" | "minecraft:fireworks"
            );
        let attacker = attack.player(self);
        let attacker_id = attacker.map(|p| p.uuid.as_u128());
        let shot = attack
            .direct
            .and_then(|id| self.entities.by_id(id))
            .is_some_and(|slot| slot.pool() == crate::entity::ARROWS);
        let mob = self.entities.mob(slot);
        let creative = attacker.is_some_and(|player| player.game_mode == GameMode::Creative);
        let bypass = bypass || creative && mob.flags.invulnerable();
        let victim = mob.type_id.name();
        if let Some(immune) = mob.ty.hooks.immune
            && !kind.has(tags::damage_type::BYPASSES_INVULNERABILITY)
            && immune(mob, kind, shot)
        {
            return false;
        }
        if mob.ty.hooks.spares_own_type
            && let Some((id, _)) = attack.cause
            && let Some(cause) = self.entities.by_id(id).filter(|slot| slot.is_mob())
            && self.entities.mob(cause).type_id == mob.type_id
        {
            return false;
        }
        if let Some(trusts) = self.entities.mob(slot).ty.hooks.trusts
            && attacker.is_some_and(|p| trusts(self.entities.mob(slot), p.uuid.as_u128()))
        {
            return false;
        }
        if victim == vanilla::creaking::NAME
            && !kind.has(tags::damage_type::BYPASSES_INVULNERABILITY)
            && let Some(pos) = vanilla::creaking::home(self.entities.mob(slot))
        {
            return self.hurt_creaking(slot, pos, attack.cause.is_some());
        }
        let amount = if victim == storm::WITCH {
            if attack
                .cause
                .is_some_and(|(id, _)| id == self.entities.mob(slot).id)
            {
                return false;
            }
            if enchanting::damage_tag(source, tags::damage_type::WITCH_RESISTANT_TO) {
                amount * 0.15
            } else {
                amount
            }
        } else {
            amount
        };
        let amount = if glowberry_data::tags::entity_type::FREEZE_HURTS_EXTRA_TYPES
            .contains(self.entities.mob(slot).type_id.0)
            && crate::enchantments::damage_tag(
                source,
                glowberry_data::tags::damage_type::IS_FREEZING,
            ) {
            amount * 5.0
        } else {
            amount
        };
        let reflected_ghast_shot = victim == crate::entity::mob::vanilla::ghast::NAME
            && source == "minecraft:fireball"
            && attacker.is_some()
            && attack.direct.is_some_and(|id| {
                self.entities
                    .by_id(id)
                    .is_some_and(|slot| slot.pool() == crate::entity::LARGE_FIREBALLS)
            });
        let living = super::effects::Living::Mob(slot).enchantment_context(self);
        let context = if arrow {
            EnchantContext {
                damage: Some(source),
                direct: attack
                    .direct
                    .and_then(|id| self.entities.by_id(id))
                    .map(|slot| self.entities.description(slot).0),
                event: living.event,
                ..EnchantContext::arrow(victim, attacker.map(|_| "minecraft:player"))
            }
        } else if melee || armed && attacker.is_some() {
            EnchantContext {
                damage: Some(source),
                event: living.event,
                ..EnchantContext::melee(victim)
            }
        } else if thrown {
            EnchantContext {
                target: Some(victim),
                attacker: attacker.map(|_| "minecraft:player"),
                direct: attack
                    .direct
                    .and_then(|id| self.entities.by_id(id))
                    .map(|slot| self.entities.description(slot).0),
                damage: Some(source),
                ..living
            }
        } else {
            EnchantContext {
                damage: Some(source),
                ..living
            }
        };
        let weapon = if let Some(held) = attack.melee_weapon.filter(|_| attacker.is_some()) {
            Some(held.clone())
        } else if arrow {
            attack
                .direct
                .and_then(|id| self.entities.by_id(id))
                .filter(|slot| slot.pool() == crate::entity::ARROWS)
                .map(|slot| self.entities.arrow(slot).weapon_stack().clone())
        } else if thrown {
            None
        } else {
            attacker.map(|attacker| attacker.inventory.main_hand().clone())
        };
        let player_credit = if attacker.is_some() {
            Some(100)
        } else {
            attack
                .cause
                .and_then(|(id, _)| self.entities.by_id(id))
                .filter(|slot| slot.is_mob())
                .and_then(|slot| {
                    let source = self.entities.mob(slot);
                    source.ty.hooks.credit_owner?(source)
                })
                .map(|owner| {
                    if self.all_players().any(|p| p.uuid == owner) {
                        100
                    } else {
                        -100
                    }
                })
        };
        let drop_bonus = weapon.as_ref().map_or(0.0, |weapon| {
            enchanting::modify(
                weapon,
                enchanting::MAIN,
                ValueKind::EquipmentDrops,
                0.0,
                context,
                None,
            )
        });
        let mob = self.entities.mob_mut(slot);
        if (mob.ty.hooks.fire_immune
            && !reflected_ghast_shot
            && enchanting::damage_tag(source, tags::damage_type::IS_FIRE))
            || (kind.has(tags::damage_type::IS_FIRE)
                && mob.effects.level("minecraft:fire_resistance") > 0)
        {
            return false;
        }
        let resistance = mob.effects.resistance(source);
        let falling = kind.has(tags::damage_type::DAMAGES_HELMET);
        let mut defence = [0.0; 2];
        let mut protection = 0.0;
        let uses_armour = !enchanting::damage_tag(source, tags::damage_type::BYPASSES_ARMOR);
        let uses_effects = !kind.has(tags::damage_type::BYPASSES_EFFECTS)
            && !kind.has(tags::damage_type::BYPASSES_ENCHANTMENTS);
        if uses_armour {
            defence[0] = mob
                .registered_attribute("minecraft:armor")
                .unwrap_or_default() as f32;
            defence[1] = mob
                .registered_attribute("minecraft:armor_toughness")
                .unwrap_or_default() as f32;
        }
        for (slot, _, equipment) in mob.equipped() {
            let mask = 1 << slot;
            if enchanting::immune(&equipment, mask, context) {
                return false;
            }
            let barding = mob.ty.hooks.mount.is_some() || mob.ty.riding.swims();
            if uses_armour && mob.ticks != 0 && ((2..=5).contains(&slot) || slot == 6 && barding) {
                let group = if slot == 6 { 9 } else { i32::from(slot) + 2 };
                let [points, toughness] = armour(&equipment, group);
                defence[0] += points;
                defence[1] += toughness;
            }
            if uses_effects {
                protection = enchanting::modify(
                    &equipment,
                    mask,
                    ValueKind::Protection,
                    protection,
                    context,
                    None,
                );
            }
        }
        if uses_armour {
            defence[0] = mob.defence("minecraft:armor", defence[0]);
            defence[1] = mob.defence("minecraft:armor_toughness", defence[1]);
        }
        let previous_absorption = mob.effects.absorption();
        let protected = mob.ty.hooks.companion() == Some(vanilla::companions::Companion::Wolf)
            && !kind.has(tags::damage_type::BYPASSES_WOLF_ARMOR)
            && mob.equipment("body").item().name() == "minecraft:wolf_armor";
        let mut absorbed = 0_f32;
        let mut resisted = 0.;
        let mitigate = |damage| {
            if protected {
                absorbed = damage;
                return 0.;
            }
            let armour = crate::vitals::armour_fraction(damage, defence[0], defence[1]);
            let armour = weapon
                .as_ref()
                .or(attack.melee_weapon)
                .filter(|_| uses_armour)
                .map_or(armour, |weapon| {
                    enchanting::modify(
                        weapon,
                        enchanting::MAIN,
                        ValueKind::ArmourEffectiveness,
                        armour,
                        context,
                        None,
                    )
                });
            resisted = damage * (1.0 - armour.clamp(0.0, 1.0)) * (1.0 - resistance);
            damage
                * (1.0 - armour.clamp(0.0, 1.0))
                * (1.0 - protection.clamp(0.0, 20.0) / 25.0)
                * resistance
        };
        let amount = if reflected_ghast_shot {
            1000.0
        } else if falling && !mob.equipment("head").is_empty() {
            amount * 0.75
        } else {
            amount
        };
        let previous_health = mob.health;
        if kind.has(tags::damage_type::BYPASSES_COOLDOWN) {
            mob.flags.clear_damage_cooldown();
        }
        let Some(mut hurt) = mob.hurt_mitigated(
            amount,
            bypass
                || kind.has(tags::damage_type::BYPASSES_INVULNERABILITY)
                || attack.ordered && creative,
            mitigate,
        ) else {
            return false;
        };
        if let Some(attacker) = attacker_id
            && let Some(v) = mob.villager_mut()
        {
            v.add_gossip(
                attacker,
                crate::entity::mob::villager::GossipKind::MinorNegative,
                25,
            );
        }
        if victim == "minecraft:silverfish"
            && mob.state[0] == 0
            && (attack.cause.is_some() || kind.has(tags::damage_type::ALWAYS_TRIGGERS_SILVERFISH))
        {
            mob.state[0] = 10;
        }
        let spikes = mob
            .ty
            .hooks
            .retaliation
            .map_or(0., |retaliate| retaliate(mob, source, melee));
        let (id, pos) = (mob.id, mob.pos);
        let lost_health = mob.health < previous_health;
        if let Some(ticks) = player_credit {
            mob.player_damage_ticks = ticks;
        }
        if kind != DamageKind::Spit
            && !mob.ty.hooks.mount.is_some_and(vanilla::mounts::Kind::llama)
            && mob.ty.hostile.is_none()
            && match mob.ty.hooks.flees_from {
                Some(causes) => kind.has(causes),
                None => mob.ty.hooks.flight.is_none(),
            }
        {
            mob.flee();
        }
        if let Some(stung) = mob.ty.hooks.stung.filter(|_| !hurt.killed) {
            stung(self, slot, kind);
        }
        if lost_health {
            self.mob_event(slot, glowberry_data::game_event::ENTITY_DAMAGE, pos);
        }
        let resented = !kind.has(tags::damage_type::NO_ANGER);
        if let Some((attacker, _)) = attack.cause {
            if resented {
                let tick = self.entities.mob(slot).ticks;
                self.entities.attackers.insert(id, (attacker, tick));
            }
            if let Some(struck) = self.entities.mob(slot).ty.hooks.struck {
                struck(self, slot, attacker, attack.direct == Some(attacker));
            }
        }
        // A blast pushes with its own impulse, so only direct hits knock back here.
        if hurt.animate
            && !kind.has(tags::damage_type::NO_KNOCKBACK)
            && !self.launch_mob(slot, &blow)
        {
            self.knock_mob(slot, &attack);
        }
        let armoured = absorbed > 0. && self.wear_wolf_armour(slot, absorbed.ceil() as u16);
        if hurt.animate {
            let damage_type = kind.id();
            self.broadcast_entity(
                id,
                encode(&play::DamageEvent {
                    entity_id: id,
                    source_type: damage_type,
                    source_cause_id: attack.cause.map(|(id, _)| id),
                    source_direct_id: attack.direct,
                    source_position: attack.position,
                }),
            );
        }
        if victim == "minecraft:iron_golem" {
            let health = self.entities.mob(slot).health;
            if [25., 50., 75.]
                .iter()
                .any(|&threshold| previous_health >= threshold && health < threshold)
            {
                self.entity_sound("minecraft:entity.iron_golem.damage", pos, 1., 1.);
            }
        }
        self.infested_hit(super::effects::Living::Mob(slot));
        if !hurt.killed
            && let Some((source_id, _)) = attack.cause
        {
            self.defend_caravan(slot, source_id);
        }
        let protected = hurt.killed && self.protect_death(super::effects::Living::Mob(slot), kind);
        hurt.killed &= !protected;
        if hurt.killed {
            let hostile = self.entities.mob(slot).ty.hostile.as_ref();
            if hostile.is_some_and(|hostile| hostile.ranged.is_some()) {
                self.lower_weapon(slot);
                self.entities.mob_mut(slot).set_aggressive(false);
            }
            self.mob_event(slot, glowberry_data::game_event::ENTITY_DIE, pos);
        }
        let fed = hurt.killed && self.feed_with_mob(slot, pos);
        if hurt.killed
            && victim == "minecraft:villager"
            && let Some((id, _)) = attack.cause
            && self.infect_villager(slot, id)
        {
            return true;
        }
        if hurt.animate && !protected {
            if kind == DamageKind::Thorns {
                self.entity_sound_from("minecraft:enchant.thorns.hit", pos, 1., 1., 5);
            }
            if armoured {
                if let Some((_, volume, pitch, source)) = self.mob_voice(slot, MobSound::Hurt, 1.0)
                {
                    let sound = "minecraft:item.wolf_armor.damage";
                    self.entity_sound_from(sound, pos, volume, pitch, source);
                }
            } else {
                self.mob_sound(
                    slot,
                    if hurt.killed {
                        MobSound::Death
                    } else {
                        MobSound::Hurt
                    },
                    1.0,
                );
            }
        }
        if self.entities.mob(slot).ty.hooks.swimmer.is_some() {
            self.hurt_swimmer(slot, amount, attack.cause);
        }
        if !hurt.killed
            && let Some(on_hurt) = self.entities.mob(slot).ty.hooks.on_hurt
        {
            on_hurt(self.entities.mob_mut(slot), &mut self.rng);
        }
        let mut shed = SmallVec::<[u8; 8]>::new();
        if hurt.killed {
            let mob = self.entities.mob_mut(slot);
            if let Some(died) = mob.ty.hooks.died {
                died(mob);
            }
            // During the death animation a hunter can still identify the helper.
            if tags::entity_type::AXOLOTL_HUNT_TARGETS.contains(mob.type_id.0)
                || tags::entity_type::AXOLOTL_ALWAYS_HOSTILES.contains(mob.type_id.0)
            {
                mob.goal_target = attack.cause.map_or(0, |(id, _)| id);
            }
            self.broadcast_entity(
                id,
                encode(&play::EntityEvent {
                    entity_id: id,
                    event: 3,
                }),
            );
            if let Some(belongings) = self.entities.mob(slot).ty.hooks.belongings {
                let mob = self.entities.mob_mut(slot);
                shed.extend(mob.equipped().map(|(wire, ..)| wire));
                let stacks = belongings(mob);
                shed.retain(|&mut wire| !mob.equipped().any(|(kept, ..)| kept == wire));
                for stack in stacks {
                    self.mob_drop(pos, stack);
                }
            }
            if self
                .world
                .game_rules()
                .get_bool("minecraft:mob_drops", true)
            {
                let mob = self.entities.mob(slot);
                let vehicle = self
                    .entities
                    .by_id(mob.vehicle)
                    .filter(|&slot| Entities::is_mob(slot))
                    .map(|slot| self.entities.mob(slot).type_id.name());
                let attacker = attack
                    .cause
                    .and_then(|(id, _)| self.entities.by_id(id))
                    .filter(|s| s.is_mob())
                    .map(|s| self.entities.mob(s));
                let killer = loot::Killer {
                    looting,
                    skeleton: attacker
                        .is_some_and(|mob| tags::entity_type::SKELETONS.contains(mob.type_id.0)),
                    frog: attacker
                        .filter(|mob| mob.type_id.name() == "minecraft:frog")
                        .and_then(|mob| mob.ty.variant_name(mob.variant, false)),
                    lightning: kind.has(tags::damage_type::IS_LIGHTNING),
                    fireball: reflected_ghast_shot,
                    player: reflected_ghast_shot,
                    luck: attack.player(self).map_or(0., |p| p.luck()),
                };
                // A bite or a blow cooks the meat as a player's would.
                let own = attacker.filter(|_| attack.direct == attack.cause.map(|(id, _)| id));
                let tool = weapon.or_else(|| own.map(|mob| mob.equipment("mainhand")));
                let drops = if mob.leaves_nothing() {
                    Vec::new()
                } else {
                    loot::kill(
                        &mut self.world,
                        mob,
                        vehicle,
                        killer,
                        tool.as_ref().unwrap_or(&ItemStack::EMPTY),
                        Stage::when(|| {
                            let cast = Cast::around(&self.players, &self.entities);
                            let find = |id| {
                                cast.find(id).or_else(|| {
                                    if !attack.ordered {
                                        return None;
                                    }
                                    self.parked
                                        .iter()
                                        .flat_map(|level| &level.players)
                                        .find(|p| p.entity_id == id)
                                        .map(Who::Player)
                                })
                            };
                            let cause = attack.cause.and_then(|(id, _)| find(id));
                            let direct = attack.direct.and_then(find).or(cause);
                            Stage::new(Cast {
                                attacker: cause.or(direct),
                                direct,
                                hunter: cause.filter(|who| matches!(who, Who::Player(_))),
                                damage: Some(kind),
                                ..cast.by(Who::Slot(&self.entities, slot))
                            })
                        }),
                        mob.extra
                            .as_deref()
                            .and_then(|saved| saved.long("DeathLootTableSeed"))
                            .unwrap_or(0),
                    )
                    .unwrap_or_else(loot::Stock::take)
                };
                let carried = if victim == vanilla::enderman::NAME
                    && let Some(state) = vanilla::enderman::carried(mob)
                {
                    let carrier = Stage::mob(&self.players, &self.entities, slot);
                    loot::carried_block_drops(
                        state,
                        crate::entity::mob::block_at(pos),
                        carrier.map(|stage| (&self.world, stage)),
                        &mut self.rng,
                    )
                } else {
                    Vec::new()
                };
                let pack =
                    (vanilla::mounts::columns(mob) > 0).then(|| vanilla::mounts::Menu::read(mob));
                let equipped = loot::mob_equipment_drops(mob, drop_bonus, &mut self.rng);
                if let Some(drop) = mob.ty.hooks.death_drop {
                    let (stack, age) = drop(mob);
                    self.mob_drop_aged(pos, stack, age);
                }
                shed.extend(equipped.iter().map(|&(slot, _)| slot));
                let equipped = equipped.into_iter().map(|(_, stack)| stack);
                for stack in drops.into_iter().chain(carried).chain(equipped) {
                    self.mob_drop(pos, stack);
                }
                if let Some(menu) = pack {
                    self.mob_drop(pos, loot::farm_stack("chest", 1));
                    for stack in menu.cargo() {
                        self.mob_drop(pos, stack);
                    }
                }
                self.drop_piglin_inventory(slot, false);
                let mob = self.entities.mob(slot);
                if !fed && mob.player_damage_ticks != 0 {
                    let points = loot::mob_experience(mob, &mut self.rng);
                    self.spawn_experience(pos, points);
                }
                if let Some((id, _)) = attack.cause
                    && let Some(killer) = self.entities.by_id(id).filter(|s| s.is_mob())
                    && let Some(drop) = self.entities.mob(killer).ty.hooks.kill_drop
                {
                    drop(self, killer, slot, kind);
                }
            }
            let killer = attack.cause.map(|(id, _)| id).or_else(|| {
                // Effects run before the victim's clock advances. A difference
                // of 100 already puts this hit on the 101st tick.
                let &(attacker, tick) = self.entities.attackers.get(&id)?;
                (kind != DamageKind::GenericKill
                    && self.entities.mob(slot).ticks.wrapping_sub(tick) < 100)
                    .then_some(attacker)
            });
            self.mob_kill_hook(
                killer
                    .and_then(|id| self.entities.by_id(id))
                    .filter(|s| s.is_mob()),
                pos,
            );
        }
        if let Some(index) = attack.cause.and_then(|(attacker, _)| {
            self.players
                .iter()
                .position(|player| player.entity_id == attacker)
        }) {
            self.players[index].statistics.mitigated(
                previous_absorption - self.entities.mob(slot).effects.absorption(),
                resisted,
            );
            if hurt.killed && !self.world.board().teams.is_empty() {
                self.team_kill(
                    index,
                    &uuid::Uuid::from_u128(self.entities.identity(slot).1).to_string(),
                );
            }
            self.attack_criteria(
                index,
                super::advancements::Victim::Entity(slot),
                source,
                attack.direct,
                amount,
                hurt.killed,
            );
            if !hurt.killed {
                self.anger_from_hit(slot, index);
                self.alert_wolves(slot, index);
            }
            if spikes > 0. {
                self.hurt_from(index, DamageKind::Thorns, spikes, Some((id, pos)));
            }
            // Melee resolves Thorns after the swing.
            if !armed && (melee || arrow || thrown) {
                self.mob_thorns(slot, index, context);
            }
        } else {
            if !hurt.killed
                && resented
                && company::is_social(self.entities.mob(slot))
                && let Some(foe) = attack
                    .cause
                    .and_then(|(id, _)| self.entities.by_id(id))
                    .filter(|s| s.is_mob() && *s != slot)
            {
                self.company_struck(slot, super::effects::Living::Mob(foe));
            }
            if spikes > 0.
                && let Some(other) = attack
                    .direct
                    .and_then(|id| self.entities.by_id(id))
                    .filter(|s| s.is_mob() && *s != slot)
            {
                self.damage_mob(other, spikes, "minecraft:thorns", Some((id, pos)), 0, false);
            }
        }
        if hurt.killed {
            self.company_fell(slot, attack.cause.map(|(id, _)| id));
        }
        // The experience and the killer's advancements count what it wore.
        if !shed.is_empty() {
            let bare = shed.iter().map(|&slot| (slot, ItemStack::EMPTY));
            let body = encode(&play::SetEquipment {
                entity_id: id,
                slots: &bare.collect::<SmallVec<[_; 8]>>(),
            });
            self.broadcast_entity(id, body);
            self.entities.mob_mut(slot).strip(shed);
        }
        true
    }

    pub(super) fn mob_thorns(&mut self, slot: Slot, index: usize, context: EnchantContext) {
        let mob = self.entities.mob(slot);
        let (id, pos) = (mob.id, mob.pos);
        let mut thorns = SmallVec::<[_; 4]>::new();
        for (index, name, stack) in mob.equipped() {
            thorns.extend(
                enchanting::retaliation(&stack, 1 << index, context, &mut self.rng)
                    .into_iter()
                    .map(|(damage, wear)| (index, name, damage, wear)),
            );
        }
        for (piece, name, damage, wear) in thorns {
            self.reflect_thorns(index, damage, (id, pos));
            self.wear_mob_armour(slot, piece, name, wear);
        }
    }

    /// Lets the mob's type answer a blow with its own push.
    pub(super) fn launch_mob(&mut self, slot: Slot, blow: &Blow) -> bool {
        let launch = self.entities.mob(slot).ty.hooks.launch;
        launch.is_some_and(|launch| launch(self, slot, blow))
    }

    /// The usual push away from whoever answers for a blow.
    fn knock_mob(&mut self, slot: Slot, attack: &HitSource) {
        let mob = self.entities.mob_mut(slot);
        let mut away = match (attack.direction, attack.origin()) {
            (Some(direction), _) => direction,
            (None, Some(at)) => [mob.pos[0] - at[0], mob.pos[2] - at[2]],
            (None, None) => return,
        };
        if away[0].hypot(away[1]) < 0.001 {
            away = std::array::from_fn(|_| self.rng.between_f64(-1.0, 1.0));
        }
        let scale = mob.knockback_scale();
        if scale > 0.0 {
            mob.knockback(away, f64::from(0.4_f32) * scale, &mut self.rng);
        }
    }

    fn use_mob_item(&mut self, index: usize, slot: Slot, hand: Hand) -> bool {
        let mob = self.entities.mob_mut(slot);
        match mob.ty.hooks.item_use {
            Some(ItemUse::Companion(kind)) => self.use_companion(index, slot, hand, kind),
            Some(ItemUse::Game(apply)) => apply(self, index, slot, hand),
            Some(ItemUse::Farm(apply)) => {
                let player = &self.players[index];
                let held = player.inventory.slot(super::bows::hand_slot(player, hand));
                let Some(action) = apply(mob, held) else {
                    return false;
                };
                self.farm_action(index, slot, hand, action);
                true
            }
            None => false,
        }
    }

    pub(super) fn interact_mob(&mut self, index: usize, id: i32, hand: Hand) {
        if let Some(slot) = self.reachable_vehicle(index, id, false) {
            if self.players[index].game_mode == GameMode::Spectator {
                if self.entities.cargo(slot).kind.is_some() {
                    self.open_vehicle(index, slot);
                }
            } else if slot.pool() == crate::entity::BOATS {
                self.interact_boat(index, slot, hand);
            } else {
                self.interact_cart(index, slot, hand);
            }
            return;
        }
        if self.use_frame(index, id, hand) || self.use_cushion(index, id, hand) {
            return;
        }
        let Some(slot) = self.reachable_mob(index, id) else {
            return;
        };
        let held = self.players[index]
            .inventory
            .slot(super::bows::hand_slot(&self.players[index], hand))
            .clone();
        let interacted = |game: &mut Self| {
            game.trigger(
                index,
                "minecraft:player_interacted_with_entity",
                super::advancements::Event {
                    item: Some(&held),
                    mob: Some(slot),
                    ..Default::default()
                },
            );
        };
        let pos = self.entities.mob(slot).pos;
        // Whatever the mob did about it has been heard by now.
        let accepted = |game: &mut Self| {
            let event = glowberry_data::game_event::ENTITY_INTERACT;
            game.world.game_event(&game.rules, event, pos, false, None);
        };
        // A name tag or an egg leaves the lead on.
        if self.use_utility_on_mob(index, slot, hand, &held) {
            accepted(self);
            interacted(self);
            return;
        }
        // Taking something off a mob sends events of its own.
        if self.lead_interaction(index, slot, hand) || self.shear_gear(index, slot, hand) {
            interacted(self);
            return;
        }
        let mount = self.use_mount(index, slot, hand, &held);
        if mount == Some(false) {
            interacted(self);
            return;
        }
        if mount.is_some()
            || self.riding_interaction(index, slot, hand)
            || self.use_mob_item(index, slot, hand)
            || self.take_from_golem(index, slot, hand)
            || self.offer_piglin_ingot(slot, index, hand)
            || self.village_interaction(index, slot, hand, &held)
            || self.use_villager(index, slot, hand == Hand::Main)
        {
            accepted(self);
            interacted(self);
            return;
        }
        let player = &self.players[index];
        let tool = match hand {
            Hand::Main => player.inventory.main_hand(),
            Hand::Off => player.inventory.off_hand(),
        };
        if let Some(bucket) = self.entities.mob(slot).ty.hooks.bucket()
            && tool.item().name() == bucket.empty_item()
            && let Some(stack) = vanilla::aquatic::catch(self.entities.mob(slot))
        {
            let mob = self.entities.mob(slot);
            let (id, pos, leashed) = (mob.id, mob.pos, mob.flags.leashed());
            if !mob.flags.silent() {
                self.entity_sound(bucket.fill, pos, 1.0, 1.0);
            }
            accepted(self);
            if leashed {
                self.release_leads(id);
            }
            interacted(self);
            let gone = self.entities.remove_where(|_, other| other == slot);
            self.untrack_entities(&gone);
            self.exchange_bucket(index, hand, stack);
            return;
        }
        // The mob is having its turn, so nobody else in the pool can be asked about.
        let stage = Stage::when(|| {
            Stage::new(Cast {
                user: Some(Who::Player(&self.players[index])),
                players: &self.players,
                ..Cast::default()
            })
            .with(tool)
        });
        let mob = self.entities.mob_mut(slot);
        let Some(interaction) =
            crate::loot::interact(&mut self.world, mob, tool.item(), &mut self.rng, stage)
        else {
            if !tool.is_empty() && self.feed_mob(index, slot, hand == Hand::Off, tool.item()) {
                accepted(self);
            }
            return;
        };
        if mob.data::<Golem>().is_some() {
            let event = match interaction.sound {
                "minecraft:item.honeycomb.wax_on" => 3003,
                "minecraft:item.axe.wax_off" => 3004,
                _ => 3005,
            };
            let mut level = blocks!(self);
            level.level_event(None, event, crate::entity::mob::block_at(pos), 0);
            let effects = level.effects;
            self.apply_effects(effects);
        }
        let (consume, tool_damage) = (interaction.consume, interaction.tool_damage);
        self.finish_mob_interaction(slot, interaction, 7);
        accepted(self);
        let off_hand = hand == Hand::Off;
        if consume || tool_damage > 0 {
            self.players[index].statistics.used(held.item());
        }
        if consume && self.players[index].game_mode != GameMode::Creative {
            self.players[index].inventory.consume(off_hand, 1);
        }
        interacted(self);
        self.damage_held_item(index, off_hand, tool_damage);
    }

    pub(super) fn finish_mob_interaction(
        &mut self,
        slot: Slot,
        result: crate::entity::mob::MobInteraction,
        source: i32,
    ) {
        let mob = self.entities.mob(slot);
        let mut pos = mob.pos;
        if let Some(shear) = result.shearing {
            self.world.game_event(
                &self.rules,
                glowberry_data::game_event::SHEAR,
                pos,
                false,
                None,
            );
            pos[1] += shear.drop_height;
            if !mob.flags.silent() {
                self.attached_sound(slot, result.sound, source, result.pitch, None);
            }
            if let Some(kind) = shear.convert_to {
                self.farm_particles(slot, "minecraft:explosion", 1);
                self.convert_mob(slot, kind, false);
            }
        } else if !mob.flags.silent() {
            let category = mob.sound_source();
            self.entity_sound_from(result.sound, pos, 1.0, result.pitch, category);
        }
        for stack in result.drops {
            self.mob_drop(pos, stack);
        }
    }

    pub(super) fn mob_drop(&mut self, pos: [f64; 3], stack: ItemStack) {
        self.mob_drop_aged(pos, stack, 0);
    }

    fn mob_drop_aged(&mut self, pos: [f64; 3], stack: ItemStack, age: i16) {
        let vel = [
            self.rng.between_f64(-0.1, 0.1),
            0.2,
            self.rng.between_f64(-0.1, 0.1),
        ];
        self.spawn_aged_item(pos, vel, stack, BLOCK_DROP_DELAY, None, age);
    }

    pub(super) fn mob_sound(&mut self, slot: Slot, action: MobSound, volume: f32) {
        let mob = self.entities.mob(slot);
        let range = mob
            .pack_voice(action.key())
            .and_then(|sound| sound.range)
            .map_or_else(|| earshot(voice(mob, action, volume).0), f64::from);
        let heard = self
            .players
            .iter()
            .any(|p| distance_squared(mob.pos, p.position) < range * range);
        // A redstone recording hears sounds even in an empty world.
        #[cfg(test)]
        let heard = heard || self.world.trace.is_some();
        if mob.flags.silent() || !heard {
            return;
        }
        let pos = mob.pos;
        if let Some((sound, volume, pitch, source)) = self.mob_voice(slot, action, volume) {
            self.entity_sound_from(sound, pos, volume, pitch, source);
        }
    }

    pub(super) fn mob_voice(
        &mut self,
        slot: Slot,
        action: MobSound,
        volume: f32,
    ) -> Option<(Noise<'static>, f32, f32, i32)> {
        let mob = self.entities.mob(slot);
        let sound = mob.pack_voice(action.key()).unwrap_or_else(|| {
            let select = mob.ty.hooks.sound;
            Noise::from(select.map_or_else(|| mob.ty.sounds.get(action), |by| by(mob, action)))
        });
        if sound.name.is_empty() || mob.flags.silent() {
            return None;
        }
        let source = mob.sound_source();
        if matches!(action, MobSound::Step) {
            return Some((sound, volume, 1., source));
        }
        let (volume, base) = voice(mob, action, volume);
        let pitch = (self.rng.next_f32() - self.rng.next_f32()) * 0.2 + base;
        Some((sound, volume, pitch, source))
    }

    pub(super) fn entity_sound<'a>(
        &mut self,
        noise: impl Into<Noise<'a>>,
        pos: [f64; 3],
        volume: f32,
        pitch: f32,
    ) {
        self.entity_sound_from(noise, pos, volume, pitch, 6); // Neutral creatures.
    }

    pub(super) fn entity_sound_from<'a>(
        &mut self,
        noise: impl Into<Noise<'a>>,
        pos: [f64; 3],
        volume: f32,
        pitch: f32,
        source: i32,
    ) {
        self.body_sound(noise, pos, volume, pitch, source, None);
    }

    pub(super) fn broadcast_entity_sound(
        &mut self,
        pos: [f64; 3],
        range: f64,
        except: Option<usize>,
        encode_sound: impl Fn(i64) -> Bytes,
    ) {
        let mut packet = None;
        for (index, player) in self.players.iter().enumerate() {
            if except == Some(index) || distance_squared(pos, player.position) >= range * range {
                continue;
            }
            let body = packet.get_or_insert_with(|| encode_sound(self.rng.next_u64() as i64));
            player.send_bytes(body.clone());
        }
    }

    pub(super) fn sync_mob(&mut self, slot: Slot, has_viewers: bool) {
        let mob = self.entities.mob_mut(slot);
        let (id, pos, velocity, yaw, pitch, head_yaw, ground) = (
            mob.id,
            mob.pos,
            mob.vel,
            mob.yaw,
            mob.pitch,
            mob.head_yaw,
            mob.on_ground,
        );
        let seated = mob.vehicle != 0;
        let angles = [yaw, pitch, head_yaw].map(pack_angle);
        let mut updates = SmallVec::<[Bytes; 4]>::new();
        // Hearts spawn after entity sync. The first pairing must precede the event.
        if mob.type_id.name() == vanilla::creaking::NAME && mob.state[4] != 0 {
            mob.state[4] = 0;
            updates.push(encode(&play::EntityEvent {
                entity_id: id,
                event: 60,
            }));
        }
        let dirty = mob.sync.dirty;
        if dirty && has_viewers {
            updates.push(metadata(mob, false));
        }
        if let Some(bar) = mob.ty.hooks.boss_bar {
            let progress = (bar.progress)(mob);
            let previous = (bar.last_progress)(mob).replace(progress);
            if has_viewers && previous.is_some_and(|old| old != progress) {
                updates.push(encode(&BossEvent(mob.uuid, BossChange::Progress(progress))));
            }
        }
        let synchronise = mob.movement_due() || !has_viewers;
        let speed_changed = mob
            .pending_speed_change()
            .filter(|_| has_viewers && synchronise);
        mob.sync.dirty = false;
        mob.sync.clear_arrows_changed();
        mob.sync.clear_effects_changed();
        mob.sync.clear_boost_changed();
        let stepped = mob
            .ty
            .hooks
            .take_position_sync
            .is_some_and(|take| take(mob));
        let sync = &mut mob.sync;
        if synchronise {
            let moving = distance_squared(sync.base, pos) >= 7.629_394_5e-6;
            let turning = angles[..2] != sync.angles[..2];
            if has_viewers {
                let delta = std::array::from_fn(|i| {
                    i16::try_from(
                        (pos[i] * 4096.0).round() as i64 - (sync.base[i] * 4096.0).round() as i64,
                    )
                });
                let absolute = stepped
                    || ground != sync.on_ground()
                    || moving && delta.iter().any(Result::is_err);
                let movement = if absolute {
                    Some(encode(&play::EntityPositionSync {
                        entity_id: id,
                        path: if stepped {
                            play::PositionPath::Stepped {
                                first: play::PositionStep {
                                    position: pos,
                                    ticks: 3,
                                },
                                rest: &[],
                                start_immediately: false,
                            }
                        } else {
                            play::PositionPath::Linear(pos)
                        },
                        yaw,
                        pitch,
                        head_yaw,
                        on_ground: ground,
                    }))
                } else if moving {
                    match delta {
                        [Ok(dx), Ok(dy), Ok(dz)] if turning => {
                            Some(encode(&play::MoveEntityPosRot {
                                entity_id: id,
                                delta: play::PositionDelta::Linear([dx, dy, dz]),
                                yaw,
                                pitch,
                                on_ground: ground,
                            }))
                        }
                        [Ok(dx), Ok(dy), Ok(dz)] => Some(encode(&play::MoveEntityPos {
                            entity_id: id,
                            delta: play::PositionDelta::Linear([dx, dy, dz]),
                            on_ground: ground,
                        })),
                        _ => unreachable!("relative movement fits the wire"),
                    }
                } else if turning {
                    Some(encode(&play::MoveEntityRot {
                        entity_id: id,
                        yaw,
                        pitch,
                        on_ground: ground,
                    }))
                } else {
                    None
                };
                let drifts = !seated && distance_squared(sync.velocity, velocity) > 1.0e-7;
                if sync.urgent() || drifts {
                    updates.push(encode(&play::SetEntityMotion {
                        entity_id: id,
                        velocity,
                    }));
                    sync.velocity = velocity;
                }
                updates.extend(movement);
                if !absolute && sync.angles[2] != angles[2] {
                    updates.push(encode(&play::RotateHead {
                        entity_id: id,
                        head_yaw,
                    }));
                }
            } else {
                sync.velocity = velocity;
            }
            if stepped || moving || ground != sync.on_ground() || !has_viewers {
                sync.base = pos;
            }
            sync.angles = angles;
            sync.set_on_ground(ground);
            sync.clear_urgent();
        }
        if let Some(flag) = speed_changed {
            mob.state[flag] = 0;
        }
        for body in updates {
            self.broadcast_entity(id, body);
        }
        if speed_changed.is_some() {
            self.send_attribute(
                super::effects::Living::Mob(slot),
                "minecraft:movement_speed",
            );
        }
        self.villager_birth_hearts(slot);
    }
}

impl Player {
    pub(super) fn update_attack_item(&mut self, tick: u64) {
        let item = self.inventory.main_hand().item();
        if item != self.attack_item {
            self.last_attack = Some(tick);
            self.attack_item = item;
        }
    }

    pub(super) fn remove_untracked_bars(&mut self) {
        for index in (0..self.bossbars.len()).rev() {
            if !self.tracking.contains(&self.bossbars[index].0) {
                let (_, uuid) = self.bossbars.swap_remove(index);
                self.send(&BossEvent(uuid, BossChange::Remove));
            }
        }
    }
}

impl Mob {
    // Tracking starts at tick zero, before the first movement tick is counted.
    pub(super) fn movement_due(&self) -> bool {
        self.sync.urgent()
            || self.sync.dirty
            || self
                .ticks
                .saturating_sub(1)
                .is_multiple_of(self.ty.hooks.sync_every)
    }

    pub(super) fn pending_speed_change(&self) -> Option<usize> {
        self.ty
            .hooks
            .speed_change_flag
            .filter(|&flag| self.state[flag] != 0)
    }
}

pub(super) fn pairing(mob: &Mob) -> SmallVec<[Bytes; 3]> {
    let add = encode(&play::AddEntity {
        entity_id: mob.id,
        uuid: mob.uuid,
        kind: i32::from(mob.type_id.0),
        position: mob.sync.base,
        yaw: mob.yaw,
        pitch: mob.pitch,
        head_yaw: mob.head_yaw,
        data: 0,
        velocity: mob.sync.velocity,
    });
    let mut packets: SmallVec<[Bytes; 3]> = smallvec::smallvec![add, metadata(mob, true)];
    if let Some(bar) = mob.ty.hooks.boss_bar {
        let title = custom_name(mob).unwrap_or_else(|| Text::translate(mob.ty.translation, vec![]));
        packets.push(encode(&BossEvent(
            mob.uuid,
            BossChange::Add {
                title: &title.to_nbt(),
                progress: (bar.progress)(mob),
                colour: bar.colour,
                overlay: bar.overlay,
                flags: bar.flags,
            },
        )));
    }
    if let Some(kind) = mob.ty.hooks.mount {
        use glowberry_data::attribute as attr;
        packets.push(encode(&play::UpdateAttributes {
            entity_id: mob.id,
            attributes: &[
                (
                    attr::MOVEMENT_SPEED.into(),
                    mob.attribute("minecraft:movement_speed", mob.ty.speed),
                    &[],
                ),
                (attr::MAX_HEALTH.into(), f64::from(mob.max_health()), &[]),
                (
                    attr::JUMP_STRENGTH.into(),
                    mob.attribute("minecraft:jump_strength", kind.jump()),
                    &[],
                ),
            ],
        }));
    }
    mob.saved_attributes(|packet| packets.push(packet));
    mob.effect_attributes(super::effects::AttributeUpdate::Join, |packet| {
        packets.push(packet)
    });
    let slots = mob
        .equipped()
        .map(|(slot, _, stack)| (slot, stack))
        .collect::<SmallVec<[_; 8]>>();
    if !slots.is_empty() {
        packets.push(encode(&play::SetEquipment {
            entity_id: mob.id,
            slots: &slots,
        }));
    }
    packets
}

pub(super) fn custom_name(mob: &Mob) -> Option<Text> {
    Some(Text::from_nbt(
        mob.extra.as_ref()?.get("CustomName")?.clone(),
    ))
}

/// How loud it is and the pitch its voice varies around.
fn voice(mob: &Mob, action: MobSound, volume: f32) -> (f32, f32) {
    if matches!(action, MobSound::Step) {
        return (volume, 1.);
    }
    let hooks = &mob.ty.hooks;
    let (scale, pitch) = if mob.age < 0 {
        hooks.young_voice.unwrap_or((hooks.voice_volume, 1.5))
    } else {
        (hooks.voice_volume, 1.)
    };
    let volume = if matches!(hooks.attack, Some(AttackGoal::Hop(_))) {
        0.4 * cubes::size(mob) as f32
    } else {
        volume * scale
    };
    (volume, pitch)
}

fn metadata(mob: &Mob, full: bool) -> Bytes {
    let name = if full { custom_name(mob) } else { None };
    let particles = mob.effects.particles();
    let ageable = mob.ty.hostile.is_none()
        && !mob.ty.hooks.lifeless
        && !mob.ty.hooks.flight.is_some_and(FlightGoal::ageless)
        && mob.data::<Golem>().is_none()
        && !matches!(
            mob.type_id.name(),
            "minecraft:iron_golem" | "minecraft:snow_golem"
        );
    let saved = mob.extra.as_ref();
    let extra = |key| saved.is_some_and(|extra| extra.bool(key) == Some(true));
    let mut values = Metadata::new();
    if (full || mob.sync.boost_changed())
        && let Some(duration) = super::riding::boost_duration(mob)
    {
        values.push((18, EntityData::VarInt(duration)));
    }
    if full && mob.frozen_ticks > 0 {
        values.push((
            play::ENTITY_TICKS_FROZEN,
            EntityData::VarInt(i32::from(mob.frozen_ticks)),
        ));
    }
    let sync_effects = if full {
        !particles.is_empty()
    } else {
        mob.sync.effects_changed()
    };
    if sync_effects {
        values.push((
            play::LIVING_EFFECT_PARTICLES,
            EntityData::EffectParticles(&particles),
        ));
        values.push((
            play::LIVING_EFFECT_AMBIENCE,
            EntityData::Bool(mob.effects.ambient_particles()),
        ));
    }
    if full {
        let visible_name = mob
            .extra
            .as_ref()
            .is_some_and(|extra| extra.bool("CustomNameVisible") == Some(true));
        values.extend([
            (
                play::ENTITY_CUSTOM_NAME,
                EntityData::OptionalText(name.as_ref()),
            ),
            (
                play::ENTITY_CUSTOM_NAME_VISIBLE,
                EntityData::Bool(visible_name),
            ),
            (play::ENTITY_SILENT, EntityData::Bool(mob.flags.silent())),
            (
                play::ENTITY_NO_GRAVITY,
                EntityData::Bool(mob.flags.no_gravity()),
            ),
        ]);
        if ageable
            && !mob
                .ty
                .hooks
                .swimmer
                .is_some_and(|s| s.growth == vanilla::aquatic::Growth::Fixed)
        {
            values.push((
                play::MOB_AGE_LOCKED,
                EntityData::Bool(mob.flags.age_locked()),
            ));
        }
        if let Some(write) = mob.ty.hooks.initial_metadata {
            write(mob, &mut values);
        }
    }
    let fights = mob.ty.hostile.is_some() || mob.ty.hooks.snarls;
    if (full || fights) && !mob.ty.hooks.lifeless {
        let left = mob.flags.left_handed();
        let flags =
            u8::from(mob.no_ai) | (u8::from(left) << 1) | (u8::from(mob.flags.aggressive()) << 2);
        values.push((play::MOB_FLAGS, EntityData::Byte(flags)));
    }
    values.extend([
        (
            play::ENTITY_SHARED_FLAGS,
            EntityData::Byte(
                u8::from(mob.fire > 0 || extra("HasVisualFire"))
                    | mob.effects.shared_flags()
                    | (u8::from(extra("Glowing")) << 6)
                    | (u8::from(mob.gliding()) << 7),
            ),
        ),
        (
            play::ENTITY_AIR_SUPPLY,
            EntityData::VarInt(i32::from(mob.air)),
        ),
        (play::LIVING_HEALTH, EntityData::Float(mob.health)),
    ]);
    if ageable && !mob.ty.hooks.swimmer.is_some_and(|s| s.flop.is_some()) {
        values.push((play::MOB_BABY, EntityData::Bool(mob.age < 0)));
    }
    if mob
        .ty
        .hostile
        .as_ref()
        .is_some_and(|hostile| hostile.ranged.is_some())
    {
        values.push((
            play::LIVING_HAND_STATES,
            EntityData::Byte(ranged::hand_state(mob)),
        ));
    }
    if mob.sync.arrows_stuck != 0 || mob.sync.arrows_changed() {
        values.push((
            play::LIVING_ARROW_COUNT,
            EntityData::VarInt(i32::from(mob.sync.arrows_stuck)),
        ));
    }
    if let Some(write) = mob.ty.hooks.metadata {
        write(mob, &mut values);
    }
    encode(&play::SetEntityData {
        entity_id: mob.id,
        values: &values,
    })
}

/// Search loaded section palettes so flowers, hives and chests need no index.
fn nearest<K: PartialOrd>(
    world: &crate::world::World,
    origin: BlockPos,
    [range, vertical]: [i32; 2],
    matches: fn(BlockState) -> bool,
    mut rank: impl FnMut(BlockPos) -> Option<K>,
) -> Option<BlockPos> {
    let mut best = None;
    for x in (origin.x - range) >> 4..=(origin.x + range) >> 4 {
        for z in (origin.z - range) >> 4..=(origin.z + range) >> 4 {
            let Some(chunk) = world.loaded(ChunkPos { x, z }) else {
                continue;
            };
            let heights = origin.y - vertical..=origin.y + vertical;
            chunk.find_blocks(heights, matches, |dx, y, dz| {
                let pos = BlockPos::new(x * 16 + dx as i32, y, z * 16 + dz as i32);
                if (pos.x - origin.x).abs() > range || (pos.z - origin.z).abs() > range {
                    return;
                }
                if let Some(key) = rank(pos)
                    && best.as_ref().is_none_or(|(other, _)| key < *other)
                {
                    best = Some((key, pos));
                }
            });
        }
    }
    best.map(|(_, pos)| pos)
}

fn find_target(mob: &Mob, players: &[Player]) -> Option<Target> {
    players
        .iter()
        .filter(|p| !p.vitals.is_dead() && p.game_mode != GameMode::Spectator)
        .filter_map(|p| {
            let distance = distance_squared(mob.pos, p.position);
            if distance > 100.0 && mob.extra.is_none() {
                return None;
            }
            let tempted = mob.can_tempt()
                && [p.inventory.main_hand(), p.inventory.off_hand()]
                    .into_iter()
                    .any(|stack| !stack.is_empty() && mob.ty.tempts(stack.item()))
                && distance
                    <= mob
                        .registered_attribute("minecraft:tempt_range")
                        .unwrap_or(10.)
                        .powi(2);
            (tempted || distance <= 36.0).then(|| {
                (
                    Target {
                        feet: p.position,
                        eyes: Some(p.actor().eye_position()[1]),
                        pursuit: tempted.then_some(Pursuit::Tempt),
                    },
                    distance,
                )
            })
        })
        .min_by(|(a, da), (b, db)| {
            b.pursuit
                .is_some()
                .cmp(&a.pursuit.is_some())
                .then_with(|| da.total_cmp(db))
        })
        .map(|(target, _)| target)
}

pub(super) fn distance_to_box(point: [f64; 3], bounds: Aabb) -> f64 {
    (0..3)
        .map(|i| (point[i] - point[i].clamp(bounds.min[i], bounds.max[i])).powi(2))
        .sum()
}

/// How far a sound carries. A loud one goes further.
pub(super) fn earshot(volume: f32) -> f64 {
    16. * f64::from(volume.max(1.))
}

pub(super) fn distance_squared(a: [f64; 3], b: [f64; 3]) -> f64 {
    (0..3).map(|i| (a[i] - b[i]).powi(2)).sum()
}

pub(super) fn attack_charge(ticks: u64, speed: f32) -> f32 {
    let delay = (20.0 / f64::from(speed)) as f32;
    ((ticks as f32 + 0.5) / delay).clamp(0.0, 1.0)
}

pub(super) fn scaled_damage(damage: f32, charge: f32, critical: bool) -> f32 {
    damage * (0.2 + charge * charge * 0.8) * if critical { 1.5 } else { 1.0 }
}

/// The stack patch replaces the item's built-in attribute modifiers.
pub(super) fn melee_attribute(
    stack: &ItemStack,
    attribute: &str,
    base: f64,
    default: f64,
    max: f64,
) -> f32 {
    equipment_attribute(stack, attribute, &[0, 1, 3], base, default, max)
}

pub(super) fn armour(stack: &ItemStack, group: i32) -> [f32; 2] {
    use glowberry_data::EquipmentSlot;
    let expected = match group {
        4 => EquipmentSlot::Feet,
        5 => EquipmentSlot::Legs,
        6 => EquipmentSlot::Chest,
        7 => EquipmentSlot::Head,
        9 => EquipmentSlot::Body,
        _ => unreachable!("armour group expected"),
    };
    let groups: &[i32] = if group == 9 { &[0, 9] } else { &[0, group, 8] };
    let [points, toughness] = if stack.item().data().equipment_slot == Some(expected) {
        stack.item().armour()
    } else {
        [0.0; 2]
    };
    [
        equipment_attribute(
            stack,
            "minecraft:armor",
            groups,
            0.0,
            f64::from(points),
            30.0,
        ),
        equipment_attribute(
            stack,
            "minecraft:armor_toughness",
            groups,
            0.0,
            f64::from(toughness),
            20.0,
        ),
    ]
}

pub(super) fn equipment_attribute(
    stack: &ItemStack,
    attribute: &str,
    groups: &[i32],
    base: f64,
    default: f64,
    max: f64,
) -> f32 {
    let mut modifiers = AttributeModifiers::default();
    if modifiers.collect_patch(stack, attribute, groups) {
        modifiers.apply(base, max) as f32
    } else {
        default as f32
    }
}

/// How much of a push one piece of armour takes. `group` is its slot's number
/// in the item component.
pub(crate) fn armour_steadiness(stack: &ItemStack, group: i32) -> f64 {
    f64::from(equipment_attribute(
        stack,
        "minecraft:knockback_resistance",
        &[0, group, 8],
        0.0,
        f64::from(stack.item().knockback_resistance()),
        1.0,
    ))
}

pub(super) struct AttributeModifiers {
    additive: f64,
    relative: f64,
    total: f64,
}

impl Default for AttributeModifiers {
    fn default() -> Self {
        Self {
            additive: 0.,
            relative: 0.,
            total: 1.,
        }
    }
}

impl AttributeModifiers {
    fn add(&mut self, operation: i32, amount: f64) {
        match operation {
            0 => self.additive += amount,
            1 => self.relative += amount,
            2 => self.total *= 1. + amount,
            _ => {}
        }
    }

    pub(super) fn add_named(&mut self, operation: &str, amount: f64) {
        self.add(
            match operation {
                "add_value" => 0,
                "add_multiplied_base" => 1,
                "add_multiplied_total" => 2,
                _ => return,
            },
            amount,
        );
    }

    pub(super) fn apply(&self, base: f64, max: f64) -> f64 {
        let value = (base + self.additive) * (1. + self.relative) * self.total;
        if value.is_nan() {
            base
        } else {
            value.clamp(0., max)
        }
    }

    /// An explicit removal also replaces the item's default modifiers.
    pub(super) fn collect_patch(
        &mut self,
        stack: &ItemStack,
        attribute: &str,
        groups: &[i32],
    ) -> bool {
        let Some(patch) = stack.patch() else {
            return false;
        };
        let ty = ComponentType::from_name("minecraft:attribute_modifiers").unwrap();
        let Some(replacement) = patch.get(ty) else {
            return false;
        };
        patched_modifiers(replacement, groups, |name, _, amount, operation| {
            if name == attribute {
                self.add(operation, amount);
            }
        });
        true
    }
}

fn patched_modifiers(
    replacement: Option<&Component>,
    groups: &[i32],
    mut each: impl FnMut(&str, &str, f64, i32),
) {
    let Some(Component::Other(ComponentValue::List(modifiers))) = replacement else {
        return;
    };
    let names = SyncedRegistry::get("minecraft:attribute").map_or_else(
        || StaticRegistry::get("minecraft:attribute").unwrap().entries,
        |r| r.entries,
    );
    for modifier in modifiers.iter() {
        if let ComponentValue::Record(fields) = modifier
            && let [
                ComponentValue::VarInt(id),
                ComponentValue::String(name),
                ComponentValue::Double(bits),
                ComponentValue::VarInt(operation),
                ComponentValue::VarInt(slot),
                _,
            ] = fields.as_ref()
            && let Some(attribute) = names.get(*id as usize)
            && groups.contains(slot)
        {
            each(attribute, name, f64::from_bits(*bits), *operation);
        }
    }
}

/// The modifiers a stack gives whoever has it in a network equipment slot,
/// read together so a slot change parses the item report once.
pub(super) fn stack_modifiers(
    stack: &ItemStack,
    slot: usize,
    mut each: impl FnMut(&str, &str, f64, i32),
) {
    const GROUPS: [&str; 11] = [
        "any", "mainhand", "offhand", "hand", "feet", "legs", "chest", "head", "armor", "body",
        "saddle",
    ];
    let groups: &[i32] = match slot {
        0 => &[0, 1, 3],
        1 => &[0, 2, 3],
        2 => &[0, 4, 8],
        3 => &[0, 5, 8],
        4 => &[0, 6, 8],
        5 => &[0, 7, 8],
        6 => &[0, 9],
        _ => &[0, 10],
    };
    let ty = ComponentType::from_name("minecraft:attribute_modifiers").unwrap();
    if let Some(replacement) = stack.patch().and_then(|patch| patch.get(ty)) {
        return patched_modifiers(replacement, groups, each);
    }
    let Some(list) = stack
        .item()
        .default_component("minecraft:attribute_modifiers")
    else {
        return;
    };
    for entry in list.as_array().into_iter().flatten() {
        let group = entry["slot"].as_str().unwrap_or("any");
        let operation = crate::entity::attributes::OPERATIONS
            .iter()
            .position(|&name| entry["operation"] == name);
        if let Some(attribute) = entry["type"].as_str()
            && groups.iter().any(|&at| GROUPS[at as usize] == group)
            && let Some(operation) = operation
            && let (Some(id), Some(amount)) = (entry["id"].as_str(), entry["amount"].as_f64())
        {
            each(attribute, id, amount, operation as i32);
        }
    }
}

#[cfg(test)]
mod tests {
    use glowberry_data::ItemId;

    use super::*;
    use crate::entity::mob::test_type;

    #[test]
    fn attack_delays_and_damage_follow_vanilla_weapons() {
        let hand = ItemId(0).melee();
        let iron = ItemId::from_name("minecraft:iron_sword").unwrap().melee();
        let axe = ItemId::from_name("minecraft:diamond_axe").unwrap().melee();
        assert_eq!((hand.damage, iron.damage, axe.damage), (1.0, 6.0, 9.0));
        assert_eq!(attack_charge(0, hand.speed as f32), 0.1);
        assert_eq!(attack_charge(5, hand.speed as f32), 1.0);
        assert!((attack_charge(12, iron.speed as f32) - 1.0).abs() < 1.0e-6);
        assert!(attack_charge(19, axe.speed as f32) < 1.0);
        assert_eq!(scaled_damage(6.0, 1.0, true), 9.0);
        assert!((scaled_damage(6.0, 0.5, false) - 2.4).abs() < 1.0e-6);
    }

    #[test]
    fn sheep_health_and_wool_use_vanilla_metadata_slots() {
        let mut sheep = Mob::new(test_type("sheep"), 0, [0.0; 3]);
        sheep.id = 300;
        sheep.health = 4.0;
        sheep.state[0] = 0x1e; // Red and sheared.
        assert_eq!(
            &metadata(&sheep, false)[..],
            &[
                102, 0xac, 2, 0, 0, 0, 1, 1, 0xac, 2, 9, 3, 0x40, 0x80, 0, 0, 16, 8, 0, 18, 0,
                0x1e, 0xff,
            ]
        );
    }

    #[test]
    fn zombie_uses_vanilla_aggressive_baby_and_conversion_metadata() {
        let mut zombie = Mob::new(test_type("zombie"), 0, [0.0; 3]);
        zombie.id = 1;
        zombie.set_age(-24_000);
        zombie.set_aggressive(true);
        assert_eq!(
            &metadata(&zombie, false)[..],
            &[
                102, 1, 15, 0, 4, 0, 0, 0, 1, 1, 0xac, 2, 9, 3, 0x41, 0xa0, 0, 0, 16, 8, 1, 18, 8,
                0, 19, 8, 0, 0xff,
            ]
        );
        use crate::entity::mob::vanilla::zombie::{
            DROWNING_EXPOSURE, FREEZING_EXPOSURE, load_countdown, set_conversion_progress,
        };
        load_countdown(&mut zombie, FREEZING_EXPOSURE, 300);
        assert!(metadata(&zombie, false).ends_with(&[18, 8, 0, 19, 8, 1, 0xff]));
        set_conversion_progress(&mut zombie, FREEZING_EXPOSURE, 0);
        load_countdown(&mut zombie, DROWNING_EXPOSURE, 300);
        assert!(metadata(&zombie, false).ends_with(&[18, 8, 1, 19, 8, 0, 0xff]));
    }

    #[test]
    fn villager_data_uses_vanilla_slots_and_serialiser() {
        let mut villager = Mob::new(test_type("villager"), 0, [0.0; 3]);
        villager.id = 2;
        let data = villager.villager_mut().unwrap();
        data.set_profession("minecraft:farmer");
        data.settle_kind("minecraft:taiga");
        data.level = 2;
        data.unhappy = 40;
        // Unhappy counter, then type, profession and level by registry id.
        assert!(metadata(&villager, false).ends_with(&[18, 1, 40, 19, 18, 6, 5, 2, 0xff]));
        assert!(
            metadata(&villager, true)
                .windows(3)
                .any(|w| w == [20, 8, 1])
        );
    }

    #[test]
    fn calf_metadata_toggles_the_vanilla_baby_flag() {
        let mut calf = Mob::new(test_type("cow"), 1, [0.0; 3]);
        for (age, baby) in [(-24_000, 1), (0, 0)] {
            calf.set_age(age);
            assert!(metadata(&calf, false).ends_with(&[16, 8, baby, 0xff]));
        }
    }
    /// As vanilla does, whatever it drops leaves its body at once and the
    /// rest stays on until it is gone.
    #[test]
    fn a_dying_mob_wears_only_what_it_kept() {
        use crate::game::entity_chunks::tests::{TestWorld, load, open_game};
        use crate::world::chunk::ChunkPos;
        use glowberry_nbt::{Compound, Tag};

        // One that fights and one that doesn't.
        for kind in ["minecraft:zombie", "minecraft:pig"] {
            let dir = TestWorld(
                std::env::temp_dir().join(format!("glowberry-shed-{}", uuid::Uuid::new_v4())),
            );
            let mut game = open_game(&dir.0);
            load(&mut game, ChunkPos { x: 0, z: 0 });
            let gear = |id: &str| Tag::compound(Compound::new().with("id", id).with("count", 1));
            let data = Compound::new()
                .with("NoAI", true)
                .with(
                    "equipment",
                    Compound::new()
                        .with("head", gear("minecraft:golden_helmet"))
                        .with("chest", gear("minecraft:iron_chestplate")),
                )
                .with(
                    "drop_chances",
                    Compound::new().with("head", 2_f32).with("chest", 0_f32),
                );
            let mob = game.summon(kind, [8.5, -60., 8.5], data).unwrap();
            game.damage_mob(mob, 100., "minecraft:generic", None, 0, false);
            game.tick_entities();

            let slot = game.entities.mob_slots().next().unwrap();
            let mob = game.entities.mob(slot);
            assert!(mob.health <= 0.);
            let worn = mob.equipped().map(|(slot, ..)| slot).collect::<Vec<_>>();
            assert_eq!(worn, [4]);
            assert_eq!(mob.equipment_drop_chance("head"), 2.);
            let shown = encode(&play::SetEquipment {
                entity_id: mob.id,
                slots: &[(4, mob.equipment("chest"))],
            });
            assert!(pairing(mob).contains(&shown));

            // A save leaves the body out, so the helmet on the ground is the only
            // one there is.
            game.shutdown();
            let mut game = open_game(&dir.0);
            load(&mut game, ChunkPos { x: 0, z: 0 });
            let items = game.entities.slots().map(|slot| game.entities.item(slot));
            let items = items.map(|item| item.stack.item().name().to_owned());
            let gear = items
                .filter(|name| name.contains("golden_") || name.contains("iron_"))
                .collect::<Vec<_>>();
            assert_eq!(gear, ["minecraft:golden_helmet"]);
            assert_eq!(game.entities.mob_slots().count(), 0);
            game.shutdown();
        }
    }

    /// The young of a mob that grows up keep even what is sure to drop.
    #[test]
    fn only_mobs_that_grow_up_are_too_young_to_drop_their_gear() {
        use glowberry_nbt::{Compound, Tag};

        for (kind, drops) in [
            ("pig", false),
            ("hoglin", false),
            ("strider", false),
            ("zombie", true),
            ("piglin", true),
        ] {
            let mut mob = Mob::new(test_type(kind), 1, [0.; 3]);
            let gem = Compound::new()
                .with("id", "minecraft:diamond")
                .with("count", 1);
            let extra = Compound::new()
                .with(
                    "equipment",
                    Compound::new().with("offhand", Tag::compound(gem)),
                )
                .with("drop_chances", Compound::new().with("offhand", 2_f32));
            mob.extra = Some(std::sync::Arc::new(extra));
            mob.set_age(-24_000);
            let mut rng = crate::rng::Rng::seeded(1);
            let left = loot::mob_equipment_drops(&mob, 0., &mut rng);
            assert_eq!(!left.is_empty(), drops, "{kind}");
            mob.set_age(0);
            assert_eq!(
                loot::mob_equipment_drops(&mob, 0., &mut rng).len(),
                1,
                "{kind}"
            );
        }
    }
}
