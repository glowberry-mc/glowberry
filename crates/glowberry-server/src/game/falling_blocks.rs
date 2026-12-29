use bytes::Bytes;
use glowberry_data::{
    BlockState, EntityTypeId, block,
    property::{Direction, WATERLOGGED},
};
use glowberry_nbt::Compound;
use glowberry_protocol::{
    encode,
    item::ItemStack,
    packets::{
        block::{AddTransientBlock, BlockPos, BlockUpdate, LevelEvent},
        play::{self, EntityData},
    },
};
use smallvec::SmallVec;
use uuid::Uuid;

use super::{Game, items::position_sync, projectiles::HitSource, ray::Ray};
use crate::{
    block::{flags, gravity, relative},
    block_entity::BlockEntityData,
    entity::{
        Slot,
        falling_block::{self, FallingBlock},
        intersects,
        item::BLOCK_DROP_DELAY,
        mob::block_at,
    },
    vitals::DamageKind,
    world::chunk::ChunkPos,
};

impl Game {
    pub(super) fn spawn_falling_block(
        &mut self,
        pos: BlockPos,
        state: BlockState,
        damage_per_block: f32,
        block_entity: Option<Box<Compound>>,
    ) {
        let position = [
            f64::from(pos.x) + 0.5,
            f64::from(pos.y),
            f64::from(pos.z) + 0.5,
        ];
        let mut entity = FallingBlock::new(crate::host::uuid().as_u128(), position, state);
        entity.id = self.next_entity_id;
        self.next_entity_id += 1;
        entity.damage_per_block = damage_per_block;
        entity.hurt_entities = damage_per_block > 0.0;
        entity.cancel_drop = state.block() == block::SUSPICIOUS_SAND.block()
            || state.block() == block::SUSPICIOUS_GRAVEL.block();
        entity.block_entity = block_entity.map(Into::into);
        self.entities.add_falling_block(entity);
    }

    pub(super) fn tick_falling_block(&mut self, slot: Slot) {
        let entity = self.entities.falling_block(slot);
        let before = entity.pos;
        if entity.removed
            || !self
                .world
                .has_entity_chunk(ChunkPos::containing(before[0], before[2]))
        {
            return;
        }
        if entity.state.data().is_air() {
            self.entities.falling_block_mut(slot).removed = true;
            return;
        }

        self.entities.falling_block_mut(slot).advance(&self.world);
        self.entities.refile(slot, before);
        self.body_came_down(slot, before, self.entities.falling_block(slot).on_ground);
        let entity = self.entities.falling_block(slot);
        let mut at = block_at(entity.pos);
        let mut hardened = None;
        if let Some(concrete) = gravity::hardened(entity.state) {
            if entity
                .velocity
                .iter()
                .map(|component| component * component)
                .sum::<f64>()
                > 1.0
                && let Some((hit, _)) = Ray::between(before, entity.pos).target(&self.world, true)
                && self.water_at(hit)
            {
                at = hit;
                hardened = Some(concrete);
            } else if self.water_at(at) {
                hardened = Some(concrete);
            }
        }

        if entity.on_ground || hardened.is_some() {
            if entity.on_ground {
                self.falling_block_impact(slot);
            }
            self.land_falling_block(slot, at, hardened);
        } else if entity.age > 600
            || (entity.age > 100 && !(self.world.min_y()..=self.world.max_y()).contains(&at.y))
        {
            self.finish_falling_block(slot, at, false);
        }

        self.falling_contact(slot);
        if self.tick_moving_portal(slot, before) {
            return;
        }
        let entity = self.entities.falling_block_mut(slot);
        let drag = f64::from(0.98_f32);
        entity.velocity = entity.velocity.map(|component| component * drag);
    }

    fn water_at(&self, pos: BlockPos) -> bool {
        self.world.block(pos).data().fluid.is_water()
    }

    fn falling_block_impact(&mut self, slot: Slot) {
        let entity = self.entities.falling_block(slot);
        let distance = (entity.fall_distance - 1.0).ceil() as f32;
        let damage = (distance * entity.damage_per_block)
            .floor()
            .min(entity.max_damage as f32);
        if entity.hurt_entities && damage > 0.0 {
            let kind = if entity.anvil() {
                DamageKind::FallingAnvil
            } else if glowberry_data::tags::block::SPELEOTHEMS.contains(entity.state.block().0) {
                DamageKind::FallingStalactite
            } else {
                DamageKind::FallingBlock
            };
            let bounds = entity.bounds();
            let source = HitSource {
                direct: Some(entity.id),
                ..HitSource::default()
            };
            let mut mobs = SmallVec::<[Slot; 8]>::new();
            self.entities.visit_sections(&bounds, |target| {
                if target.is_mob() && intersects(&bounds, &self.entities.mob(target).bbox()) {
                    mobs.push(target);
                }
            });
            for target in mobs {
                self.damage_mob_from(target, damage, kind.registry_name(), source, 0, false);
            }
            for index in 0..self.players.len() {
                if intersects(&bounds, &self.players[index].hitbox()) {
                    self.hurt_with_source(index, kind, damage, source);
                }
            }

            if self.entities.falling_block(slot).anvil()
                && self.rng.next_f32() < 0.05 + 0.05 * distance
            {
                self.entities.falling_block_mut(slot).chip_anvil();
            }
        }
        self.entities.falling_block_mut(slot).fall_distance = 0.0;
    }

    fn land_falling_block(&mut self, slot: Slot, pos: BlockPos, hardened: Option<BlockState>) {
        let entity = self.entities.falling_block(slot);
        let previous = self.world.block(pos);
        if previous.block() == block::MOVING_PISTON.block() {
            let velocity = &mut self.entities.falling_block_mut(slot).velocity;
            *velocity = [velocity[0] * 0.7, velocity[1] * -0.5, velocity[2] * 0.7];
            return;
        }

        let mut state = hardened.unwrap_or(entity.state);
        let beneath = self.world.block(relative(pos, Direction::Down));
        if !entity.cancel_drop
            && previous.data().is_replaceable()
            && (hardened.is_some()
                || !gravity::falls_through::<crate::world::World>(&self.rules, beneath))
        {
            let fluid = previous.data().fluid;
            if fluid.is_source() && fluid.is_water() {
                state = state.with(WATERLOGGED, true).unwrap_or(state);
            }
            let carried = entity.block_entity.clone();
            let mut level = blocks!(self);
            if (level.behaviour(state).supported)(&level, pos, state)
                && level.set_block(pos, state, flags::DEFAULT)
            {
                let effects = level.effects;
                self.apply_effects(effects);
                if let Some(data) = carried
                    && let Some(kind) = self.world.block(pos).block().data().block_entity_type()
                {
                    self.restore_falling_block_data(pos, kind.name(), &data);
                }
                // The ordinary chunk update comes later. Show the landing
                // to the entity's viewers before removing it.
                let id = self.entities.falling_block(slot).id;
                let update = BlockUpdate {
                    pos,
                    state: self.world.block(pos),
                };
                self.broadcast_entity(id, encode(&update));
                self.broadcast_entity(id, encode(&AddTransientBlock(update)));
                self.finish_falling_block(slot, pos, true);
                return;
            }
        }
        self.finish_falling_block(slot, pos, false);
    }

    fn restore_falling_block_data(&mut self, pos: BlockPos, kind: &str, carried: &Compound) {
        let mut nbt = self
            .world
            .block_entity(pos)
            .map_or_else(Compound::new, |be| {
                be.data.save_nbt(pos, self.world.game_time())
            });
        for (key, value) in carried.iter() {
            nbt.insert(key, value.clone());
        }
        nbt.insert("id", kind);
        nbt.insert("x", pos.x);
        nbt.insert("y", pos.y);
        nbt.insert("z", pos.z);
        self.world
            .set_block_entity(pos, BlockEntityData::from_nbt(Box::new(nbt)));
    }

    fn finish_falling_block(&mut self, slot: Slot, pos: BlockPos, placed: bool) {
        let entity = self.entities.falling_block_mut(slot);
        entity.removed = true;
        let impact = entity.on_ground;
        let anvil = entity.anvil();
        let state = entity.state;
        let cancelled = entity.cancel_drop;
        let drop = !placed
            && !cancelled
            && entity.drop_item
            && self
                .world
                .game_rules()
                .get_bool("minecraft:entity_drops", true);
        if impact {
            let event = match (placed, anvil, state.block().name()) {
                (true, true, _) => Some(1031),  // Anvil lands.
                (false, true, _) => Some(1029), // Anvil breaks.
                (false, _, "minecraft:icicle") => Some(1055),
                (
                    false,
                    _,
                    "minecraft:suspicious_sand"
                    | "minecraft:suspicious_gravel"
                    | "minecraft:pointed_dripstone"
                    | "minecraft:sulfur_spike",
                ) => Some(LevelEvent::DESTROY_BLOCK),
                _ => None,
            };
            if let Some(event) = event {
                let mut level = blocks!(self);
                level.level_event(None, event, pos, i32::from(state.id()));
                let effects = level.effects;
                self.apply_effects(effects);
            }
        }
        if drop {
            let velocity = [
                self.rng.next_f64() * 0.2 - 0.1,
                0.2,
                self.rng.next_f64() * 0.2 - 0.1,
            ];
            let position = self.entities.falling_block(slot).pos;
            self.spawn_item(
                position,
                velocity,
                ItemStack::new(state.block().as_item(), 1, None),
                BLOCK_DROP_DELAY,
                None,
            );
        }
    }
}

pub(super) fn pairing(entity: &FallingBlock) -> SmallVec<[Bytes; 3]> {
    let [yaw, pitch] = entity.rotation;
    let add = encode(&play::AddEntity {
        entity_id: entity.id,
        uuid: Uuid::from_u128(entity.uuid),
        kind: i32::from(EntityTypeId::from_name(falling_block::NAME).unwrap().0),
        position: entity.pos,
        yaw,
        pitch,
        head_yaw: yaw,
        velocity: entity.velocity,
        data: i32::from(entity.state.id()),
    });
    let mut packets = smallvec::smallvec![add];
    let mut values = SmallVec::<[_; 2]>::new();
    if entity.no_gravity {
        values.push((play::ENTITY_NO_GRAVITY, EntityData::Bool(true)));
    }
    if entity.origin != BlockPos::default() {
        values.push((
            play::FALLING_BLOCK_ORIGIN,
            EntityData::BlockPos(entity.origin),
        ));
    }
    if !values.is_empty() {
        packets.push(encode(&play::SetEntityData {
            entity_id: entity.id,
            values: &values,
        }));
    }
    packets
}

impl Game {
    pub(super) fn sync_falling_block(&self, slot: Slot, has_viewers: bool) {
        let entity = self.entities.falling_block(slot);
        if has_viewers && !entity.removed && entity.age % 20 == 0 {
            self.broadcast_entity(
                entity.id,
                position_sync(entity.id, entity.pos, entity.rotation, entity.on_ground),
            );
            self.broadcast_entity(
                entity.id,
                encode(&play::SetEntityMotion {
                    entity_id: entity.id,
                    velocity: entity.velocity,
                }),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{fmt::Write, path::Path};

    use glowberry_data::{
        BlockId,
        property::{DISTANCE, PERSISTENT},
    };
    use glowberry_nbt::Tag;

    use super::*;
    use crate::{
        entity::{FALLING_BLOCKS, ITEMS},
        game::entity_chunks::tests::{TestWorld, load, open_game},
        rng::Rng,
    };

    const FLOOR: i32 = 80;
    const ORIGIN: ChunkPos = ChunkPos { x: 0, z: 0 };

    fn edit(game: &mut Game, pos: BlockPos, state: BlockState) {
        let mut level = blocks!(game);
        level.set_block(pos, state, flags::DEFAULT);
        let effects = level.effects;
        game.apply_effects(effects);
    }

    fn step(game: &mut Game, random_speed: i32) {
        game.world.tick();
        game.run_scheduled_ticks();
        game.random_tick_chunk(ORIGIN, random_speed);
        game.tick_entities();
        game.sweep_entities();
    }

    fn new_test_world() -> (TestWorld, Game) {
        let dir =
            TestWorld(std::env::temp_dir().join(format!("glowberry-gravity-{}", Uuid::new_v4())));
        let mut game = open_game(&dir.0);
        for x in -1..=1 {
            for z in -1..=1 {
                load(&mut game, ChunkPos { x, z });
            }
        }
        game.rng = Rng::seeded(42);
        (dir, game)
    }

    fn position(x: i32, dy: i32, z: i32) -> BlockPos {
        BlockPos::new(x, FLOOR + dy, z)
    }

    fn trace_gravity(game: &mut Game) -> String {
        let mut trace = String::new();
        for (case, x, z) in [
            ("column", 2, 2),
            ("torch", 6, 2),
            ("water", 10, 2),
            ("concrete", 2, 6),
            ("anvil", 6, 6),
            ("dripstone", 10, 6),
            ("scaffolding", 2, 10),
            ("slab", 6, 10),
            ("suspicious", 10, 10),
            ("dragon_egg", 13, 2),
        ] {
            edit(game, position(x, 0, z), block::STONE);
            let mut pig = None;
            let source = match case {
                "column" => {
                    edit(game, position(x, 7, z), block::STONE);
                    edit(game, position(x, 8, z), block::SAND);
                    edit(game, position(x, 9, z), block::SAND);
                    step(game, 0);
                    step(game, 0);
                    edit(game, position(x, 7, z), block::AIR);
                    None
                }
                "torch" => {
                    edit(game, position(x, 1, z), block::TORCH);
                    Some(block::SAND)
                }
                "slab" => {
                    edit(game, position(x, 1, z), block::STONE_SLAB);
                    Some(block::SAND)
                }
                "water" | "concrete" => {
                    for (dx, dz) in [(0, -1), (0, 1), (1, 0), (-1, 0)] {
                        for dy in 1..=3 {
                            edit(game, position(x + dx, dy, z + dz), block::STONE);
                        }
                    }
                    for dy in 1..=3 {
                        edit(game, position(x, dy, z), block::WATER);
                    }
                    Some(if case == "concrete" {
                        block::WHITE_CONCRETE_POWDER
                    } else {
                        block::SAND
                    })
                }
                "anvil" | "dripstone" => {
                    let id = game.next_entity_id;
                    game.summon(
                        "minecraft:pig",
                        [f64::from(x) + 0.5, f64::from(FLOOR + 1), f64::from(z) + 0.5],
                        Compound::new()
                            .with("NoAI", true)
                            .with("Health", 50.0_f32)
                            .with(
                                "attributes",
                                vec![Tag::compound(
                                    Compound::new()
                                        .with("id", "minecraft:max_health")
                                        .with("base", 50.0),
                                )],
                            ),
                    )
                    .unwrap();
                    pig = Some(game.entities.by_id(id).unwrap());
                    if case == "anvil" {
                        Some(block::ANVIL)
                    } else {
                        edit(game, position(x, 9, z), block::STONE);
                        edit(
                            game,
                            position(x, 8, z),
                            block::POINTED_DRIPSTONE
                                .with_str("vertical_direction", "down")
                                .unwrap(),
                        );
                        edit(game, position(x, 9, z), block::AIR);
                        None
                    }
                }
                "scaffolding" => Some(block::SCAFFOLDING.with(DISTANCE, 7).unwrap()),
                "suspicious" => Some(block::SUSPICIOUS_SAND),
                "dragon_egg" => Some(block::DRAGON_EGG),
                _ => unreachable!(),
            };
            if let Some(state) = source {
                let pos = position(x, 8, z);
                edit(game, pos, state);
                if case == "suspicious" {
                    let crate::block_entity::BlockEntityData::Brush(brush) =
                        &mut game.world.block_entity_mut(pos).unwrap().data
                    else {
                        panic!("missing brushable block")
                    };
                    brush
                        .data
                        .insert("LootTable", "minecraft:archaeology/ocean_ruin_warm");
                    brush.data.insert("LootTableSeed", 42_i64);
                }
            }

            for tick in 0..=35 {
                if tick != 0 {
                    step(game, 0);
                }
                write!(trace, "{case} {tick}").unwrap();
                for dy in 1..=9 {
                    let state = game.world.block(position(x, dy, z));
                    if !state.data().is_air() {
                        write!(trace, " {dy}={}", state.id()).unwrap();
                    }
                }
                let mut in_flight = Vec::new();
                for index in 0..game.entities.len() {
                    let slot = game.entities.at(index);
                    let (id, _, [ex, ey, ez]) = game.entities.identity(slot);
                    if slot.pool() == FALLING_BLOCKS && ex as i32 == x && ez as i32 == z {
                        let entity = game.entities.falling_block(slot);
                        if case == "suspicious" {
                            assert!(entity.cancel_drop && entity.block_entity.is_none());
                        }
                        in_flight.push((ey - f64::from(FLOOR), entity.state.id()));
                    }
                    if slot.pool() == ITEMS
                        && (ex - f64::from(x) - 0.5).abs() < 2.5
                        && (ez - f64::from(z) - 0.5).abs() < 2.5
                        && ey >= f64::from(FLOOR - 3)
                    {
                        let item = game
                            .entities
                            .item(game.entities.by_id(id).unwrap())
                            .stack
                            .item();
                        write!(
                            trace,
                            " drop={}",
                            item.name().strip_prefix("minecraft:").unwrap()
                        )
                        .unwrap();
                    }
                }
                in_flight.sort_by(|a, b| a.0.total_cmp(&b.0));
                for (y, state) in in_flight {
                    write!(trace, " fall={state},{y:.8}").unwrap();
                }
                if let Some(slot) = pig {
                    write!(trace, " health={:.1}", game.entities.mob(slot).health).unwrap();
                }
                trace.push('\n');
            }
        }
        trace
    }

    fn trace_leaves(game: &mut Game) -> String {
        let mut trace = String::new();
        let log = BlockPos::new(4, 96, 13);
        let leaf = |i| BlockPos::new(log.x + i, log.y, log.z);
        for trial in 0..32 {
            edit(game, log, block::OAK_LOG);
            for i in (1..=6).rev() {
                edit(
                    game,
                    leaf(i),
                    block::OAK_LEAVES
                        .with(DISTANCE, i as u8)
                        .unwrap()
                        .with(PERSISTENT, i == 6)
                        .unwrap(),
                );
            }
            edit(game, log, block::AIR);
            let mut previous = String::new();
            for tick in 0..=320 {
                if tick != 0 {
                    step(game, 96);
                }
                let row = (1..=6)
                    .map(|i| {
                        let state = game.world.block(leaf(i));
                        state.get(DISTANCE).map_or('.', |d| char::from(b'0' + d))
                    })
                    .collect::<String>();
                if row != previous {
                    writeln!(trace, "leaves {trial} {tick} {row}").unwrap();
                    previous = row;
                }
            }
        }
        trace
    }

    fn leaf_times(trace: &str) -> Vec<u32> {
        let mut previous = *b"123456";
        let mut times = Vec::new();
        for line in trace.lines().filter(|line| line.starts_with("leaves ")) {
            let mut fields = line.split_whitespace().skip(2);
            let tick = fields.next().unwrap().parse::<u32>().unwrap();
            let states: [u8; 6] = fields.next().unwrap().as_bytes().try_into().unwrap();
            if let Some(expected) =
                [b"123456", b"323456", b"343456", b"545456", b"565656"].get(tick as usize)
            {
                assert_eq!(&states, *expected, "distance propagated at {line}");
            } else {
                assert_ne!(states[5], b'.', "persistent leaf decayed at {line}");
                for (&old, &new) in previous.iter().zip(&states) {
                    if new == b'.' && old != b'.' {
                        assert!(
                            tick >= 5 && (old == b'7' || tick <= 6),
                            "premature decay at {line}"
                        );
                        times.push(tick.saturating_sub(6));
                    }
                }
            }
            previous = states;
        }
        times.sort_unstable();
        times
    }

    #[test]
    fn vanilla_gravity_and_decay() {
        let (_dir, mut game) = new_test_world();
        let mut trace = trace_gravity(&mut game);
        for expected in [
            format!(
                "column 2 9={} fall={},7.96000000",
                block::SAND.id(),
                block::SAND.id()
            ),
            format!("column 23 1={} 2={}", block::SAND.id(), block::SAND.id()),
            format!("torch 21 1={} drop=sand", block::TORCH.id()),
            format!(
                "water 21 1={} 2={} 3={}",
                block::SAND.id(),
                block::WATER.id(),
                block::WATER.id()
            ),
            format!(
                "concrete 16 1={} 2={} 3={}",
                block::WATER.id(),
                block::WATER.id(),
                block::WHITE_CONCRETE.id()
            ),
            "suspicious 21".into(),
            "dripstone 21 drop=pointed_dripstone health=14.0".into(),
        ] {
            assert!(
                trace.lines().any(|line| line == expected),
                "missing {expected}:\n{trace}"
            );
        }
        trace.push_str(&trace_leaves(&mut game));
        let decay = leaf_times(&trace);
        assert!(
            (157..=160).contains(&decay.len()),
            "decayed {}",
            decay.len()
        );
        game.world.shutdown();

        if let Some(path) = std::env::var_os("GLOWBERRY_GRAVITY_ACTUAL") {
            std::fs::write(path, &trace).unwrap();
        }
        if let Some(path) = std::env::var_os("GLOWBERRY_GRAVITY_TRACE") {
            compare_vanilla(&trace, Path::new(&path), &decay);
        }
    }

    #[test]
    fn winter_blocks_match_vanilla_support_and_melt() {
        use glowberry_data::property::{
            AGE, THICKNESS, Thickness, VERTICAL_DIRECTION, VerticalDirection,
        };

        let (_dir, mut game) = new_test_world();
        let at = position(5, 8, 5);
        let above = relative(at, Direction::Up);
        let below = relative(at, Direction::Down);
        let icicle = block::ICICLE
            .with(VERTICAL_DIRECTION, VerticalDirection::Down)
            .unwrap();
        edit(&mut game, above, block::STONE);
        edit(&mut game, at, icicle);
        edit(&mut game, below, icicle);
        assert_eq!(
            game.world.block(at).get(THICKNESS),
            Some(Thickness::Frustum)
        );
        edit(&mut game, above, block::AIR);
        step(&mut game, 0);
        assert_eq!(game.world.block(below), icicle);
        step(&mut game, 0);
        assert_eq!(game.world.block(at), block::AIR);
        assert_eq!(game.world.block(below), block::AIR);
        let falls = (0..game.entities.len())
            .filter(|&index| {
                let slot = game.entities.at(index);
                slot.pool() == FALLING_BLOCKS
                    && game.entities.falling_block(slot).state.block() == block::ICICLE.block()
            })
            .count();
        assert_eq!(falls, 2);

        let support = position(8, 8, 8);
        let crystal = relative(support, Direction::Up);
        edit(&mut game, support, block::STONE);
        edit(
            &mut game,
            crystal,
            block::ICE_CRYSTAL.with(WATERLOGGED, true).unwrap(),
        );
        edit(&mut game, support, block::AIR);
        assert_eq!(game.world.block(crystal), block::WATER);

        edit(&mut game, above, block::STONE);
        edit(&mut game, at, icicle);
        edit(&mut game, below, icicle);
        edit(&mut game, position(5, 5, 5), block::MAGMA_BLOCK);
        let mut level = blocks!(game);
        for pos in [at, below] {
            let state = level.block(pos);
            (level.behaviour(state).random_tick)(&mut level, pos, state, &mut game.rng);
        }
        assert_eq!(level.block(at), icicle);
        assert_eq!(level.block(below), block::AIR);

        let brittle = position(11, 8, 11);
        edit(&mut game, brittle, block::BRITTLE_ICE);
        let at = [11.5, f64::from(brittle.y + 1), 11.5];
        for (mob, age) in [("stray", 0), ("frostbite", 0), ("pig", 1)] {
            game.summon(&format!("minecraft:{mob}"), at, rooted())
                .unwrap();
            step(&mut game, 0);
            step(&mut game, 0);
            assert_eq!(game.world.block(brittle).get(AGE), Some(age));
        }
        for _ in 0..72 {
            step(&mut game, 0);
        }
        assert_eq!(game.world.block(brittle), block::AIR);
        game.world.shutdown();
    }

    /// A mob that falls and lands but never walks. `NoAI` would hang it in the air.
    fn rooted() -> Compound {
        let still = Compound::new()
            .with("id", "minecraft:movement_speed")
            .with("base", 0.0);
        Compound::new().with("attributes", vec![Tag::compound(still)])
    }

    #[test]
    fn stationary_players_and_pigs_crack_brittle_ice_every_24_ticks() {
        use glowberry_data::property::AGE;
        use glowberry_protocol::packets::play::GameMode;

        let (_dir, mut game) = new_test_world();
        let under_pig = position(10, 0, 10);
        let under_player = position(12, 0, 10);
        for pos in [under_pig, under_player] {
            edit(&mut game, pos, block::BRITTLE_ICE);
        }
        game.summon("minecraft:pig", [10.5, 81.0, 10.5], rooted())
            .unwrap();
        step(&mut game, 0);
        super::super::entity_chunks::tests::join_probe(&mut game, [12.5, 81.0, 10.5]);
        game.players[0].game_mode = GameMode::Survival;
        game.players[0].on_ground = true;
        for elapsed in 0..=72 {
            game.world.tick();
            game.tick_dimension();
            let expected = (elapsed < 72).then_some(1 + elapsed / 24);
            assert_eq!(game.world.block(under_pig).get(AGE), expected, "{elapsed}");
            assert_eq!(
                game.world.block(under_player).get(AGE),
                expected,
                "{elapsed}"
            );
        }
        assert_eq!(game.world.block(under_player), block::AIR);
        game.world.shutdown();
    }

    #[test]
    fn a_fractional_fall_onto_an_icicle_deals_one_damage() {
        use glowberry_data::property::{VERTICAL_DIRECTION, VerticalDirection};
        use glowberry_protocol::packets::play::GameMode;

        let (_dir, mut game) = new_test_world();
        let tip = position(4, 0, 4);
        edit(&mut game, relative(tip, Direction::Down), block::STONE);
        edit(
            &mut game,
            tip,
            block::ICICLE
                .with(VERTICAL_DIRECTION, VerticalDirection::Up)
                .unwrap(),
        );
        let landed = [4.5, 80.6875, 4.5];
        let start = [landed[0], landed[1] + 1.25, landed[2]];
        super::super::entity_chunks::tests::join_probe(&mut game, landed);
        let player = &mut game.players[0];
        player.game_mode = GameMode::Survival;
        player.spawn_protection = 0;
        player.on_ground = true;
        game.moved(0, start, false);
        assert_eq!(game.players[0].vitals.health, 19.0);

        game.summon("minecraft:pig", start, rooted()).unwrap();
        let pig = game.entities.mob_slots().next().unwrap();
        for _ in 0..20 {
            game.tick_entities();
            if game.entities.mob(pig).on_ground {
                break;
            }
        }
        assert_eq!(game.entities.mob(pig).health, 9.0);
        game.world.shutdown();
    }

    #[test]
    fn a_waterlogged_icicle_tip_cannot_grow() {
        use glowberry_data::property::{VERTICAL_DIRECTION, VerticalDirection};

        let (_dir, mut game) = new_test_world();
        let icicle = block::ICICLE
            .with(VERTICAL_DIRECTION, VerticalDirection::Down)
            .unwrap();
        for (x, waterlogged) in [(4, false), (6, true)] {
            let at = position(x, 10, 4);
            let extension = relative(at, Direction::Down);
            edit(&mut game, relative(at, Direction::Up), block::PACKED_ICE);
            edit(
                &mut game,
                at,
                icicle.with(WATERLOGGED, waterlogged).unwrap(),
            );
            let mut rng = Rng::seeded(42);
            let mut level = blocks!(game);
            for _ in 0..2000 {
                let state = level.block(at);
                (level.behaviour(state).random_tick)(&mut level, at, state, &mut rng);
                if level.block(extension) != block::AIR {
                    break;
                }
            }
            assert_eq!(
                level.block(extension),
                if waterlogged { block::AIR } else { icicle }
            );
        }
        game.world.shutdown();
    }

    fn compare_vanilla(trace: &str, path: &Path, decay: &[u32]) {
        let vanilla = std::fs::read_to_string(path).unwrap();
        let actual = trace
            .lines()
            .take_while(|line| !line.starts_with("leaves "));
        let expected = vanilla
            .lines()
            .filter(|line| !line.starts_with("family "))
            .take_while(|line| !line.starts_with("leaves "));
        let expected = expected.filter(|line| {
            !line.starts_with("icicle ")
                && !line.starts_with("ice_crystal ")
                && !line.starts_with("brittle ")
        });
        assert_eq!(actual.clone().count(), expected.clone().count());
        for (actual, expected) in actual.zip(expected) {
            let normalise = |row: &str| {
                let mut words = row
                    .split_whitespace()
                    .map(str::to_owned)
                    .collect::<Vec<_>>();
                if words[0] == "anvil"
                    && let Some(value) = words.get_mut(2)
                    && let Some(id) = value.strip_prefix("1=")
                {
                    assert!(
                        [block::ANVIL, block::CHIPPED_ANVIL]
                            .iter()
                            .any(|state| id == state.id().to_string())
                    );
                    *value = "1=anvil".into();
                }
                words
            };
            let actual = normalise(actual);
            let expected = normalise(expected);
            assert_eq!(actual.len(), expected.len(), "{actual:?} vs {expected:?}");
            for (a, b) in actual.iter().zip(&expected) {
                if let (Some((a_state, a_y)), Some((b_state, b_y))) =
                    (a.split_once(','), b.split_once(','))
                {
                    assert_eq!(a_state, b_state);
                    assert!(
                        (a_y.parse::<f64>().unwrap() - b_y.parse::<f64>().unwrap()).abs() <= 2e-8,
                        "{actual:?} vs {expected:?}"
                    );
                } else {
                    assert_eq!(a, b, "{actual:?} vs {expected:?}");
                }
            }
        }
        let vanilla_decay = leaf_times(&vanilla);
        let median = |times: &[u32]| times[times.len() / 2];
        let mean = |times: &[u32]| f64::from(times.iter().sum::<u32>()) / times.len() as f64;
        eprintln!(
            "leaf decay after the six-tick distance update: Glowberry {} leaves, median {} and mean {:.1} ticks; vanilla {} leaves, median {} and mean {:.1} ticks",
            decay.len(),
            median(decay),
            mean(decay),
            vanilla_decay.len(),
            median(&vanilla_decay),
            mean(&vanilla_decay)
        );
        assert!((mean(decay) - mean(&vanilla_decay)).abs() < 15.0);
    }

    #[test]
    fn an_in_flight_block_reloads_with_its_payload_and_times_out() {
        let (dir, mut game) = new_test_world();
        let pos = [2.5, 90.0, 2.5];
        let payload = Compound::new().with("CustomName", "in flight");
        game.summon(
            "minecraft:falling_block",
            pos,
            Compound::new()
                .with("BlockState", "minecraft:chest")
                .with("Time", 599)
                .with("NoGravity", true)
                .with("TileEntityData", payload.clone()),
        )
        .unwrap();
        step(&mut game, 0);
        game.shutdown_entities();
        game.world.shutdown();

        let mut game = open_game(&dir.0);
        load(&mut game, ORIGIN);
        let falling = game.entities.falling_block(game.entities.at(0));
        assert_eq!(
            falling.state.block(),
            BlockId::from_name("minecraft:chest").unwrap()
        );
        assert_eq!(falling.block_entity.as_deref(), Some(&payload));
        assert_eq!(falling.pos, pos);
        assert_eq!(falling.age, 600);
        step(&mut game, 0);
        let slot = game.entities.at(0);
        assert_eq!(slot.pool(), ITEMS);
        assert_eq!(
            game.entities.item(slot).stack.item().name(),
            "minecraft:chest"
        );

        edit(&mut game, position(5, 0, 2), block::STONE);
        game.summon(
            "minecraft:falling_block",
            [5.5, f64::from(FLOOR + 5), 2.5],
            Compound::new()
                .with("BlockState", "minecraft:chest")
                .with("TileEntityData", payload.clone()),
        )
        .unwrap();
        for _ in 0..20 {
            step(&mut game, 0);
        }
        let landed = position(5, 1, 2);
        assert_eq!(game.world.block(landed), block::CHEST);
        let loaded = game
            .world
            .block_entity(landed)
            .unwrap()
            .data
            .save_nbt(landed, game.world.game_time());
        assert_eq!(loaded.get("CustomName"), payload.get("CustomName"));
        assert_eq!(loaded.int("y"), Some(landed.y));
        game.world.shutdown();
    }
}
