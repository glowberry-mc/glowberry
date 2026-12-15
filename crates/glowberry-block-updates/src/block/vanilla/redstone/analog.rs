//! What a comparator reads from the block behind it: how full a container
//! is, or how far along a cake, composter or cauldron has got.

use glowberry_data::{BlockState, property::Direction};
use glowberry_protocol::{item::ItemStack, packets::block::BlockPos};

use super::super::CHEST;
use crate::{
    block::{Behaviour, BlockWorld},
    block_entity::{BlockEntityData, StorageKind},
    container::resolve_chest_pair,
};

pub fn read(level: &BlockWorld<'_>, pos: BlockPos, state: BlockState) -> u8 {
    let number = |name: &str| -> u8 {
        state
            .get_str(name)
            .and_then(|value| value.parse().ok())
            .unwrap_or(0)
    };
    let flag = |name: &str| state.get_str(name) == Some("true");
    let name = state.block().name().trim_start_matches("minecraft:");
    match name {
        "composter" => number("level"),
        "water_cauldron" | "powder_snow_cauldron" => number("level"),
        "lava_cauldron" => 3,
        "end_portal_frame" => 15 * u8::from(flag("eye")),
        "respawn_anchor" => number("charges") * 15 / 4,
        "beehive" | "bee_nest" => number("honey_level"),
        _ if name.ends_with("copper_bulb") => 15 * u8::from(flag("lit")),
        _ => container(level, pos, state),
    }
}

/// Vanilla's measure of fullness: each slot counts for the share of a stack
/// it holds, and anything at all reads at least 1.
#[derive(Default)]
struct Fill {
    stacks: f32,
    slots: usize,
}

impl Fill {
    /// Takes `(count, stack size)` for each filled slot of `slots`.
    fn add(&mut self, stacks: impl IntoIterator<Item = (i32, u8)>, slots: usize) {
        self.slots += slots;
        for (count, size) in stacks {
            self.stacks += count as f32 / f32::from(size.min(99));
        }
    }

    fn signal(&self) -> u8 {
        if self.slots == 0 {
            return 0;
        }
        let share = self.stacks / self.slots as f32;
        (share * 14.0).floor() as u8 + u8::from(share > 0.0)
    }
}

fn held(items: &[ItemStack]) -> impl Iterator<Item = (i32, u8)> + '_ {
    items
        .iter()
        .filter(|stack| !stack.is_empty())
        .map(|stack| (stack.count(), stack.max_stack_size()))
}

pub fn inventory_signal(slots: &[ItemStack]) -> u8 {
    let mut fill = Fill::default();
    fill.add(held(slots), slots.len());
    fill.signal()
}

fn container(level: &BlockWorld<'_>, pos: BlockPos, state: BlockState) -> u8 {
    let Some(world) = level.world() else {
        return 0;
    };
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
    let (first, second) = resolve_chest_pair(pos, |at| level.block(at));
    add(first);
    if let Some(second) = second {
        add(second);
    }
    fill.signal()
}

/// A trapped chest gives one level of power per player looking inside,
/// and powers the block under it strongly.
pub static TRAPPED_CHEST: Behaviour = Behaviour {
    power: |level, pos, _, _| viewers(level, pos),
    strong_power: |level, pos, _, towards| {
        if towards == Direction::Down {
            viewers(level, pos)
        } else {
            0
        }
    },
    ..CHEST
};

fn viewers(level: &BlockWorld<'_>, pos: BlockPos) -> u8 {
    level
        .world()
        .map_or(0, |world| world.open_inventories.viewers(pos).min(15) as u8)
}
