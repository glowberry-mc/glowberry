//! Farmer work uses the same drops, block updates and compost rolls as players.

use glowberry_data::{block, property::AGE, tags};
use glowberry_protocol::packets::block::BlockPos;

use crate::{
    block::{BlockWorld, Effect, ItemPlacement, composter, flags},
    entity::{Slot, mob::block_at},
    game::Game,
    inventory::take,
};

impl Game {
    pub(super) fn work_composter(&mut self, slot: Slot, site: BlockPos) {
        let state = self.world.block(site);
        if state.block() != block::COMPOSTER.block() {
            return;
        }
        let inventory = &mut self
            .entities
            .mob_mut(slot)
            .villager_mut()
            .unwrap()
            .inventory;
        let bread = inventory.bake_bread();
        let mut level = BlockWorld::new(&mut self.world, &self.rules, &mut self.changes);
        if !bread.is_empty() {
            level.effects.push(Effect::DropItem {
                pos: site,
                stack: bread,
            });
        }
        composter::empty(&mut level, site, state);
        // The ten kept seeds are per type, across all eight slots.
        let mut keep = [10, 10];
        let mut attempts = 20;
        'slots: for seeds in inventory.slots_mut().iter_mut().rev() {
            let reserve = match seeds.item().name() {
                "minecraft:wheat_seeds" => &mut keep[0],
                "minecraft:beetroot_seeds" => &mut keep[1],
                _ => continue,
            };
            let spare = (seeds.count() - *reserve).max(0);
            *reserve = (*reserve - seeds.count()).max(0);
            for _ in 0..spare {
                if attempts == 0 || !composter::compost(&mut level, site, seeds) {
                    break 'slots;
                }
                take(seeds, 1);
                attempts -= 1;
            }
        }
        let effects = level.effects;
        self.apply_effects(effects);
    }

    /// Harvest and plant on different ticks so the break and its loot
    /// reach the world before the farmer looks for empty soil.
    pub(super) fn tend_crops(&mut self, slot: Slot, now: i64) -> bool {
        let mob = self.entities.mob_mut(slot);
        let origin = block_at(mob.pos);
        let v = mob.villager_mut().unwrap();
        if now < v.brain.next_farm
            || !self
                .world
                .game_rules()
                .get_bool("minecraft:mob_griefing", true)
        {
            return false;
        }
        v.brain.next_farm = now + 20;
        let seeds =
            v.inventory.slots_mut().iter_mut().find(|s| {
                !s.is_empty() && tags::item::VILLAGER_PLANTABLE_SEEDS.contains(s.item().0)
            });
        let mut candidates = smallvec::SmallVec::<[_; 27]>::new();
        for dx in -1..=1 {
            for dy in -1..=1 {
                for dz in -1..=1 {
                    let pos = BlockPos::new(origin.x + dx, origin.y + dy, origin.z + dz);
                    let crop = self.world.block(pos);
                    let ripe = [
                        block::WHEAT,
                        block::BEETROOTS,
                        block::CARROTS,
                        block::POTATOES,
                    ]
                    .iter()
                    .any(|b| b.block() == crop.block())
                        && crop.get(AGE) == crop.block().max_value(AGE);
                    if ripe
                        || (seeds.is_some()
                            && crop.data().is_air()
                            && self
                                .world
                                .block(BlockPos::new(pos.x, pos.y - 1, pos.z))
                                .block()
                                == block::FARMLAND.block())
                    {
                        candidates.push((pos, ripe));
                    }
                }
            }
        }
        if candidates.is_empty() {
            return false;
        }
        let (pos, ripe) = candidates[self.rng.below(candidates.len() as u32) as usize];
        let mut level = BlockWorld::new(&mut self.world, &self.rules, &mut self.changes);
        if ripe {
            level.break_unsupported(pos);
            v.brain.next_farm = now + 1;
            let effects = level.effects;
            self.apply_effects(effects);
            return true;
        }
        if let Some(seeds) = seeds
            && let ItemPlacement::Block(crop) = self.rules.item(seeds.item())
            && level.set_block(pos, crop.default_state(), flags::DEFAULT)
        {
            take(seeds, 1);
            level.play_sound(None, pos, "minecraft:block.crop.planted", 1.0, 1.0);
            let effects = level.effects;
            self.apply_effects(effects);
            return true;
        }
        false
    }
}
