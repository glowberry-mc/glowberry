//! A dispenser must know whether the target accepted an item before the
//! next block tick. Only the game thread can change a player or a mob.
use crate::game::tables::Stage;
use crate::{
    block::dispenser::Target,
    entity::{
        STANDS, Slot, intersects,
        mob::vanilla::mounts,
        riding::{Steering, put_on_saddle},
    },
    game::{Game, GameMode},
    inventory::{armour_slot, equipment, equipment_slot},
};
use glowberry_data::{Aabb, EquipmentSlot, SoundEventId};
use glowberry_protocol::{
    encode,
    item::ItemStack,
    packets::{
        block::{BlockPos, Sound},
        play::SetEquipment,
    },
};

pub(super) enum Outcome {
    Miss,
    Used,
    Equipped(i32, u8),
}

impl Outcome {
    // The item is already worn, but the smoke and click reach viewers first.
    pub(super) fn notify(self, game: &Game, stack: &ItemStack) {
        if let Self::Equipped(id, network) = self {
            game.broadcast_entity(
                id,
                encode(&SetEquipment {
                    entity_id: id,
                    slots: &[(network, stack.with_count(1))],
                }),
            );
        }
    }
}

impl Game {
    #[cfg(test)]
    pub(in crate::game) fn dispenser_target(
        &mut self,
        at: BlockPos,
        target: Target,
        stack: &ItemStack,
    ) -> bool {
        let outcome = self.try_dispenser_target(at, target, stack);
        let used = !matches!(outcome, Outcome::Miss);
        outcome.notify(self, stack);
        used
    }

    pub(super) fn try_dispenser_target(
        &mut self,
        at: BlockPos,
        target: Target,
        stack: &ItemStack,
    ) -> Outcome {
        let min = [at.x, at.y, at.z].map(f64::from);
        let area = Aabb {
            min,
            max: min.map(|v| v + 1.),
        };
        if matches!(target, Target::Spawn) {
            return if self.dispense_egg([min[0] + 0.5, min[1], min[2] + 0.5], stack) {
                Outcome::Used
            } else {
                Outcome::Miss
            };
        }
        let armour = armour_slot(stack);
        if matches!(target, Target::Equip)
            && let Some(slot) = armour
            && let Some(gear) = equipment::player_wearable(stack)
            && let Some(player) = self.players.iter_mut().find(|player| {
                player.game_mode != GameMode::Spectator
                    && !player.vitals.is_dead()
                    && intersects(&area, &player.hitbox())
                    && player.inventory.slot(slot).is_empty()
            })
        {
            let before = player.inventory.worn();
            player.inventory.set_slot(slot, stack.with_count(1));
            let (pos, conn) = (player.position, player.conn);
            self.dispenser_sound(pos, gear.sound, 1., 1., 7);
            if let Some(index) = self.locate(conn) {
                self.wardrobe_events(index, before);
            }
            return Outcome::Used;
        }
        let mut candidates = smallvec::SmallVec::<[Slot; 4]>::new();
        self.entities.visit_sections(&area, |slot| {
            if slot.is_mob() {
                let mob = self.entities.mob(slot);
                if mob.health > 0. && intersects(&area, &mob.bbox()) {
                    candidates.push(slot);
                }
            } else if matches!(target, Target::Equip)
                && slot.pool() == STANDS
                && intersects(&area, &self.entities.stand(slot).bounds())
            {
                candidates.push(slot);
            }
        });
        for slot in candidates {
            if slot.pool() == STANDS {
                if let Some(to) = self.stand_takes(slot, stack) {
                    self.dress_stand(slot, to, stack.with_count(1));
                    return Outcome::Used;
                }
                continue;
            }
            if matches!(target, Target::EquipChest) {
                if self.fit_pack_chest(slot, Sound::BLOCKS) {
                    return Outcome::Used;
                }
                continue;
            }
            let leashed = self.entities.links.leashed(self.entities.mob(slot).id);
            let mob = self.entities.mob_mut(slot);
            let (pos, id, silent) = (mob.pos, mob.id, mob.flags.silent() || mob.ticks == 0);
            if matches!(target, Target::Shear) {
                if leashed {
                    self.release_leads(id);
                    let event = glowberry_data::game_event::SHEAR;
                    self.world.game_event(&self.rules, event, pos, false, None);
                    self.dispenser_sound(
                        pos.map(|c| c.floor() + 0.5),
                        SoundEventId::from_name("minecraft:item.shears.snip"),
                        1.,
                        1.,
                        6,
                    );
                    return Outcome::Used;
                }
                if mob
                    .ty
                    .hooks
                    .dispensed
                    .is_some_and(|take| take(self, slot, target, stack))
                {
                    return Outcome::Used;
                }
                let stage = Stage::when(|| Stage::default().with(stack));
                let mob = self.entities.mob_mut(slot);
                let Some(result) =
                    crate::loot::interact(&mut self.world, mob, stack.item(), &mut self.rng, stage)
                else {
                    continue;
                };
                self.finish_mob_interaction(slot, result, Sound::BLOCKS);
                return Outcome::Used;
            }
            if let Some(take) = mob.ty.hooks.dispensed {
                if take(self, slot, target, stack) {
                    return Outcome::Used;
                }
                continue;
            }
            if !matches!(target, Target::Equip) {
                continue;
            }
            let (network, sound) = if equipment_slot(stack) == Some(EquipmentSlot::Body)
                && (mob.ty.hooks.mount.is_some() || mob.ty.riding.swims() || mob.ty.riding.soars())
            {
                let Some(gear) = equipment::wearable(stack, mob.type_id) else {
                    continue;
                };
                let accepts = if mob.ty.riding.soars() {
                    mob.age >= 0
                } else {
                    mounts::tame(mob) && (!mob.ty.riding.swims() || mob.age >= 0)
                };
                if !accepts || !mob.equipment("body").is_empty() {
                    continue;
                }
                mob.equip_loot("body", &stack.with_count(1));
                (6, gear.sound)
            } else if let Some(rules) = &mob.ty.riding.saddle {
                if matches!(rules.steering, Steering::Jump | Steering::Swim) && !mounts::tame(mob) {
                    continue;
                }
                if put_on_saddle(mob, stack).is_none() {
                    continue;
                }
                (7, SoundEventId::from_name(rules.sound))
            } else if armour.is_some() || mob.ty.hooks.lifeless {
                let Some(gear) = equipment::wearable(stack, mob.type_id) else {
                    continue;
                };
                let (name, network) = crate::game::mobs::pickup::worn_as(stack);
                let accepts = mob.picks_up_loot();
                let takes = mob.ty.hooks.lifeless || accepts && mob.ty.hostile.is_some();
                if !takes || !mob.equipment(name).is_empty() {
                    continue;
                }
                if mob.ty.hooks.lifeless {
                    mob.set_equipment(name, &stack.with_count(1), None);
                    mob.wake();
                } else {
                    mob.equip_loot(name, &stack.with_count(1));
                }
                (network, gear.sound)
            } else {
                continue;
            };
            if !silent {
                self.dispenser_sound(pos, sound, 1., 1., 6);
            }
            self.gear_event(slot, &ItemStack::EMPTY, stack);
            return Outcome::Equipped(id, network);
        }
        Outcome::Miss
    }

    pub(in crate::game) fn dispenser_sound(
        &mut self,
        pos: [f64; 3],
        sound: Option<SoundEventId>,
        volume: f32,
        pitch: f32,
        source: i32,
    ) {
        let Some(sound) = sound else { return };
        let mut level = blocks!(self);
        level.play_sound_at(None, pos, sound, source, volume, pitch);
        let effects = level.effects;
        self.apply_effects(effects);
    }
}
