use super::*;
use crate::{
    block_entity::{
        BlockEntityData, StorageKind,
        furnace::{Furnace, FurnaceKind},
    },
    container::resolve_chest_pair,
    world::World,
};
use engine::{
    BlockEntities, Host, Policy, Sky,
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
        self.block_entity(pos)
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
        self.replace_block(pos, state, &mut Vec::new())
    }

    fn replace_block(
        &mut self,
        pos: BlockPos,
        state: BlockState,
        effects: &mut Vec<Effect>,
    ) -> Option<BlockState> {
        let old = self.set_block_with_drops(pos, state, |stack| {
            effects.push(Effect::DropItem { pos, stack })
        })?;
        if old == block::BEACON && old != state {
            use glowberry_protocol::packets::block::Sound;
            effects.push(Effect::Sound {
                except: None,
                sound: Sound {
                    sound: glowberry_data::SoundEventId::from_name(
                        "minecraft:block.beacon.deactivate",
                    )
                    .unwrap(),
                    source: Sound::BLOCKS,
                    position: [pos.x, pos.y, pos.z].map(|p| f64::from(p) + 0.5),
                    volume: 1.0,
                    pitch: 1.0,
                    seed: 0,
                },
            });
        }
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
    fn inventory_signal(&self, pos: BlockPos, state: BlockState) -> u8 {
        let world = self;
        if state.block() == glowberry_data::block::CRAFTER.block() {
            let Some(storage) = world
                .block_entity(pos)
                .and_then(|entity| entity.as_storage())
            else {
                return 0;
            };
            let disabled = storage
                .extra
                .as_ref()
                .and_then(|data| data.int_array("disabled_slots"))
                .unwrap_or_default();
            return storage.items[..StorageKind::Crafter.slots()]
                .iter()
                .enumerate()
                .filter(|(slot, item)| !item.is_empty() || disabled.contains(&(*slot as i32)))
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
        // Both halves of a double chest count.
        let (first, second) = resolve_chest_pair(pos, |at| self.block(at));
        add(first);
        if let Some(second) = second {
            add(second);
        }
        fill.signal()
    }
}
impl Host for World {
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
        matches!(item, Dispense::Target(..) | Dispense::Finish(..))
    }
    fn dispense(level: &mut BlockWorld<'_>, pos: BlockPos, state: BlockState) {
        dispenser::fire(level, pos, state)
    }
    fn piston_drop(&self, pos: BlockPos, state: BlockState) -> Option<Effect> {
        let Some(storage) = self
            .block_entity(pos)
            .and_then(|be| be.as_storage())
            .filter(|s| s.kind == StorageKind::ShulkerBox)
        else {
            return Some(Effect::Drops { pos, state });
        };
        self.game_rules()
            .get_bool("minecraft:block_drops", true)
            .then(|| {
                let item =
                    glowberry_protocol::item::ItemStack::new(state.block().as_item(), 1, None);
                Effect::DropItem {
                    pos,
                    stack: storage.pack_shulker(item),
                }
            })
    }
}
