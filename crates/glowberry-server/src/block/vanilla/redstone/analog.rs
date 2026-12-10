//! What a comparator reads from the block behind it: how full a container
//! is, or how far along a cake, composter or cauldron has got.

use glowberry_data::{BlockState, ItemId, property::Direction};
use glowberry_nbt::Compound;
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
        "cake" => (7 - number("bites").min(7)) * 2,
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

/// Containers Glowberry keeps only as saved NBT still report how full they are.
fn saved_items(nbt: &Compound) -> Vec<(i32, u8)> {
    nbt.list("Items")
        .into_iter()
        .flatten()
        .filter_map(|item| {
            let item = item.as_compound()?;
            let id = ItemId::from_name(item.str("id")?)?;
            Some((item.int("count").unwrap_or(1), id.max_stack_size()))
        })
        .collect()
}

fn container(level: &BlockWorld<'_>, pos: BlockPos, state: BlockState) -> u8 {
    let Some(world) = level.world() else {
        return 0;
    };
    let mut fill = Fill::default();
    let mut add = |at: BlockPos| match world.block_entity(at).map(|entity| &entity.data) {
        Some(BlockEntityData::Storage(storage)) => {
            let slots = storage.kind.slots();
            fill.add(held(&storage.items[..slots]), slots);
        }
        Some(BlockEntityData::Furnace(furnace)) => fill.add(held(&furnace.items), 3),
        Some(BlockEntityData::Unmodelled(nbt)) => {
            let name = state.block().name();
            let slots = if name.ends_with("shulker_box") {
                27
            } else if name.ends_with("brewing_stand") {
                5
            } else {
                return;
            };
            fill.add(saved_items(nbt), slots);
        }
        _ => {
            // An empty container that was never opened has no block entity yet.
            let slots = StorageKind::from_id(state.block().name()).map_or(0, StorageKind::slots);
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
        .and_then(|world| world.chest_viewers.get(&pos).copied())
        .unwrap_or(0)
}
