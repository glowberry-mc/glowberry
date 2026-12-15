//! A waiting horse needs only a counter. Once triggered, the four
//! skeletons run their usual bow goal from their horses' backs.

use glowberry_data::{ItemId, enchantments::mob_equipment};
use glowberry_nbt::Compound;
use glowberry_protocol::{item::ItemStack, packets::play::GameMode};
use smallvec::SmallVec;
use std::sync::Arc;

use super::{ChunkPos, Difficulty, Game, Slot, storm};
use crate::{
    container::enchanting::{EnchantRandom, enchant_with_levels},
    rng::Rng,
};

impl Game {
    pub(super) fn spawn_trap(&mut self, pos: [f64; 3]) {
        let data = Compound::new().with("SkeletonTrap", true);
        let _ = self.summon(storm::HORSE, pos, data);
    }

    /// Returns true when the waiting horse has expired and must stop ticking.
    pub(in crate::game) fn tick_trap(&mut self, slot: Slot) -> bool {
        let horse = self.entities.mob_mut(slot);
        if horse.state[0] == 0 || horse.health <= 0.0 {
            return false;
        }
        let age = storm::trap_age(horse);
        if age >= 18000 {
            horse.death_ticks = 20;
            return true;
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
            return false;
        }
        horse.state[0] = 0;
        self.strike(pos, true, None);
        let factor = self
            .world
            .spawn_equipment_factor(ChunkPos::containing(pos[0], pos[2]));
        let hard = self.world.difficulty() == Difficulty::Hard;
        for i in 0..4 {
            let mount = if i == 0 {
                slot
            } else {
                let Ok(new) = self.summon(storm::HORSE, pos, Compound::new()) else {
                    break;
                };
                let mut kick = || (self.rng.next_f64() - self.rng.next_f64()) * 1.1485;
                let horse = self.entities.mob_mut(new);
                horse.vel = [kick(), 0., kick()];
                horse.spawn_protection = 60;
                new
            };
            let horse = self.entities.mob_mut(mount);
            horse.set_age(0);
            horse.sync.dirty = true;
            let extra = Arc::make_mut(horse.extra.get_or_insert_with(Default::default));
            extra.insert("Tame", true);
            extra.insert("PersistenceRequired", true);
            let data = Compound::new()
                .with("equipment", rider_equipment(&mut self.rng, factor, hard))
                .with("PersistenceRequired", true);
            if let Ok(rider) = self.summon("minecraft:skeleton", pos, data) {
                self.entities.mob_mut(rider).spawn_protection = 60;
                self.entities.mount(mount, rider);
            }
        }
        false
    }
}

/// The bow and helmet always get a roll. A rider keeps any armour rolled
/// on spawn, with an iron helmet filling an otherwise empty head slot.
fn rider_equipment(rng: &mut Rng, factor: f32, hard: bool) -> Compound {
    let mut gear = Compound::new();
    let mut helmet = ItemId::from_name("iron_helmet").unwrap();
    if rng.next_f32() < 0.15 * factor {
        let base = rng.below(3) as usize;
        let upgrades = (0..3).filter(|_| rng.next_f32() < 0.1087).count();
        let material = [
            "leather",
            "copper",
            "golden",
            "chainmail",
            "iron",
            "diamond",
        ][base + upgrades];
        let piece = |kind| ItemId::from_name(&format!("{material}_{kind}")).unwrap();
        helmet = piece("helmet");
        let stop = if hard { 0.1 } else { 0.25 };
        for (slot, kind) in [
            ("chest", "chestplate"),
            ("legs", "leggings"),
            ("feet", "boots"),
        ] {
            if rng.next_f32() < stop {
                break;
            }
            let stack = ItemStack::new(piece(kind), 1, None);
            let stack = if rng.next_f32() < 0.5 * factor {
                enchant_gear(rng, factor, &stack)
            } else {
                stack
            };
            gear.insert(slot, stack.to_nbt(|_| {}).unwrap());
        }
    }
    for (slot, item) in [
        ("mainhand", ItemId::from_name("bow").unwrap()),
        ("head", helmet),
    ] {
        let stack = enchant_gear(rng, factor, &ItemStack::new(item, 1, None));
        gear.insert(slot, stack.to_nbt(|_| {}).unwrap());
    }
    gear
}

pub(in crate::game) fn enchant_gear(
    rng: &mut impl EnchantRandom,
    factor: f32,
    stack: &ItemStack,
) -> ItemStack {
    let provider = mob_equipment();
    let span = (f32::from(provider.max_cost_span) * factor) as u32;
    let cost = i32::from(provider.min_cost) + rng.below(span + 1) as i32;
    let options: SmallVec<[u32; 64]> = provider
        .options
        .ids()
        .iter()
        .copied()
        .map(u32::from)
        .collect();
    enchant_with_levels(rng, stack, cost, &options)
}
