//! Hand interactions and the sheep's grazing goal.
use super::*;
use crate::{
    block::{BlockWorld, flags},
    entity::mob::{block_at, vanilla::farm::Action},
};
use glowberry_data::block;
use glowberry_protocol::packets::block::{EntitySound, LevelEvent};

impl Game {
    pub(super) fn farm_item(
        &mut self,
        index: usize,
        slot: Slot,
        hand: Hand,
        held: &ItemStack,
    ) -> bool {
        let mob = self.entities.mob_mut(slot);
        let Some(action) = mob.ty.hooks.farm_item.and_then(|apply| apply(mob, held)) else {
            return false;
        };
        let (pos, silent) = (mob.pos, mob.flags.silent());
        let player = &mut self.players[index];
        if matches!(action, Action::Feed | Action::Dye) {
            player.statistics.used(held.item());
            if player.game_mode != GameMode::Creative {
                player.inventory.consume(hand == Hand::Off, 1);
            }
        }
        match action {
            Action::Milk => {
                let pos = player.position;
                let sound = SoundEventId::from_name("minecraft:entity.cow.milk").unwrap();
                self.broadcast_entity_sound(pos, 16., Some(index), |seed| {
                    encode(&Sound {
                        sound,
                        source: 7,
                        position: pos,
                        volume: 1.,
                        pitch: 1.,
                        seed,
                    })
                });
                self.finish_bucket(index, hand, loot::farm_stack("milk_bucket", 1));
            }
            Action::Dye => self.farm_sound(slot, "minecraft:item.dye.use", Some(index)),
            Action::Stew(stack) => {
                if !silent {
                    let sound = if stack.item().name() == "minecraft:suspicious_stew" {
                        "minecraft:entity.mooshroom.suspicious_milk"
                    } else {
                        "minecraft:entity.mooshroom.milk"
                    };
                    self.entity_sound(sound, pos, 1., 1.);
                }
                self.finish_bucket(index, hand, stack);
            }
            Action::Feed => {
                self.farm_particles(slot, "minecraft:effect", 4);
                if !silent {
                    self.entity_sound("minecraft:entity.mooshroom.eat", pos, 2., 1.);
                }
            }
            Action::Full => self.farm_particles(slot, "minecraft:smoke", 2),
        }
        true
    }

    pub(super) fn farm_sound(&mut self, slot: Slot, name: &str, except: Option<usize>) {
        let mob = self.entities.mob(slot);
        let entity_id = mob.id;
        let sound = SoundEventId::from_name(name).unwrap();
        self.broadcast_entity_sound(mob.pos, 16., except, |seed| {
            encode(&EntitySound {
                sound,
                source: 7,
                entity_id,
                volume: 1.,
                pitch: 1.,
                seed,
            })
        });
    }

    pub(super) fn farm_particles(&self, slot: Slot, name: &str, count: i32) {
        let mob = self.entities.mob(slot);
        let mut position = mob.pos;
        position[1] += f64::from(mob.dimensions()[1] as f32) * 0.5;
        let particle_id = StaticRegistry::get("minecraft:particle_type")
            .unwrap()
            .id_of(name)
            .unwrap() as i32;
        let packet = if name == "minecraft:explosion" {
            encode(&play::LevelParticles {
                particle_id,
                override_limiter: false,
                always_show: false,
                uniform: false,
                position,
                delta: [0.; 3],
                speed: 0.,
                count,
            })
        } else {
            encode(&play::DirectedParticles {
                particle_id,
                position,
                delta: [0.5, 0., 0.5],
                velocity: [0., 0.2, 0.],
                count,
            })
        };
        for player in &self.players {
            if distance_squared(position, player.position) <= 1024. {
                player.send_bytes(packet.clone());
            }
        }
    }

    fn pasture(&self, feet: BlockPos) -> Option<(BlockPos, BlockState)> {
        if self.world.block(feet) == block::SHORT_GRASS {
            return Some((feet, block::AIR));
        }
        let below = BlockPos::new(feet.x, feet.y - 1, feet.z);
        (self.world.block(below).block() == block::GRASS_BLOCK.block())
            .then_some((below, block::DIRT))
    }

    pub(super) fn graze(&mut self, slot: Slot, busy: bool) -> bool {
        let mob = self.entities.mob(slot);
        if !mob.ty.hooks.grazes {
            return false;
        }
        if busy || mob.no_ai || mob.health <= 0. || mob.panicking() || mob.vehicle != 0 {
            self.entities.mob_mut(slot).state[1] = 0;
            return false;
        }
        let feet = block_at(mob.pos);
        if mob.state[1] == 0 {
            if !mob.goal_update()
                || self.rng.below(if mob.age < 0 { 25 } else { 500 }) != 0
                || self.pasture(feet).is_none()
            {
                return false;
            }
            let id = mob.id;
            self.broadcast_entity(
                id,
                encode(&play::EntityEvent {
                    entity_id: id,
                    event: 10,
                }),
            );
            let mob = self.entities.mob_mut(slot);
            mob.reset_navigation();
            mob.state[1] = 40;
        }
        let mob = self.entities.mob_mut(slot);
        mob.state[1] -= 1;
        // Check the grass again when the sheep takes its bite.
        if mob.state[1] == 4
            && let Some((pos, replacement)) = self.pasture(feet)
        {
            if self
                .world
                .game_rules()
                .get_bool("minecraft:mob_griefing", true)
            {
                let state = self.world.block(pos);
                let mut level = BlockWorld::new(&mut self.world, &self.rules, &mut self.changes);
                level.level_event(None, LevelEvent::DESTROY_BLOCK, pos, i32::from(state.id()));
                level.set_block(pos, replacement, flags::DEFAULT);
                let effects = level.effects;
                self.apply_effects(effects);
            }
            vanilla::farm::regrow(self.entities.mob_mut(slot));
        }
        true
    }
}

#[cfg(test)]
mod tests;
