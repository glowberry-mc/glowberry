use super::*;
use crate::effects::{Effect, EffectId};
use crate::game::effects::Living;
use crate::game::tables::Stage;
use Companion::{Cat, Ocelot, Parrot, Wolf};
use glowberry_data::SoundEventId;
use vanilla::companions::*;

impl Game {
    pub(super) fn use_companion(
        &mut self,
        index: usize,
        slot: Slot,
        hand: Hand,
        kind: Companion,
    ) -> bool {
        let mob = self.entities.mob(slot);
        let player = &self.players[index];
        let off = hand == Hand::Off;
        let stack = if off {
            player.inventory.off_hand()
        } else {
            player.inventory.main_hand()
        };
        let item = stack.item();
        let food = mob.ty.is_food(item);
        let uuid = player.uuid;
        let id = mob.id;
        let pos = mob.pos;
        let keeper = owner(mob);
        let mut consume = true;
        if kind == Parrot && tags::item::PARROT_POISONOUS_FOOD.contains(item.0) {
            let attacker = (player.entity_id, player.position);
            self.add_effect_from(
                Living::Mob(slot),
                Effect::new(EffectId::named("minecraft:poison").unwrap(), 900, 0, true),
                Some(attacker.0),
            );
            self.damage_mob(
                slot,
                f32::MAX,
                "minecraft:player_attack",
                Some(attacker),
                0,
                true,
            );
        } else if keeper.is_none() && (kind != Ocelot || mob.state[0] & TRUST == 0) {
            let chance = match kind {
                Wolf if item.name() == "minecraft:bone"
                    && crate::entity::mob::anger(mob).is_none() =>
                {
                    3
                }
                Parrot if food => 10,
                Cat if food => 3,
                Ocelot
                    if food && distance_squared(pos, player.position) < 9. && mob.state[2] != 0 =>
                {
                    3
                }
                _ => return false,
            };
            let success = self.rng.below(chance) == 0;
            if success {
                let mob = self.entities.mob_mut(slot);
                if kind == Ocelot {
                    mob.state[0] |= TRUST;
                } else {
                    tame(mob, uuid);
                    if kind != Parrot {
                        mob.state[0] |= SIT;
                    }
                }
                mob.reset_navigation();
                mob.sync.dirty = true;
            }
            self.broadcast_entity(
                id,
                encode(&play::EntityEvent {
                    entity_id: id,
                    event: match (kind, success) {
                        (Ocelot, true) => 41,
                        (Ocelot, false) => 40,
                        (_, true) => 7,
                        (_, false) => 6,
                    },
                }),
            );
        } else if food && kind != Parrot {
            if kind == Ocelot || mob.health >= mob.max_health() {
                return false;
            }
            let amount = super::super::food::meal(stack)
                .and_then(|m| m.food)
                .map_or(1, |f| f.nutrition);
            let mob = self.entities.mob_mut(slot);
            mob.health = (mob.health + amount as f32 * if kind == Wolf { 2. } else { 1. })
                .min(mob.max_health());
            mob.sync.dirty = true;
        } else if keeper != Some(uuid) {
            return false;
        } else if ((kind == Cat && tags::item::CAT_COLLAR_DYES.contains(item.0))
            || (kind == Wolf && tags::item::WOLF_COLLAR_DYES.contains(item.0)))
            && let Some(colour) = crate::dyes::colour(stack)
            && colour as u8 != mob.state[1]
        {
            let mob = self.entities.mob_mut(slot);
            mob.state[1] = colour as u8;
            mob.sync.dirty = true;
        } else if kind == Wolf
            && crate::inventory::equipment_slot(stack) == Some(glowberry_data::EquipmentSlot::Body)
            && let Some(gear) = crate::inventory::equipment::wearable(stack, mob.type_id)
                .filter(|gear| item.name() == "minecraft:wolf_armor" || gear.equip_on_interact)
            && mob.age >= 0
            && mob.equipment("body").is_empty()
        {
            let armour = stack.with_count(1);
            self.entities.mob_mut(slot).equip_loot("body", &armour);
            self.body_equipped(slot, armour, gear.sound);
        } else if kind == Wolf
            && mob.state[0] & SIT != 0
            && tags::item::REPAIRS_WOLF_ARMOR.contains(item.0)
            && let armour = mob.equipment("body")
            && let Some(max) = armour.item().max_damage()
            && let Some(wear) = armour.integer_component("minecraft:damage", Some(0))
            && wear > 0
        {
            let key = ComponentType::from_name("minecraft:damage").unwrap();
            let remaining = (wear - i32::from(max) / 8).max(0);
            self.set_wolf_armour(
                slot,
                armour.with_component(key, Some(Component::Integer(remaining))),
            );
        } else if kind == Ocelot || kind == Parrot && !mob.on_ground {
            // One never sits, the other can't in the air.
            return false;
        } else {
            let mob = self.entities.mob_mut(slot);
            mob.state[0] ^= SIT;
            mob.reset_navigation();
            mob.sync.dirty = true;
            consume = false;
        }
        if consume {
            self.players[index].statistics.used(item);
            self.spend_food(index, off, item);
        }
        true
    }

    pub(super) fn wear_wolf_armour(&mut self, slot: Slot, cost: u16) -> bool {
        let armour = self.entities.mob(slot).equipment("body");
        if armour.has_unit_component("minecraft:unbreakable") {
            return true;
        }
        let Some(max) = armour.integer_component(
            "minecraft:max_damage",
            armour.item().max_damage().map(i32::from),
        ) else {
            return true;
        };
        let damage = armour
            .integer_component("minecraft:damage", Some(0))
            .unwrap_or(0)
            .saturating_add(enchanting::durability(&armour, cost, &mut self.rng));
        let key = ComponentType::from_name("minecraft:damage").unwrap();
        let worn = if damage >= max {
            ItemStack::EMPTY
        } else {
            armour.with_component(key, Some(Component::Integer(damage)))
        };
        let broken = worn.is_empty();
        self.set_wolf_armour(slot, worn);
        if broken {
            let entity_id = self.entities.mob(slot).id;
            let event = encode(&play::EntityEvent {
                entity_id,
                event: 65,
            });
            self.broadcast_entity(entity_id, event);
        }
        !broken
    }

    fn set_wolf_armour(&mut self, slot: Slot, stack: ItemStack) {
        let mob = self.entities.mob_mut(slot);
        let id = mob.id;
        if stack.is_empty() {
            mob.unequip("body");
            mob.effects.break_gear("body");
        } else {
            mob.equip_loot("body", &stack);
        }
        self.broadcast_entity(
            id,
            encode(&play::SetEquipment {
                entity_id: id,
                slots: &[(6, stack)],
            }),
        );
    }

    pub(crate) fn dry_wolf(&mut self, slot: Slot) {
        let mob = self.entities.mob_mut(slot);
        if mob.health <= 0. || mob.no_ai {
            return;
        }
        let pos = mob.pos;
        let Some(event) = shake(mob, self.world.rains_at(crate::entity::mob::block_at(pos))) else {
            return;
        };
        let (id, silent) = (mob.id, mob.flags.silent());
        self.broadcast_entity(
            id,
            encode(&play::EntityEvent {
                entity_id: id,
                event,
            }),
        );
        if event == 8 {
            if !silent {
                let pitch = (self.rng.next_f32() - self.rng.next_f32()) * 0.2 + 1.;
                self.entity_sound("minecraft:entity.wolf.shake", pos, 0.4, pitch);
            }
            self.mob_event(slot, glowberry_data::game_event::ENTITY_ACTION, pos);
        }
    }

    pub(crate) fn avoid_wolves(&mut self, slot: Slot, target: Option<Target>) -> Option<Target> {
        let mob = self.entities.mob(slot);
        if mob.no_ai || mob.health <= 0. || mob.vehicle != 0 {
            return target;
        }
        // Keep the escape route even after leaving the wolf's sight.
        if let Some(end) = mob.visiting() {
            return Some(away(end, 1.3, 0.));
        }
        if !mob.goal_update()
            || (!mob.on_ground && !crate::entity::physics::in_water(&self.world, mob.pos))
        {
            return target;
        }
        let wolf = self.nearby_companion(mob.pos, 6., |other| {
            other.ty.hooks.companion() == Some(Wolf)
                && hostile::sees(mob, hostile::mob_eyes(other), &self.world)
        });
        wolf.and_then(|s| self.escape_from(slot, self.entities.mob(s).pos, 0))
            .map(|end| away(end, 1.3, 0.))
            .or(target)
    }

    pub(super) fn companion_goal(&mut self, slot: Slot, target: Option<Target>) -> Option<Target> {
        let mob = self.entities.mob(slot);
        // A leap ends on the first goal update back on the ground. Water or a
        // seat cuts it short, whatever became of the prey.
        if mob.ty.hooks.companion() == Some(Wolf)
            && mob.state[3] == LEAPING
            && (mob.vehicle != 0
                || mob.on_ground && mob.goal_update()
                || mob.travel_fluid(&self.world).is_some())
        {
            self.entities.mob_mut(slot).state[3] = 0;
        }
        let mob = self.entities.mob(slot);
        if mob.no_ai || mob.health <= 0. || mob.vehicle != 0 {
            if mob.ty.hooks.tame_prey.is_some() {
                let mob = self.entities.mob_mut(slot);
                set_hunted_prey(mob, 0);
                set_waiting(mob, false);
            }
            return target;
        }
        let pos = mob.pos;
        if let Some((range, threat)) = mob.ty.hooks.avoids {
            // It only looks round when it makes up its mind, and runs on in between.
            if !mob.goal_update() {
                return mob.visiting().map(|end| away(end, 1.3, 1.)).or(target);
            }
            return self
                .nearby_companion(pos, range, |other| {
                    threat(other) && hostile::sees(mob, hostile::mob_eyes(other), &self.world)
                })
                .map(|s| flee(pos, self.entities.mob(s).pos, 1.3))
                .or(target);
        }
        let Some(kind) = mob.ty.hooks.companion() else {
            return target;
        };
        let keeper = owner(mob);
        let player = keeper.and_then(|uuid| self.players.iter().position(|p| p.uuid == uuid));
        let prey = if let (Some(hunts), Some(_)) = (mob.ty.hooks.tame_prey, keeper) {
            // Picking a target is independent of whether the wolf can move.
            let waiting =
                mob.on_ground && player.is_none() && mob.travel_fluid(&self.world).is_none();
            let adult = mob.age >= 0 && !mob.panicking();
            set_waiting(self.entities.mob_mut(slot), waiting);
            if adult {
                self.hunt_prey(slot, hunts)
            } else {
                None
            }
        } else {
            None
        };
        let mob = self.entities.mob(slot);
        if sitting(mob) {
            return Some(hold(pos));
        }
        if kind == Wolf && keeper.is_none() {
            // Keep the same destination between goal updates, including for a weak llama.
            if mob.state[4] != 0
                && let Some(end) = mob.path_target()
            {
                return Some(away(end, 1.3, 2.5));
            }
            if mob.goal_update()
                && let Some(llama) = self.nearby_companion(pos, 24., |m| {
                    m.ty.hooks.mount.is_some_and(vanilla::mounts::Kind::llama)
                })
                && u32::from(self.entities.mob(llama).state[1]) >= self.rng.below(5)
            {
                self.entities.mob_mut(slot).state[4] = 1;
                return Some(flee(pos, self.entities.mob(llama).pos, 1.3));
            }
            self.entities.mob_mut(slot).state[4] = 0;
        }
        if kind == Wolf
            && let Some(goal) = self.wolf_target(slot)
        {
            return Some(goal);
        }
        let mob = self.entities.mob(slot);
        if keeper.is_none() {
            if matches!(kind, Cat | Ocelot) && mob.state[0] & TRUST == 0 {
                let tempted = target.is_some_and(|t| matches!(t.pursuit, Some(Pursuit::Tempt)));
                self.entities.mob_mut(slot).state[2] = u8::from(tempted);
                if tempted {
                    return target;
                }
                let range = 16.;
                if let Some(p) = self
                    .players
                    .iter()
                    .filter(|p| hostile::attackable(p))
                    .filter(|p| distance_squared(pos, p.position) < range * range)
                    .min_by(|a, b| {
                        distance_squared(pos, a.position)
                            .total_cmp(&distance_squared(pos, b.position))
                    })
                {
                    return Some(flee(pos, p.position, 1.3));
                }
            }
            let mob = self.entities.mob(slot);
            if let Some(hunts) = mob.ty.hooks.prey
                && mob.age >= 0
                && !mob.panicking()
                && let Some(victim) =
                    self.nearby_companion(pos, mob.follow_range(), |m| hunts(m, &self.world))
            {
                return Some(self.companion_attack(
                    slot,
                    Living::Mob(victim),
                    if kind == Wolf { 4. } else { 3. },
                ));
            }
            return target;
        }
        if matches!(
            target.and_then(|t| t.pursuit),
            Some(Pursuit::Breed | Pursuit::Parent)
        ) {
            return target;
        }
        // The lead still directs movement, but permits a bite within reach.
        if let Some(prey) = prey {
            self.entities.mob_mut(slot).state[2] = 0;
            return Some(self.companion_attack(slot, Living::Mob(prey), 4.));
        }
        if mob.flags.leashed() {
            return target;
        }
        let Some(player) = player
            .map(|i| &self.players[i])
            .filter(|p| p.game_mode != GameMode::Spectator && !p.vitals.is_dead())
        else {
            self.entities.mob_mut(slot).state[2] = 0;
            return target;
        };
        let to = player.position;
        let d = distance_squared(pos, to);
        let bed = kind == Cat && player.sleep.bed.is_some();
        let close = if bed || kind == Parrot { 0.5 } else { 2. };
        let follow = d > close * close
            && (bed || mob.state[2] != 0 || d >= if kind == Parrot { 25. } else { 100. });
        let [width, height, _] = mob.dimensions();
        self.entities.mob_mut(slot).state[2] = u8::from(follow);
        if !follow {
            return target;
        }
        if d >= 144. {
            for _ in 0..10 {
                let dx = self.rng.between(-3, 3);
                let dz = self.rng.between(-3, 3);
                if dx.abs() < 2 && dz.abs() < 2 {
                    continue;
                }
                let candidate = [
                    to[0].floor() + dx as f64 + 0.5,
                    to[1].floor() + 2.,
                    to[2].floor() + dz as f64 + 0.5,
                ];
                if let Some(at) = self.teleport_landing(
                    candidate,
                    width,
                    height,
                    (kind == Cat).then_some(tags::block::CAT_DOES_NOT_TELEPORT_TO),
                ) && (at[1] - to[1]).abs() <= 1.
                {
                    let mob = self.entities.mob_mut(slot);
                    mob.pos = at;
                    mob.sync.mark_urgent();
                    mob.reset_navigation();
                    self.entities.refile(slot, pos);
                    return Some(hold(at));
                }
            }
        }
        Some(Target {
            feet: to,
            eyes: None,
            pursuit: Some(Pursuit::Visit {
                speed: 1.,
                close: close as f32,
            }),
        })
    }

    /// A tame companion needs sight to choose prey. After that it tracks
    /// the same mob by id until it dies, disappears or leaves follow range.
    fn hunt_prey(&mut self, slot: Slot, hunts: fn(&Mob) -> bool) -> Option<Slot> {
        let mob = self.entities.mob(slot);
        let id = hunted_prey(mob);
        if id != 0 {
            if let Some(prey) = self
                .entities
                .by_id(id)
                .filter(|s| s.is_mob() && !self.entities.removed(*s))
            {
                let other = self.entities.mob(prey);
                if other.health > 0.
                    && (!mob.goal_update()
                        || distance_squared(mob.pos, other.pos) <= mob.follow_range().powi(2))
                {
                    return Some(prey);
                }
            }
            let mob = self.entities.mob_mut(slot);
            set_hunted_prey(mob, 0);
            mob.reset_navigation();
            return None;
        }
        if !mob.goal_update() || self.rng.below(5) != 0 {
            return None;
        }
        let range = mob.follow_range();
        let mut candidates = SmallVec::<[(f64, Slot); 4]>::new();
        self.entities.visit_sections(
            &Aabb {
                min: mob.pos.map(|x| x - range),
                max: mob.pos.map(|x| x + range),
            },
            |s| {
                if s.is_mob() {
                    let prey = self.entities.mob(s);
                    let d = distance_squared(mob.pos, prey.pos);
                    if d <= range * range && prey.health > 0. && hunts(prey) {
                        candidates.push((d, s));
                    }
                }
            },
        );
        candidates.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
        let (_, prey) = candidates.into_iter().find(|&(_, s)| {
            hostile::sees(mob, hostile::mob_eyes(self.entities.mob(s)), &self.world)
        })?;
        let id = self.entities.mob(prey).id;
        set_hunted_prey(self.entities.mob_mut(slot), id);
        Some(prey)
    }

    pub(super) fn nearby_companion(
        &self,
        pos: [f64; 3],
        range: f64,
        accept: impl Fn(&Mob) -> bool,
    ) -> Option<Slot> {
        let mut best = None;
        let mut distance = range * range;
        self.entities.visit_sections(
            &Aabb {
                min: pos.map(|x| x - range),
                max: pos.map(|x| x + range),
            },
            |slot| {
                if slot.is_mob() {
                    let mob = self.entities.mob(slot);
                    let d = distance_squared(pos, mob.pos);
                    if d < distance && mob.health > 0. && accept(mob) {
                        best = Some(slot);
                        distance = d;
                    }
                }
            },
        );
        best
    }
}

fn set_waiting(mob: &mut Mob, waiting: bool) {
    if (mob.state[0] & WAITING != 0) != waiting {
        mob.state[0] ^= WAITING;
        mob.sync.dirty = true;
    }
}

fn hold(feet: [f64; 3]) -> Target {
    Target {
        feet,
        eyes: None,
        pursuit: Some(Pursuit::Hold),
    }
}

/// Runs on to where a route it already has ends.
fn away(end: BlockPos, speed: f32, close: f32) -> Target {
    Target {
        feet: [
            f64::from(end.x) + 0.5,
            f64::from(end.y),
            f64::from(end.z) + 0.5,
        ],
        eyes: None,
        pursuit: Some(Pursuit::Visit { speed, close }),
    }
}

pub(super) fn flee([x, y, z]: [f64; 3], from: [f64; 3], speed: f32) -> Target {
    let scale = 8. / (x - from[0]).hypot(z - from[2]).max(0.1);
    Target {
        feet: [x + (x - from[0]) * scale, y, z + (z - from[2]) * scale],
        eyes: None,
        pursuit: Some(Pursuit::Visit { speed, close: 1. }),
    }
}

impl Game {
    pub(crate) fn wolf_hurt_by(&mut self, slot: Slot, player: usize) {
        let mob = self.entities.mob_mut(slot);
        if mob.state[0] & SIT != 0 {
            mob.state[0] &= !SIT;
            mob.reset_navigation();
            mob.sync.dirty = true;
        }
        self.queue_neutral_anger(slot, player);
    }

    pub(crate) fn alert_wolf_pack(&mut self, slot: Slot, index: usize) {
        let victim = self.entities.mob(slot);
        let pos = victim.pos;
        let victim_owner = owner(victim);
        let mut pack_members = SmallVec::<[Slot; 4]>::new();
        self.entities.visit_sections(
            &Aabb {
                min: pos.map(|x| x - 16.),
                max: pos.map(|x| x + 16.),
            },
            |s| {
                if s == slot || !s.is_mob() {
                    return;
                }
                let mob = self.entities.mob(s);
                if mob.ty.hooks.companion() == Some(Wolf)
                    && !mob.no_ai
                    && !self.neutral_mate_busy(mob)
                    && owner(mob) == victim_owner
                {
                    pack_members.push(s);
                }
            },
        );
        for s in pack_members {
            self.alert_neutral_mate(s, index);
        }
    }

    pub(super) fn alert_wolves(&mut self, slot: Slot, index: usize) {
        let victim = self.entities.mob(slot);
        let pos = victim.pos;
        let player = &self.players[index];
        if matches!(
            victim.type_id.name(),
            "minecraft:creeper" | "minecraft:ghast"
        ) || owner(victim) == Some(player.uuid)
        {
            return;
        }
        let uuid = victim.uuid.as_u128();
        let mut mob_targets = SmallVec::<[Slot; 4]>::new();
        self.entities.visit_sections(
            &Aabb {
                min: pos.map(|x| x - 16.),
                max: pos.map(|x| x + 16.),
            },
            |s| {
                if !s.is_mob() {
                    return;
                }
                let mob = self.entities.mob(s);
                if mob.ty.hooks.companion() == Some(Wolf)
                    && mob.state[0] & SIT == 0
                    && !mob.no_ai
                    && owner(mob) == Some(player.uuid)
                {
                    mob_targets.push(s);
                }
            },
        );
        for s in mob_targets {
            let mob = self.entities.mob_mut(s);
            crate::entity::mob::set_anger(
                mob,
                Some(uuid),
                neutral::anger_expiry(self.world.game_time(), &mut self.rng),
            );
            mob.sync.dirty = true;
        }
    }

    fn wolf_target(&mut self, slot: Slot) -> Option<Target> {
        let mob = self.entities.mob(slot);
        let victim = if let Some(state) = crate::entity::mob::anger(mob) {
            if state.until <= self.world.game_time() {
                self.clear_neutral_anger(slot);
                return None;
            }
            let range = mob.follow_range();
            if let Some(i) = self.neutral_player_target(slot, range) {
                Living::Player(i)
            } else {
                Living::Mob(self.entities.find_mob_by_uuid(state.target?)?)
            }
        } else {
            let uuid = owner(mob)?;
            let p = self
                .players
                .iter()
                .find(|p| p.uuid == uuid && p.combat.credit > 0)?;
            if let Some(i) = self.players.iter().position(|attacker| {
                attacker.entity_id == p.combat.last_attacker
                    && attacker.uuid != uuid
                    && hostile::attackable(attacker)
            }) {
                Living::Player(i)
            } else {
                let s = self
                    .entities
                    .by_id(p.combat.last_attacker)
                    .filter(|s| s.is_mob())?;
                let attacker = self.entities.mob(s);
                if owner(attacker) == Some(uuid) || attacker.type_id.name() == "minecraft:creeper" {
                    return None;
                }
                Living::Mob(s)
            }
        };
        if let Living::Mob(s) = victim
            && self.entities.mob(s).health <= 0.
        {
            return None;
        }
        Some(self.companion_attack(slot, victim, 4.))
    }

    fn companion_attack(&mut self, slot: Slot, victim: Living, damage: f32) -> Target {
        let (mut target, eyes, bounds) = self.melee_target(victim);
        target.pursuit = Some(Pursuit::Visit {
            speed: 1.,
            close: 0.5,
        });
        let mob = self.entities.mob_mut(slot);
        if mob.ty.hooks.companion() == Some(Wolf) {
            if mob.state[3] == LEAPING {
                return hold(mob.pos);
            }
            if !mob.flags.leashed()
                && mob.goal_update()
                && spider::hop(mob, target.feet, 0.4, &mut self.rng)
            {
                mob.state[3] = LEAPING;
                mob.reset_navigation();
                return hold(mob.pos);
            }
            target.pursuit = Some(Pursuit::Chase { speed: 1. });
        }
        mob.state[3] = mob.state[3].saturating_sub(1);
        if mob.state[3] == 0
            && hostile::melee_reach(mob.bbox(), bounds, 0.8)
            && (mob.ty.hooks.tame_prey.is_none()
                || hunted_prey(mob) == 0
                || hostile::sees(mob, eyes, &self.world))
        {
            mob.state[3] = 20;
            self.strike_living(slot, victim, damage);
        }
        target
    }

    pub(in crate::game) fn cat_gift(&mut self, index: usize) {
        let player = &self.players[index];
        let Some(slot) = self.nearby_companion(player.position, 2.5, |m| {
            m.ty.hooks.companion() == Some(Cat)
                && !m.no_ai
                && m.state[0] & SIT == 0
                && owner(m) == Some(player.uuid)
        }) else {
            return;
        };
        if self.rng.next_f32() < 0.7
            && self
                .world
                .game_rules()
                .get_bool("minecraft:mob_drops", true)
        {
            let pos = self.entities.mob(slot).pos;
            for stack in loot::entity_roll(
                &mut self.world,
                "minecraft:gameplay/cat_morning_gift",
                self.entities.mob(slot),
                Stage::mob(&self.players, &self.entities, slot),
            ) {
                self.mob_drop(pos, stack);
            }
        }
    }
}

/// What a wolf's bite clock reads for as long as it leaps.
const LEAPING: u8 = u8::MAX;

const SHOULDERS: [&str; 2] = ["ShoulderEntityLeft", "ShoulderEntityRight"];
impl Player {
    pub(in crate::game) fn shoulder_metadata(&self) -> [(u8, EntityData<'static>); 2] {
        [0, 1].map(|i| {
            let value = self
                .data
                .as_ref()
                .and_then(|d| d.data.compound(SHOULDERS[i]))
                .filter(|n| n.str("id") == Some(PARROT))
                .map(|n| n.int("Variant").unwrap_or(0).clamp(0, 4) as u32);
            (19 + i as u8, EntityData::OptionalUnsignedInt(value))
        })
    }
}
impl Game {
    fn sync_shoulders(&self, index: usize) {
        let player = &self.players[index];
        let packet = encode(&play::SetEntityData {
            entity_id: player.entity_id,
            values: &player.shoulder_metadata(),
        });
        self.broadcast_player(player.entity_id, packet);
    }

    pub(super) fn tick_shoulders(&mut self) {
        for index in 0..self.players.len() {
            let player = &self.players[index];
            if player.flying
                || player.sleep.bed.is_some()
                || player.air < 300
                || player.vitals.is_dead()
                || player.vitals.fall_distance > 0.5
            {
                self.release_parrots(index);
                continue;
            }
            let pos = player.position;
            for key in SHOULDERS {
                if self.players[index]
                    .data
                    .as_ref()
                    .and_then(|d| d.data.compound(key))
                    .is_some_and(|bird| {
                        bird.str("id") == Some(PARROT) && !bird.bool("Silent").unwrap_or(false)
                    })
                    && self.rng.below(200) == 0
                {
                    let sound = if self.rng.below(2) == 0 {
                        self.imitation(pos)
                    } else {
                        None
                    };
                    self.entity_sound(
                        sound.unwrap_or("minecraft:entity.parrot.ambient"),
                        pos,
                        1.,
                        1.,
                    );
                }
            }
        }
    }

    pub(in crate::game) fn release_parrots(&mut self, index: usize) {
        for key in SHOULDERS {
            let player = &self.players[index];
            let Some(bird) = player
                .data
                .as_ref()
                .and_then(|d| d.data.compound(key))
                .filter(|n| n.str("id") == Some(PARROT))
            else {
                continue;
            };
            let [x, y, z] = player.position;
            if self.summon(PARROT, [x, y + 0.7, z], bird.clone()).is_ok() {
                self.players[index].data.as_mut().unwrap().data.remove(key);
                self.sync_shoulders(index);
            }
        }
    }

    // Reservoir sampling keeps every possible voice equally likely without
    // retaining a list of nearby entities.
    fn imitation(&mut self, pos: [f64; 3]) -> Option<&'static str> {
        let mut selected = None;
        let mut count = 0;
        self.entities.visit_sections(
            &Aabb {
                min: pos.map(|v| v - 20.),
                max: pos.map(|v| v + 20.),
            },
            |slot| {
                if !slot.is_mob() {
                    return;
                }
                let mob = self.entities.mob(slot);
                if mob.health <= 0. || mob.flags.silent() || distance_squared(pos, mob.pos) > 400. {
                    return;
                }
                let Some(name) = mob.type_id.name().strip_prefix("minecraft:") else {
                    return;
                };
                let mut key = SmallVec::<[u8; 64]>::from_slice(b"minecraft:entity.parrot.imitate.");
                key.extend_from_slice(name.as_bytes());
                if let Some(sound) = SoundEventId::from_name(std::str::from_utf8(&key).unwrap()) {
                    count += 1;
                    if self.rng.below(count) == 0 {
                        selected = Some(sound.name());
                    }
                }
            },
        );
        selected
    }

    pub(super) fn fly_parrot(&mut self, slot: Slot, target: Option<Target>) -> bool {
        let mob = self.entities.mob(slot);
        if mob.no_ai || mob.health <= 0. || mob.vehicle != 0 {
            return false;
        }
        let pos = mob.pos;
        if !mob.flags.silent()
            && self.rng.below(800) == 0
            && let Some(sound) = self.imitation(pos)
        {
            self.entity_sound(sound, pos, 0.7, 1.);
        }
        let mob = self.entities.mob(slot);
        if sitting(mob) {
            return false;
        }
        if mob.ticks > 100
            && !mob.flags.leashed()
            && let Some(uuid) = owner(mob)
            && let Some(index) = self.players.iter().position(|p| {
                p.uuid == uuid
                    && p.on_ground
                    && p.controls.vehicle == 0
                    && !p.flying
                    && p.sleep.bed.is_none()
                    && p.air == 300
                    && !p.vitals.is_dead()
                    && p.game_mode != GameMode::Spectator
                    && distance_squared(pos, p.position) < 1.
            })
            && let Some(data) = self.players[index].data.as_mut()
            && let Some(key) = SHOULDERS.into_iter().find(|key| !data.data.contains(key))
            && let Ok(mut bird) = StoredEntity::Mob(mob.clone()).into_nbt()
        {
            bird.remove("Pos");
            data.data.insert(key, bird);
            self.entities.mob_mut(slot).death_ticks = 20;
            self.sync_shoulders(index);
            return true;
        }
        if let Some(t) = target
            && t.pursuit.is_some()
        {
            self.fly_to(slot, t.feet, 1.);
        } else {
            self.wander_in_air(slot);
            let mob = self.entities.mob_mut(slot);
            if !mob.on_ground && mob.vel[1] <= 0. {
                mob.vel[1] -= 0.03;
            }
        }
        false
    }
}

#[cfg(test)]
mod tests;
