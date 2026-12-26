//! Nautiluses ram whoever strikes them until they're tamed. A saddled one
//! dashes for its rider and lends them its breath.

use super::*;
use crate::{
    effects::{Effect, EffectId},
    entity::{
        intersects,
        mob::{TravelFluid, block_at, heading},
    },
    game::effects::Living,
};
use glowberry_data::ItemId;
use std::sync::Arc;
use vanilla::{
    companions, mounts,
    nautilus::{self, GRUDGE, RAMMING, Reins, has, set},
};

const SIGHT: f64 = 16.;
const RAM: f64 = 0.61;
/// Ticks from a hit to the next ram.
const RAM_REST: u8 = 82;
/// It gives up on a ram that hits nothing.
const RAM_TICKS: u8 = 40;
/// How far a tame one strays from where it was left, saddled or not.
const MOORED: f64 = 16.;
const LOOSE: f64 = 32.;
const BREATH: i32 = 60;

/// Where a tame nautilus was left.
#[derive(Clone)]
struct Mooring(BlockPos);

fn still(mob: &Mob) -> Target {
    Target {
        feet: mob.pos,
        eyes: None,
        pursuit: Some(Pursuit::Hold),
    }
}

impl Game {
    /// Runs for both kinds, with or without a rider.
    pub(super) fn tick_swimming_mount(&mut self, slot: Slot) {
        let mob = self.entities.mob_mut(slot);
        if mob.health <= 0. {
            return;
        }
        if nautilus::recover(mob) {
            self.nautilus_sound(slot, "dash_ready");
        }
        let mob = self.entities.mob(slot);
        let Some(rider) = self.entities.links.riders(mob.id).next() else {
            return;
        };
        let (id, due) = (mob.id, mob.ticks.is_multiple_of(20));
        if let Some(index) = self.players.iter().position(|p| p.entity_id == rider)
            && let Some(breath) = EffectId::named("minecraft:breath_of_the_nautilus")
            && (due || !self.players[index].effects.iter().any(|e| e.id == breath))
        {
            let breath = Effect::new(breath, BREATH, 0, true);
            self.add_effect_from(Living::Player(index), breath, Some(id));
        }
    }

    fn nautilus_sound(&mut self, slot: Slot, action: &str) {
        let mob = self.entities.mob(slot);
        if mob.flags.silent() {
            return;
        }
        let dry = mob.travel_fluid(&self.world) != Some(TravelFluid::Water);
        let kind = mob.type_id.name().trim_start_matches("minecraft:");
        let suffix = if dry { "_land" } else { "" };
        let name = format!("minecraft:entity.{kind}.{action}{suffix}");
        self.entity_sound(name.as_str(), mob.pos, 1., 1.);
    }

    /// Takes the rider's keys while the server still drives. A client that
    /// reports positions has already moved it, so only the dash counts.
    pub(in crate::game) fn rein(
        &mut self,
        slot: Slot,
        reins: &Reins,
        charge: Option<f64>,
        reported: bool,
    ) {
        let mob = self.entities.mob(slot);
        let wet = mob.travel_fluid(&self.world) == Some(TravelFluid::Water);
        let ready = nautilus::dash_rest(mob) == 0;
        let mob = self.entities.mob_mut(slot);
        let before = mob.vel;
        if !reported {
            mob.yaw += ((reins.yaw - mob.yaw + 180.).rem_euclid(360.) - 180.) * 0.5;
            mob.head_yaw = mob.yaw;
            mob.pitch = reins.pitch * 0.5;
            if wet {
                nautilus::paddle(mob, reins);
            }
        }
        let Some(power) = charge.filter(|_| ready) else {
            return;
        };
        nautilus::dash(mob, reins, power, wet);
        if reported {
            mob.vel = before;
        }
        self.nautilus_sound(slot, "dash");
    }

    pub(crate) fn nautilus_goal(&mut self, slot: Slot, target: Option<Target>) -> Option<Target> {
        let mob = self.entities.mob_mut(slot);
        mob.state[3] = mob.state[3].saturating_sub(1);
        if mob.no_ai || mob.health <= 0. || mob.vehicle != 0 {
            return None;
        }
        if self
            .entities
            .links
            .riders(self.entities.mob(slot).id)
            .next()
            .is_some()
        {
            self.entities.mob_mut(slot).data = None;
            return Some(still(self.entities.mob(slot)));
        }
        if has(self.entities.mob(slot), GRUDGE)
            && let Some(ram) = self.ram(slot)
        {
            return Some(ram);
        }
        if target.is_some_and(|t| t.pursuit.is_some()) {
            return target;
        }
        let mob = self.entities.mob_mut(slot);
        if !mounts::tame(mob) {
            return target;
        }
        let stay = if mob.equipment("saddle").is_empty() {
            LOOSE
        } else {
            MOORED
        };
        let at = block_at(mob.pos);
        mob.data.get_or_insert_with(|| Box::new(Mooring(at)));
        let Mooring(moored) = *mob.data()?;
        let feet = [moored.x, moored.y, moored.z].map(|v| f64::from(v) + 0.5);
        if distance_squared(mob.pos, feet) < stay * stay {
            return target;
        }
        Some(Target {
            feet,
            eyes: None,
            pursuit: Some(Pursuit::Visit {
                speed: 1.,
                close: stay as f32 / 2.,
            }),
        })
    }

    fn ram(&mut self, slot: Slot) -> Option<Target> {
        let mob = self.entities.mob(slot);
        let owner = companions::owner(mob);
        let index = self
            .players
            .iter()
            .position(|p| p.entity_id == mob.goal_target)
            .filter(|&i| hostile::attackable(&self.players[i]))
            .filter(|&i| {
                Some(self.players[i].uuid) != owner
                    && distance_squared(mob.pos, self.players[i].position) < SIGHT * SIGHT
                    && self.world.difficulty() != glowberry_anvil::Difficulty::Peaceful
            });
        let ramming = has(mob, RAMMING);
        let tired = mob.state[3];
        let Some(index) = index else {
            let mob = self.entities.mob_mut(slot);
            mob.goal_target = 0;
            set(mob, GRUDGE | RAMMING, false);
            return None;
        };
        if !ramming {
            if tired > 0 {
                return None;
            }
            let mob = self.entities.mob_mut(slot);
            set(mob, RAMMING, true);
            mob.state[3] = RAM_TICKS;
            self.nautilus_sound(slot, "dash");
        } else if intersects(&mob.bbox(), &self.players[index].hitbox()) {
            self.strike_living(slot, Living::Player(index), 3.);
            let mob = self.entities.mob_mut(slot);
            set(mob, RAMMING, false);
            mob.state[3] = RAM_REST;
            return None;
        } else if tired == 0 {
            let mob = self.entities.mob_mut(slot);
            set(mob, RAMMING, false);
            mob.state[3] = RAM_REST;
            return None;
        }
        let feet = self.players[index].position;
        let mob = self.entities.mob_mut(slot);
        let [x, y, z]: [f64; 3] = std::array::from_fn(|i| feet[i] - mob.pos[i]);
        let distance = x.hypot(y).hypot(z).max(0.01);
        mob.vel = [x, y, z].map(|v| v / distance * RAM);
        mob.yaw = heading(x, z);
        mob.head_yaw = mob.yaw;
        Some(still(mob))
    }

    /// Fish tame it, then heal it. The shared paths breed, saddle and board.
    pub(super) fn use_swimming_mount(
        &mut self,
        index: usize,
        slot: Slot,
        hand: Hand,
        held: &ItemStack,
    ) -> bool {
        let mob = self.entities.mob_mut(slot);
        let player = &self.players[index];
        let (item, off) = (held.item(), hand == Hand::Off);
        if !mounts::tame(mob) {
            // A young one only grows on fish, which the shared path sees to.
            let young = mob.can_grow() && mob.ty.breeding.is_some();
            let wanted = if young {
                tags::item::NAUTILUS_FOOD
            } else {
                tags::item::NAUTILUS_TAMING_ITEMS
            };
            if !wanted.contains(item.0) {
                return false;
            }
            Arc::make_mut(mob.extra.get_or_insert_with(Default::default))
                .insert("PersistenceRequired", true);
            if young {
                return false;
            }
            let (id, uuid) = (mob.id, player.uuid);
            let tamed = self.rng.below(3) == 0;
            if tamed {
                let mob = self.entities.mob_mut(slot);
                companions::tame(mob, uuid);
                set(mob, GRUDGE | RAMMING, false);
                mob.goal_target = 0;
                mob.reset_navigation();
            }
            self.feed_nautilus(index, slot, off, item);
            self.broadcast_entity(
                id,
                encode(&play::EntityEvent {
                    entity_id: id,
                    event: if tamed { 7 } else { 6 },
                }),
            );
            if tamed {
                self.trigger(
                    index,
                    "minecraft:tame_animal",
                    crate::game::advancements::Event {
                        mob: Some(slot),
                        ..Default::default()
                    },
                );
            }
            return true;
        }
        if player.sneaking && mob.age >= 0 {
            self.open_mount(index, slot);
            return true;
        }
        let edible = tags::item::NAUTILUS_FOOD.contains(item.0);
        if edible && mob.health < mob.max_health() {
            let nutrition = super::super::food::meal(held)
                .and_then(|meal| meal.food)
                .map_or(1, |food| food.nutrition);
            mob.health = (mob.health + nutrition as f32 * 2.).min(mob.max_health());
            mob.sync.dirty = true;
            self.feed_nautilus(index, slot, off, item);
            return true;
        }
        if mob.age < 0
            || !mob.equipment("body").is_empty()
            || crate::inventory::equipment_slot(held) != Some(glowberry_data::EquipmentSlot::Body)
        {
            return false;
        }
        let Some(gear) = crate::inventory::equipment::wearable(held, mob.type_id) else {
            return false;
        };
        mob.equip_loot("body", &held.with_count(1));
        let (pos, silent) = (mob.pos, mob.flags.silent());
        let event = glowberry_data::game_event::EQUIP;
        self.world.game_event(&self.rules, event, pos, false, None);
        self.sync_mount_equipment(slot);
        if let Some(sound) = gear.sound.filter(|_| !silent) {
            self.entity_sound(sound.name(), pos, 1., 1.);
        }
        let player = &mut self.players[index];
        if player.game_mode != GameMode::Creative {
            player.inventory.consume(off, 1);
        }
        true
    }

    fn feed_nautilus(&mut self, index: usize, slot: Slot, off: bool, item: ItemId) {
        self.players[index].statistics.used(item);
        self.spend_food(index, off, item);
        let mob = self.entities.mob(slot);
        if !mob.flags.silent() {
            self.entity_sound(nautilus::eating_sound(mob), mob.pos, 1., 1.);
        }
    }
}

#[cfg(test)]
mod tests;
