//! A waiting horse needs only a counter. Once triggered, the four
//! skeletons run their usual bow goal from their horses' backs.

use glowberry_nbt::Compound;
use glowberry_protocol::packets::play::GameMode;
use std::sync::Arc;

use super::{Game, Slot, storm};
use crate::entity::mob::{
    Mob,
    vanilla::storm::{MountedBy, Riding},
};

impl Game {
    pub(super) fn spawn_trap(&mut self, pos: [f64; 3]) {
        let data = Compound::new().with("SkeletonTrap", true);
        let _ = self.summon(storm::HORSE, pos, data);
    }

    pub(in crate::game) fn tick_trap(&mut self, slot: Slot) {
        let horse = self.entities.mob_mut(slot);
        if horse.state[0] == 0 || horse.health <= 0.0 {
            return;
        }
        let age = storm::trap_age(horse);
        if age >= 18000 {
            horse.death_ticks = 20;
            return;
        }
        horse.state[1..].copy_from_slice(&(age + 1).to_ne_bytes());
        let pos = horse.pos;
        if horse.no_ai
            || !self.players.iter().any(|player| {
                player.game_mode != GameMode::Spectator
                    && !player.vitals.is_dead()
                    && (0..3)
                        .map(|axis| (player.position[axis] - pos[axis]).powi(2))
                        .sum::<f64>()
                        < 100.
            })
        {
            return;
        }
        horse.state[0] = 0;
        self.strike(pos, true, None);
        for i in 0..4 {
            let mount = if i == 0 {
                slot
            } else {
                let Ok(new) = self.summon(storm::HORSE, pos, Compound::new()) else {
                    break;
                };
                let mut kick = || (self.rng.next_f64() - self.rng.next_f64()) * 1.1485;
                self.entities.mob_mut(new).vel = [kick(), 0., kick()];
                new
            };
            let horse = self.entities.mob_mut(mount);
            horse.set_age(0);
            horse.sync.dirty = true;
            let extra = Arc::make_mut(horse.extra.get_or_insert_with(Default::default));
            extra.insert("Tame", true);
            extra.insert("PersistenceRequired", true);
            let gear = Compound::new()
                .with(
                    "head",
                    Compound::new()
                        .with("id", "minecraft:iron_helmet")
                        .with("count", 1),
                )
                .with(
                    "mainhand",
                    Compound::new().with("id", "minecraft:bow").with("count", 1),
                );
            let data = Compound::new()
                .with("equipment", gear)
                .with("PersistenceRequired", true);
            if let Ok(rider) = self.summon("minecraft:skeleton", seat(pos), data) {
                self.mount_skeleton(mount, rider);
            }
        }
    }

    fn mount_skeleton(&mut self, mount: Slot, rider: Slot) {
        let horse_id = self.entities.mob(mount).id;
        let rider_id = self.entities.mob(rider).id;
        self.entities.mob_mut(mount).data = Some(Box::new(MountedBy(rider_id)));
        self.entities.mob_mut(rider).data = Some(Box::new(Riding(horse_id)));
    }

    pub(in crate::game) fn add_loaded_mob(&mut self, mut mob: Mob) {
        let passenger = mob.data_mut::<storm::Passenger>().and_then(|p| p.0.take());
        let horse = self.entities.add_mob(mob, self.world.mob_registry());
        if let Some(mut skeleton) = passenger {
            skeleton.id = self.next_entity_id;
            self.next_entity_id += 1;
            skeleton.pos = seat(self.entities.mob(horse).pos);
            skeleton.sync.base = skeleton.pos;
            let rider = self.entities.add_mob(skeleton, self.world.mob_registry());
            self.mount_skeleton(horse, rider);
        }
    }

    pub(in crate::game) fn follow_mount(&mut self, rider: Slot, id: i32) {
        let horse = self
            .entities
            .by_id(id)
            .map(|slot| self.entities.mob(slot))
            .filter(|mob| mob.health > 0.)
            .map(|mob| mob.pos);
        let rider = self.entities.mob_mut(rider);
        if let Some(pos) = horse {
            rider.pos = seat(pos);
            rider.vel = [0.; 3];
            rider.fall = 0.;
        } else {
            rider.data = None;
        }
    }
}

fn seat([x, y, z]: [f64; 3]) -> [f64; 3] {
    [x, y + 1.45, z]
}
