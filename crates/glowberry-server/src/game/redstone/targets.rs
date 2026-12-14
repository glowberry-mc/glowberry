//! A dispenser must know whether the target accepted an item before the
//! next block tick. Only the game thread can change a player or a mob.
use crate::{
    block::{BlockWorld, dispenser::Target},
    entity::{
        Slot, intersects,
        mob::MobSound,
        riding::{Steering, put_on_saddle},
    },
    game::{Game, GameMode},
    inventory::armour_slot,
};
use glowberry_data::{Aabb, EntityTypeId, SoundEventId};
use glowberry_nbt::Compound;
use glowberry_protocol::{
    encode,
    item::{Component, ItemStack},
    packets::{
        block::{BlockPos, EntitySound, Sound},
        play::SetEquipment,
    },
};

impl Game {
    pub(super) fn dispenser_target(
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
            && let Some(player) = self.players.iter_mut().find(|player| {
                player.game_mode != GameMode::Spectator
                    && !player.vitals.is_dead()
                    && intersects(&area, &player.hitbox())
                    && player.inventory.slot(slot).is_empty()
            })
        {
            player.inventory.set_slot(slot, stack.with_count(1));
            let pos = player.position;
            self.dispenser_sound(pos, equip_sound(stack), 1., 1., 7);
            return true;
        }
        let mut candidates = smallvec::SmallVec::<[Slot; 4]>::new();
        self.entities.visit_sections(&area, |slot| {
            if slot.is_mob() {
                let mob = self.entities.mob(slot);
                if mob.health > 0. && intersects(&area, &mob.bbox()) {
                    candidates.push(slot);
                }
            }
        });
        for slot in candidates {
            let mob = self.entities.mob_mut(slot);
            let (pos, id, silent) = (mob.pos, mob.id, mob.flags.silent() || mob.ticks == 0);
            if matches!(target, Target::Shear) {
                if mob.flags.leashed() {
                    self.release_leads(id);
                    let mut level =
                        BlockWorld::new(&mut self.world, &self.rules, &mut self.changes);
                    level.play_sound(
                        None,
                        crate::entity::mob::block_at(pos),
                        "minecraft:item.shears.snip",
                        1.,
                        1.,
                    );
                    let effects = level.effects;
                    self.apply_effects(effects);
                    return true;
                }
                let Some(result) = mob
                    .ty
                    .hooks
                    .interact
                    .and_then(|interact| interact(mob, stack.item(), &mut self.rng))
                else {
                    continue;
                };
                let height = if result.convert_to.is_some() {
                    mob.ty.height
                } else {
                    1.
                };
                if !mob.flags.silent()
                    && let Some(sound) = SoundEventId::from_name(result.sound)
                {
                    self.broadcast_entity_sound(pos, 16., None, |seed| {
                        encode(&EntitySound {
                            sound,
                            source: Sound::BLOCKS,
                            entity_id: id,
                            volume: 1.,
                            pitch: result.pitch,
                            seed,
                        })
                    });
                }
                if let Some(kind) = result.convert_to {
                    self.convert_mob(slot, kind, false);
                }
                if let Some((drop, n)) = result.drops {
                    for _ in 0..n {
                        self.mob_drop([pos[0], pos[1] + height, pos[2]], drop.clone());
                    }
                }
                return true;
            }
            let (network, sound) = if let Some(rules) = &mob.ty.riding.saddle {
                if matches!(rules.steering, Steering::Jump)
                    && !mob
                        .extra
                        .as_ref()
                        .is_some_and(|n| n.bool("Tame") == Some(true))
                {
                    continue;
                }
                if put_on_saddle(mob, stack).is_none() {
                    continue;
                }
                (7, SoundEventId::from_name(rules.sound))
            } else if let Some(slot) = armour {
                let name = match slot {
                    5 => "head",
                    6 => "chest",
                    7 => "legs",
                    _ => "feet",
                };
                let accepts = if mob.type_id.name() == "minecraft:frostbite" {
                    crate::entity::mob::vanilla::frostbite::picks_up_loot(mob)
                } else {
                    mob.extra
                        .as_ref()
                        .and_then(|nbt| nbt.bool("CanPickUpLoot"))
                        .unwrap_or(mob.ty.hooks.picks_up_loot)
                };
                if !accepts || mob.ty.hostile.is_none() || !mob.equipment(name).is_empty() {
                    continue;
                }
                mob.equip_loot(name, &stack.with_count(1));
                ((10 - slot) as u8, equip_sound(stack))
            } else {
                continue;
            };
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
        let (kind, mut data) = match crate::enchantments::component(stack, "minecraft:entity_data")
        {
            Some(Some(Component::EntityData(entity))) => (
                EntityTypeId(entity.kind as u16),
                entity.data.as_compound().clone(),
            ),
            None => {
                let Some(kind) = stack
                    .item()
                    .default_component("minecraft:entity_data")
                    .and_then(|data| EntityTypeId::from_name(data["id"].as_str()?))
                else {
                    return false;
                };
                (kind, Compound::new())
            }
            _ => return false,
        };
        if self.world.mob_registry().get(kind).is_none() {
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
        if let Some((name, volume, pitch, source)) = self.mob_voice(slot, MobSound::Ambient, 1.) {
            self.dispenser_sound(pos, SoundEventId::from_name(name), volume, pitch, source);
        }
        true
    }

    fn dispenser_sound(
        &mut self,
        pos: [f64; 3],
        sound: Option<SoundEventId>,
        volume: f32,
        pitch: f32,
        source: i32,
    ) {
        let Some(sound) = sound else { return };
        let mut level = BlockWorld::new(&mut self.world, &self.rules, &mut self.changes);
        level.play_sound_at(None, pos, sound, source, volume, pitch);
        let effects = level.effects;
        self.apply_effects(effects);
    }
}

fn equip_sound(stack: &ItemStack) -> Option<SoundEventId> {
    let data = stack.item().default_component("minecraft:equippable")?;
    SoundEventId::from_name(data["equip_sound"].as_str()?)
}
