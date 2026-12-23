//! The chest of supplies `--bonusChest` asks for beside a new world's spawn.

use glowberry_data::block;
use glowberry_nbt::Compound;
use glowberry_protocol::packets::block::BlockPos;

use super::{World, chunk::ChunkPos};
use crate::block_entity::BlockEntityData;

const TABLE: &str = "minecraft:chests/spawn_bonus_chest";
const MOTION_BLOCKING_NO_LEAVES: usize = 3;

impl World {
    /// Puts the chest on dry ground somewhere in the chunk, with a torch on
    /// each side that can hold one. Vanilla can also pick the chunk's edge.
    /// This keeps a block clear of it, because the next chunk may not have
    /// loaded to take the torch.
    pub(super) fn place_bonus_chest(&mut self, at: ChunkPos) {
        let random = crate::host::entropy().unwrap_or_default();
        let columns = 14 * 14;
        let first = random % columns;
        let spot = (0..columns).find_map(|i| {
            let column = (first + i) % columns;
            let [x, z] = [column / 14 + 1, column % 14 + 1].map(|n| n as usize);
            let y = self.chunks[&at].height(MOTION_BLOCKING_NO_LEAVES, x, z);
            let pos = BlockPos::new(at.x * 16 + x as i32, y, at.z * 16 + z as i32);
            self.has_room_on_ground(pos).then_some(pos)
        });
        let Some(pos) = spot else {
            return;
        };
        self.set_block_with_drops(pos, block::CHEST, false, |_| {});
        let nbt = Compound::new()
            .with("id", "minecraft:chest")
            .with("x", pos.x)
            .with("y", pos.y)
            .with("z", pos.z)
            .with("keepPacked", false)
            .with("LootTable", TABLE)
            .with("LootTableSeed", random as i64);
        self.set_block_entity(pos, BlockEntityData::from_nbt(Box::new(nbt)));
        for [x, z] in [[0, -1], [1, 0], [0, 1], [-1, 0]] {
            let side = BlockPos::new(pos.x + x, pos.y, pos.z + z);
            if self.has_room_on_ground(side) {
                self.set_block_with_drops(side, block::TORCH, false, |_| {});
            }
        }
    }

    fn has_room_on_ground(&self, pos: BlockPos) -> bool {
        let state = self.block(pos).data();
        let ground = self.block(BlockPos::new(pos.x, pos.y - 1, pos.z));
        state.is_replaceable() && state.fluid.is_empty() && super::spawn::has_whole_top(ground)
    }
}
