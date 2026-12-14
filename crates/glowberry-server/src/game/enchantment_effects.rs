use glowberry_data::{StaticRegistry, block, enchantments::Action};
use glowberry_protocol::{
    encode,
    item::ItemStack,
    packets::{
        block::BlockPos,
        play::{self, AttributeModifier, UpdateAttributes},
    },
};
use smallvec::SmallVec;

use super::{Game, Player, effects::Living};
use crate::{
    block::{BlockWorld, flags},
    enchantments::{self, FEET, HEAD, MAIN},
    entity::{Entities, Slot, mob::block_at},
    vitals::DamageKind,
};

const ATTRIBUTES: [(&str, u8, f64); 5] = [
    ("minecraft:mining_efficiency", MAIN, 0.0),
    ("minecraft:submerged_mining_speed", HEAD, 0.2),
    ("minecraft:oxygen_bonus", HEAD, 0.0),
    ("minecraft:water_movement_efficiency", FEET, 0.0),
    ("minecraft:sneaking_speed", 8, 0.3),
];

impl Player {
    pub(super) fn location_modifiers(
        &self,
        attribute: &'static str,
    ) -> impl Iterator<Item = AttributeModifier<'static>> + '_ {
        enchantments::effects(self.inventory.slot(8), FEET).filter_map(move |(level, effect)| {
            if let Action::LocationAttribute(name, id, operation, amount) = effect.action
                && self.location_level == level
                && name == attribute
            {
                Some(AttributeModifier {
                    id,
                    amount: f64::from(amount.value(level)),
                    operation: i32::from(operation),
                })
            } else {
                None
            }
        })
    }

    fn set_location_level(&mut self, level: u8) {
        if self.location_level == level {
            return;
        }
        self.location_level = level;
        self.send_effect_attributes(super::effects::AttributeUpdate::Movement);
        let modifiers: SmallVec<[_; 2]> = self
            .location_modifiers("minecraft:movement_efficiency")
            .collect();
        let id = StaticRegistry::get("minecraft:attribute")
            .unwrap()
            .id_of("minecraft:movement_efficiency")
            .unwrap();
        self.send(&UpdateAttributes {
            entity_id: self.entity_id,
            attributes: &[(id as i32, 0., &modifiers)],
        });
    }

    /// Compare with the equipment snapshot already kept for other viewers.
    pub(super) fn sync_enchantment_attributes(
        &self,
        slot: u8,
        previous: &ItemStack,
        stack: &ItemStack,
    ) {
        if enchantments::list(previous, false) == enchantments::list(stack, false) {
            return;
        }
        let registry = StaticRegistry::get("minecraft:attribute").expect("vanilla attributes");
        for (name, mask, base) in ATTRIBUTES {
            if mask != 1 << slot {
                continue;
            }
            let entries = enchantments::attributes(stack, mask, name);
            if entries == enchantments::attributes(previous, mask, name) {
                continue;
            }
            let modifiers: SmallVec<[_; 2]> = entries
                .into_iter()
                .map(|(id, operation, amount)| AttributeModifier {
                    id,
                    amount,
                    operation: i32::from(operation),
                })
                .collect();
            let id = registry.id_of(name).expect("vanilla attribute") as i32;
            self.send(&UpdateAttributes {
                entity_id: self.entity_id,
                attributes: &[(id, base, &modifiers)],
            });
        }
    }
}

impl Game {
    pub(super) fn tick_boots(&mut self, index: usize, changed: bool) {
        let player = &self.players[index];
        let boots = player.inventory.slot(8);
        if enchantments::list(boots, false).is_empty() {
            self.players[index].set_location_level(0);
            return;
        }
        let event = enchantments::Event {
            active: player.location_level != 0,
            ground: player.on_ground,
            flying: player.flying,
            riding: player.controls.vehicle != 0,
            tick: self.ticks,
            ..Default::default()
        };
        self.boot_effects(
            Living::Player(index),
            boots.clone(),
            event,
            player.known_movement,
            changed,
        );
    }

    pub(super) fn mob_boots(&mut self, slot: Slot, before: [f64; 3]) {
        let mob = self.entities.mob(slot);
        if mob.extra.is_none() && !mob.sync.location_active() {
            return;
        }
        let boots = mob.equipment("feet");
        if enchantments::list(&boots, false).is_empty() {
            self.entities.mob_mut(slot).sync.set_location_active(false);
            return;
        }
        let event = enchantments::Event {
            active: mob.sync.location_active(),
            ground: mob.on_ground,
            riding: mob.vehicle != 0,
            tick: u64::from(mob.ticks),
            ..Default::default()
        };
        let changed = block_at(mob.pos) != block_at(before);
        let movement = std::array::from_fn(|i| mob.pos[i] - before[i]);
        self.boot_effects(Living::Mob(slot), boots, event, movement, changed);
    }

    fn boot_effects(
        &mut self,
        wearer: Living,
        boots: ItemStack,
        mut event: enchantments::Event,
        [dx, _, dz]: [f64; 3],
        changed: bool,
    ) {
        let [x, y, z] = wearer.position(self);
        event.speed = dx.hypot(dz) * 20.;
        event.surface = Some(self.world.block(block_at([x, y - 0.500001, z])));
        let context = enchantments::Context {
            target: Some(wearer.entity_type(self).name()),
            ..Default::default()
        };
        let mut next = 0;
        for (level, effect) in enchantments::effects(&boots, FEET) {
            match effect.action {
                Action::LocationWear(_) if changed => (),
                Action::Frost(_) if changed && matches!(wearer, Living::Mob(_)) => (),
                Action::LocationAttribute(..)
                | Action::TickParticle(..)
                | Action::TickSound(..) => (),
                _ => continue,
            }
            if !context.test(effect.condition, level, &event, &mut Some(&mut self.rng)) {
                continue;
            }
            match effect.action {
                Action::LocationAttribute(..) => next = level,
                Action::Frost(_) => self.frost_walk([x, y, z], &boots),
                Action::LocationWear(wear) => {
                    let cost = wear.value(level) as u16;
                    match wearer {
                        Living::Player(index)
                            if !self.players[index].game_mode.is_invulnerable() =>
                        {
                            self.wear_equipment(index, 8, cost, 52)
                        }
                        Living::Mob(slot) if self.wear_mob_armour(slot, 2, "feet", cost) => {
                            next = 0
                        }
                        _ => (),
                    }
                }
                Action::TickSound(sound, volume, min, max) => {
                    let pitch = min + self.rng.next_f32() * (max - min);
                    self.entity_sound_from(sound, [x, y, z], volume, pitch, 7);
                }
                Action::TickParticle(name, values) => {
                    let Some(id) =
                        StaticRegistry::get("minecraft:particle_type").and_then(|r| r.id_of(name))
                    else {
                        continue;
                    };
                    let mut offset = || f64::from(self.rng.next_f32() - 0.5) * 0.6;
                    let scale = values[1].value(level);
                    let packet = encode(&play::LevelParticles {
                        particle_id: id as i32,
                        override_limiter: false,
                        always_show: false,
                        uniform: false,
                        position: [
                            x + offset(),
                            y + f64::from(values[0].value(level)),
                            z + offset(),
                        ],
                        delta: [dx as f32 * scale, values[2].value(level), dz as f32 * scale],
                        speed: values[3].value(level),
                        count: 0,
                    });
                    for viewer in &self.players {
                        if super::mobs::distance_squared([x, y, z], viewer.position) < 1024. {
                            viewer.send_bytes(packet.clone());
                        }
                    }
                }
                _ => (),
            }
        }
        match wearer {
            Living::Player(index) => self.players[index].set_location_level(next),
            Living::Mob(slot) => self
                .entities
                .mob_mut(slot)
                .sync
                .set_location_active(next != 0),
        }
    }

    pub(super) fn wear_mob_armour(&mut self, slot: Slot, index: u8, name: &str, cost: u16) -> bool {
        let mob = self.entities.mob_mut(slot);
        if !mob.wear_armour(name, cost, &mut self.rng) {
            return false;
        }
        let id = mob.id;
        if let Some(&event) = [47, 48, 52, 51, 50, 49].get(usize::from(index)) {
            self.broadcast_entity(
                id,
                encode(&play::EntityEvent {
                    entity_id: id,
                    event,
                }),
            );
        }
        self.broadcast_entity(
            id,
            encode(&play::SetEquipment {
                entity_id: id,
                slots: &[(index, ItemStack::EMPTY)],
            }),
        );
        true
    }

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
