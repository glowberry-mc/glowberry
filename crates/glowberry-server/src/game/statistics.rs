//! Live statistic awards. Loading, saving and packet deltas live in player_data.
use super::{BlockState, GameMode, ItemStack, Player, UseResult};
use crate::{block_entity::StorageKind, player_data::Statistics};
use glowberry_data::{EntityTypeId, ItemId, custom_stat as stat, stat_type as family};

impl Statistics {
    pub fn used(&mut self, item: ItemId) {
        self.add(family::USED, item.0, 1);
    }

    pub(super) fn dropped(&mut self, stack: &ItemStack) {
        self.add(family::DROPPED, stack.item().0, stack.count());
        self.custom(stat::DROP);
    }

    pub(super) fn kill(&mut self, victim: EntityTypeId) {
        self.add(family::KILLED, victim.0, 1);
        self.custom(if victim.name() == "minecraft:player" {
            stat::PLAYER_KILLS
        } else {
            stat::MOB_KILLS
        });
    }

    pub(super) fn damage(&mut self, id: u16, amount: f32) {
        if amount < f32::MAX {
            self.add(family::CUSTOM, id, (amount * 10.).round() as i32);
        }
    }

    pub(super) fn opened(&mut self, kind: StorageKind) {
        self.custom(match kind {
            StorageKind::Chest => stat::OPEN_CHEST,
            StorageKind::TrappedChest => stat::TRIGGER_TRAPPED_CHEST,
            StorageKind::Barrel => stat::OPEN_BARREL,
            StorageKind::EnderChest => stat::OPEN_ENDERCHEST,
            StorageKind::ShulkerBox => stat::OPEN_SHULKER_BOX,
            StorageKind::Hopper => stat::INSPECT_HOPPER,
            StorageKind::Dispenser => stat::INSPECT_DISPENSER,
            StorageKind::Dropper => stat::INSPECT_DROPPER,
            StorageKind::BrewingStand => stat::INTERACT_WITH_BREWINGSTAND,
            StorageKind::Crafter => return,
        });
    }

    pub(super) fn menu(&mut self, name: &str) {
        self.custom(match name {
            "minecraft:crafting_table" => stat::INTERACT_WITH_CRAFTING_TABLE,
            "minecraft:lectern" => stat::INTERACT_WITH_LECTERN,
            "minecraft:anvil" | "minecraft:chipped_anvil" | "minecraft:damaged_anvil" => {
                stat::INTERACT_WITH_ANVIL
            }
            "minecraft:smithing_table" => stat::INTERACT_WITH_SMITHING_TABLE,
            "minecraft:stonecutter" => stat::INTERACT_WITH_STONECUTTER,
            "minecraft:grindstone" => stat::INTERACT_WITH_GRINDSTONE,
            "minecraft:cartography_table" => stat::INTERACT_WITH_CARTOGRAPHY_TABLE,
            "minecraft:loom" => stat::INTERACT_WITH_LOOM,
            "minecraft:beacon" => stat::INTERACT_WITH_BEACON,
            "minecraft:furnace" => stat::INTERACT_WITH_FURNACE,
            "minecraft:blast_furnace" => stat::INTERACT_WITH_BLAST_FURNACE,
            "minecraft:smoker" => stat::INTERACT_WITH_SMOKER,
            _ => return,
        });
    }

    pub(super) fn mitigated(&mut self, absorbed: f32, resisted: f32) {
        self.damage(stat::DAMAGE_DEALT_ABSORBED, absorbed);
        self.damage(stat::DAMAGE_DEALT_RESISTED, resisted);
    }

    pub(super) fn interaction(
        &mut self,
        state: BlockState,
        held: &ItemStack,
        result: UseResult,
        exchanged: bool,
    ) {
        use glowberry_data::tags;
        let item = held.item();
        let name = state.block().name();
        if result == UseResult::DefaultAction {
            if name == "minecraft:note_block" {
                self.custom(stat::TUNE_NOTEBLOCK);
            }
            return;
        }
        if result == UseResult::Done {
            // A full campfire, a blocked bucket and a click on an occupied
            // pot can all consume the click without using the held item.
            if !exchanged {
                return;
            }
            if tags::block::CAULDRONS.contains(state.block().0) {
                let id = if tags::item::CAULDRON_CAN_REMOVE_DYE.contains(item.0) {
                    stat::CLEAN_ARMOR
                } else if tags::item::BANNERS.contains(item.0) {
                    stat::CLEAN_BANNER
                } else if tags::item::SHULKER_BOXES.contains(item.0) {
                    stat::CLEAN_SHULKER_BOX
                } else if item.name().ends_with("_bucket") {
                    stat::FILL_CAULDRON
                } else {
                    stat::USE_CAULDRON
                };
                self.custom(id);
                if matches!(
                    id,
                    stat::CLEAN_ARMOR | stat::CLEAN_BANNER | stat::CLEAN_SHULKER_BOX
                ) {
                    return;
                }
            } else if name == "minecraft:flower_pot" {
                self.custom(stat::POT_FLOWER);
            } else if tags::block::CAMPFIRES.contains(state.block().0) {
                self.custom(stat::INTERACT_WITH_CAMPFIRE);
            }
        }
        if !held.is_empty()
            && !(matches!(result, UseResult::Placed(_))
                && item.name() == "minecraft:powder_snow_bucket")
        {
            self.used(item);
        }
    }
}

impl Player {
    pub(super) fn tick_statistics(&mut self, entities: &crate::entity::Entities) {
        self.statistics.custom(stat::PLAY_TIME);
        self.statistics.custom(stat::TOTAL_WORLD_TIME);
        if !self.vitals.is_dead() {
            self.statistics.custom(stat::TIME_SINCE_DEATH);
        }
        if self.sneaking {
            self.statistics.custom(stat::SNEAK_TIME);
        }
        // Count each ride once, even if the driver sent several positions.
        if self.controls.vehicle != 0
            && let Some(slot) = entities.by_id(self.controls.vehicle)
        {
            use crate::entity::riding::Vehicle;
            let id = match Vehicle::of(slot) {
                Some(Vehicle::Boat(_)) => stat::BOAT_ONE_CM,
                Some(Vehicle::Cart(_)) => stat::MINECART_ONE_CM,
                Some(Vehicle::Mob(slot)) => match entities.mob(slot).type_id.name() {
                    "minecraft:pig" => stat::PIG_ONE_CM,
                    "minecraft:strider" => stat::STRIDER_ONE_CM,
                    "minecraft:skeleton_horse" | "minecraft:horse" | "minecraft:zombie_horse" => {
                        stat::HORSE_ONE_CM
                    }
                    _ => return,
                },
                None => return,
            };
            let metres = (0..3)
                .map(|i| (self.position[i] - self.last_tick_position[i]).powi(2))
                .sum::<f64>()
                .sqrt();
            self.statistics
                .add(family::CUSTOM, id, (metres * 100.).round() as i32);
        }
    }

    pub(super) fn travel(&mut self, delta: [f64; 3], wet: bool, submerged: bool, climbing: bool) {
        if self.controls.vehicle != 0 || self.game_mode == GameMode::Spectator {
            return;
        }
        let [x, y, z] = delta;
        let horizontal = (x * x + z * z).sqrt();
        let distance = || (x * x + y * y + z * z).sqrt();
        let (id, metres) = if self.motion.swimming() {
            (stat::SWIM_ONE_CM, distance())
        } else if submerged {
            (stat::WALK_UNDER_WATER_ONE_CM, distance())
        } else if wet {
            (stat::WALK_ON_WATER_ONE_CM, horizontal)
        } else if climbing && y > 0. {
            (stat::CLIMB_ONE_CM, y)
        } else if self.on_ground {
            (
                if self.sprinting {
                    stat::SPRINT_ONE_CM
                } else if self.sneaking {
                    stat::CROUCH_ONE_CM
                } else {
                    stat::WALK_ONE_CM
                },
                horizontal,
            )
        } else if self.gliding() {
            (stat::AVIATE_ONE_CM, distance())
        } else {
            (stat::FLY_ONE_CM, horizontal)
        };
        let cm = (metres * 100.).round() as i32;
        if id != stat::FLY_ONE_CM || cm > 25 {
            self.statistics.add(family::CUSTOM, id, cm);
        }
    }
}

#[cfg(test)]
mod tests;
