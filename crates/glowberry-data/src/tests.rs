use crate::{
    Aabb, BlockState, EquipmentSlot, ItemId, MiningModifiers, ParseBlockStateError, block,
    destroy_progress_with_attributes, property::*,
};

/// The data generator's files, for tests that bake some of them again.
pub(crate) fn files() -> glowberry_bake::DirSource {
    let data = std::env::var_os("GLOWBERRY_DATA_DIR").map_or_else(
        || std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data/generated"),
        std::path::PathBuf::from,
    );
    glowberry_bake::DirSource::new(&data).unwrap()
}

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
        .with(SLAB_TYPE, SlabLayer::Bottom)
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
    assert!(!stone.collision_depends_on_context());
    for state in [
        block::DANDELION,
        block::BAMBOO,
        block::SCAFFOLDING,
        block::POWDER_SNOW,
        block::WATER,
        block::MOVING_PISTON,
    ] {
        assert!(state.data().collision_depends_on_context(), "{state:?}");
    }
}

#[test]
fn vanilla_26_4_wall_heads_and_copper_grates() {
    let mut counts = [0, 0];
    for id in 0..crate::BLOCK_STATE_COUNT {
        let state = BlockState(u16::try_from(id).unwrap());
        let name = state.block().name();
        let data = state.data();
        if name.ends_with("_wall_head") || name.ends_with("_wall_skull") {
            assert!(data.occlusion.boxes().is_empty(), "{name}");
            counts[0] += 1;
        }
        if name.ends_with("copper_grate") && state.get(WATERLOGGED) == Some(true) {
            assert!(data.fluid.is_water() && data.fluid.is_source(), "{name}");
            assert!(!data.fluid.is_falling(), "{name}");
            counts[1] += 1;
        }
    }
    assert_eq!(counts, [56, 8]);
}

#[test]
fn light_and_heightmap_predicates_match_vanilla() {
    assert_eq!(block::TORCH.data().light_emission, 14);
    assert_eq!(block::GLOWSTONE.data().light_emission, 15);
    let glass = block::GLASS.data();
    assert_eq!(glass.light_block, 0);
    assert!(glass.passes_skylight_below());
    let stone = block::STONE.data();
    assert_eq!(stone.light_block, 15);
    assert!(stone.has_occlusion() && !stone.passes_skylight_below());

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
    assert_eq!(block::WATER.data().fluid.kind().name(), "minecraft:water");
    for level in 0..16 {
        let water = block::WATER.with(LEVEL, level).unwrap().data().fluid;
        let lava = block::LAVA.with(LEVEL, level).unwrap().data().fluid;
        let amount = if (1..=7).contains(&level) {
            8 - level
        } else {
            8
        };
        assert_eq!(water.amount(), amount, "water level {level}");
        assert_eq!(water.is_falling(), level >= 8, "water level {level}");
        assert_eq!(water.is_source(), level == 0, "water level {level}");
        assert!(water.is_water() && !water.is_lava() && !water.is_empty());
        assert!(lava.is_lava() && !lava.is_water() && !lava.is_empty());
        assert!(water.is_same_kind(block::WATER.data().fluid));
        assert!(lava.is_same_kind(block::LAVA.data().fluid));
        assert!(!water.is_same_kind(lava));
    }

    let dry = block::OAK_STAIRS.with(WATERLOGGED, false).unwrap();
    let wet = dry.with(WATERLOGGED, true).unwrap();
    assert!(dry.data().fluid.is_empty());
    assert!(!dry.data().fluid.is_water() && !dry.data().fluid.is_lava());
    assert_eq!(wet.data().fluid, block::WATER.data().fluid);
}

#[test]
fn every_oak_stair_state_round_trips() {
    use BlockHalf::{Bottom, Top};
    use Direction::{East, North, South, West};
    use StairCorner::{InnerLeft, InnerRight, OuterLeft, OuterRight, Straight};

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
    use WireLink::{None as Disconnected, Side, Up};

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
    assert_eq!(state.get(HALF), Some(BlockHalf::Bottom));
    assert_eq!(state.get(FACING), Some(Direction::South));
    assert_eq!(state.get(WATERLOGGED), Some(true));
    assert_eq!(
        state.with_str("shape", "outer_left"),
        state.with(SHAPE, StairCorner::OuterLeft)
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
    assert!(block::STONE.data().needs_harvest_tool());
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
    assert!(block::WHEAT.data().takes_random_ticks());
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

    // Durability (max_damage) matches vanilla.
    assert_eq!(item("wooden_pickaxe").max_damage(), Some(59));
    assert_eq!(item("iron_shovel").max_damage(), Some(250));
    assert_eq!(item("diamond_pickaxe").max_damage(), Some(1561));
    assert_eq!(item("netherite_pickaxe").max_damage(), Some(2031));
    assert_eq!(item("shears").max_damage(), Some(238));
    assert_eq!(item("flint_and_steel").max_damage(), Some(64));
    assert_eq!(item("stone").max_damage(), None);
}

#[test]
fn block_sounds_and_hardness_match_vanilla() {
    let stone = block::STONE.block().data();
    assert_eq!(stone.destroy_speed, 1.5);
    assert_eq!(stone.explosion_resistance, 6.0);
    let stone_sound = stone.sound_group();
    assert_eq!(stone_sound.volume, 1.0);
    assert_eq!(stone_sound.pitch, 1.0);
    assert_eq!(
        stone_sound.break_sound.unwrap().name(),
        "minecraft:block.stone.break"
    );
    assert_eq!(
        stone_sound.step_sound.unwrap().name(),
        "minecraft:block.stone.step"
    );
    assert_eq!(
        stone_sound.place_sound.unwrap().name(),
        "minecraft:block.stone.place"
    );
    assert_eq!(
        stone_sound.hit_sound.unwrap().name(),
        "minecraft:block.stone.hit"
    );
    assert_eq!(
        stone_sound.fall_sound.unwrap().name(),
        "minecraft:block.stone.fall"
    );

    let obsidian = block::OBSIDIAN.block().data();
    assert_eq!(obsidian.destroy_speed, 50.0);
    assert_eq!(obsidian.explosion_resistance, 1200.0);
    assert!(block::OBSIDIAN.block().needs_harvest_tool());
    assert_eq!(obsidian.sound_group(), stone_sound);

    let planks_sound = block::OAK_PLANKS.block().data().sound_group();
    assert_eq!(
        planks_sound.break_sound.unwrap().name(),
        "minecraft:block.wood.break"
    );
    assert_eq!(
        planks_sound.step_sound.unwrap().name(),
        "minecraft:block.wood.step"
    );

    let glass_sound = block::GLASS.block().data().sound_group();
    assert_eq!(
        glass_sound.break_sound.unwrap().name(),
        "minecraft:block.glass.break"
    );
    assert_eq!(
        glass_sound.place_sound.unwrap().name(),
        "minecraft:block.glass.place"
    );

    let cactus_flower = block::CACTUS_FLOWER.block().data().sound_group();
    assert_eq!(
        cactus_flower.break_sound.unwrap().name(),
        "minecraft:block.cactus_flower.break"
    );
    assert_eq!(cactus_flower.step_sound, None);
    let water = block::WATER.block().data().sound_group();
    assert_eq!(
        [
            water.break_sound,
            water.step_sound,
            water.place_sound,
            water.hit_sound,
            water.fall_sound
        ],
        [None; 5]
    );
}

#[test]
fn tool_components_match_vanilla() {
    let tool = |name| ItemId::from_name(name).unwrap().tool().unwrap();
    let stone = block::STONE.block();
    let obsidian = block::OBSIDIAN.block();
    let oak_log = block::OAK_LOG.block();
    let cobweb = block::COBWEB.block();

    let diamond_pick = tool("diamond_pickaxe");
    assert_eq!(diamond_pick.default_mining_speed, 1.0);
    assert_eq!(diamond_pick.damage_per_block, 1);
    assert_eq!(diamond_pick.mining_speed(stone), 8.0);
    assert_eq!(diamond_pick.mining_speed(obsidian), 8.0);
    assert_eq!(diamond_pick.mining_speed(oak_log), 1.0);
    assert!(diamond_pick.can_harvest(stone));
    assert!(diamond_pick.can_harvest(obsidian));
    assert!(!diamond_pick.can_harvest(oak_log));

    // Iron pickaxe mines obsidian at pickaxe speed, but cannot harvest it.
    let iron_pick = tool("iron_pickaxe");
    assert_eq!(iron_pick.mining_speed(obsidian), 6.0);
    assert!(!iron_pick.can_harvest(obsidian));
    assert!(iron_pick.can_harvest(stone));

    let sword = tool("diamond_sword");
    assert_eq!(sword.damage_per_block, 2);
    assert_eq!(sword.mining_speed(cobweb), 15.0);
    assert!(sword.can_harvest(cobweb));
    assert!(sword.mining_speed(block::BAMBOO.block()) > 1e30);

    assert!(ItemId::from_name("stone").unwrap().tool().is_none());
}

#[test]
fn mining_time_matches_vanilla() {
    let item = |name| Some(ItemId::from_name(name).unwrap());
    // Ticks to break a block, `None` if nothing can and 0 if it goes at once.
    let ticks = |block, tool, modifiers, efficiency, submerged| {
        let progress =
            destroy_progress_with_attributes(block, tool, modifiers, efficiency, submerged);
        if progress <= 0.0 {
            None
        } else if progress >= 1.0 {
            Some(0)
        } else {
            Some((1.0 / progress).ceil() as u32)
        }
    };
    let mining_time_ticks = |block, tool, modifiers| ticks(block, tool, modifiers, 0.0, 1.0);
    let plain = MiningModifiers::default();
    let stone = block::STONE.block();
    let obsidian = block::OBSIDIAN.block();

    // Unbreakable and instant-break blocks.
    assert_eq!(
        mining_time_ticks(block::BEDROCK.block(), item("netherite_pickaxe"), plain),
        None
    );
    assert_eq!(
        mining_time_ticks(block::TORCH.block(), None, plain),
        Some(0)
    );
    assert_eq!(
        mining_time_ticks(block::BAMBOO.block(), item("diamond_sword"), plain),
        Some(0)
    );

    // Stone (hardness 1.5, requires pickaxe).
    assert_eq!(mining_time_ticks(stone, None, plain), Some(150));
    assert_eq!(
        mining_time_ticks(stone, item("wooden_pickaxe"), plain),
        Some(23)
    );
    assert_eq!(
        mining_time_ticks(stone, item("stone_pickaxe"), plain),
        Some(12)
    );
    assert_eq!(
        mining_time_ticks(stone, item("iron_pickaxe"), plain),
        Some(8)
    );
    assert_eq!(
        mining_time_ticks(stone, item("diamond_pickaxe"), plain),
        Some(6)
    );
    assert_eq!(
        mining_time_ticks(stone, item("netherite_pickaxe"), plain),
        Some(5)
    );
    assert_eq!(
        mining_time_ticks(stone, item("golden_pickaxe"), plain),
        Some(4)
    );

    // Efficiency V + Haste II insta-mines stone; Efficiency V + Haste I takes 2 ticks.
    assert_eq!(
        ticks(
            stone,
            item("diamond_pickaxe"),
            MiningModifiers { haste: 2, ..plain },
            26.0,
            1.0
        ),
        Some(0)
    );
    assert_eq!(
        ticks(
            stone,
            item("diamond_pickaxe"),
            MiningModifiers { haste: 1, ..plain },
            26.0,
            1.0
        ),
        Some(2)
    );

    // Obsidian (hardness 50, requires diamond+ pickaxe).
    assert_eq!(mining_time_ticks(obsidian, None, plain), Some(5000));
    assert_eq!(
        mining_time_ticks(obsidian, item("iron_pickaxe"), plain),
        Some(834)
    );
    assert_eq!(
        mining_time_ticks(obsidian, item("diamond_pickaxe"), plain),
        Some(188)
    );
    assert_eq!(
        mining_time_ticks(obsidian, item("netherite_pickaxe"), plain),
        Some(167)
    );

    // Cobweb (hardness 4, requires shears or sword).
    assert_eq!(
        mining_time_ticks(block::COBWEB.block(), item("shears"), plain),
        Some(8)
    );
    assert_eq!(
        mining_time_ticks(block::COBWEB.block(), item("diamond_sword"), plain),
        Some(8)
    );

    // Penalties: off ground (/5), submerged (/5), Mining Fatigue I (*0.3) and III (*0.0027).
    assert_eq!(
        mining_time_ticks(
            stone,
            item("diamond_pickaxe"),
            MiningModifiers {
                on_ground: false,
                ..plain
            }
        ),
        Some(29)
    );
    assert_eq!(
        ticks(
            stone,
            item("diamond_pickaxe"),
            MiningModifiers {
                on_ground: false,
                ..plain
            },
            0.0,
            0.2
        ),
        Some(141)
    );
    assert_eq!(
        mining_time_ticks(
            stone,
            item("diamond_pickaxe"),
            MiningModifiers {
                mining_fatigue: 1,
                ..plain
            }
        ),
        Some(19)
    );
    assert_eq!(
        mining_time_ticks(
            stone,
            item("diamond_pickaxe"),
            MiningModifiers {
                mining_fatigue: 3,
                ..plain
            }
        ),
        Some(2084)
    );
}

#[test]
fn column_offsets_distinguish_outlines_from_collision_and_models() {
    let cell = [7, 100, 9];
    let fixed = cell.map(f64::from);
    let shifted = [7.266666680574417, 100., 9.433333337306976];
    for state in [block::DANDELION, block::BAMBOO_SAPLING] {
        assert_eq!(state.data().shape_origin(cell), fixed);
        assert_eq!(state.data().shifted_outline_origin(cell), Some(shifted));
    }
    assert_eq!(block::SHORT_GRASS.data().shifted_outline_origin(cell), None);
    assert_eq!(block::BAMBOO.data().shape_origin(cell), shifted);
    assert_eq!(
        block::BAMBOO.data().shifted_outline_origin(cell),
        Some(shifted)
    );
}
