//! What a comparator reads from the block behind it: how full a container
//! is, or how far along a cake, composter or cauldron has got.

use crate::block::Host;
use glowberry_data::{BlockState, property::Direction};
use glowberry_protocol::{item::ItemStack, packets::block::BlockPos};

use crate::block::{Behaviour, BlockWorld};
pub fn read<W: Host>(
    level: &BlockWorld<'_, W>,
    pos: BlockPos,
    state: BlockState,
    _: Direction,
) -> u8 {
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
        _ => level.world().map_or(0, |w| {
            w.inventory_signal(pos, state, level.entities.as_ref())
        }),
    }
}

/// Vanilla's measure of fullness: each slot counts for the share of a stack
/// it holds, and anything at all reads at least 1.
#[derive(Default)]
pub struct Fill {
    stacks: f32,
    slots: usize,
}

impl Fill {
    /// Takes `(count, stack size)` for each filled slot of `slots`.
    pub fn add(&mut self, stacks: impl IntoIterator<Item = (i32, u8)>, slots: usize) {
        self.slots += slots;
        for (count, size) in stacks {
            self.stacks += count as f32 / f32::from(size.min(99));
        }
    }

    pub fn signal(&self) -> u8 {
        if self.slots == 0 {
            return 0;
        }
        let share = self.stacks / self.slots as f32;
        (share * 14.0).floor() as u8 + u8::from(share > 0.0)
    }
}

pub fn held(items: &[ItemStack]) -> impl Iterator<Item = (i32, u8)> + '_ {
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

impl<W: Host> Behaviour<W> {
    /// A trapped chest gives one level of power per player looking inside,
    /// and powers the block under it strongly.
    pub const TRAPPED_CHEST: Self = Behaviour {
        power: |level, pos, _, _| viewers(level, pos),
        strong_power: |level, pos, _, towards| {
            if towards == Direction::Down {
                viewers(level, pos)
            } else {
                0
            }
        },
        ..Self::CHEST
    };
}

fn viewers<W: Host>(level: &BlockWorld<'_, W>, pos: BlockPos) -> u8 {
    level.world().map_or(0, |world| world.viewers(pos).min(15))
}
