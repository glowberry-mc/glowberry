//! A dispenser must know whether the target accepted an item before the
//! next block tick. Only the game thread can change a player or a mob.
use crate::game::tables::Stage;
use crate::{
    block::dispenser::Target,
    entity::{
        STANDS, Slot, intersects,
        mob::MobSound,
        riding::{Steering, put_on_saddle},
    },
    game::{Game, GameMode},
    inventory::{armour_slot, equipment, equipment_slot},
};
use glowberry_data::{Aabb, EquipmentSlot, SoundEventId};
use glowberry_protocol::{
    encode,
    item::{Component, ItemStack},
    packets::{
        block::{BlockPos, Sound},
        play::SetEquipment,
    },
};

impl Game {
    pub(in crate::game) fn dispenser_target(
        &mut self,
        at: BlockPos,
        target: Target,
        stack: &ItemStack,
    ) -> bool {
        let min = [at.x, at.y, at.z].map(f64::from);
        let area = Aabb {
            min,
            max: min.map(|v| v + 1.),
        };
        if matches!(target, Target::Spawn) {
            return self.dispense_egg([min[0] + 0.5, min[1], min[2] + 0.5], stack);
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
            return true;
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
                    return true;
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
                    return true;
                }
                if mob
                    .ty
                    .hooks
                    .dispensed
                    .is_some_and(|take| take(self, slot, target, stack))
                {
                    return true;
                }
                let stage = Stage::when(|| Stage::default().with(stack));
                let mob = self.entities.mob_mut(slot);
                let Some(result) =
                    crate::loot::interact(&mut self.world, mob, stack.item(), &mut self.rng, stage)
                else {
                    continue;
                };
                self.finish_mob_interaction(slot, result, Sound::BLOCKS);
                return true;
            }
            if let Some(take) = mob.ty.hooks.dispensed {
                if take(self, slot, target, stack) {
                    return true;
                }
                continue;
            }
            if !matches!(target, Target::Equip) {
                continue;
            }
            let (network, sound) =
                if equipment_slot(stack) == Some(EquipmentSlot::Body) && mob.ty.riding.soars() {
                    let Some(gear) = equipment::wearable(stack, mob.type_id) else {
                        continue;
                    };
                    if mob.age < 0 || !mob.equipment("body").is_empty() {
                        continue;
                    }
                    mob.equip_loot("body", &stack.with_count(1));
                    (6, gear.sound)
                } else if let Some(rules) = &mob.ty.riding.saddle {
                    if matches!(rules.steering, Steering::Jump | Steering::Swim)
                        && !crate::entity::mob::vanilla::mounts::tame(mob)
                    {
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
            self.gear_event(slot, &ItemStack::EMPTY, stack);
            self.broadcast_entity(
                id,
                encode(&SetEquipment {
                    entity_id: id,
                    slots: &[(network, stack.with_count(1))],
                }),
            );
            if !silent {
                self.dispenser_sound(pos, sound, 1., 1., 6);
            }
            return true;
        }
        false
    }

    fn dispense_egg(&mut self, pos: [f64; 3], stack: &ItemStack) -> bool {
        let Some((kind, mut data)) = super::super::mobs::utility::egg_data(stack) else {
            return false;
        };
        if self
            .world
            .mob_registry()
            .get(kind)
            .is_none_or(|ty| !ty.can_hatch(self.world.difficulty()))
        {
            return false;
        }
        if let Some(Some(Component::Text(name))) =
            crate::enchantments::component(stack, "minecraft:custom_name")
        {
            data.insert("CustomName", name.clone());
        }
        let Ok(slot) = self.summon(kind.name(), pos, data) else {
            return false;
        };
        self.world.game_event(
            &self.rules,
            glowberry_data::game_event::ENTITY_PLACE,
            pos,
            false,
            None,
        );
        if let Some((name, volume, pitch, source)) = self.mob_voice(slot, MobSound::Ambient, 1.) {
            self.entity_sound_from(name, pos, volume, pitch, source);
        }
        true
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
