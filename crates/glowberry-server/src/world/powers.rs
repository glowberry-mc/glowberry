//! Structure checks run on the block entity already found by the inventory ticker.
use super::{
    InventoryTick, World,
    chunk::{Chunk, ChunkPos},
};
use crate::{
    block_entity::{Beacon, TickScratch},
    effects::EffectId,
    entity::saved,
};
use glowberry_data::{block, tags};
use glowberry_nbt::Compound;
use glowberry_protocol::packets::block::BlockPos;

pub struct BeaconTick {
    pub level: i32,
    pub old: i32,
    pub powers: [Option<EffectId>; 2],
    pub completed: bool,
}

pub struct ConduitTick {
    pub active: bool,
    pub was_active: bool,
    pub short: bool,
    pub count: i32,
    pub target: Option<u128>,
}

// Never interpret a missing neighbour as a hole in a working structure.
fn loaded(world: &World, pos: BlockPos, radius: i32) -> bool {
    let centre = ChunkPos::of_block(pos);
    for x in (pos.x - radius) >> 4..=(pos.x + radius) >> 4 {
        for z in (pos.z - radius) >> 4..=(pos.z + radius) >> 4 {
            let at = ChunkPos { x, z };
            if at != centre && world.loaded(at).is_none() {
                return false;
            }
        }
    }
    true
}

pub(super) fn beacon(world: &World, chunk: &Chunk, pos: BlockPos, data: &Beacon) -> InventoryTick {
    let previous = data.scan.get();
    let next = scan(world, chunk, pos, previous & !Beacon::CHECKED);
    data.scan.set(next | (previous & Beacon::CHECKED));
    if previous & CLEAR == 0 || world.game_time() % 80 != 0 || !loaded(world, pos, 4) {
        return InventoryTick::Idle;
    }
    let old = data.level();
    let level = pyramid(world, pos);
    data.scan.set(next | Beacon::CHECKED);
    // Only the tick finishing a column announces a change in activation.
    InventoryTick::Beacon(BeaconTick {
        level,
        old,
        powers: data.powers,
        completed: next & !CLEAR == 0,
    })
}

pub(super) fn conduit(
    world: &World,
    pos: BlockPos,
    data: &Compound,
    clock: &TickScratch,
    rng: &mut crate::rng::Rng,
) -> InventoryTick {
    let remaining = clock.get();
    let was_active = remaining != 0;
    let check = world.game_time() % 40 == 0;
    if (!check && !was_active) || !loaded(world, pos, 2) {
        return InventoryTick::Idle;
    }
    let target = if check {
        saved::read_uuid(data, "Target")
    } else {
        None
    };
    let count = if check { frame(world, pos) } else { 0 };
    let active = if check { count >= 16 } else { was_active };
    let short = active && remaining <= 1;
    clock.set(if !active {
        0
    } else if short {
        61 + rng.below(40) as u16
    } else {
        remaining - 1
    });
    InventoryTick::Conduit(ConduitTick {
        active,
        was_active,
        short,
        count,
        target,
    })
}

// A scan sees at most ten blocks per tick. The last completed result stays
// in force while scanning a tall column. Colour filters transmit the beam.
const CLEAR: u16 = 1 << 15;
fn scan(world: &World, chunk: &Chunk, pos: BlockPos, previous: u16) -> u16 {
    let (x, z) = ((pos.x & 15) as usize, (pos.z & 15) as usize);
    let top = chunk.height(0, x, z).min(world.max_y());
    let start = pos.y + i32::from(previous & !CLEAR);
    let end = (start + 9).min(top);
    for y in start..=end {
        let state = chunk.block(x, y, z);
        if state.data().light_block == 15 && state != block::BEDROCK {
            return 0;
        }
    }
    if end == top {
        CLEAR
    } else {
        (previous & CLEAR) | (end + 1 - pos.y) as u16
    }
}

fn pyramid(world: &World, pos: BlockPos) -> i32 {
    for depth in 1..=4 {
        if pos.y - depth < world.min_y() {
            return depth - 1;
        }
        for z in pos.z - depth..=pos.z + depth {
            let mut x = pos.x - depth;
            while x <= pos.x + depth {
                let Some(chunk) = world.loaded(ChunkPos::of_block(BlockPos::new(x, pos.y, z)))
                else {
                    return depth - 1;
                };
                let last = (x | 15).min(pos.x + depth);
                for column in x..=last {
                    let state =
                        chunk.block((column & 15) as usize, pos.y - depth, (z & 15) as usize);
                    if !tags::block::BEACON_BASE_BLOCKS.contains(state.block().0) {
                        return depth - 1;
                    }
                }
                x = last + 1;
            }
        }
    }
    4
}

fn frame(world: &World, pos: BlockPos) -> i32 {
    let mut count = 0;
    for x in -2i32..=2 {
        for z in -2i32..=2 {
            let at = BlockPos::new(pos.x + x, pos.y, pos.z + z);
            let chunk = world.loaded(ChunkPos::of_block(at));
            for y in -2i32..=2 {
                let inner = x.abs().max(y.abs()).max(z.abs()) <= 1;
                if !inner && x * y * z != 0 {
                    continue;
                }
                let state = chunk
                    .filter(|_| (world.min_y()..=world.max_y()).contains(&(pos.y + y)))
                    .map_or(block::AIR, |c| {
                        c.block((at.x & 15) as usize, pos.y + y, (at.z & 15) as usize)
                    });
                if inner {
                    if !state.data().fluid.is_water() {
                        return 0;
                    }
                } else if tags::block::CONDUIT_EFFECT_BLOCK.contains(state.block().0) {
                    count += 1;
                }
            }
        }
    }
    count
}
