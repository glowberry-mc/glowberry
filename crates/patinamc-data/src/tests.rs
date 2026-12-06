use crate::{Aabb, BlockState, EquipmentSlot, ItemId, ParseBlockStateError, block, property::*};

#[test]
fn collision_and_occlusion_match_vanilla() {
    let stone = block::STONE.data();
    let cube = Aabb {
        min: [0.0; 3],
        max: [1.0; 3],
    };
    assert_eq!(stone.collision.boxes(), &[cube]);
    assert_eq!(stone.occlusion.boxes(), &[cube]);
    assert_eq!(stone.collision, stone.occlusion);

    let slab = block::OAK_SLAB
        .unwrap()
        .data();
    let half_cube = Aabb {
        min: [0.0; 3],
        max: [1.0, 0.5, 1.0],
    };
    assert_eq!(slab.collision.boxes(), &[half_cube]);
    assert_eq!(slab.occlusion.boxes(), &[half_cube]);

    let air = block::AIR.data();
    assert!(air.collision.boxes().is_empty() && air.occlusion.boxes().is_empty());
    for state in [
        block::DANDELION,
        block::BAMBOO,
        block::SCAFFOLDING,
        block::POWDER_SNOW,
        block::WATER,
        block::MOVING_PISTON,
    ] {
    }
}

#[test]
fn light_and_heightmap_predicates_match_vanilla() {
    assert_eq!(block::TORCH.data().light_emission, 14);
    assert_eq!(block::GLOWSTONE.data().light_emission, 15);
    let glass = block::GLASS.data();
    assert_eq!(glass.light_block, 0);
    let stone = block::STONE.data();
    assert_eq!(stone.light_block, 15);

    let air = block::CAVE_AIR.data();
    assert!(air.is_air() && !air.is_world_surface());
    assert!(block::TORCH.data().is_world_surface());
    let water = block::WATER.data();
    assert!(!water.is_ocean_floor() && water.is_motion_blocking());
    assert!(water.is_motion_blocking_no_leaves());
    let leaves = block::OAK_LEAVES.data();
    assert!(leaves.is_leaves() && leaves.is_ocean_floor() && leaves.is_motion_blocking());
    assert!(!leaves.is_motion_blocking_no_leaves());
    let wet_leaves = block::OAK_LEAVES.with(WATERLOGGED, true).unwrap().data();
    assert!(wet_leaves.is_motion_blocking_no_leaves());
}

#[test]
fn water_levels_and_waterlogging_match_vanilla() {
    for level in 0..16 {
        let water = block::WATER.with(LEVEL, level).unwrap().data().fluid;
        let amount = if (1..=7).contains(&level) {
            8 - level
        } else {
            8
        };
        assert_eq!(water.amount(), amount, "water level {level}");
        assert_eq!(water.is_falling(), level >= 8, "water level {level}");
        assert_eq!(water.is_source(), level == 0, "water level {level}");
        let kind = if level == 0 {
            "minecraft:water"
        } else {
            "minecraft:flowing_water"
        };
        assert_eq!(water.kind().name(), kind);
    }

    let dry = block::OAK_STAIRS.with(WATERLOGGED, false).unwrap();
    let wet = dry.with(WATERLOGGED, true).unwrap();
    assert!(dry.data().fluid.is_empty());
    assert_eq!(wet.data().fluid, block::WATER.data().fluid);
}

#[test]
fn every_oak_stair_state_round_trips() {
    use Direction::{East, North, South, West};
    use Half::{Bottom, Top};

    let info = block::OAK_STAIRS.block().info();
    let mut offset = 0;
    for facing in [North, South, West, East] {
        for half in [Top, Bottom] {
            for shape in [Straight, InnerLeft, InnerRight, OuterLeft, OuterRight] {
                for wet in [true, false] {
                    let state = BlockState(info.first_state + offset);
                    assert_eq!(state.get(FACING), Some(facing));
                    assert_eq!(state.get(HALF), Some(half));
                    assert_eq!(state.get(SHAPE), Some(shape));
                    assert_eq!(state.get(WATERLOGGED), Some(wet));
                    let rebuilt = block::OAK_STAIRS
                        .with(FACING, facing)
                        .unwrap()
                        .with(HALF, half)
                        .unwrap()
                        .with(SHAPE, shape)
                        .unwrap()
                        .with(WATERLOGGED, wet)
                        .unwrap();
                    assert_eq!(rebuilt, state);
                    let flipped = state.with(WATERLOGGED, !wet).unwrap();
                    assert_eq!(flipped.0, info.first_state + (offset ^ 1));
                    let north = state.with(FACING, North).unwrap();
                    assert_eq!(north.0, info.first_state + offset % 20);
                    offset += 1;
                }
            }
        }
    }
    assert_eq!(offset, info.state_count);
    assert_eq!(block::OAK_STAIRS.with(FACING, Direction::Up), None);
}

#[test]
fn every_redstone_wire_state_round_trips() {

    let info = block::REDSTONE_WIRE.block().info();
    let sides = [Up, Side, Disconnected];
    let mut offset = 0;
    for east in sides {
        for north in sides {
            for power in 0..16 {
                for south in sides {
                    for west in sides {
                        let state = BlockState(info.first_state + offset);
                        assert_eq!(state.get(EAST), Some(east));
                        assert_eq!(state.get(NORTH), Some(north));
                        assert_eq!(state.get(POWER), Some(power));
                        assert_eq!(state.get(SOUTH), Some(south));
                        assert_eq!(state.get(WEST), Some(west));
                        let rebuilt = block::REDSTONE_WIRE
                            .with(EAST, east)
                            .unwrap()
                            .with(NORTH, north)
                            .unwrap()
                            .with(POWER, power)
                            .unwrap()
                            .with(SOUTH, south)
                            .unwrap()
                            .with(WEST, west)
                            .unwrap();
                        assert_eq!(rebuilt, state);
                        let unpowered = state.with(POWER, 0).unwrap();
                        assert_eq!(unpowered.0, state.0 - u16::from(power) * 9);
                        offset += 1;
                    }
                }
            }
        }
    }
    assert_eq!(offset, info.state_count);
    assert_eq!(block::REDSTONE_WIRE.with(POWER, 16), None);
    assert_eq!(block::REDSTONE_WIRE.get(FENCE_EAST), None);
}

#[test]
fn parses_state_strings_using_the_default_for_omitted_properties() {
    let state: BlockState = "oak_stairs[facing=south,shape=inner_left,waterlogged=true]"
        .parse()
        .unwrap();
    assert_eq!(state.get_str("shape"), Some("inner_left"));
    assert_eq!(state.get(HALF), Some(Half::Bottom));
    assert_eq!(state.get(FACING), Some(Direction::South));
    assert_eq!(state.get(WATERLOGGED), Some(true));
    assert_eq!(
        state.with_str("shape", "outer_left"),
    );
    assert_eq!("minecraft:stone".parse(), Ok(block::STONE));
    assert_eq!(
        "minecraft:oak_stairs[facing=up]".parse::<BlockState>(),
        Err(ParseBlockStateError::InvalidValue)
    );
    assert_eq!(
        "oak_stairs[half=top,half=bottom]".parse::<BlockState>(),
        Err(ParseBlockStateError::DuplicateProperty)
    );
}

#[test]
fn block_and_item_facts_match_vanilla() {
    let item = |name| ItemId::from_name(name).unwrap();
    assert_eq!(item("ender_pearl").max_stack_size(), 16);
    assert_eq!(item("diamond_sword").max_stack_size(), 1);
    assert_eq!(item("diamond_sword").placed_block(), None);
    assert_eq!(item("stone").placed_block(), Some(block::STONE.block()));
    assert_eq!(block::STONE.block().as_item(), item("stone"));
    assert_eq!(block::WALL_TORCH.block().as_item(), item("torch"));
    assert_eq!(item("torch").placed_block(), Some(block::TORCH.block()));

    let stone = block::STONE.block().data();
    assert_eq!(stone.destroy_speed, 1.5);
    assert_eq!(stone.explosion_resistance, 6.0);
    assert_eq!(stone.block_entity_type(), None);
    assert_eq!(
        block::CHEST
            .block()
            .data()
            .block_entity_type()
            .unwrap()
            .name(),
        "minecraft:chest"
    );
    assert!(block::WATER.data().is_replaceable());
}

#[test]
fn item_defaults_match_vanilla() {
    let item = |name| ItemId::from_name(name).unwrap().data();
    assert_eq!(
        item("diamond_helmet").equipment_slot,
        Some(EquipmentSlot::Head)
    );
    assert_eq!(item("elytra").equipment_slot, Some(EquipmentSlot::Chest));
    assert_eq!(
        item("carved_pumpkin").equipment_slot,
        Some(EquipmentSlot::Head)
    );
    assert_eq!(item("shield").equipment_slot, Some(EquipmentSlot::Offhand));
    assert_eq!(item("saddle").equipment_slot, Some(EquipmentSlot::Saddle));
    assert_eq!(item("stone").equipment_slot, None);

    // Weapons stop a creative player breaking blocks; everything else lets them.
    assert!(!item("diamond_sword").creative_breaking);
    assert!(!item("trident").creative_breaking);
    assert!(!item("mace").creative_breaking);
    assert!(item("diamond_pickaxe").creative_breaking);
    assert!(item("stone").creative_breaking);
}
