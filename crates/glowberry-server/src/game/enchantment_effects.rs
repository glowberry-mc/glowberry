use glowberry_data::{StaticRegistry, block};
use glowberry_protocol::{
    item::ItemStack,
    packets::{
        block::BlockPos,
        play::{AttributeModifier, UpdateAttributes},
    },
};
use smallvec::SmallVec;

use super::{Game, Player};
use crate::{
    block::{BlockWorld, flags},
    enchantments::{self, FEET, HEAD, MAIN},
    entity::{Entities, mob::block_at},
    vitals::DamageKind,
};

const ATTRIBUTES: [(&str, usize, u8, f64); 4] = [
    ("minecraft:mining_efficiency", 0, MAIN, 0.0),
    ("minecraft:submerged_mining_speed", 5, HEAD, 0.2),
    ("minecraft:oxygen_bonus", 5, HEAD, 0.0),
    ("minecraft:water_movement_efficiency", 8, FEET, 0.0),
];

impl Player {
    /// The client predicts mining and swimming using the synced attributes.
    pub(super) fn sync_enchantment_attributes(&mut self) {
        let keys = ATTRIBUTES.map(|(name, slot, mask, _)| {
            let stack = if slot == 0 {
                self.inventory.main_hand()
            } else {
                self.inventory.slot(slot)
            };
            enchantments::attributes(stack, mask, name)
        });
        let values = std::array::from_fn(|index| {
            let (_, _, _, base) = ATTRIBUTES[index];
            keys[index]
                .iter()
                .fold(base, |total, (_, op, amount)| match op {
                    0 => total + amount,
                    1 => total + base * amount,
                    _ => total * (1.0 + amount),
                }) as f32
        });
        if values == self.sent_enchantment_attributes {
            return;
        }
        let registry = StaticRegistry::get("minecraft:attribute").expect("vanilla attributes");
        let modifiers: [_; 4] = keys.map(|entries| {
            entries
                .into_iter()
                .map(|(id, operation, amount)| AttributeModifier {
                    id,
                    amount,
                    operation: i32::from(operation),
                })
                .collect::<SmallVec<[_; 2]>>()
        });
        let mut updates = SmallVec::<[_; 4]>::new();
        for (index, (name, _, _, base)) in ATTRIBUTES.into_iter().enumerate() {
            if self.sent_enchantment_attributes[index] != values[index] {
                let id = registry.id_of(name).expect("vanilla attribute") as i32;
                updates.push((id, base, modifiers[index].as_slice()));
            }
        }
        self.send(&UpdateAttributes {
            entity_id: self.entity_id,
            attributes: &updates,
        });
        self.sent_enchantment_attributes = values;
    }
}

impl Game {
    pub(super) fn player_thorns(&mut self, index: usize, attacker: i32) {
        let enemy = self
            .entities
            .by_id(attacker)
            .filter(|&slot| Entities::is_mob(slot));
        let player = self.players.iter().position(|player| {
            player.entity_id == attacker && player.entity_id != self.players[index].entity_id
        });
        if enemy.is_none() && player.is_none() {
            return;
        }
        let held = 36 + self.players[index].inventory.selected();
        for (slot, mask, event) in crate::inventory::ARMOUR
            .zip([32, 16, 8, 4])
            .zip([49, 50, 51, 52])
            .map(|((slot, mask), event)| (slot, mask, event))
            .chain([
                (held, MAIN, 47),
                (crate::inventory::OFF_HAND, enchantments::OFF, 48),
            ])
        {
            let stack = self.players[index].inventory.slot(slot);
            for (damage, wear) in enchantments::retaliation(stack, mask, &mut self.rng) {
                if let Some(enemy) = enemy {
                    self.damage_mob(enemy, damage, "minecraft:thorns", None, 0, false);
                }
                if let Some(player) = player {
                    let defender = &self.players[index];
                    self.hurt_from(
                        player,
                        DamageKind::Thorns,
                        damage,
                        Some((defender.entity_id, defender.position)),
                    );
                }
                self.wear_equipment(index, slot, wear, event);
            }
        }
    }

    pub(super) fn frost_walk(&mut self, position: [f64; 3], stack: &ItemStack) {
        let radius = enchantments::frost_radius(stack);
        if radius <= 0.0 {
            return;
        }
        let centre = block_at(position);
        let width = radius.ceil() as i32;
        let mut level = BlockWorld::new(&mut self.world, &self.rules, &mut self.changes);
        for z in centre.z - width..=centre.z + width {
            for x in centre.x - width..=centre.x + width {
                if (f64::from(x) + 0.5 - position[0]).hypot(f64::from(z) + 0.5 - position[2])
                    >= f64::from(radius)
                {
                    continue;
                }
                let pos = BlockPos::new(x, centre.y - 1, z);
                if level.block(pos).block() == block::WATER.block()
                    && level.is_water_source(pos)
                    && level.block(BlockPos::new(x, centre.y, z)).data().is_air()
                    && level.set_block(pos, block::FROSTED_ICE, flags::DEFAULT)
                {
                    level.schedule_tick(pos, self.rng.between(60, 120) as u32);
                }
            }
        }
        let effects = level.effects;
        self.apply_effects(effects);
    }

    pub(super) fn thaw_frost(&mut self, pos: BlockPos, state: glowberry_data::BlockState) {
        let ice = state.block();
        let adjacent = [
            BlockPos::new(pos.x, pos.y - 1, pos.z),
            BlockPos::new(pos.x, pos.y + 1, pos.z),
            BlockPos::new(pos.x, pos.y, pos.z - 1),
            BlockPos::new(pos.x, pos.y, pos.z + 1),
            BlockPos::new(pos.x - 1, pos.y, pos.z),
            BlockPos::new(pos.x + 1, pos.y, pos.z),
        ];
        let age = |state: glowberry_data::BlockState| {
            state
                .get_str("age")
                .and_then(|age| age.parse::<usize>().ok())
                .unwrap_or(0)
        };
        let threshold = 11i32 - age(state) as i32 - i32::from(state.data().light_block);
        let melts = (self.rng.below(3) == 0
            || adjacent
                .iter()
                .filter(|&&pos| self.world.block(pos).block() == ice)
                .count()
                < 4)
            && i32::from(self.world.brightness(pos)) > threshold;
        let melted = if self.world.dimension().water_evaporates() {
            block::AIR
        } else {
            block::WATER
        };
        let advance = |state| {
            ["1", "2", "3"]
                .get(age(state))
                .and_then(|age| state.with_str("age", age))
                .unwrap_or(melted)
        };
        let mut level = BlockWorld::new(&mut self.world, &self.rules, &mut self.changes);
        let next = if melts { advance(state) } else { state };
        if next != state {
            level.set_block(pos, next, flags::DEFAULT);
        }
        if next == melted {
            for neighbour in adjacent {
                let prior = level.block(neighbour);
                if prior.block() == ice {
                    let next = advance(prior);
                    level.set_block(neighbour, next, flags::DEFAULT);
                    if next != melted {
                        level.schedule_tick(neighbour, self.rng.between(20, 40) as u32);
                    }
                }
            }
        } else {
            level.schedule_tick(pos, self.rng.between(20, 40) as u32);
        }
        let effects = level.effects;
        self.apply_effects(effects);
    }
}

#[cfg(test)]
mod tests {
    use glowberry_data::{
        ItemId, SyncedRegistry,
        property::{LEVEL, WATERLOGGED},
    };
    use glowberry_protocol::item::Enchantment;
    use uuid::Uuid;

    use super::*;
    use crate::{
        game::entity_chunks::tests::{TestWorld, load, open_game},
        world::chunk::ChunkPos,
    };

    #[test]
    fn frost_walker_freezes_only_exposed_water_source_blocks() {
        let dir = TestWorld(
            std::env::temp_dir().join(format!("glowberry-frost-walker-{}", Uuid::new_v4())),
        );
        let mut game = open_game(&dir.0);
        load(&mut game, ChunkPos { x: 0, z: 0 });
        let source = BlockPos::new(6, 80, 5);
        let flowing = BlockPos::new(6, 80, 7);
        let grate = BlockPos::new(7, 80, 6);
        let covered = BlockPos::new(5, 80, 6);
        let occupied = BlockPos::new(5, 80, 5);
        let flow = block::WATER.with(LEVEL, 1).unwrap();
        let wet_grate = block::COPPER_GRATE.with(WATERLOGGED, true).unwrap();
        for (pos, state) in [
            (source, block::WATER),
            (flowing, flow),
            (grate, wet_grate),
            (covered, block::WATER),
            (BlockPos::new(5, 81, 6), block::STONE),
            (occupied, block::WATER),
        ] {
            game.world.set_block(pos, state);
        }
        game.summon(
            "minecraft:pig",
            [5.5, 80.0, 5.5],
            glowberry_nbt::Compound::new(),
        )
        .unwrap();
        let frost_walker = SyncedRegistry::get("minecraft:enchantment")
            .unwrap()
            .id_of("minecraft:frost_walker")
            .unwrap();
        let boots = ItemStack::new(ItemId::from_name("minecraft:iron_boots").unwrap(), 1, None);
        let boots = enchantments::with_list(
            &boots,
            false,
            &[Enchantment {
                id: frost_walker as i32,
                level: 1,
            }],
        );
        game.frost_walk([6.5, 81.0, 6.5], &boots);
        for (pos, expected) in [
            (source, block::FROSTED_ICE),
            (flowing, flow),
            (grate, wet_grate),
            (covered, block::WATER),
            (occupied, block::FROSTED_ICE),
        ] {
            assert_eq!(game.world.block(pos), expected);
        }
        game.world.shutdown();
    }
}
