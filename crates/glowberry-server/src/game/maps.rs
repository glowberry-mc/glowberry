//! Maps follow the level across dimension swaps. Compasses carry their
//! target on the stack, recovery compasses read it from the spawn packet.

use super::{BlockPos, Dimension, Game, GameMode, Hand, ItemStack, Player, World, bows::hand_slot};
use crate::{crafting::maps, entity::mob::block_at, inventory::OFF_HAND};
use glowberry_data::ItemId;
use glowberry_nbt::{Compound, Tag};
use glowberry_protocol::item::{Component, ComponentType, ComponentValue as V};

const TRACKER: &str = "minecraft:lodestone_tracker";

impl Player {
    fn exchange_one(&mut self, slot: usize, result: ItemStack) {
        let source = self.inventory.slot(slot);
        if self.inventory.creative() {
            self.inventory.add_or_throw(result);
        } else if source.count() == 1 {
            self.inventory.set_slot(slot, result);
        } else {
            self.inventory
                .set_slot(slot, source.with_count(source.count() - 1));
            self.inventory.add_or_throw(result);
        }
    }

    pub(super) fn tick_navigation(&mut self, world: &mut World) {
        for slot in 9..=OFF_HAND {
            let stack = self.inventory.slot(slot);
            if stack.patch().is_none() {
                continue;
            }
            if stack.item().name() == "minecraft:compass" {
                if missing_target(world, stack) {
                    self.inventory.set_slot(slot, bind(stack, None));
                }
            } else if maps::id(stack).is_some() {
                let held = slot == OFF_HAND || slot == 36 + self.inventory.selected();
                world.carry_map(stack, self.entity_id, self.position, self.yaw, held);
            }
        }
    }

    pub(super) fn record_death(&mut self, dimension: Dimension) {
        let pos = block_at(self.position);
        if let Some(data) = &mut self.data {
            data.data.insert(
                "LastDeathLocation",
                Compound::new()
                    .with("dimension", dimension.id())
                    .with("pos", Tag::int_array([pos.x, pos.y, pos.z])),
            );
        }
    }

    pub(super) fn death_location(&self) -> Option<(&'static str, BlockPos)> {
        let data = self.data.as_ref()?.data.compound("LastDeathLocation")?;
        let &[x, y, z] = data.int_array("pos")? else {
            return None;
        };
        // A saved death stays visible even if travel to the End is now disabled.
        let saved = data.str("dimension")?;
        let dimension = Dimension::registered()
            .iter()
            .copied()
            .find(|d| d.id() == saved)?;
        Some((dimension.id(), BlockPos::new(x, y, z)))
    }
}

fn bind(stack: &ItemStack, target: Option<(&str, BlockPos)>) -> ItemStack {
    let target = target.map(|(dimension, pos)| {
        Box::new(V::Record(Box::new([
            V::String(dimension.into()),
            V::Long(pos.packed()),
        ])))
    });
    stack.with_component(
        ComponentType::from_name(TRACKER).unwrap(),
        Some(Component::Other(V::Record(Box::new([
            V::Optional(target),
            V::Bool(true),
        ])))),
    )
}

fn missing_target(world: &mut World, stack: &ItemStack) -> bool {
    let Some(Some(Component::Other(V::Record(record)))) =
        crate::enchantments::component(stack, TRACKER)
    else {
        return false;
    };
    let [V::Optional(Some(target)), V::Bool(true)] = record.as_ref() else {
        return false;
    };
    let V::Record(pair) = target.as_ref() else {
        return false;
    };
    let [V::String(dimension), V::Long(packed)] = pair.as_ref() else {
        return false;
    };
    let pos = BlockPos::from_packed(*packed);
    dimension.as_ref() == world.dimension().id() && world.missing_lodestone(pos)
}

impl Game {
    pub(super) fn start_map(&mut self, index: usize, slot: usize) {
        let player = &mut self.players[index];
        if player.game_mode == GameMode::Spectator
            || player.vitals.is_dead()
            || player.awaiting_teleport.is_some()
        {
            return;
        }
        let dimension = self.world.dimension().id();
        if let Some(id) = self
            .world
            .maps()
            .survey(dimension, block_at(player.position))
        {
            let map = ItemStack::new(ItemId::from_name("filled_map").unwrap(), 1, None)
                .with_component(
                    ComponentType::from_name("minecraft:map_id").unwrap(),
                    Some(Component::Other(V::VarInt(id))),
                );
            player.statistics.used(player.inventory.slot(slot).item());
            player.exchange_one(slot, map);
            let pos = player.position;
            self.entity_sound("minecraft:ui.cartography_table.take_result", pos, 1., 1.);
        }
    }

    pub(super) fn use_navigation(&mut self, index: usize, pos: BlockPos, hand: Hand) -> bool {
        let player = &mut self.players[index];
        let slot = hand_slot(player, hand);
        let stack = player.inventory.slot(slot);
        if let Some(id) = maps::id(stack) {
            return self.world.mark_banner(id, pos);
        }
        if stack.item().name() != "minecraft:compass"
            || self.world.block(pos).block().name() != "minecraft:lodestone"
        {
            return false;
        }
        let bound = bind(
            &stack.with_count(1),
            Some((self.world.dimension().id(), pos)),
        );
        player.statistics.used(stack.item());
        player.exchange_one(slot, bound);
        let at = player.position;
        self.entity_sound("minecraft:item.lodestone_compass.lock", at, 1., 1.);
        true
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use crate::entity::{mob::MobRegistry, saved::StoredEntity};
    use crate::game::entity_chunks::tests::{join_probe, open_game};
    use glowberry_data::block;

    #[test]
    fn vanilla_navigation_reloads() {
        let Some(root) = std::env::var_os("GLOWBERRY_MAP_PROBE") else {
            return;
        };
        let read = |name: &str| {
            let path = std::path::Path::new(&root).join("flat").join(name);
            glowberry_nbt::read_disk_compound(
                std::fs::File::open(path).unwrap(),
                glowberry_nbt::Limits::network(),
            )
            .unwrap()
        };
        let scratch = tempfile::tempdir().unwrap();
        let mut game = open_game(scratch.path());
        let _out = join_probe(&mut game, [3., 90., 5.]);
        let data = read("player-0.nbt");
        let compass = |data: &Compound| {
            let stack = data
                .list("Inventory")
                .unwrap()
                .iter()
                .filter_map(Tag::as_compound)
                .find(|s| s.str("id") == Some("minecraft:compass"))
                .unwrap();
            ItemStack::from_nbt(stack).unwrap()
        };
        let bound = compass(&data);
        let pos = BlockPos::new(3, 90, 5);
        game.players[0].data.as_mut().unwrap().data = data;
        assert_eq!(
            game.players[0].death_location(),
            Some(("minecraft:the_nether", pos))
        );
        game.world
            .add_test_chunk(crate::world::chunk::ChunkPos { x: 0, z: 0 }, 0);
        game.world.set_block(pos, block::LODESTONE);
        let plain = ItemStack::new(ItemId::from_name("compass").unwrap(), 1, None);
        assert!(crate::inventory::same_stack(
            &bind(&plain, Some(("minecraft:overworld", pos))),
            &bound
        ));
        assert!(!missing_target(&mut game.world, &bound));
        game.world.set_block(pos, block::AIR);
        assert!(missing_target(&mut game.world, &bound));
        assert!(crate::inventory::same_stack(
            &bind(&bound, None),
            &compass(&read("player-1.nbt"))
        ));
        assert!(!missing_target(
            &mut game.world,
            &bind(&plain, Some(("minecraft:the_nether", pos)))
        ));
        let fixed = ItemStack::from_nbt(
            &Compound::new().with("id", "minecraft:compass").with(
                "components",
                Compound::new().with(
                    TRACKER,
                    Compound::new().with("tracked", false).with(
                        "target",
                        Compound::new()
                            .with("dimension", "minecraft:overworld")
                            .with("pos", Tag::int_array([3, 90, 5])),
                    ),
                ),
            ),
        )
        .unwrap();
        assert!(!missing_target(&mut game.world, &fixed));
        let original = read("frame.nbt");
        let stored = StoredEntity::read_counting(
            original.clone(),
            &MobRegistry::vanilla(),
            &mut Default::default(),
        )
        .unwrap();
        let StoredEntity::Frame(frame) = &stored else {
            panic!("frame not recognised")
        };
        assert_eq!(frame.position(), [7.5, 91.5, 5.96875]);
        assert_eq!(frame.turn, 3);
        assert_eq!(maps::id(&frame.item), Some(14));
        let saved = stored.into_nbt().unwrap();
        for key in [
            "Item",
            "ItemRotation",
            "block_pos",
            "Facing",
            "Pos",
            "Rotation",
        ] {
            assert_eq!(saved.get(key), original.get(key), "{key}");
        }
        game.world.shutdown();
    }
}
