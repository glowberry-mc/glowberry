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
    let Some(tests) = item.patch().and_then(|patch| patch.saved_value(key)) else {
        return false;
    };
    let tests = tests.as_ref();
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
            test.iter().all(|(field, expected)| {
                if matches!(field, "blocks" | "state") {
                    return true;
                }
                let Some(nbt) = entity.get_or_init(|| {
                    world
                        .block_entity(pos)
                        .map(|be| Tag::compound(be.data.save_nbt(pos, world.game_time())))
                }) else {
                    return false;
                };
                match field {
                    "nbt" => lock::subset(expected, nbt),
                    "components" | "predicates" => expected.as_compound().is_some_and(|tests| {
                        let data = nbt.as_compound().unwrap();
                        tests.iter().all(|(name, expected)| {
                            let actual = data
                                .compound("components")
                                .and_then(|c| c.get(name))
                                .or_else(|| match name {
                                    "minecraft:custom_name" => data.get("CustomName"),
                                    "minecraft:lock" => data.get("lock"),
                                    _ => None,
                                });
                            actual.is_some_and(|value| {
                                if field == "components" {
                                    value == expected
                                } else {
                                    lock::predicate(name, expected, &ItemStack::EMPTY, value)
                                }
                            })
                        })
                    }),
                    _ => false,
                }
            })
        })
}
