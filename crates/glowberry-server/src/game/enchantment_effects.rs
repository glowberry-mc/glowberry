use glowberry_data::{StaticRegistry, block, enchantments::Action, game_event};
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
    block::flags,
    enchantments::{self, FEET, HEAD, MAIN},
    entity::{Entities, Slot, mob::block_at},
    vitals::DamageKind,
};

/// The widest ring of ice a pack's enchantment can leave.
const MAX_FROST: f32 = 16.;

const ATTRIBUTES: [(&str, u8, f64); 5] = [
    ("minecraft:mining_efficiency", MAIN, 0.0),
    ("minecraft:submerged_mining_speed", HEAD, 0.2),
    ("minecraft:oxygen_bonus", HEAD, 0.0),
    ("minecraft:water_movement_efficiency", FEET, 0.0),
    ("minecraft:sneaking_speed", enchantments::LEGS, 0.3),
];

impl Player {
    pub(super) fn location_modifiers(
        &self,
        attribute: &'static str,
    ) -> impl Iterator<Item = AttributeModifier<'static>> + '_ {
        enchantments::effects(self.inventory.slot(8), FEET).filter_map(move |(level, effect)| {
            if let Action::LocationAttribute(group, name, id, operation, amount) = effect.action
                && self.location_groups & group != 0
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

    fn set_location_groups(&mut self, groups: u8, replaced: bool) {
        if self.location_groups == groups && (!replaced || groups == 0) {
            return;
        }
        self.location_groups = groups;
        if let Some(body) = self.attribute_packet("minecraft:movement_speed") {
            self.send_bytes(body);
        }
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

impl Player {
    pub(super) fn enchantment_context(&self, world: &crate::world::World) -> enchantments::Context {
        let event = enchantments::Event {
            ground: self.on_ground,
            flying: self.flying,
            gliding: self.gliding(),
            riding: self.controls.vehicle != 0,
            creative: self.game_mode == play::GameMode::Creative,
            food: self.vitals.food,
            tick: self.age.into(),
            ..Default::default()
        };
        event.at(
            world,
            "minecraft:player",
            self.position,
            self.hitbox(),
            self.known_movement,
        )
    }
}

impl enchantments::Event {
    fn at(
        mut self,
        world: &crate::world::World,
        name: &'static str,
        [x, y, z]: [f64; 3],
        bounds: glowberry_data::Aabb,
        [dx, _, dz]: [f64; 3],
    ) -> enchantments::Context {
        self.wet = crate::entity::projectile::touches_water(world, bounds);
        self.storm = world.storm_active();
        self.sky = world.sees_sky(block_at([x, y, z]));
        self.surface = Some(world.block(block_at([x, y - 0.500001, z])));
        self.speed = dx.hypot(dz) * 20.;
        enchantments::Context {
            target: Some(name),
            event: self,
            ..Default::default()
        }
    }
}

impl Living {
    pub(super) fn enchantment_context(self, game: &Game) -> enchantments::Context {
        match self {
            Self::Player(index) => game.players[index].enchantment_context(&game.world),
            Self::Mob(slot) => {
                let m = game.entities.mob(slot);
                enchantments::Event {
                    ground: m.on_ground,
                    riding: m.vehicle != 0,
                    tick: m.ticks.into(),
                    ..Default::default()
                }
                .at(&game.world, m.type_id.name(), m.pos, m.bbox(), m.vel)
            }
            Self::Stand(slot) => {
                let s = game.entities.stand(slot);
                enchantments::Event {
                    ground: s.grounded(),
                    riding: s.vehicle != 0,
                    tick: s.ticks.into(),
                    ..Default::default()
                }
                .at(
                    &game.world,
                    crate::entity::stand::NAME,
                    s.pos,
                    s.bounds(),
                    s.vel,
                )
            }
        }
    }

    pub(super) fn sound_source(self, game: &Game) -> i32 {
        match self {
            Self::Player(_) => 7,
            Self::Mob(slot) => game.entities.mob(slot).sound_source(),
            Self::Stand(_) => 6,
        }
    }
}

impl Game {
    pub(super) fn tick_boots(&mut self, index: usize, changed: bool) {
        let player = &mut self.players[index];
        let replaced = std::mem::take(&mut player.boots_changed);
        let boots = player.inventory.slot(8);
        if enchantments::list(boots, false).is_empty() {
            player.set_location_groups(0, replaced);
            return;
        }
        let movement = player.known_movement;
        let boots = boots.clone();
        self.boot_effects(Living::Player(index), boots, movement, changed, replaced);
    }

    pub(super) fn mob_boots(&mut self, slot: Slot, before: [f64; 3]) {
        let mob = self.entities.mob_mut(slot);
        let replaced = mob.sync.take_boots_changed();
        let enchanted = mob
            .extra
            .as_ref()
            .and_then(|n| n.compound("equipment"))
            .and_then(|e| e.compound("feet"))
            .and_then(|s| s.compound("components"))
            .and_then(|c| c.compound("minecraft:enchantments"))
            .is_some();
        if !enchanted {
            mob.effects.set_location(0, 0., 0.);
            return;
        }
        let boots = mob.equipment("feet");
        let changed = block_at(mob.pos) != block_at(before);
        let movement = std::array::from_fn(|i| mob.pos[i] - before[i]);
        self.boot_effects(Living::Mob(slot), boots, movement, changed, replaced);
    }

    pub(super) fn boot_effects(
        &mut self,
        wearer: Living,
        boots: ItemStack,
        [dx, _, dz]: [f64; 3],
        changed: bool,
        replaced: bool,
    ) {
        let [x, y, z] = wearer.position(self);
        let mut context = wearer.enchantment_context(self);
        context.event.speed = dx.hypot(dz) * 20.;
        let previous = if replaced {
            0
        } else {
            match wearer {
                Living::Player(index) => self.players[index].location_groups,
                Living::Mob(slot) => self.entities.mob(slot).effects.location_groups(),
                Living::Stand(slot) => self.entities.stand(slot).effects.location_groups(),
            }
        };
        let mut evaluated = 0;
        let mut next = 0;
        let mut speed = 0.;
        let mut efficiency = 0.;
        for (level, effect) in enchantments::effects(&boots, FEET) {
            match effect.action {
                Action::LocationWear(_) if changed || replaced => (),
                Action::Frost(_)
                    if replaced || (changed && !matches!(wearer, Living::Player(_))) => {}
                Action::LocationAttribute(group, ..) if changed || replaced => {
                    context.event.active = previous & group != 0;
                }
                Action::TickParticle(..) | Action::TickSound(..) => (),
                _ => continue,
            }
            // All attributes in one group share a single roll.
            if let Action::LocationAttribute(group, ..) = effect.action
                && evaluated & group != 0
            {
                if next & group == 0 {
                    continue;
                }
            } else {
                if let Action::LocationAttribute(group, ..) = effect.action {
                    evaluated |= group;
                }
                if !context.matches(effect.condition, level, &mut Some(&mut self.rng)) {
                    continue;
                }
            }
            match effect.action {
                Action::LocationAttribute(group, name, _, _, amount) => {
                    next |= group;
                    if name == "minecraft:movement_speed" {
                        speed += amount.value(level);
                    } else {
                        efficiency += amount.value(level);
                    }
                }
                Action::Frost(radius) => self.frost_walk([x, y, z], radius.value(level)),
                Action::LocationWear(wear) => {
                    let cost = wear.value(level) as u16;
                    match wearer {
                        Living::Player(index)
                            if !self.players[index].game_mode.is_invulnerable() =>
                        {
                            self.wear_equipment(index, 8, cost, 52)
                        }
                        Living::Mob(_) | Living::Stand(_) if self.wear_boots(wearer, cost) => {
                            next = 0;
                            speed = 0.;
                            efficiency = 0.;
                            break;
                        }
                        _ => (),
                    }
                }
                Action::TickSound(sound, playback) => {
                    let [volume, pitch] = playback.map(|p| p.sample(|| self.rng.next_f32()));
                    self.entity_sound_from(
                        sound,
                        [x, y, z],
                        volume,
                        pitch,
                        wearer.sound_source(self),
                    );
                }
                Action::TickParticle(name, [height, scale], providers) => {
                    let Some(id) =
                        StaticRegistry::get("minecraft:particle_type").and_then(|r| r.id_of(name))
                    else {
                        continue;
                    };
                    let bounds = wearer.bounds(self);
                    let width = bounds.max[0] - bounds.min[0];
                    let mut offset = || f64::from(self.rng.next_f32() - 0.5) * width;
                    let packet = encode(&play::LevelParticles {
                        particle_id: id as i32,
                        override_limiter: false,
                        always_show: false,
                        uniform: false,
                        position: [x + offset(), y + f64::from(height), z + offset()],
                        delta: [
                            dx as f32 * scale,
                            providers[0].sample(|| self.rng.next_f32()),
                            dz as f32 * scale,
                        ],
                        speed: providers[1].sample(|| self.rng.next_f32()),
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
        if changed || replaced {
            match wearer {
                Living::Player(index) => self.players[index].set_location_groups(next, replaced),
                Living::Mob(slot) => {
                    self.entities
                        .mob_mut(slot)
                        .effects
                        .set_location(next, speed, efficiency);
                }
                Living::Stand(slot) => {
                    self.entities
                        .stand_mut(slot)
                        .effects
                        .set_location(next, speed, efficiency);
                }
            }
        }
    }

    fn wear_boots(&mut self, wearer: Living, cost: u16) -> bool {
        match wearer {
            Living::Player(_) => false,
            Living::Mob(slot) => self.wear_mob_armour(slot, 2, "feet", cost),
            Living::Stand(slot) => self.wear_stand_gear(slot, crate::entity::stand::FEET, cost),
        }
    }

    pub(super) fn wear_mob_armour(&mut self, slot: Slot, index: u8, name: &str, cost: u16) -> bool {
        let mob = self.entities.mob_mut(slot);
        let id = mob.id;
        let damage = |mob: &crate::entity::mob::Mob| {
            (mob.equipment(name)).integer_component("minecraft:damage", Some(0))
        };
        let before = damage(mob);
        if !mob.wear_armour(name, cost, &mut self.rng) {
            if damage(mob) != before {
                let after = mob.equipment(name);
                let slots = &[(index, after.public().into_owned())];
                let body = encode(&play::SetEquipment {
                    entity_id: id,
                    slots,
                });
                self.broadcast_entity(id, body);
            }
            return false;
        }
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
        let context = Living::Player(index).enchantment_context(self);
        let held = 36 + self.players[index].inventory.selected();
        for (slot, mask, event) in crate::inventory::ARMOUR
            .zip([HEAD, enchantments::CHEST, enchantments::LEGS, FEET])
            .zip([49, 50, 51, 52])
            .map(|((slot, mask), event)| (slot, mask, event))
            .chain([
                (held, MAIN, 47),
                (crate::inventory::OFF_HAND, enchantments::OFF, 48),
            ])
        {
            let stack = self.players[index].inventory.slot(slot);
            for (damage, wear) in enchantments::retaliation(stack, mask, context, &mut self.rng) {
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

    pub(super) fn player_frost(&mut self, index: usize) {
        let boots = self.players[index].inventory.slot(8);
        if enchantments::list(boots, false).is_empty() {
            return;
        }
        let context = Living::Player(index).enchantment_context(self);
        let radius = enchantments::effects(boots, FEET)
            .filter_map(|(level, effect)| {
                if let Action::Frost(radius) = effect.action
                    && context.matches(effect.condition, level, &mut Some(&mut self.rng))
                {
                    Some(radius.value(level))
                } else {
                    None
                }
            })
            .fold(0., f32::max);
        self.frost_walk(self.players[index].position, radius);
    }

    pub(super) fn frost_walk(&mut self, position: [f64; 3], radius: f32) {
        if radius <= 0.0 {
            return;
        }
        let centre = block_at(position);
        let width = radius.min(MAX_FROST).ceil() as i32;
        let mut level = blocks!(self);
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
                    level.emit_game_event(pos, game_event::BLOCK_PLACE, block::FROSTED_ICE);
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
        let mut level = blocks!(self);
        let next = if melts { advance(state) } else { state };
        if next != state {
            level.set_block(pos, next, flags::DEFAULT);
            let event = if next == melted {
                game_event::BLOCK_DESTROY
            } else {
                game_event::BLOCK_CHANGE
            };
            level.emit_machine_event(pos, event);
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
    use glowberry_data::property::{LEVEL, WATERLOGGED};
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
        game.frost_walk([6.5, 81.0, 6.5], 3.);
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
