//! Adventure restrictions apply to the clicked block, before a placement
//! chooses its destination. Mining checks again when the block actually goes.
use super::{Player, advancements, storage::lock};
use crate::world::World;
use glowberry_nbt::Tag;
use glowberry_protocol::{
    item::ItemStack,
    packets::{block::BlockPos, play::GameMode},
};

impl Player {
    pub(super) fn can_place(&self, world: &World, pos: BlockPos, item: &ItemStack) -> bool {
        self.game_mode.may_build()
            || (self.game_mode == GameMode::Adventure && can_place(world, pos, item))
    }

    pub(super) fn can_break(&self, world: &World, pos: BlockPos) -> bool {
        self.game_mode.may_build()
            || (self.game_mode == GameMode::Adventure
                && allows(
                    world,
                    pos,
                    self.inventory.main_hand(),
                    "minecraft:can_break",
                ))
    }
}

pub(crate) fn can_place(world: &World, pos: BlockPos, item: &ItemStack) -> bool {
    allows(world, pos, item, "minecraft:can_place_on")
}

fn allows(world: &World, pos: BlockPos, item: &ItemStack, key: &str) -> bool {
    let Some(tests) = item.patch().and_then(|patch| patch.block_predicates(key)) else {
        return false;
    };
    let state = world.block(pos);
    let entity = std::cell::OnceCell::new();
    tests
        .as_list()
        .unwrap_or_else(|| std::slice::from_ref(tests))
        .iter()
        .any(|test| {
            let Some(test) = test.as_compound() else {
                return false;
            };
            if !advancements::block(test, state) {
                return false;
            }
            // Vanilla ignores component filters here, even on named chests.
            test.get("nbt").is_none_or(|expected| {
                entity
                    .get_or_init(|| {
                        world
                            .block_entity(pos)
                            .map(|be| Tag::compound(be.data.save_nbt(pos, world.game_time())))
                    })
                    .as_ref()
                    .is_some_and(|nbt| lock::subset(expected, nbt))
            })
        })
}
