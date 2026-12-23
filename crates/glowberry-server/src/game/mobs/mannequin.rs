//! What a mannequin does on its turn and when somebody dresses it.
use super::*;
use crate::entity::mob::block_at;
use crate::{
    entity::{current::Immersion, mob::vanilla::mannequin},
    game::bows::hand_slot,
    inventory::equipment,
};
use glowberry_data::{block, game_event};
use glowberry_protocol::packets::play::{EntityPose, SetEquipment};

/// It has no will, so its goal only looks at what it is standing in.
pub(crate) fn live(game: &mut Game, slot: Slot, target: Option<Target>) -> Option<Target> {
    let mob = game.entities.mob(slot);
    let (pos, vel, silent) = (mob.pos, mob.vel, mob.flags.silent());
    let wet = Immersion::still(&game.world, mob.bbox()).water().is_some();
    let gliding = mannequin::gliding(mob);
    let second = mob.ticks % 20;
    let asleep = mannequin::bed(mob).is_none_or(|[x, y, z]| {
        let bed = game.world.block(BlockPos::new(x, y, z)).block();
        tags::block::BEDS.contains(bed.0)
    });
    let mob = game.entities.mob_mut(slot);
    let id = mob.id;
    if !asleep {
        mannequin::wake_up(mob);
    }
    if mannequin::soak(mob, wet) && mob.ticks > 0 {
        game.splash(pos, vel, silent);
    }
    if !asleep {
        let values = &[
            (play::ENTITY_POSE, EntityData::Pose(EntityPose::Standing)),
            (
                play::LIVING_SLEEPING_POS,
                EntityData::OptionalBlockPos(None),
            ),
        ];
        let packet = encode(&play::SetEntityData {
            entity_id: id,
            values,
        });
        game.broadcast_entity(id, packet);
    }
    if gliding && second % 10 == 9 {
        game.mob_event(slot, game_event::ELYTRA_GLIDE, pos);
        if second == 19 {
            game.wear_mob_armour(slot, 4, "chest", 1);
        }
    }
    target
}

/// Puts on what a player holds out, if it goes on at a touch.
pub(crate) fn dress(game: &mut Game, index: usize, slot: Slot, hand: Hand) -> bool {
    let player = &game.players[index];
    let held = player.inventory.slot(hand_slot(player, hand));
    let mob = game.entities.mob(slot);
    let Some(gear) = equipment::wearable(held, mob.type_id).filter(|gear| gear.equip_on_interact)
    else {
        return false;
    };
    let (name, network) = pickup::worn_as(held);
    if !mob.equipment(name).is_empty() {
        return false;
    }
    let stack = held.with_count(1);
    let cause = player.cause();
    game.hang_gear(slot, name, network, stack, gear.sound);
    if game.players[index].game_mode != GameMode::Creative {
        game.players[index].inventory.consume(hand == Hand::Off, 1);
    }
    let pos = game.entities.mob(slot).pos;
    game.world
        .caused_event(&game.rules, game_event::ENTITY_INTERACT, pos, false, cause);
    true
}

impl Game {
    fn hang_gear(
        &mut self,
        slot: Slot,
        name: &str,
        network: u8,
        stack: ItemStack,
        sound: Option<glowberry_data::SoundEventId>,
    ) {
        let mob = self.entities.mob_mut(slot);
        mob.set_equipment(name, &stack, None);
        mob.wake();
        let (id, pos, silent) = (mob.id, mob.pos, mob.flags.silent());
        self.mob_event(slot, game_event::EQUIP, pos);
        self.broadcast_entity(
            id,
            encode(&SetEquipment {
                entity_id: id,
                slots: &[(network, stack)],
            }),
        );
        if let Some(sound) = sound.filter(|_| !silent) {
            self.entity_sound(sound.name(), pos, 1., 1.);
        }
    }

    /// The dust and noise a floor makes under a fall that hurt.
    pub(in crate::game) fn thud(&mut self, pos: [f64; 3], damage: f32, silent: bool) {
        let floor = self.world.block(block_at([pos[0], pos[1] - 0.2, pos[2]]));
        if floor == block::AIR {
            return;
        }
        self.send_block_particles(play::BlockParticles {
            state: floor.0.into(),
            position: pos,
            delta: [0.0; 3],
            speed: 0.15,
            count: (150.0 * (0.2 + damage / 15.0).min(2.5)) as i32,
        });
        let group = floor.block().data().sound_group();
        if let Some(sound) = group.fall_sound.filter(|_| !silent) {
            self.entity_sound(sound.name(), pos, group.volume * 0.5, group.pitch * 0.75);
        }
    }

    /// Something falls or drifts into water.
    pub(in crate::game) fn splash(&mut self, pos: [f64; 3], vel: [f64; 3], silent: bool) {
        let [vx, vy, vz] = vel;
        let speed = (vx * vx * 0.2 + vy * vy + vz * vz * 0.2).sqrt() as f32;
        if !silent {
            let pitch = 1.0 + (self.rng.next_f32() - self.rng.next_f32()) * 0.4;
            let volume = (speed * 0.2).min(1.0);
            self.entity_sound("minecraft:entity.generic.splash", pos, volume, pitch);
        }
        self.world
            .game_event(&self.rules, game_event::SPLASH, pos, false, None);
    }
}
