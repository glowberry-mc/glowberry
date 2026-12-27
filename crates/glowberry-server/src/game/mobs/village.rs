use super::*;
use crate::{
    block::flags,
    effects::{Effect, EffectId},
    entity::mob::{
        block_at,
        vanilla::zombie,
        villager::{self, GossipKind},
    },
    game::effects::Living,
};
use glowberry_anvil::Difficulty;
use glowberry_data::block;
use glowberry_features::block::{Direction, covers_face};
use std::sync::Arc;

pub(super) fn transfer(source: &Mob, target: &mut Mob) {
    if target.type_id.name() == zombie::INFECTED {
        target.no_ai = source.no_ai;
        let v = source.villager().unwrap();
        zombie::set_infected(target, v.kind, v.profession, v.level, v.finalized);
        if v.offers.is_some() || !v.gossips.is_empty() || v.xp != 0 {
            v.write_trades(Arc::make_mut(
                target.extra.get_or_insert_with(Default::default),
            ));
        }
    } else if source.type_id.name() == zombie::INFECTED {
        target.no_ai = source.no_ai;
        let v = target.villager_mut().unwrap();
        v.kind = source.voice;
        v.profession = source.variant;
        v.level = zombie::infected_level(source);
        v.finalized = zombie::finalized(source);
        for key in ["Offers", "Gossips", "Xp"] {
            if let Some(value) = source.extra.as_ref().and_then(|n| n.get(key)) {
                target.ty.hooks.read_field.unwrap()(target, key, value);
            }
        }
    }
}

// Summons scan through these blocks even when the top face is solid.
fn skip_golem_floor(floor: BlockState) -> bool {
    let id = floor.block();
    if !floor.data().is_solid() || tags::block::LEAVES.contains(id.0) {
        return true;
    }
    let name = id.name();
    matches!(
        name,
        "minecraft:glass"
            | "minecraft:glass_pane"
            | "minecraft:tinted_glass"
            | "minecraft:ice"
            | "minecraft:frosted_ice"
            | "minecraft:tnt"
            | "minecraft:glowstone"
            | "minecraft:sea_lantern"
            | "minecraft:beacon"
            | "minecraft:conduit"
            | "minecraft:cactus"
            | "minecraft:cobweb"
    ) || name.ends_with("_stained_glass")
        || name.ends_with("_stained_glass_pane")
}

impl Game {
    pub(super) fn infect_villager(&mut self, slot: Slot, attacker: i32) -> bool {
        let Some(source) = self
            .entities
            .by_id(attacker)
            .filter(|&s| Entities::is_mob(s))
        else {
            return false;
        };
        if !zombie::infects(self.entities.mob(source).type_id.name()) {
            return false;
        }
        match self.world.difficulty() {
            Difficulty::Hard => {}
            Difficulty::Normal if self.rng.below(2) == 0 => {}
            _ => return false,
        }
        let who = self.entities.mob(source).uuid.as_u128();
        self.entities
            .mob_mut(slot)
            .villager_mut()
            .unwrap()
            .add_gossip(who, GossipKind::MinorNegative, 25);
        self.wake_villager(slot, self.world.game_time());
        self.convert_mob(slot, zombie::INFECTED, false);
        self.village_event(source, 1026);
        true
    }

    fn village_event(&mut self, slot: Slot, event: i32) {
        let mob = self.entities.mob(slot);
        let pos = mob.pos;
        if !mob.flags.silent() {
            let mut level = blocks!(self);
            level.level_event(None, event, block_at(pos), 0);
            let effects = level.effects;
            self.apply_effects(effects);
        }
    }

    pub(super) fn tick_cure(&mut self, slot: Slot) -> bool {
        let mob = self.entities.mob(slot);
        let Some(time) = mob
            .extra
            .as_ref()
            .and_then(|n| n.int("ConversionTime"))
            .filter(|&t| t >= 0 && mob.health > 0.)
        else {
            return false;
        };
        let mut step = 1;
        if self.rng.next_f32() < 0.01 {
            let pos = block_at(mob.pos);
            let mut found = 0;
            'scan: for x in -4..4 {
                for y in -4..4 {
                    for z in -4..4 {
                        let state =
                            self.world
                                .block(BlockPos::new(pos.x + x, pos.y + y, pos.z + z));
                        if state.block() == block::IRON_BARS.block()
                            || tags::block::BEDS.contains(state.block().0)
                        {
                            step += i32::from(self.rng.next_f32() < 0.3);
                            found += 1;
                            if found == 14 {
                                break 'scan;
                            }
                        }
                    }
                }
            }
        }
        if time <= step {
            // Only bound equipment follows the villager. Return picked up items.
            use glowberry_data::enchantments::Action;
            let gear: SmallVec<[_; 2]> = mob.equipped().collect();
            let player = mob
                .extra
                .as_ref()
                .and_then(|n| saved::read_uuid(n, "ConversionPlayer"))
                .and_then(|uuid| self.players.iter().position(|p| p.uuid.as_u128() == uuid));
            let mut bound = SmallVec::<[_; 2]>::new();
            for (_, name, stack) in gear {
                let mob = self.entities.mob_mut(slot);
                let pos = mob.pos;
                let drop = mob.equipment_drop_chance(name) > 1.;
                let extra = Arc::make_mut(mob.extra.as_mut().unwrap());
                for key in ["equipment", "drop_chances"] {
                    if let Some(fields) = extra.compound_mut(key) {
                        fields.remove(name);
                        if fields.is_empty() {
                            extra.remove(key);
                        }
                    }
                }
                if crate::enchantments::enabled(&stack, crate::enchantments::ANY, Action::Binding) {
                    // The villager uses the index within each equipment group.
                    let index = match name {
                        "offhand" | "legs" => 1,
                        "chest" => 2,
                        "head" => 3,
                        _ => 0,
                    };
                    bound.push((index, stack));
                } else if drop {
                    self.mob_drop(pos, stack);
                }
            }
            let (_, _, cured) = self.convert_mob(slot, villager::NAME, true);
            self.village_event(slot, 1027);
            let v = self.entities.mob_mut(cured).villager_mut().unwrap();
            for (index, stack) in bound {
                v.inventory.store_equipment(index, stack);
            }
            if let Some(index) = player {
                let uuid = self.players[index].uuid.as_u128();
                v.add_gossip(uuid, GossipKind::MajorPositive, 20);
                v.add_gossip(uuid, GossipKind::MinorPositive, 25);
                self.trigger(
                    index,
                    "minecraft:cured_zombie_villager",
                    crate::game::advancements::Event {
                        mob: Some(cured),
                        ..Default::default()
                    },
                );
            }
            return true;
        }
        Arc::make_mut(self.entities.mob_mut(slot).extra.as_mut().unwrap())
            .insert("ConversionTime", time - step);
        false
    }

    pub(super) fn village_interaction(
        &mut self,
        index: usize,
        slot: Slot,
        hand: Hand,
        held: &ItemStack,
    ) -> bool {
        let mob = self.entities.mob_mut(slot);
        let pos = mob.pos;
        match (mob.type_id.name(), held.item().name()) {
            // Without Weakness it is refused and kept.
            (zombie::INFECTED, "minecraft:golden_apple")
                if mob.effects.level("minecraft:weakness") == 0 =>
            {
                return true;
            }
            (zombie::INFECTED, "minecraft:golden_apple")
                if mob.effects.level("minecraft:weakness") > 0 =>
            {
                let id = mob.id;
                let nbt = Arc::make_mut(mob.extra.get_or_insert_with(Default::default));
                nbt.insert(
                    "ConversionPlayer",
                    saved::uuid_words(self.players[index].uuid.as_u128()),
                );
                let duration = 3600 + self.rng.below(2401) as i32;
                nbt.insert("ConversionTime", duration);
                mob.sync.dirty = true;
                self.clear_effects(Living::Mob(slot), EffectId::named("minecraft:weakness"));
                self.add_effect(
                    Living::Mob(slot),
                    Effect::new(
                        EffectId::named("minecraft:strength").unwrap(),
                        duration,
                        0,
                        true,
                    ),
                );
                self.broadcast_entity(
                    id,
                    encode(&play::EntityEvent {
                        entity_id: id,
                        event: 16,
                    }),
                );
            }
            ("minecraft:iron_golem", "minecraft:iron_ingot") if mob.health < mob.max_health() => {
                mob.health = (mob.health + 25.).min(mob.max_health());
                mob.sync.dirty = true;
                self.entity_sound("minecraft:entity.iron_golem.repair", pos, 1., 1.);
            }
            ("minecraft:snow_golem", "minecraft:shears") if mob.state[0] != 0 => {
                mob.state[0] = 0;
                mob.sync.dirty = true;
                self.entity_sound("minecraft:entity.snow_golem.shear", pos, 1., 1.);
                let event = glowberry_data::game_event::SHEAR;
                self.world.game_event(&self.rules, event, pos, false, None);
                self.mob_drop(
                    pos,
                    ItemStack::new(
                        glowberry_data::ItemId::from_name("minecraft:carved_pumpkin").unwrap(),
                        1,
                        None,
                    ),
                );
                self.damage_held_item(index, hand == Hand::Off, 1);
                return true;
            }
            _ => return false,
        }
        self.players[index].statistics.used(held.item());
        if self.players[index].game_mode != GameMode::Creative {
            self.players[index].inventory.consume(hand == Hand::Off, 1);
        }
        true
    }
}

const IRON: &str = "minecraft:iron_golem";
const SNOW: &str = "minecraft:snow_golem";

impl Game {
    pub(in crate::game) fn build_defender(&mut self, head: BlockPos) {
        use crate::block::{DirectionExt, NEIGHBOUR_ORDER, relative};
        if ![block::CARVED_PUMPKIN.block(), block::JACK_O_LANTERN.block()]
            .contains(&self.world.block(head).block())
        {
            return;
        }
        for down in NEIGHBOUR_ORDER {
            let body = relative(head, down);
            let feet = relative(body, down);
            let material = self.world.block(body);
            if self.world.block(feet) != material {
                continue;
            }
            let mut parts: SmallVec<[BlockPos; 5]> = smallvec::smallvec![head, body, feet];
            let (name, nbt) = if material == block::IRON_BLOCK {
                let Some(pattern) = NEIGHBOUR_ORDER.into_iter().find_map(|arm| {
                    if arm.axis() == down.axis() {
                        return None;
                    }
                    let pattern = crate::block::t_pattern(&self.world, head, down, arm, |state| {
                        state == material
                    })?;
                    [0, 6]
                        .into_iter()
                        .all(|i| self.world.block(pattern[i]).data().is_air())
                        .then_some(pattern)
                }) else {
                    continue;
                };
                parts.extend([pattern[1], pattern[7]]);
                (IRON, Compound::new().with("PlayerCreated", true))
            } else if material == block::SNOW_BLOCK {
                (SNOW, Compound::new())
            } else {
                continue;
            };
            self.build_mob(name, nbt, &parts, feet, 0.05);
            return;
        }
    }

    pub(super) fn build_mob(
        &mut self,
        name: &str,
        nbt: Compound,
        parts: &[BlockPos],
        feet: BlockPos,
        offset: f64,
    ) {
        let mut level = blocks!(self);
        for &part in parts {
            let state = level.block(part);
            level.set_block(part, block::AIR, flags::SEND);
            level.level_event(
                None,
                glowberry_protocol::packets::block::LevelEvent::DESTROY_BLOCK,
                part,
                i32::from(state.id()),
            );
        }
        let effects = level.effects;
        self.apply_effects(effects);
        let centre = [
            f64::from(feet.x) + 0.5,
            f64::from(feet.y) + offset,
            f64::from(feet.z) + 0.5,
        ];
        if let Ok(entity) = self.summon(name, centre, nbt) {
            self.summon_criteria(entity);
        }
        let mut level = blocks!(self);
        for &part in parts {
            level.notify_neighbours(part, block::AIR.block());
        }
        let effects = level.effects;
        self.apply_effects(effects);
    }

    /// Where it has got to, a snow golem takes the heat and then lays snow.
    pub(crate) fn snow_trail(&mut self, slot: Slot) {
        let [x, y, z] = self.entities.mob(slot).pos;
        let biome = self.world.biome([x, y, z].map(|a| a.floor() as i32));
        if self.world.dimension().settings().snow_golem_melts
            || glowberry_data::BiomeClimate::get(biome).is_some_and(|b| b.melts_snow_golems)
        {
            self.damage_mob(slot, 1., "minecraft:on_fire", None, 0, false);
        }
        if !self
            .world
            .game_rules()
            .get_bool("minecraft:mob_griefing", true)
        {
            return;
        }
        let mut level = blocks!(self);
        for dx in [-0.25, 0.25] {
            for dz in [-0.25, 0.25] {
                let p = block_at([x + dx, y, z + dz]);
                if level.block(p).data().is_air()
                    && crate::block::snow_rests_on(level.block(BlockPos::new(p.x, p.y - 1, p.z)))
                    && level.set_block(p, block::SNOW, flags::DEFAULT)
                {
                    level.emit_game_event(p, glowberry_data::game_event::BLOCK_PLACE, block::SNOW);
                }
            }
        }
        let effects = level.effects;
        self.apply_effects(effects);
    }

    pub(super) fn defender_goal(&mut self, slot: Slot) -> Option<Target> {
        let mob = self.entities.mob(slot);
        if mob.health <= 0. {
            return None;
        }
        let snow = mob.type_id.name() == SNOW;
        let mob = self.entities.mob_mut(slot);
        if mob.no_ai || mob.health <= 0. {
            return None;
        }
        mob.state[1] = mob.state[1].saturating_sub(1);
        if !snow {
            mob.state[2] = mob.state[2].saturating_sub(1);
        }
        let id = mob.goal_target;
        let current = (id != 0)
            .then(|| {
                self.entities
                    .by_id(id)
                    .filter(|&s| {
                        s.is_mob() && self.entities.mob(s).health > 0. && !self.entities.removed(s)
                    })
                    .map(Living::Mob)
                    .or_else(|| {
                        self.players
                            .iter()
                            .position(|p| p.entity_id == id && hostile::attackable(p))
                            .map(Living::Player)
                    })
            })
            .flatten();
        let mob = self.entities.mob(slot);
        let current = current.filter(|v| distance_squared(mob.pos, v.position(self)) <= 256.);
        let victim = current.or_else(|| {
            // Keep main's 10-tick scan for ordinary village defence (players
            // disliked by villagers and hostile mobs). Neutral anger runs its
            // own lookup so the delayed 1-in-5 roll only gates `universal_anger`
            // rebinding.
            let mob = self.entities.mob(slot);
            let ordinary = mob
                .ticks
                .is_multiple_of(10)
                .then(|| self.find_defender_target(mob, snow))
                .flatten();
            if snow || matches!(ordinary, Some(Living::Player(_))) {
                return ordinary;
            }
            self.neutral_player_target(slot, 16.)
                .map(Living::Player)
                .or(ordinary)
        });
        let Some(victim) = victim else {
            self.entities.mob_mut(slot).goal_target = 0;
            return None;
        };
        let mob = self.entities.mob(slot);
        let best = distance_squared(mob.pos, victim.position(self));
        if snow && !hostile::sees(mob, self.melee_target(victim).1, &self.world) {
            self.entities.mob_mut(slot).goal_target = 0;
            return None;
        }
        self.attack_defender_target(slot, victim, snow, best)
    }

    fn find_defender_target(&self, mob: &Mob, snow: bool) -> Option<Living> {
        let range = 16.;
        let mut best = range * range;
        let mut victim = None;
        let bounds = mob.bbox();
        let margin = [10., 8., 10.];
        let village = Aabb {
            min: std::array::from_fn(|i| bounds.min[i] - margin[i]),
            max: std::array::from_fn(|i| bounds.max[i] + margin[i]),
        };
        let area = Aabb {
            min: mob.pos.map(|x| x - range),
            max: mob.pos.map(|x| x + range),
        };
        self.entities.visit_sections(&area, |other| {
            if !Entities::is_mob(other) {
                return;
            }
            let prey = self.entities.mob(other);
            if prey.health <= 0. {
                return;
            }
            if !snow
                && mob.state[0] == 0
                && let Some(v) = prey.villager()
                && crate::entity::intersects(&village, &prey.bbox())
            {
                for (i, p) in self.players.iter().enumerate() {
                    if crate::entity::intersects(&village, &p.hitbox())
                        && hostile::attackable(p)
                        && v.reputation(p.uuid.as_u128()) <= -100
                    {
                        best = 0.;
                        victim = Some(Living::Player(i));
                    }
                }
            }
            if prey.ty.hostile.is_none() || (!snow && prey.type_id.name() == "minecraft:creeper") {
                return;
            }
            let d = distance_squared(mob.pos, prey.pos);
            if d < best && hostile::sees(mob, hostile::mob_eyes(prey), &self.world) {
                best = d;
                victim = Some(Living::Mob(other));
            }
        });
        victim
    }

    fn attack_defender_target(
        &mut self,
        slot: Slot,
        victim: Living,
        snow: bool,
        best: f64,
    ) -> Option<Target> {
        let (mut target, eyes, bounds) = self.melee_target(victim);
        let id = victim.id(self);
        if let Living::Player(i) = victim
            && self.entities.mob(slot).goal_target != id
        {
            self.bind_neutral_target(slot, i);
        }
        let mob = self.entities.mob_mut(slot);
        if snow && mob.goal_target != id {
            mob.state[1] = 20;
        }
        mob.goal_target = id;
        let close = if snow {
            target.pursuit = Some(Pursuit::Visit {
                speed: 1.,
                close: 8.,
            });
            best <= 100.
        } else {
            let close = hostile::melee_reach(mob.bbox(), bounds, 0.8);
            // The iron golem also walks towards its enemy at a slower
            // pace while waiting to retry a melee start from the ground.
            let update = mob.goal_update();
            if mob.state[2] == 0
                && update
                && !close
                && !mob.has_path()
                && !mob.ty.navigation.can_plan(&self.world, mob)
            {
                mob.state[2] = 20;
            }
            if mob.state[2] > 0 {
                // About three in four set off in the nine goal updates
                // before the retry, roughly one chance in seven per update.
                target.pursuit = Some(
                    if mob.has_path() || (update && mob.on_ground && self.rng.below(7) == 0) {
                        Pursuit::Walk { speed: 0.9 }
                    } else {
                        Pursuit::Hold
                    },
                );
                return Some(target);
            }
            target.pursuit = Some(Pursuit::Chase { speed: 1. });
            close
        };
        if !close || mob.state[1] > 0 {
            return Some(target);
        }
        mob.state[1] = 20;
        let owner = (mob.id, mob.uuid.as_u128());
        if snow {
            let mut position = hostile::mob_eyes(mob);
            position[1] -= 0.1;
            let mut direction = std::array::from_fn(|i| eyes[i] - position[i]);
            direction[1] += direction[0].hypot(direction[2]) * 0.2 - 1.1;
            self.launch_projectile(
                &projectile::SNOWBALL,
                crate::game::projectiles::Shot {
                    owner,
                    position,
                    direction,
                    inherited: [0.; 3],
                    speed: 1.6,
                    spread: 12.,
                    base_damage: 0.,
                    critical: false,
                    pickup: crate::entity::arrow::Pickup::Disallowed,
                    ammunition: ItemStack::new(
                        glowberry_data::ItemId::from_name("minecraft:snowball").unwrap(),
                        1,
                        None,
                    ),
                    weapon: ItemStack::default(),
                },
            );
            self.entity_sound("minecraft:entity.snow_golem.shoot", position, 1., 1.);
        } else {
            self.broadcast_entity(
                owner.0,
                encode(&play::EntityEvent {
                    entity_id: owner.0,
                    event: 4,
                }),
            );
            let damage = 7.5 + self.rng.below(15) as f32;
            if self.strike_living(slot, victim, damage) {
                let lift = 0.4 * victim.resistance_scale(self);
                match victim {
                    Living::Mob(other) => self.entities.mob_mut(other).vel[1] += lift,
                    Living::Player(index) => self.players[index].add_motion([0., lift, 0.]),
                    Living::Stand(other) => self.entities.stand_mut(other).push([0., lift, 0.]),
                }
            }
            self.entity_sound(
                "minecraft:entity.iron_golem.attack",
                self.entities.mob(slot).pos,
                1.,
                1.,
            );
        }
        Some(target)
    }
}

impl Game {
    pub(super) fn trader_goal(&mut self, slot: Slot) -> Option<Target> {
        let mob = self.entities.mob_mut(slot);
        if mob.no_ai || mob.health <= 0. {
            return None;
        }
        if mob
            .data::<villager::Villager>()
            .is_some_and(|v| v.customer.is_some())
        {
            return Some(Target {
                feet: mob.pos,
                eyes: None,
                pursuit: Some(Pursuit::Hold),
            });
        }
        if mob.panicking() {
            return None;
        }
        let pos = mob.pos;
        if let Some(threat) = self.nearby_companion(pos, 15., |m| {
            let range = match m.type_id.name() {
                "minecraft:pillager" => 15.,
                "minecraft:evoker" | "minecraft:illusioner" => 12.,
                "minecraft:zoglin" => 10.,
                "minecraft:vex" | "minecraft:vindicator" | "minecraft:zombified_piglin" => 8.,
                name if zombie::infects(name) => 8.,
                _ => return false,
            };
            distance_squared(pos, m.pos) < range * range
        }) {
            return Some(companions::flee(pos, self.entities.mob(threat).pos, 0.5));
        }
        let mob = self.entities.mob(slot);
        let data = mob.extra.as_ref()?;
        let &[x, y, z] = data.int_array("wander_target")? else {
            return None;
        };
        let feet = [f64::from(x) + 0.5, f64::from(y), f64::from(z) + 0.5];
        if distance_squared(feet, mob.pos) < 4. {
            return None;
        }
        Some(Target {
            feet,
            eyes: None,
            pursuit: Some(Pursuit::Visit {
                speed: 0.35,
                close: 2.,
            }),
        })
    }

    pub(super) fn trader_drink(&mut self, slot: Slot) {
        let mob = self.entities.mob_mut(slot);
        if mob.no_ai || mob.health <= 0. {
            return;
        }
        let pos = mob.pos;
        if mob.state[0] > 0 {
            mob.state[0] -= 1;
            if mob.state[0] == 0 {
                let stack = mob.equipment("mainhand");
                self.mob_event(slot, glowberry_data::game_event::DRINK, pos);
                // It has the empty bottle or bucket for a moment.
                for held in [crate::game::food::remainder(&stack), ItemStack::EMPTY] {
                    self.mob_takes(slot, Hand::Main, held);
                }
                if stack.item().name() == "minecraft:milk_bucket" {
                    self.clear_effects(Living::Mob(slot), None);
                    self.entity_sound("minecraft:entity.wandering_trader.reappeared", pos, 1., 1.);
                } else {
                    for effect in crate::potion::scaled(&stack) {
                        self.apply_potion(Living::Mob(slot), effect, 1., HitSource::default());
                    }
                    self.entity_sound("minecraft:entity.wandering_trader.disappeared", pos, 1., 1.);
                }
            }
        } else {
            let dark = !physics::Terrain::bright_outside(&self.world);
            if dark == (mob.effects.level("minecraft:invisibility") > 0) {
                return;
            }
            mob.state[0] = 32;
            let stack = if dark {
                witch::bottle("minecraft:potion", "minecraft:invisibility")
            } else {
                ItemStack::new(
                    glowberry_data::ItemId::from_name("minecraft:milk_bucket").unwrap(),
                    1,
                    None,
                )
            };
            self.mob_takes(slot, Hand::Main, stack);
            self.mob_event(slot, glowberry_data::game_event::ITEM_INTERACT_START, pos);
            let sound = if dark {
                "minecraft:entity.wandering_trader.drink_potion"
            } else {
                "minecraft:entity.wandering_trader.drink_milk"
            };
            self.entity_sound(sound, pos, 1., 1.);
        }
    }

    /// Even a villager that cannot summon notices golems through walls.
    pub(in crate::game) fn notice_golem(&mut self, slot: Slot) {
        let bounds = self.entities.mob(slot).bbox();
        let area = Aabb {
            min: bounds.min.map(|x| x - 16.),
            max: bounds.max.map(|x| x + 16.),
        };
        let mut found = false;
        self.entities.visit_sections(&area, |other| {
            if !found && Entities::is_mob(other) {
                let mob = self.entities.mob(other);
                found = mob.type_id.name() == IRON
                    && mob.health > 0.
                    && crate::entity::intersects(&area, &mob.bbox());
            }
        });
        if found {
            self.entities.mob_mut(slot).remember_golem(600);
        }
    }

    pub(in crate::game) fn summon_defender(&mut self, slot: Slot, needed: usize) {
        let now = self.world.game_time();
        let centre = self.entities.mob(slot).pos;
        let ready = |m: &Mob| {
            m.health > 0.
                && m.villager().is_some_and(|v| {
                    v.memories
                        .last_slept
                        .is_some_and(|t| now.saturating_sub(t) < 24000)
                })
                && m.golem_memory() == 0
        };
        if !ready(self.entities.mob(slot)) {
            return;
        }
        let area = Aabb {
            min: centre.map(|x| x - 16.),
            max: centre.map(|x| x + 16.),
        };
        let mut nearby: SmallVec<[Slot; 8]> = SmallVec::new();
        let mut present = false;
        self.entities.visit_sections(&area, |s| {
            if !Entities::is_mob(s) {
                return;
            }
            let m = self.entities.mob(s);
            if m.type_id.name() == IRON
                && m.health > 0.
                && m.pos.iter().zip(centre).all(|(&a, b)| (a - b).abs() <= 16.)
            {
                present = true
            }
            if m.villager().is_some()
                && m.pos.iter().zip(centre).all(|(&a, b)| (a - b).abs() <= 10.)
            {
                nearby.push(s)
            }
        });
        if !present
            && nearby
                .iter()
                .filter(|&&s| ready(self.entities.mob(s)))
                .count()
                >= needed
        {
            let origin = block_at(centre);
            'search: for _ in 0..10 {
                let x = origin.x + self.rng.below(17) as i32 - 8;
                let z = origin.z + self.rng.below(17) as i32 - 8;
                for y in (origin.y - 6..=origin.y + 6).rev() {
                    let floor = self.world.block(BlockPos::new(x, y - 1, z));
                    let space = self.world.block(BlockPos::new(x, y, z));
                    if !space.data().is_air() && space.block() != block::WATER.block() {
                        continue;
                    }
                    if skip_golem_floor(floor) {
                        continue;
                    }
                    // Soul sand and mud support attachments but their collision
                    // shapes stop below the top of the block.
                    if !covers_face(floor.data().collision.boxes(), Direction::Up) {
                        break;
                    }
                    let pos = [f64::from(x) + 0.5, f64::from(y), f64::from(z) + 0.5];
                    let [cx, cy, cz] = pos;
                    let body = Aabb {
                        min: [cx - 0.7, cy, cz - 0.7],
                        max: [cx + 0.7, cy + 2.7, cz + 0.7],
                    };
                    if (1..3).all(|dy| {
                        self.world
                            .block(BlockPos::new(x, y + dy, z))
                            .allows_spawn_inside()
                    }) && self.living_targets(body).is_empty()
                    {
                        present = self.summon(IRON, pos, Compound::new()).is_ok();
                        if present {
                            break 'search;
                        }
                    }
                    break;
                }
            }
        }
        if present {
            for s in nearby {
                self.entities.mob_mut(s).remember_golem(600);
            }
        }
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::game::entity_chunks::tests::{TestWorld, join_probe, load, open_game};
    use glowberry_data::ItemId;

    pub(in crate::game::mobs) fn setup() -> (TestWorld, Game) {
        let dir = TestWorld(std::env::temp_dir().join(uuid::Uuid::new_v4().to_string()));
        let mut game = open_game(&dir.0);
        game.world.set_difficulty(Difficulty::Hard);
        game.world.set_day_time(18000);
        load(&mut game, ChunkPos { x: 0, z: 0 });
        (dir, game)
    }
    pub(in crate::game::mobs) fn reload(game: &mut Game, s: Slot) {
        let nbt = StoredEntity::Mob(game.entities.mob(s).clone())
            .into_nbt()
            .unwrap();
        let StoredEntity::Mob(mut copy) =
            StoredEntity::read_counting(nbt, game.world.mob_registry(), &mut Default::default())
                .unwrap()
        else {
            panic!("mob failed to load")
        };
        copy.id = game.entities.mob(s).id;
        *game.entities.mob_mut(s) = copy;
    }
    #[test]
    fn infection_and_cure_keep_the_custom_offer_across_reload() {
        let (_dir, mut game) = setup();
        let _rx = join_probe(&mut game, [8.5, -60., 8.5]);
        let player = game.players[0].uuid.as_u128();
        let at = [9.5, -60., 8.5];
        let source = game
            .summon("minecraft:zombie", at, Compound::new())
            .unwrap();
        let farmer = game.summon(villager::NAME, at, Compound::new()).unwrap();
        let v = game.entities.mob_mut(farmer).villager_mut().unwrap();
        v.set_profession("minecraft:farmer");
        v.add_level_offers(
            &mut game.world,
            &mut game.trade_draws,
            1,
            block_at(at),
            1,
            None,
        );
        v.level = 2;
        v.xp = 17;
        v.add_gossip(12, GossipKind::Trading, 4);
        let offers = v.offers.clone().unwrap();
        assert!(game.strike_living(source, Living::Mob(farmer), 100.));
        let infected = game
            .entities
            .mob_slots()
            .find(|&s| game.entities.mob(s).type_id.name() == zombie::INFECTED)
            .unwrap();
        assert!(!game.entities.mob(infected).excluded_from_spawn_caps());
        assert!(zombie::keeps_villager(game.entities.mob(infected)));
        game.entities.mob_mut(infected).flags.set_breaks_doors(true);
        let shovel = ItemStack::new(ItemId::from_name("minecraft:iron_shovel").unwrap(), 1, None);
        game.entities
            .mob_mut(infected)
            .equip_loot("mainhand", &shovel);
        let helmet = ItemStack::from_nbt(&crate::game::commands::probe_tag(
            r#"{id:"minecraft:iron_helmet",count:1,components:{"minecraft:enchantments":{"minecraft:binding_curse":1}}}"#,
        )).unwrap();
        game.entities.mob_mut(infected).equip_loot("head", &helmet);
        let apple = ItemStack::new(
            ItemId::from_name("minecraft:golden_apple").unwrap(),
            1,
            None,
        );
        // Refused without Weakness, which still counts as a click.
        assert!(game.village_interaction(0, infected, Hand::Main, &apple));
        let curing = |game: &Game| {
            let extra = game.entities.mob(infected).extra.as_ref();
            extra.is_some_and(|extra| extra.int("ConversionTime").is_some_and(|t| t > 0))
        };
        assert!(!curing(&game));
        game.add_effect(
            Living::Mob(infected),
            Effect::new(EffectId::named("minecraft:weakness").unwrap(), 100, 0, true),
        );
        assert!(game.village_interaction(0, infected, Hand::Main, &apple));
        assert!(curing(&game));
        let extra = Arc::make_mut(game.entities.mob_mut(infected).extra.as_mut().unwrap());
        assert!((3600..=6000).contains(&extra.int("ConversionTime").unwrap()));
        extra.insert("ConversionTime", 4);
        assert!(!game.tick_cure(infected));
        reload(&mut game, infected);
        for t in 1..=3 {
            assert_eq!(game.tick_cure(infected), t == 3);
        }
        assert!(game.players[0].progress.done(
            glowberry_data::advancements::find("minecraft:story/cure_zombie_villager").unwrap()
        ));
        let cured = game
            .entities
            .mob_slots()
            .find_map(|s| {
                let m = game.entities.mob(s);
                if m.health > 0. && m.villager().is_some() {
                    assert!(!m.flags.breaks_doors());
                    assert!(m.equipment("mainhand").is_empty());
                    m.villager()
                } else {
                    None
                }
            })
            .unwrap();
        assert_eq!(cured.inventory.clone().slots_mut()[3].item(), helmet.item());
        assert_eq!(cured.profession_name(), "minecraft:farmer");
        assert_eq!(
            (
                cured.xp,
                cured.level,
                cured.reputation(player),
                cured.reputation(12)
            ),
            (17, 2, 125, 4)
        );
        assert_eq!(cured.offers.as_ref().unwrap().len(), offers.len());
        for (a, b) in cured.offers.as_ref().unwrap().iter().zip(offers) {
            assert_eq!(
                (a.buy.item(), a.sell.item(), a.uses),
                (b.buy.item(), b.sell.item(), b.uses)
            );
        }
        let drops = game
            .entities
            .slots()
            .filter(|s| s.pool() == crate::entity::ITEMS)
            .map(|s| game.entities.item(s).stack.item())
            .collect::<Vec<_>>();
        assert_eq!(drops, [shovel.item()]);
        if let Ok(file) = std::env::var("GLOWBERRY_VILLAGE_MOBS_TRACE") {
            let trace = std::fs::read_to_string(file).unwrap();
            assert!(trace.lines().any(|l| l == "cure_award true"));
            assert!(
                trace
                    .lines()
                    .any(|l| l == "cure_drop minecraft:iron_shovel")
            );
        }
    }

    #[test]
    fn trader_drinks_and_removes_invisibility() {
        let (_dir, mut game) = setup();
        let s = game
            .summon(vanilla::mounts::WANDERER, [8.5, -60., 8.5], Compound::new())
            .unwrap();
        for (time, held, hidden) in [
            (18000, "minecraft:potion", true),
            (6000, "minecraft:milk_bucket", false),
        ] {
            game.world.set_day_time(time);
            game.world.step_time_and_weather();
            game.trader_drink(s);
            assert_eq!(
                game.entities.mob(s).equipment("mainhand").item().name(),
                held
            );
            for _ in 1..33 {
                assert_ne!(
                    game.entities.mob(s).effects.level("minecraft:invisibility") > 0,
                    hidden
                );
                game.trader_drink(s);
            }
            let m = game.entities.mob(s);
            assert!(m.equipment("mainhand").is_empty());
            assert_eq!(m.effects.level("minecraft:invisibility") > 0, hidden);
            if let Ok(file) = std::env::var("GLOWBERRY_VILLAGE_MOBS_TRACE") {
                let trace = std::fs::read_to_string(file).unwrap();
                assert!((32..=36).any(|ticks| {
                    let expected = format!("drink {time} {ticks} {hidden}");
                    trace.lines().any(|line| line == expected)
                }));
            }
        }
    }

    #[test]
    fn iron_golem_only_starts_chasing_after_the_wall_opens() {
        let (_dir, mut game) = setup();
        let _rx = join_probe(&mut game, [8.5, -60., 2.5]);
        let golem = game
            .summon(IRON, [4.5, -60., 8.5], Compound::new())
            .unwrap();
        let zombie = game
            .summon(
                "minecraft:zombie",
                [11.5, -60., 8.5],
                Compound::new().with("NoAI", 1i8),
            )
            .unwrap();
        for state in [block::GLASS, block::AIR] {
            for y in -60..=-57 {
                for z in 1..15 {
                    game.world.set_block(BlockPos::new(8, y, z), state);
                }
            }
            for _ in 0..20 {
                game.tick_entities();
            }
            let target = if state == block::AIR {
                game.entities.mob(zombie).id
            } else {
                0
            };
            assert_eq!(game.entities.mob(golem).goal_target, target);
        }
    }

    #[test]
    fn snow_golem_trail_and_volley() {
        let (_dir, mut game) = setup();
        let s = game
            .summon(SNOW, [8.5, -60., 8.5], Compound::new())
            .unwrap();
        game.summon("minecraft:zombie", [12.5, -60., 8.5], Compound::new())
            .unwrap();
        let mut fire = Vec::new();
        for t in 1..=100 {
            let before = game.entities.len();
            game.defender_goal(s);
            game.snow_trail(s);
            if game.entities.len() > before {
                assert_eq!(game.entities.at(before).pool(), crate::entity::SNOWBALLS);
                fire.push(t);
            }
        }
        let trail = game.world.block(BlockPos::new(8, -60, 8)) == block::SNOW;
        assert!(trail);
        assert!(fire.len() >= 3);
        if let Ok(file) = std::env::var("GLOWBERRY_VILLAGE_MOBS_TRACE") {
            let trace = std::fs::read_to_string(file).unwrap();
            let shots: Vec<i32> = trace
                .lines()
                .filter_map(|l| l.strip_prefix("snowball "))
                .map(|s| {
                    let (tick, snow) = s.split_once(' ').unwrap();
                    assert_eq!(trail, snow == "true");
                    tick.parse().unwrap()
                })
                .collect();
            assert!(shots.len() >= 2);
            for pair in fire.windows(2) {
                assert_eq!(pair[1] - pair[0], shots[1] - shots[0]);
            }
        }
    }

    #[test]
    fn replay_trader_movement() {
        let Ok(file) = std::env::var("GLOWBERRY_VILLAGE_MOBS_TRACE") else {
            return;
        };
        let trace = std::fs::read_to_string(file).unwrap();
        let (_dir, mut game) = setup();
        let home = [8.5, -60., 8.5];
        let trader = game
            .summon(
                vanilla::mounts::WANDERER,
                home,
                Compound::new().with("wander_target", vec![8, -60, 8]),
            )
            .unwrap();
        assert!(game.trader_goal(trader).is_none());
        assert!(trace.contains("wander true"));
        game.entities.mob_mut(trader).pos[0] = 14.5;
        assert_eq!(game.trader_goal(trader).unwrap().feet, home);
        assert!(trace.contains("return true"));
        game.entities.mob_mut(trader).pos = home;
        load(&mut game, ChunkPos { x: 1, z: 0 });
        for line in trace.lines() {
            let row = line.split_whitespace().collect::<Vec<_>>();
            if let ["avoid", name, distance, expected] = row.as_slice() {
                let pos = [home[0] + distance.parse::<f64>().unwrap(), home[1], home[2]];
                let threat = game.summon(name, pos, Compound::new()).unwrap();
                assert_eq!(
                    game.trader_goal(trader).is_some(),
                    *expected == "true",
                    "{line}"
                );
                game.entities.mob_mut(threat).health = 0.;
            }
        }
        let enemy = game
            .summon("minecraft:zombie", [11.5, -60., 8.5], Compound::new())
            .unwrap();
        assert!(game.trader_goal(trader).unwrap().feet[0] < home[0]);
        assert!(trace.contains("flee false true"));
        assert!(game.strike_living(enemy, Living::Mob(trader), 1.));
        game.entities.mob_mut(enemy).health = 0.;
        assert!(game.entities.mob(trader).panicking());
        assert!(game.trader_goal(trader).is_none());
        assert!(trace.contains("flee true true"));
    }

    #[test]
    fn replay_built_golems() {
        let Ok(file) = std::env::var("GLOWBERRY_VILLAGE_MOBS_TRACE") else {
            return;
        };
        use crate::block::{DirectionExt, relative};
        use glowberry_data::property::Direction::*;
        let (_dir, mut game) = setup();
        let _rx = join_probe(&mut game, [9.5, 84., 9.5]);
        let head = BlockPos::new(8, 85, 8);
        let mut checked = 0;
        for line in std::fs::read_to_string(file).unwrap().lines() {
            let row = line.split_whitespace().collect::<Vec<_>>();
            match row.as_slice() {
                ["built", name, dir, x, y, z, clear, earned] => {
                    let down = match *dir {
                        "down" => Down,
                        "up" => Up,
                        "north" => North,
                        "south" => South,
                        "east" => East,
                        "west" => West,
                        _ => panic!("{line}"),
                    };
                    let body = relative(head, down);
                    let feet = relative(body, down);
                    let material = if *name == SNOW {
                        block::SNOW_BLOCK
                    } else {
                        block::IRON_BLOCK
                    };
                    let mut parts = vec![body, feet];
                    if *name == IRON {
                        let arm = if matches!(down, East | West) {
                            Up
                        } else {
                            East
                        };
                        parts.extend([relative(body, arm), relative(body, arm.opposite())]);
                    }
                    for &p in &parts {
                        game.world.set_block(p, material);
                    }
                    game.world.set_block(head, block::CARVED_PUMPKIN);
                    parts.push(head);
                    let before = game.entities.len();
                    game.build_defender(head);
                    let mob = game.entities.mob(game.entities.at(before));
                    assert_eq!(mob.type_id.name(), *name);
                    assert_eq!(mob.pos, [x, y, z].map(|s| s.parse::<f64>().unwrap()));
                    assert_eq!(
                        parts.iter().all(|&p| game.world.block(p) == block::AIR),
                        *clear == "true"
                    );
                    assert_eq!(
                        game.players[0].progress.done(
                            glowberry_data::advancements::find(
                                "minecraft:adventure/summon_iron_golem"
                            )
                            .unwrap()
                        ),
                        *earned == "true",
                        "{line}"
                    );
                }
                ["lift", dy, events] => {
                    assert!(events.contains("entity.iron_golem.attack"));
                    game.players[0].game_mode = GameMode::Survival;
                    game.players[0].spawn_protection = 0;
                    game.players[0].on_ground = false;
                    let g = game.summon(IRON, [8.5, 84., 8.5], Compound::new()).unwrap();
                    game.entities.mob_mut(g).goal_target = game.players[0].entity_id;
                    game.defender_goal(g);
                    assert!(
                        (game.players[0].motion.velocity()[1] - dy.parse::<f64>().unwrap()).abs()
                            < 0.0001
                    );
                }
                ["trail", name, covered] => {
                    let floor = match *name {
                        "minecraft:glass" => block::GLASS,
                        "minecraft:oak_leaves" => block::OAK_LEAVES,
                        "minecraft:ice" => block::ICE,
                        _ => panic!("{line}"),
                    };
                    game.world.set_block(relative(head, Down), floor);
                    game.world.set_block(head, block::AIR);
                    let g = game
                        .summon(SNOW, [8.5, 85., 8.5], Compound::new().with("NoAI", true))
                        .unwrap();
                    game.snow_trail(g);
                    assert_eq!(
                        game.world.block(head) == block::SNOW,
                        *covered == "true",
                        "{line}"
                    );
                }
                ["melt", hp] => {
                    game.enter(crate::world::Dimension::Nether);
                    let g = game
                        .summon(SNOW, [8.5, 120., 8.5], Compound::new().with("NoAI", true))
                        .unwrap();
                    game.snow_trail(g);
                    assert_eq!(game.entities.mob(g).health, hp.parse::<f32>().unwrap());
                }
                _ => continue,
            }
            checked += 1;
        }
        assert_eq!(checked, 17);
    }

    #[test]
    fn replay_defender_plots() {
        let Ok(file) = std::env::var("GLOWBERRY_VILLAGE_MOBS_TRACE") else {
            return;
        };
        let at = [8.5, -60., 8.5];
        let mut checked = 0;
        let trace = std::fs::read_to_string(file).unwrap();
        for line in trace.lines() {
            let row = line.split_whitespace().collect::<Vec<_>>();
            match row.as_slice() {
                ["ground", name, count, pits] => {
                    let (_dir, mut game) = setup();
                    for (x, z) in [(0, 1), (1, 0), (1, 1)] {
                        load(&mut game, ChunkPos { x, z });
                    }
                    let floor = match *name {
                        "glass" => block::GLASS,
                        "glowstone" => block::GLOWSTONE,
                        "smooth_stone_slab" => block::SMOOTH_STONE_SLAB,
                        "sea_lantern" => block::SEA_LANTERN,
                        "stone" | "pits" | "hill" | "glass_roof" | "leaf_roof" => block::STONE,
                        "magma_block" => block::MAGMA_BLOCK,
                        "ochre_froglight" => block::OCHRE_FROGLIGHT,
                        "barrier" => block::BARRIER,
                        "tnt" => block::TNT,
                        "soul_sand" => block::SOUL_SAND,
                        "mud" => block::MUD,
                        "top_stairs" => block::OAK_STAIRS.with_str("half", "top").unwrap(),
                        _ => panic!("{line}"),
                    };
                    for x in 0..=16 {
                        for z in 0..=16 {
                            let top = match *name {
                                "pits" if x % 2 == 0 && z % 2 == 0 => -62,
                                "hill" => -61 + x / 3,
                                _ => -61,
                            };
                            for y in -62..=-55 {
                                game.world.set_block(
                                    BlockPos::new(x, y, z),
                                    match (*name, y) {
                                        ("glass_roof", -56) => block::GLASS,
                                        ("leaf_roof", -56) => block::OAK_LEAVES
                                            .with_str("persistent", "true")
                                            .unwrap(),
                                        _ if y <= top => floor,
                                        _ => block::AIR,
                                    },
                                );
                            }
                        }
                    }
                    let mut found = 0;
                    let mut low = 0;
                    for _ in 0..40 {
                        let v = game.summon(villager::NAME, at, Compound::new()).unwrap();
                        game.entities
                            .mob_mut(v)
                            .villager_mut()
                            .unwrap()
                            .memories
                            .last_slept = Some(0);
                        game.summon_defender(v, 1);
                        let guard = game.entities.mob_slots().find(|&s| {
                            let m = game.entities.mob(s);
                            m.health > 0. && m.type_id.name() == IRON
                        });
                        if let Some(g) = guard {
                            let mob = game.entities.mob_mut(g);
                            found += 1;
                            low += usize::from(
                                mob.pos[1] < if name.ends_with("_roof") { -56. } else { -60. },
                            );
                            if *name == "hill" {
                                assert_eq!(mob.pos[1] as i32, -60 + mob.pos[0] as i32 / 3);
                            }
                            mob.health = 0.;
                        }
                        game.entities.mob_mut(v).health = 0.;
                    }
                    assert_eq!(found, count.parse::<i32>().unwrap(), "{line}");
                    if name.ends_with("_roof") {
                        assert_eq!(low, pits.parse::<usize>().unwrap(), "{line}");
                    } else {
                        assert_eq!(low > 0, *pits != "0", "{line}");
                    }
                }
                [mode @ ("defend" | "hunt"), distance, expected] => {
                    let (_dir, mut game) = setup();
                    let g = game.summon(IRON, at, Compound::new()).unwrap();
                    let target = [8.5 + distance.parse::<f64>().unwrap(), -60., 8.5];
                    let id = if *mode == "defend" {
                        let _rx = join_probe(&mut game, target);
                        game.players[0].game_mode = GameMode::Survival;
                        let v = game
                            .summon(villager::NAME, [7.5, -60., 8.5], Compound::new())
                            .unwrap();
                        game.entities.mob_mut(v).villager_mut().unwrap().add_gossip(
                            game.players[0].uuid.as_u128(),
                            GossipKind::MajorNegative,
                            100,
                        );
                        game.players[0].entity_id
                    } else {
                        let z = game
                            .summon("minecraft:zombie", target, Compound::new())
                            .unwrap();
                        game.entities.mob(z).id
                    };
                    game.defender_goal(g);
                    assert_eq!(
                        game.entities.mob(g).goal_target == id,
                        *expected == "true",
                        "{line}"
                    );
                }
                ["aim", x, y, z] => {
                    let (_dir, mut game) = setup();
                    let g = game.summon(SNOW, at, Compound::new()).unwrap();
                    let victim = game
                        .summon("minecraft:zombie", [14.5, -60., 8.5], Compound::new())
                        .unwrap();
                    let mut mean = [0.; 3];
                    for _ in 0..400 {
                        game.entities.mob_mut(g).state[1] = 0;
                        game.entities.mob_mut(g).goal_target = game.entities.mob(victim).id;
                        let index = game.entities.len();
                        game.defender_goal(g);
                        let ball = game.entities.fireball(game.entities.at(index));
                        for (sum, v) in mean.iter_mut().zip(ball.velocity) {
                            *sum += v / 400.;
                        }
                    }
                    for (v, want) in mean.into_iter().zip([x, y, z]) {
                        assert!(
                            (v - want.parse::<f64>().unwrap()).abs() < 0.04,
                            "{line} got {mean:?}"
                        );
                    }
                }
                _ => continue,
            }
            checked += 1;
        }
        assert_eq!(checked, 25);
    }

    #[test]
    fn replay_infected_spawns() {
        let Ok(file) = std::env::var("GLOWBERRY_VILLAGE_MOBS_TRACE") else {
            return;
        };
        let mut checked = 0;
        for line in std::fs::read_to_string(file).unwrap().lines() {
            let row = line.split_whitespace().collect::<Vec<_>>();
            let ["infected_spawn", name, reason, kind, jobs] = row.as_slice() else {
                continue;
            };
            let (_dir, mut game) = setup();
            let biome = SyncedRegistry::get("minecraft:worldgen/biome")
                .unwrap()
                .id_of(&format!("minecraft:{name}"))
                .unwrap() as u16;
            game.world.add_test_chunk(ChunkPos { x: 1, z: 0 }, biome);
            let mut seen = std::collections::BTreeSet::new();
            let at = [24.5, 80., 8.5];
            let mut rng = glowberry_features::random::FeatureRandom::new(42);
            for i in 0..256 {
                let slot = if *reason == "NATURAL" {
                    let registry = game.world.mob_registry();
                    let ty = registry
                        .get(EntityTypeId::from_name(zombie::INFECTED).unwrap())
                        .unwrap();
                    let mut mob = Mob::new(ty, i + 1, at);
                    mob.id = game.next_entity_id;
                    game.next_entity_id += 1;
                    mob.set_generated(
                        &glowberry_data::spawns::Spot::of(biome),
                        0,
                        Difficulty::Hard,
                        &mut rng,
                    );
                    game.entities.add_mob(mob, registry)
                } else {
                    game.summon_command(zombie::INFECTED, at, None).unwrap()
                };
                let mob = game.entities.mob(slot);
                assert!(mob.extra.as_ref().is_none_or(|n| n.contains("equipment")));
                let mut saved = Compound::new();
                mob.ty.hooks.write_fields.unwrap()(mob, &mut saved);
                let data = saved.compound("VillagerData").unwrap();
                assert_eq!(saved.bool("VillagerDataFinalized"), Some(true));
                assert_eq!(data.str("type"), Some(*kind));
                let job = data.str("profession").unwrap().to_owned();
                seen.insert(job.clone());
                if i == 0 {
                    reload(&mut game, slot);
                    let mob = game.entities.mob_mut(slot);
                    assert!(!mob.excluded_from_spawn_caps());
                    assert!(mob.extra.is_none());
                    Arc::make_mut(mob.extra.get_or_insert_with(Default::default))
                        .insert("ConversionTime", 1);
                    assert!(!mob.excluded_from_spawn_caps());
                    assert!(zombie::keeps_villager(mob));
                    let id = game.next_entity_id;
                    assert!(game.tick_cure(slot));
                    let v = game
                        .entities
                        .mob(game.entities.by_id(id).unwrap())
                        .villager()
                        .unwrap();
                    assert_eq!((v.kind_name(), v.profession_name()), (*kind, job.as_str()));
                }
            }
            assert_eq!(
                seen.into_iter().collect::<Vec<_>>().join(","),
                *jobs,
                "{line}"
            );
            checked += 1;
        }
        assert_eq!(checked, 14);
    }

    #[test]
    fn replay_village_mobs() {
        let Ok(file) = std::env::var("GLOWBERRY_VILLAGE_MOBS_TRACE") else {
            return;
        };
        let (_dir, mut game) = setup();
        let at = [9.5, -60., 8.5];
        let _rx = join_probe(&mut game, [8.5, -60., 8.5]);
        let trader = game
            .summon(
                vanilla::mounts::WANDERER,
                at,
                Compound::new().with("DespawnDelay", 4),
            )
            .unwrap();
        let id = game.entities.mob(trader).id;
        let mut checked = 0;
        for line in std::fs::read_to_string(&file).unwrap().lines() {
            let row = line.split_ascii_whitespace().collect::<Vec<_>>();
            match row.as_slice() {
                ["infection", difficulty, count] => {
                    game.world.set_difficulty(
                        Difficulty::parse(&difficulty.to_ascii_lowercase()).unwrap(),
                    );
                    let z = game
                        .summon("minecraft:zombie", at, Compound::new())
                        .unwrap();
                    let mut hits = 0i32;
                    for _ in 0..32 {
                        let v = game.summon(villager::NAME, at, Compound::new()).unwrap();
                        hits += i32::from(game.infect_villager(v, game.entities.mob(z).id));
                    }
                    let tolerance = if *difficulty == "NORMAL" { 12 } else { 0 };
                    assert!(
                        hits.abs_diff(count.parse().unwrap()) <= tolerance,
                        "{line} got {hits}"
                    );
                }
                ["gather", panic, count, first] => {
                    let (_plot, mut plot) = setup();
                    let mut group = Vec::new();
                    for i in 0..count.parse::<usize>().unwrap() {
                        let at = [7. + i as f64, -60., 8.];
                        let s = plot.summon(villager::NAME, at, Compound::new()).unwrap();
                        plot.entities
                            .mob_mut(s)
                            .villager_mut()
                            .unwrap()
                            .memories
                            .last_slept = Some(0);
                        group.push(s);
                    }
                    let needed = if *panic == "true" { 3 } else { 5 };
                    plot.summon_defender(group[0], needed);
                    let found = plot
                        .entities
                        .mob_slots()
                        .any(|s| plot.entities.mob(s).type_id.name() == IRON);
                    assert_eq!(found, *first != "-1", "{line}");
                    if found {
                        reload(&mut plot, group[0]);
                        assert_eq!(plot.entities.mob(group[0]).golem_memory(), 600);
                    }
                }
                ["repair", health, _] => {
                    let iron = game
                        .summon(IRON, at, Compound::new().with("Health", 40f32))
                        .unwrap();
                    let item =
                        ItemStack::new(ItemId::from_name("minecraft:iron_ingot").unwrap(), 2, None);
                    assert!(game.village_interaction(0, iron, Hand::Main, &item));
                    assert_eq!(
                        game.entities.mob(iron).health,
                        health.parse::<f32>().unwrap()
                    );
                }
                ["stock", filename] => {
                    assert!(game.use_villager(0, trader, true));
                    let expected = glowberry_nbt::read_disk_compound(
                        std::fs::File::open(std::path::Path::new(&file).with_file_name(filename))
                            .unwrap(),
                        glowberry_nbt::Limits::network(),
                    )
                    .unwrap();
                    let actual = StoredEntity::Mob(game.entities.mob(trader).clone())
                        .into_nbt()
                        .unwrap();
                    assert_eq!(actual.compound("Offers"), Some(&expected));
                    game.close_open_container(0, false);
                }
                ["trader", tick, delay] => {
                    if *tick == "3" {
                        reload(&mut game, trader)
                    }
                    game.tick_entities();
                    let left = game
                        .entities
                        .by_id(id)
                        .filter(|&s| !game.entities.removed(s))
                        .and_then(|s| game.entities.mob(s).extra.as_ref()?.int("DespawnDelay"))
                        .unwrap_or(-1);
                    assert_eq!(left, delay.parse::<i32>().unwrap(), "{line}");
                }
                _ => continue,
            }
            checked += 1;
        }
        assert_eq!(checked, 14);
    }
}
