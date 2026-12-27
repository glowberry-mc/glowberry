//! Spawn eggs and name tags share the ordinary block, eye ray and mob checks.
use super::*;
use crate::{
    block::{self, ItemAction},
    game::bows::hand_slot,
};
use glowberry_data::{block as blocks, property::Direction};
use glowberry_nbt::Tag;
use std::sync::Arc;

pub(in crate::game) fn egg_data(stack: &ItemStack) -> Option<(EntityTypeId, Compound)> {
    let (kind, mut data) = match enchanting::component(stack, "minecraft:entity_data") {
        Some(Some(Component::EntityData(entity))) => Some((
            EntityTypeId(entity.kind.try_into().ok()?),
            entity.data.as_compound().clone(),
        )),
        None => {
            let data = stack.item().default_component("minecraft:entity_data")?;
            Some((
                EntityTypeId::from_name(data["id"].as_str()?)?,
                Compound::new(),
            ))
        }
        _ => None,
    }?;
    if let Some(patch) = stack.patch() {
        for (ty, value) in patch.added() {
            let Some((mob, field @ ("variant" | "sound_variant"))) = ty.name().rsplit_once('/')
            else {
                continue;
            };
            if mob == kind.name()
                && let Component::Other(glowberry_protocol::item::ComponentValue::VarInt(id)) =
                    value
                && let Some(registry) =
                    glowberry_data::SyncedRegistry::get(&format!("{mob}_{field}"))
                && let Some(&name) = registry.entries.get(*id as usize)
            {
                data.insert(field, name);
            }
        }
    }
    Some((kind, data))
}

pub(in crate::game) fn name(stack: &ItemStack) -> Option<&Tag> {
    match enchanting::component(stack, "minecraft:custom_name") {
        Some(Some(Component::Text(name))) => Some(name),
        _ => None,
    }
}

fn rename(mob: &mut Mob, name: &Tag, persistent: bool) {
    let data = Arc::make_mut(mob.extra.get_or_insert_with(Default::default));
    data.insert("CustomName", name.clone());
    if persistent {
        data.insert("PersistenceRequired", true);
    }
}

impl Game {
    fn spend_utility(&mut self, index: usize, hand: Hand) {
        let p = &mut self.players[index];
        if p.game_mode != GameMode::Creative {
            p.inventory.consume(hand == Hand::Off, 1);
        }
    }

    pub(super) fn use_utility_on_mob(
        &mut self,
        index: usize,
        slot: Slot,
        hand: Hand,
        held: &ItemStack,
    ) -> bool {
        let player = &self.players[index];
        if player.cooldowns.blocks(held) || player.awaiting_teleport.is_some() {
            return false;
        }
        match self.rules.item_action(held.item()) {
            Some(ItemAction::ToggleGrowth) => {
                let mob = self.entities.mob_mut(slot);
                if !mob.toggle_growth() {
                    return false;
                }
                let locked = mob.flags.age_locked();
                let pos = mob.pos.map(|v| v.floor() + 0.5);
                let sound = if locked {
                    "minecraft:item.golden_dandelion.use"
                } else {
                    "minecraft:item.golden_dandelion.unuse"
                };
                let id = mob.id;
                self.broadcast_entity(
                    id,
                    encode(&play::SetEntityData {
                        entity_id: id,
                        values: &[(play::MOB_AGE_LOCKED, EntityData::Bool(locked))],
                    }),
                );
                self.entity_sound_from(sound, pos, 1., 1., play::SoundSource::Players as i32);
            }
            Some(ItemAction::NameTag) => {
                let Some(text) = name(held) else { return false };
                let mob = self.entities.mob_mut(slot);
                rename(mob, text, !mob.ty.hooks.lifeless);
                let id = mob.id;
                let name = custom_name(mob);
                if mob.ty.hooks.boss_bar.is_some() {
                    let title = encode(&BossEvent(mob.uuid, BossChange::Title(text)));
                    self.broadcast_entity(id, title);
                }
                self.broadcast_entity(
                    id,
                    encode(&play::SetEntityData {
                        entity_id: id,
                        values: &[(
                            play::ENTITY_CUSTOM_NAME,
                            EntityData::OptionalText(name.as_ref()),
                        )],
                    }),
                );
            }
            Some(ItemAction::SpawnEgg) => {
                let Some((kind, _)) = egg_data(held) else {
                    return false;
                };
                let parent = self.entities.mob(slot);
                if parent.type_id != kind || parent.ty.hooks.no_young {
                    return false;
                }
                let ty = self.world.mob_registry().get(kind).unwrap();
                if !ty.can_hatch(self.world.difficulty()) {
                    return false;
                }
                let mut child = Mob::new(ty, crate::host::uuid().as_u128(), parent.pos);
                if let Some(breeding) = &parent.ty.breeding {
                    let biome = self.world.biome(parent.pos.map(|v| v.floor() as i32));
                    (breeding.offspring)(&mut child, parent, parent, biome, &mut self.rng);
                    vanilla::mounts::start_pose(&mut child, self.world.game_time());
                } else if parent.villager().is_none()
                    && parent.ty.hooks.baby_dimensions.is_none()
                    && !parent.ty.hooks.read_field.is_some_and(|read| {
                        read(&mut child, "IsBaby", &Tag::Byte(1)) && child.age < 0
                    })
                {
                    return false;
                }
                if let Some(text) = name(held) {
                    rename(&mut child, text, false);
                }
                if let Some(raised) = child.ty.hooks.raised {
                    raised(&mut child, self.players[index].uuid.as_u128());
                }
                self.add_bred_mob(child);
            }
            _ => {
                return false;
            }
        }
        self.spend_utility(index, hand);
        true
    }

    /// An air click has no block face and only accepts a liquid source.
    pub(in crate::game) fn use_egg(
        &mut self,
        index: usize,
        hand: Hand,
        hit: BlockPos,
        face: Option<Direction>,
    ) {
        let p = &self.players[index];
        let held = p.inventory.slot(hand_slot(p, hand));
        if !p.can_place(&self.world, hit, held) || p.vitals.is_dead() || p.cooldowns.blocks(held) {
            return;
        }
        let held = held.clone();
        let state = self.world.block(hit);
        if !self.apply_egg(&held, hit, face, state) {
            return;
        }
        let (group, ticks) = crate::game::cooldowns::settings(&held);
        self.players[index].start_cooldown(group, ticks);
        self.players[index].statistics.used(held.item());
        if face.is_some() {
            self.block_criteria(index, hit, state, &held, block::UseResult::Consumed);
        }
        self.spend_utility(index, hand);
    }

    fn apply_egg(
        &mut self,
        held: &ItemStack,
        hit: BlockPos,
        face: Option<Direction>,
        state: glowberry_data::BlockState,
    ) -> bool {
        let Some((kind, data)) = egg_data(held) else {
            return false;
        };
        let Some(ty) = self.world.mob_registry().get(kind) else {
            return false;
        };
        if state.block() == blocks::TRIAL_SPAWNER.block() {
            return face.is_some() && self.change_trial_spawner(hit, kind);
        }
        if face.is_some() && state == blocks::SPAWNER {
            return self.change_spawner(hit, kind);
        }
        if !ty.can_hatch(self.world.difficulty()) {
            return false;
        }
        let pos = match face {
            None if ![blocks::WATER, blocks::LAVA].contains(&state) => return false,
            Some(side) if !state.data().collision.boxes().is_empty() => block::relative(hit, side),
            _ => hit,
        };
        if !self.world.has_entity_chunk(ChunkPos::of_block(pos))
            || !self.world.border().contains(pos)
            || !(self.world.min_y()..=self.world.max_y()).contains(&pos.y)
        {
            return false;
        }
        let mut at = [
            f64::from(pos.x) + 0.5,
            f64::from(pos.y),
            f64::from(pos.z) + 0.5,
        ];
        if face.is_some() {
            // Sweep down from a block above the target, reaching into the
            // support as well on top clicks (slabs, fences and snow).
            let (width, height) = ty.dimensions();
            let half = f64::from(width) / 2.;
            let [x, y, z] = at;
            let bounds = Aabb {
                min: [x - half, y + 1., z - half],
                max: [x + half, y + 1. + f64::from(height), z + half],
            };
            let drop = if face == Some(Direction::Up) && hit != pos {
                -2.
            } else {
                -1.
            };
            at[1] += 1. + physics::collide(&self.world, &bounds, [0., drop, 0.]).delta[1];
        }

        let Some(slot) = self.hatch_egg(held, ty, data, at) else {
            return false;
        };
        // From the middle of the block, whatever stands in it.
        let heard = self.entities.mob(slot).pos.map(|axis| axis.floor() + 0.5);
        self.world.game_event(
            &self.rules,
            glowberry_data::game_event::ENTITY_PLACE,
            heard,
            false,
            None,
        );
        self.mob_sound(slot, MobSound::Ambient, 1.);
        true
    }

    pub(in crate::game) fn dispense_egg(&mut self, at: [f64; 3], stack: &ItemStack) -> bool {
        let Some((kind, data)) = egg_data(stack) else {
            return false;
        };
        let Some(ty) = self.world.mob_registry().get(kind) else {
            return false;
        };
        if !ty.can_hatch(self.world.difficulty()) {
            return false;
        }
        let Some(slot) = self.hatch_egg(stack, ty, data, at) else {
            return false;
        };
        self.mob_sound(slot, MobSound::Ambient, 1.);
        true
    }

    fn hatch_egg(
        &mut self,
        held: &ItemStack,
        ty: crate::entity::mob::RegisteredMob,
        mut data: Compound,
        at: [f64; 3],
    ) -> Option<Slot> {
        if let Some(key) = ty.hooks().egg_colour
            && let Some(Some(Component::Other(ComponentValue::VarInt(colour)))) =
                enchanting::component(held, key)
        {
            data.insert("Color", *colour as i8);
        }
        let named = data.contains("CustomName");
        let yaw = self.rng.next_f32() * 360. - 180.;
        let slot = if data.is_empty() {
            self.spawn_single(ty, at, yaw, crate::game::spawning::Origin::Egg)
        } else {
            data.remove("UUID");
            data.remove("Passengers");
            if ty.hooks().anchored.is_none() && !data.contains("Rotation") {
                data.insert("Rotation", vec![Tag::Float(yaw), Tag::Float(0.)]);
            }
            self.summon(ty.id().name(), at, data).ok()?
        };
        if !named && let Some(text) = name(held) {
            rename(self.entities.mob_mut(slot), text, false);
        }
        Some(slot)
    }
}

#[cfg(test)]
mod tests;
