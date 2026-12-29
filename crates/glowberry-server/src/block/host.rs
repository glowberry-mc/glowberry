use super::*;
use crate::{
    block_entity::{
        BlockEntityData, StorageKind,
        furnace::{Furnace, FurnaceKind},
    },
    container::{is_chest_blocked_by, resolve_chest_pair},
    entity::{
        Entities, intersects,
        mob::vanilla::companions::{self, Companion},
    },
    world::World,
};
use engine::{
    BlockEntities, Host, Policy, Sky,
    vanilla::command::CommandSwitch,
    vanilla::redstone::{Fill, held},
};
use glowberry_block_updates::MovingBlock;
use glowberry_data::{BlockState, block};
use glowberry_nbt::Compound;
use glowberry_protocol::packets::block::BlockPos;
impl Blocks<World> for World {
    fn access(&mut self) -> engine::level::Access<'_, World> {
        engine::level::Access::Live(self)
    }
    fn biome(&self, pos: [i32; 3]) -> u16 {
        self.biome(pos)
    }
    fn world(&self) -> Option<&World> {
        Some(self)
    }

    fn world_mut(&mut self) -> Option<&mut World> {
        Some(self)
    }

    fn block(&self, pos: BlockPos) -> BlockState {
        World::block(self, pos)
    }

    fn brightness(&self, pos: BlockPos) -> u8 {
        World::brightness(self, pos)
    }

    fn ambient_brightness(&self, pos: BlockPos) -> u8 {
        self.local_brightness(pos, self.sky_darken())
    }

    fn block_entity_data(&self, pos: BlockPos) -> Option<Box<Compound>> {
        // Only start_fall reads this snapshot. A falling suspicious block shatters and carries no archaeology loot.
        self.block_entity(pos)
            .filter(|be| !matches!(be.data, BlockEntityData::Brush(_)))
            .map(|be| Box::new(be.data.save_nbt(pos, self.game_time())))
    }

    fn water_evaporates(&self) -> bool {
        self.dimension().water_evaporates()
    }

    fn min_y(&self) -> i32 {
        World::min_y(self)
    }

    fn max_y(&self) -> i32 {
        World::max_y(self)
    }

    fn set_block(&mut self, pos: BlockPos, state: BlockState) -> Option<BlockState> {
        self.replace_block(pos, state, false, &mut Vec::new())
    }

    fn replace_block(
        &mut self,
        pos: BlockPos,
        state: BlockState,
        quiet: bool,
        effects: &mut Vec<Effect>,
    ) -> Option<BlockState> {
        let old = self.set_block_with_drops(pos, state, quiet, |stack| {
            effects.push(Effect::DropItem { pos, stack })
        })?;
        if old.block() != state.block()
            && state.block().data().block_entity_type().is_some()
            && let Some(kind) = FurnaceKind::from_id(state.block().name())
        {
            self.set_block_entity(pos, BlockEntityData::Furnace(Box::new(Furnace::new(kind))));
        }
        if old.block() != state.block()
            && glowberry_data::tags::block::CAMPFIRES.contains(state.block().0)
        {
            self.set_block_entity(pos, BlockEntityData::Campfire(Box::default()));
        }
        if state.block() == block::CRAFTER.block() {
            use crate::block_entity::{StorageBlockEntity, StorageItems};
            use glowberry_data::property::TRIGGERED;
            if old.block() != state.block() {
                self.set_block_entity(
                    pos,
                    BlockEntityData::Storage(StorageBlockEntity::new(StorageKind::Crafter)),
                );
            }
            if old.get(TRIGGERED) != state.get(TRIGGERED)
                && let Some(storage) = self.block_entity_mut(pos).and_then(|e| e.as_storage_mut())
                && let StorageItems::Crafter {
                    triggered, slots, ..
                } = &mut *storage.items
            {
                *triggered = state.get(TRIGGERED) == Some(true);
                if *triggered
                    && slots[4].item().name() == "minecraft:filled_map"
                    && let Some(id) = crate::crafting::maps::id(&slots[4])
                {
                    self.maps().can_extend(id);
                }
            }
        }
        if old.block() != state.block() && state.block() == block::BREWING_STAND.block() {
            use crate::block_entity::{StorageBlockEntity, StorageKind};
            self.set_block_entity(
                pos,
                BlockEntityData::Storage(StorageBlockEntity::new(StorageKind::BrewingStand)),
            );
        }
        if old.block() != state.block() && super::is_daylight_detector(state) {
            self.watch_daylight_detector(pos);
        }
        Some(old)
    }
}

impl Sky for World {
    fn sky_light(&self, pos: BlockPos) -> u8 {
        self.sky_light(pos)
    }
    fn sky_darken(&self) -> u8 {
        self.sky_darken()
    }
    fn sun_angle(&self) -> f32 {
        self.sun_angle()
    }
}
impl BlockEntities for World {
    fn comparator(&self, pos: BlockPos) -> Option<u8> {
        Some(match self.block_entity(pos)?.data {
            BlockEntityData::Comparator(value) => value,
            _ => 0,
        })
    }
    fn set_comparator(&mut self, pos: BlockPos, signal: u8) {
        self.set_block_entity(pos, BlockEntityData::Comparator(signal));
    }
    fn head_sound(&self, pos: BlockPos) -> Option<&str> {
        let nbt = self.block_entity(pos)?.data.metadata()?;
        nbt.str("note_block_sound")
            .filter(|name| glowberry_protocol::codec::valid_identifier(name))
    }
    fn command_switch(&self, pos: BlockPos) -> Option<CommandSwitch> {
        Some(self.command_block(pos)?.switch())
    }
    fn set_command_switch(&mut self, pos: BlockPos, switch: CommandSwitch) {
        if let Some(block) = self.command_block_mut(pos) {
            block.powered = switch.powered;
            block.auto = switch.auto;
            block.met = switch.met;
            block.orders.successes = switch.successes;
        }
    }
    fn power_latch(&self, pos: BlockPos) -> Option<bool> {
        Some(self.structure_block(pos)?.powered)
    }
    fn set_power_latch(&mut self, pos: BlockPos, powered: bool) {
        if let Some(block) = self.structure_block_mut(pos) {
            block.powered = powered;
        }
    }
    fn test_block(
        &self,
        pos: BlockPos,
    ) -> Option<(glowberry_data::property::TestBlockAction, bool)> {
        let BlockEntityData::Test(block) = &self.block_entity(pos)?.data else {
            return None;
        };
        Some((block.mode, block.powered))
    }
    fn set_test_power(&mut self, pos: BlockPos, powered: bool) {
        if let Some(entity) = self.block_entity_mut(pos)
            && let BlockEntityData::Test(block) = &mut entity.data
        {
            block.powered = powered;
            if powered && block.mode == glowberry_data::property::TestBlockAction::Log {
                tracing::info!("Test log (at {pos:?}): {:?}", block.message);
            }
        }
    }
    fn restart_spring(&mut self, pos: BlockPos) {
        self.restart_spring_clock(pos);
    }
    fn viewers(&self, pos: BlockPos) -> u8 {
        self.open_inventories.viewers(pos).min(255) as u8
    }
    fn moving_block(&self, pos: BlockPos) -> Option<MovingBlock> {
        self.moving_block(pos)
    }
    fn start_moving(&mut self, pos: BlockPos, moving: MovingBlock) {
        self.set_block_entity(pos, BlockEntityData::Moving(moving));
    }
    fn advance_moving(&mut self, pos: BlockPos, moving: MovingBlock) {
        if let Some(entity) = self.block_entity_mut(pos) {
            entity.data = BlockEntityData::Moving(moving);
        }
    }
    fn remove_moving(&mut self, pos: BlockPos) {
        self.remove_block_entity(pos);
    }
    fn inventory_signal(
        &self,
        pos: BlockPos,
        state: BlockState,
        entities: Option<&crate::game::Present<'_>>,
    ) -> u8 {
        let world = self;
        if state
            .get(glowberry_data::property::SCULK_SENSOR_PHASE)
            .is_some()
        {
            return match self.block_entity(pos).map(|entity| &entity.data) {
                Some(BlockEntityData::Sensor(sensor))
                    if state.get(glowberry_data::property::POWER) != Some(0) =>
                {
                    sensor.last
                }
                _ => 0,
            };
        }
        if state.block() == glowberry_data::block::CRAFTER.block() {
            let Some(storage) = world
                .block_entity(pos)
                .and_then(|entity| entity.as_storage())
            else {
                return 0;
            };
            let crate::block_entity::StorageItems::Crafter {
                slots, disabled, ..
            } = &*storage.items
            else {
                return 0;
            };
            return slots
                .iter()
                .enumerate()
                .filter(|(slot, item)| !item.is_empty() || disabled & (1 << slot) != 0)
                .count() as u8;
        }
        let mut fill = Fill::default();
        let mut add = |at: BlockPos| match world.block_entity(at).map(|entity| &entity.data) {
            Some(BlockEntityData::Storage(storage)) => {
                let slots = storage.kind.slots();
                fill.add(held(&storage.items[..slots]), slots);
            }
            Some(BlockEntityData::Furnace(furnace)) => fill.add(held(&furnace.items), 3),
            _ => {
                // An empty container that was never opened has no block entity yet.
                let slots = StorageKind::for_block(state.block()).map_or(0, StorageKind::slots);
                fill.add([], slots);
            }
        };
        if state.get(glowberry_data::property::CHEST_TYPE).is_some() {
            let (first, second) = resolve_chest_pair(pos, |at| self.block(at));
            for half in std::iter::once(first).chain(second) {
                let above = relative(half, Direction::Up);
                if is_chest_blocked_by(self.block(above))
                    || entities.is_some_and(|view| sitting_cat(view.entities, above))
                {
                    return 0;
                }
                add(half);
            }
        } else {
            add(pos);
        }
        fill.signal()
    }
}

fn sitting_cat(entities: &Entities, above: BlockPos) -> bool {
    let min = [above.x, above.y, above.z].map(f64::from);
    let area = glowberry_data::Aabb {
        min,
        max: min.map(|v| v + 1.),
    };
    let mut found = false;
    entities.visit_sections(&area, |slot| {
        if !found && slot.is_mob() {
            let mob = entities.mob(slot);
            found = mob.ty.hooks.companion() == Some(Companion::Cat)
                && companions::sitting(mob)
                && intersects(&area, &mob.bbox());
        }
    });
    found
}

impl Host for World {
    #[cfg(test)]
    fn orientation_roll(
        &mut self,
        pos: BlockPos,
        source: glowberry_data::BlockId,
        start: engine::orientation::Start,
    ) -> u8 {
        crate::game::wire_replay::choose(pos, source, start)
    }
    #[cfg(test)]
    fn oriented_neighbour(
        &mut self,
        pos: BlockPos,
        source: glowberry_data::BlockId,
        frame: Option<engine::orientation::Frame>,
    ) {
        if let Some(trace) = &mut self.trace {
            crate::game::wire_replay::next_call();
            trace.push(crate::world::Traced::Neighbour(
                pos,
                source,
                frame.map(|f| f.index()),
            ));
        }
    }
    fn wire_orientations(&mut self, changes: &[(BlockPos, engine::orientation::Frame)]) {
        #[cfg(test)]
        if let Some(trace) = &mut self.trace {
            for &(pos, frame) in changes {
                crate::game::wire_replay::next_wire();
                trace.push(crate::world::Traced::Orientation(pos, frame.index()));
            }
        }
        if let Some(queue) = &mut self.debug_events
            && queue.subscriptions.wires
        {
            use glowberry_protocol::packets::play::DebugWire;
            queue.pending.extend(
                changes
                    .iter()
                    .take(4096usize.saturating_sub(queue.pending.len()))
                    .map(|&(pos, frame)| {
                        crate::world::DebugUpdate::Wire(DebugWire(pos, frame.index()))
                    }),
            );
        }
    }
    fn debug_neighbour(&mut self, pos: BlockPos) {
        if let Some(queue) = &mut self.debug_events {
            queue.push(glowberry_protocol::packets::play::DebugEvent::Neighbour(
                pos,
            ));
        }
    }

    fn block_event_source(
        &mut self,
        rules: &Rules,
        pos: BlockPos,
        event: u16,
        state: Option<BlockState>,
        attributed: bool,
    ) {
        let at = crate::world::vibrations::centre(pos);
        let before = (!attributed).then(|| self.blame(Default::default()));
        self.game_event(rules, event, at, false, state);
        if let Some(before) = before {
            self.blame(before);
        }
    }
    type Entities<'a> = crate::game::Present<'a>;
    type Rules = Rules;
    type Random = crate::rng::Rng;
    type BlockRandom = glowberry_terrain::random::Legacy;
    fn tip_age() -> u8 {
        thread_local! {
            static GROWTH_RANDOM: std::cell::RefCell<crate::rng::Rng> = std::cell::RefCell::new(crate::rng::new());
        }
        GROWTH_RANDOM.with_borrow_mut(|random| random.below(25) as u8)
    }
    fn block_roll(rng: &mut Self::BlockRandom, n: i32) -> i32 {
        use glowberry_terrain::random::Rng;
        rng.next_int_below(n)
    }
    fn block_pitch_draw(rng: &mut Self::BlockRandom) -> f32 {
        use glowberry_terrain::random::Rng;
        rng.next_float()
    }
    fn sound_pitch_draw(&mut self) -> f32 {
        self.rng.next_f32()
    }
    fn coral_delay(&mut self) -> u32 {
        self.rng.below(40)
    }
    fn block_random(&mut self) -> &mut Self::BlockRandom {
        &mut self.block_random
    }
    fn schedule_fluid(&mut self, pos: BlockPos, state: BlockState) {
        self.schedule_fluid(pos, state)
    }
    fn block_rules(&self) -> &Self::Rules {
        &self.block_rules
    }
    #[cfg(test)]
    fn trace_effect(&mut self, index: usize) {
        if let Some(trace) = &mut self.trace {
            trace.push(crate::world::Traced::Queued(index));
        }
    }
    fn torch_toggles(&mut self) -> &mut Vec<(BlockPos, i64)> {
        &mut self.torch_toggles
    }
    fn handling_tick(&self) -> bool {
        self.handling_tick
    }
}

impl Policy for World {
    type Dispense = Dispense;
    fn random_tick(
        level: &mut BlockWorld<'_>,
        pos: BlockPos,
        state: BlockState,
        rng: &mut <Self as Host>::Random,
    ) {
        copper::tick(level, pos, state, rng)
    }
    fn tnt_angle(&mut self) -> f64 {
        use glowberry_terrain::random::Rng;
        self.block_random.next_double() * std::f64::consts::TAU
    }
    fn tnt_explodes(&self) -> bool {
        self.game_rules().get_bool("minecraft:tnt_explodes", true)
    }
    fn fire_radius(&self) -> i32 {
        self.game_rules()
            .get_int("minecraft:fire_spread_radius_around_player", 128)
    }
    fn pause(item: &Dispense) -> bool {
        matches!(
            item,
            Dispense::TryVehicle(..)
                | Dispense::Target(..)
                | Dispense::Finish(..)
                | Dispense::Craft { .. }
        )
    }
    fn dispense(level: &mut BlockWorld<'_>, pos: BlockPos, state: BlockState) {
        if state.block() == block::CRAFTER.block() {
            vanilla::redstone::crafter::craft(level, pos, state);
        } else {
            dispenser::fire(level, pos, state);
        }
    }
    fn piston_drop(level: &mut BlockWorld<'_>, pos: BlockPos, state: BlockState) {
        let Some(world) = level.world() else {
            level.effects.push(Effect::Drops { pos, state });
            return;
        };
        match world.block_entity(pos).map(|be| &be.data) {
            Some(BlockEntityData::Display(d))
                if matches!(d.contents, crate::block_entity::display::Contents::Pot(..)) =>
            {
                crate::loot::shed(level, pos, state);
            }
            Some(BlockEntityData::Storage(storage)) if storage.kind == StorageKind::ShulkerBox => {
                if world.game_rules().get_bool("minecraft:block_drops", true) {
                    let item =
                        glowberry_protocol::item::ItemStack::new(state.block().as_item(), 1, None);
                    let stack = storage.pack_shulker(item);
                    level.effects.push(Effect::DropItem { pos, stack });
                }
            }
            _ => level.effects.push(Effect::Drops { pos, state }),
        }
    }
}
