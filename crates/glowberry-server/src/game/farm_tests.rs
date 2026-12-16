//! Replay the farm probe with the normal block hooks and loot tables.

use glowberry_block_updates::scheduled::TickStorage;
use std::collections::BTreeMap;

use glowberry_anvil::{RuleValue, gamerules::find_rule};
use glowberry_data::{
    BlockState, ItemId, block,
    property::{AGE, DOUBLE_BLOCK_HALF, Direction, FACING, LEVEL, MOISTURE, TallHalf},
};
use glowberry_nbt::Compound;
use glowberry_protocol::{
    encode,
    item::ItemStack,
    packets::{
        block::{BlockHit, BlockPos, Hand},
        play::{GameMode, PlayerPosition},
    },
};

use super::{
    Game,
    entity_chunks::tests::{TestWorld, join_probe, load, open_game},
    redstone::builder,
};
use crate::{
    block::{BlockWorld, Blocks, Effect, UseResult, flags, use_item_on},
    block_entity::transfer::Container,
    loot::{Breaking, block_drops},
    rng::Rng,
    world::{World, chunk::ChunkPos},
};

mod growth;
mod natural;
mod transform;

const P: BlockPos = BlockPos::new(8, 80, 8);
const TOP: BlockPos = BlockPos::new(8, 81, 8);
const FEET: [f64; 3] = [8.5, 80.9375, 8.5];

fn farm() -> (TestWorld, Game) {
    let dir =
        TestWorld(std::env::temp_dir().join(format!("glowberry-farm-{}", uuid::Uuid::new_v4())));
    let mut game = open_game(&dir.0);
    for x in -1..=1 {
        for z in -1..=1 {
            load(&mut game, ChunkPos { x, z });
        }
    }
    game.rng = Rng::seeded(43);
    game.world.rng = Rng::seeded(44);
    (dir, game)
}

fn edit(game: &mut Game, pos: BlockPos, state: BlockState) {
    let mut level = BlockWorld::new(&mut game.world, &game.rules, &mut game.changes);
    level.set_block(pos, state, flags::DEFAULT);
    let effects = level.effects;
    game.apply_effects(effects);
}

fn tick_plot(game: &mut Game, pos: BlockPos) {
    let mut level = BlockWorld::new(&mut game.world, &game.rules, &mut game.changes);
    let state = level.block(pos);
    if state.data().takes_random_ticks() {
        (level.behaviour(state).random_tick)(&mut level, pos, state, &mut game.rng);
    }
    let effects = level.effects;
    game.apply_effects(effects);
}

#[test]
fn spread_vines_only_stops_wall_vines() {
    let (_dir, mut game) = farm();
    let below = BlockPos::new(P.x, P.y - 1, P.z);
    let rule = find_rule("spread_vines").unwrap();
    game.world.set_game_rule(rule, RuleValue::Bool(false));
    edit(&mut game, BlockPos::new(P.x, P.y, P.z - 1), block::STONE);
    edit(&mut game, P, block::VINE.with_str("north", "true").unwrap());
    for _ in 0..512 {
        tick_plot(&mut game, P);
    }
    assert_eq!(game.world.block(below), block::AIR);
    game.world.set_game_rule(rule, RuleValue::Bool(true));
    for _ in 0..512 {
        tick_plot(&mut game, P);
    }
    assert_eq!(game.world.block(below).block(), block::VINE.block());

    game.world.set_game_rule(rule, RuleValue::Bool(false));
    edit(&mut game, below, block::NETHERRACK);
    edit(&mut game, P, block::TWISTING_VINES);
    for _ in 0..128 {
        tick_plot(&mut game, P);
    }
    assert_eq!(game.world.block(TOP).block(), block::TWISTING_VINES.block());
}

fn click(level: &mut BlockWorld<'_>, pos: BlockPos, item: &ItemStack) -> UseResult {
    let mut actor = builder(pos, item);
    actor.creative = false;
    use_item_on(
        level,
        &actor,
        item,
        Hand::Main,
        BlockHit {
            pos,
            face: Direction::Up,
            cursor: [0.5; 3],
            inside: false,
            world_border: false,
        },
        &[],
    )
}

#[test]
fn rain_and_random_ticks_grow_a_pitcher_crop_that_breaks_as_one() {
    let (_dir, mut game) = farm();
    edit(&mut game, P, block::FARMLAND);
    edit(&mut game, TOP, block::PITCHER_CROP);
    game.world.set_weather(0, 1200, true, false);
    for _ in 0..20 {
        game.world.step_time_and_weather();
    }
    let chunk = ChunkPos::of_block(P);
    game.random_tick_chunk(chunk, 0);
    assert_eq!(game.world.block(P), block::FARMLAND);
    assert_eq!(game.world.block(TOP), block::PITCHER_CROP);
    game.random_tick_chunk(chunk, 500_000);
    assert_eq!(game.world.block(P).get(MOISTURE), Some(7));
    assert_eq!(game.world.block(TOP).get(AGE), Some(4));
    let tip = BlockPos::new(8, 82, 8);
    assert_eq!(
        game.world.block(tip).get(DOUBLE_BLOCK_HALF),
        Some(TallHalf::Upper)
    );
    assert_eq!(game.world.block(tip).get(AGE), Some(4));
    edit(&mut game, P, block::DIRT);
    assert_eq!(game.world.block(TOP), block::AIR);
    assert_eq!(game.world.block(tip), block::AIR);
    let drops = game
        .entities
        .items_in(&crate::block::bounding_box([8.5, 81.0, 8.5], 2.0));
    assert_eq!(drops.len(), 1);
    assert_eq!(
        game.entities.item(drops[0]).stack.item().name(),
        "minecraft:pitcher_plant"
    );
}

#[test]
fn falling_player_and_pig_trample_planted_soil() {
    let (_dir, mut game) = farm();
    edit(&mut game, P, block::FARMLAND);
    edit(&mut game, TOP, block::WHEAT);
    join_probe(&mut game, FEET);
    game.players[0].game_mode = GameMode::Survival;
    game.players[0].on_ground = true;
    game.players[0].vitals.health = 0.0;
    game.moved(0, [8.5, 83.0, 8.5], false);
    assert_eq!(game.world.block(P), block::FARMLAND);
    game.players[0].vitals.health = 20.0;
    let (out, mut packets) = crate::net::play_channel();
    game.players[0].out = out;
    game.moved(0, [8.5, 83.0, 8.5], false);
    assert_eq!(game.world.block(P), block::DIRT);
    assert_eq!(game.world.block(TOP), block::AIR);
    assert_eq!(game.players[0].position[1], 81.0);
    let lift = encode(&PlayerPosition {
        teleport_id: game.players[0].awaiting_teleport.unwrap(),
        position: [0.0, 0.0625, 0.0],
        yaw: 0.0,
        pitch: 0.0,
        relative_flags: 0x1ff,
    });
    assert!(std::iter::from_fn(|| packets.try_recv().ok()).any(|body| body == lift));

    edit(&mut game, P, block::FARMLAND);
    edit(&mut game, TOP, block::CARROTS);
    let pig = game
        .summon(
            "minecraft:pig",
            [8.5, 83.0, 8.5],
            Compound::new().with("NoAI", true),
        )
        .unwrap();
    for _ in 0..20 {
        game.tick_entities();
    }
    assert_eq!(game.world.block(P), block::DIRT);
    assert_eq!(game.world.block(TOP), block::AIR);
    assert_eq!(game.entities.mob(pig).pos[1], 81.0);
}

#[test]
fn drying_and_covered_soil_lift_loose_entities_across_sections() {
    let (_dir, mut game) = farm();
    let soil = BlockPos::new(8, 79, 8);
    let item = [8.5, 79.9375, 8.5];
    let area = crate::block::bounding_box([8.5, 80.0, 8.5], 1.0);
    edit(&mut game, soil, block::DIRT_PATH);
    game.spawn_item(
        item,
        [0.0; 3],
        ItemStack::new(ItemId::from_name("wheat").unwrap(), 1, None),
        10,
        None,
    );
    edit(&mut game, P, block::STONE);
    game.world.tick();
    game.run_scheduled_ticks();
    assert_eq!(game.world.block(soil), block::DIRT);
    let lifted = game.entities.items_in(&area);
    assert_eq!(lifted.len(), 1);
    assert_eq!(game.entities.item(lifted[0]).pos[1], 80.0);

    edit(&mut game, P, block::FARMLAND);
    game.add_experience_orb(FEET, 1);
    game.add_experience_orb([9.25, FEET[1], 8.5], 1);
    tick_plot(&mut game, P);
    assert_eq!(game.world.block(P), block::DIRT);
    assert_eq!(game.entities.orb(game.entities.at(1)).pos[1], 81.0);
    assert_eq!(game.entities.orb(game.entities.at(2)).pos[1], FEET[1]);
}

#[test]
fn bone_meal_clicks_stop_when_surface_plants_run_out_of_space() {
    use crate::block::{HORIZONTAL, relative};

    let (_dir, mut game) = farm();
    let meal = ItemStack::new(ItemId::from_name("bone_meal").unwrap(), 1, None);
    let mut level = BlockWorld::new(&mut game.world, &game.rules, &mut game.changes);
    let at = |x, y| BlockPos::new(P.x + x, P.y + y, P.z);
    level.set_block(at(0, -1), block::DIRT, flags::DEFAULT);
    level.set_block(at(1, 0), block::OAK_LOG, flags::DEFAULT);
    level.set_block(at(1, 1), block::OAK_LOG, flags::DEFAULT);
    let carpet = block::PALE_MOSS_CARPET.with_str("east", "low").unwrap();
    level.set_block(P, carpet, flags::DEFAULT);
    assert_eq!(click(&mut level, P, &meal), UseResult::Consumed);
    assert_eq!(level.block(P).get_str("east"), Some("tall"));
    assert_ne!(click(&mut level, P, &meal), UseResult::Consumed);
    level.clear_block(TOP);

    let shelf = block::SHELF_MUSHROOM.with(FACING, Direction::West).unwrap();
    level.set_block(P, shelf, flags::DEFAULT);
    assert_eq!(click(&mut level, P, &meal), UseResult::Consumed);
    assert_eq!(level.block(P), shelf.with(AGE, 1).unwrap());
    assert_ne!(click(&mut level, P, &meal), UseResult::Consumed);

    level.set_block(at(-1, -1), block::SAND, flags::DEFAULT);
    level.set_block(P, block::SHORT_DRY_GRASS, flags::DEFAULT);
    assert_eq!(click(&mut level, P, &meal), UseResult::Consumed);
    assert_eq!(level.block(P), block::TALL_DRY_GRASS);
    assert_eq!(click(&mut level, P, &meal), UseResult::Consumed);
    assert_eq!(level.block(at(-1, 0)), block::SHORT_DRY_GRASS);
    assert_ne!(click(&mut level, P, &meal), UseResult::Consumed);

    // Each click can add one face until all six inside faces are covered.
    for side in HORIZONTAL {
        level.set_block(relative(P, side), block::STONE, flags::DEFAULT);
    }
    level.set_block(TOP, block::STONE, flags::DEFAULT);
    let lichen = block::GLOW_LICHEN.with_str("down", "true").unwrap();
    level.set_block(P, lichen, flags::DEFAULT);
    for _ in 0..5 {
        assert_eq!(click(&mut level, P, &meal), UseResult::Consumed);
    }
    assert_ne!(click(&mut level, P, &meal), UseResult::Consumed);
}

#[test]
fn bone_meal_respects_the_age_range_of_a_registered_crop() {
    let (_dir, mut game) = farm();
    let mut rules = crate::block::Rules::vanilla();
    // Register the ordinary wheat rules on a block with only four ages.
    let crop = block::SWEET_BERRY_BUSH.with(AGE, 2).unwrap();
    let wheat = rules.behaviour(block::WHEAT);
    rules.register(crop.block(), wheat);
    game.world.set_block(P, block::FARMLAND);
    game.world.set_block(TOP, crop);
    let mut level = BlockWorld::new(&mut game.world, &rules, &mut game.changes);
    let meal = ItemStack::new(ItemId::from_name("bone_meal").unwrap(), 1, None);
    assert_eq!(click(&mut level, TOP, &meal), UseResult::Consumed);
    assert_eq!(level.block(TOP).get(AGE), Some(3));
    assert_ne!(click(&mut level, TOP, &meal), UseResult::Consumed);
}

#[test]
fn dark_oak_needs_four_saplings_and_leaves_the_square_intact_when_blocked() {
    use glowberry_data::property::STAGE;

    let (_dir, mut game) = farm();
    let meal = ItemStack::new(ItemId::from_name("bone_meal").unwrap(), 1, None);
    let square = [(15, 15), (16, 15), (15, 16), (16, 16)].map(|(x, z)| BlockPos::new(x, 80, z));
    let mut level = BlockWorld::new(&mut game.world, &game.rules, &mut game.changes);
    let sapling = block::DARK_OAK_SAPLING;
    let target = square[3];
    let ceiling = BlockPos::new(target.x, target.y + 2, target.z);
    for pos in square {
        level.set_block(BlockPos::new(pos.x, 79, pos.z), block::DIRT, flags::DEFAULT);
    }
    level.set_block(target, sapling.with(STAGE, 1).unwrap(), flags::DEFAULT);
    assert_ne!(click(&mut level, target, &meal), UseResult::Consumed);
    for &pos in &square[..3] {
        level.set_block(pos, sapling, flags::DEFAULT);
    }
    level.set_block(ceiling, block::STONE, flags::DEFAULT);
    let before = level.world().unwrap().block_revision();
    for _ in 0..16 {
        assert_eq!(click(&mut level, target, &meal), UseResult::Consumed);
    }
    assert_eq!(level.world().unwrap().block_revision(), before);
    level.clear_block(ceiling);
    game.world.tick();
    game.random_tick_chunk(ChunkPos::of_block(target), 500_000);
    for pos in square {
        assert_eq!(game.world.block(pos), block::DARK_OAK_LOG);
    }
}

#[test]
fn a_lit_sapling_grows_at_midnight_and_conducts_power_through_the_trunk() {
    use glowberry_data::property::{LIT, POWERED};

    let (_dir, mut game) = farm();
    game.world.set_day_time(18_000);
    game.world.step_time_and_weather();
    let at = |x, y| BlockPos::new(x, y, P.z);
    let lamp = at(9, 80);
    let repeater = block::REPEATER
        .with(FACING, Direction::West)
        .unwrap()
        .with(POWERED, true)
        .unwrap();
    for (pos, block) in [
        (at(7, 79), block::DIRT),
        (at(8, 79), block::DIRT),
        (at(6, 80), block::REDSTONE_BLOCK),
        (at(7, 80), repeater),
        (P, block::OAK_SAPLING),
        (lamp, block::REDSTONE_LAMP),
    ] {
        game.world.set_block(pos, block);
    }
    game.world.tick();
    assert_eq!(game.world.brightness(TOP), 15);
    assert_eq!(game.world.ambient_brightness(TOP), 4);
    for _ in 0..128 {
        tick_plot(&mut game, P);
    }
    assert_eq!(game.world.block(P), block::OAK_SAPLING);
    assert_eq!(game.world.block(lamp).get(LIT), Some(false));

    edit(&mut game, at(14, 81), block::GLOWSTONE);
    game.world.tick();
    assert_eq!(game.world.ambient_brightness(TOP), 9);
    for _ in 0..128 {
        tick_plot(&mut game, P);
    }
    assert_eq!(game.world.block(P), block::OAK_LOG);
    assert_eq!(game.world.block(lamp).get(LIT), Some(true));
}

#[test]
fn a_canopy_waits_for_the_neighbouring_chunk() {
    use glowberry_data::property::STAGE;

    let (_dir, mut game) = farm();
    let pos = BlockPos::new(31, 80, 8);
    let neighbour = ChunkPos { x: 2, z: 0 };
    assert!(game.world.loaded(neighbour).is_none());
    edit(&mut game, BlockPos::new(31, 79, 8), block::DIRT);
    edit(&mut game, pos, block::BIRCH_SAPLING.with(STAGE, 1).unwrap());
    let before = game.world.block_revision();
    let meal = ItemStack::new(ItemId::from_name("bone_meal").unwrap(), 1, None);
    let mut level = BlockWorld::new(&mut game.world, &game.rules, &mut game.changes);
    for _ in 0..16 {
        assert_eq!(click(&mut level, pos, &meal), UseResult::Consumed);
    }
    assert_eq!(game.world.block_revision(), before);
    load(&mut game, neighbour);
    let trunk = BlockPos::new(31, 81, 8);
    game.world.set_block(trunk, block::VOID_AIR);
    assert_eq!(game.world.block(trunk), block::VOID_AIR);
    let mut level = BlockWorld::new(&mut game.world, &game.rules, &mut game.changes);
    for _ in 0..16 {
        if level.block(pos) == block::BIRCH_LOG {
            break;
        }
        assert_eq!(click(&mut level, pos, &meal), UseResult::Consumed);
    }
    assert_eq!(level.block(pos), block::BIRCH_LOG);
    assert_eq!(level.block(trunk), block::BIRCH_LOG);
    assert!(
        (82..=88)
            .any(|y| level.block(BlockPos::new(32, y, 8)).block() == block::BIRCH_LEAVES.block())
    );
}

#[test]
fn compost_layers_follow_the_stack_component() {
    use glowberry_protocol::item::{ComponentPatch, ComponentType};

    let (_dir, mut game) = farm();
    edit(&mut game, P, block::COMPOSTER);
    let mut level = BlockWorld::new(&mut game.world, &game.rules, &mut game.changes);
    let key = "minecraft:compostable";
    let removed =
        ComponentPatch::from_changes([(ComponentType::from_name(key).unwrap(), None)]).unwrap();
    let cake = ItemStack::new(ItemId::from_name("cake").unwrap(), 1, removed);
    click(&mut level, P, &cake);
    assert_eq!(level.block(P), block::COMPOSTER);

    for (component, expected) in [
        (Compound::new().with("layers", 3), 3),
        (
            Compound::new().with("layers", "minecraft:compostable/always_add_one"),
            4,
        ),
    ] {
        let stack = ItemStack::from_nbt(
            &Compound::new()
                .with("id", "minecraft:stick")
                .with("count", 1)
                .with("components", Compound::new().with(key, component)),
        )
        .unwrap();
        assert_eq!(click(&mut level, P, &stack), UseResult::Done);
        assert_eq!(level.block(P).get(LEVEL), Some(expected));
    }
}

#[test]
fn composter_only_takes_from_above_and_waits_for_room_below() {
    let (_dir, mut game) = farm();
    let side = BlockPos::new(7, 80, 8);
    let below = BlockPos::new(8, 79, 8);
    edit(&mut game, P, block::COMPOSTER.with(LEVEL, 6).unwrap());
    for (pos, face) in [
        (side, Direction::East),
        (TOP, Direction::Down),
        (below, Direction::Down),
    ] {
        edit(&mut game, pos, block::HOPPER.with(FACING, face).unwrap());
    }
    let cake = ItemStack::new(ItemId::from_name("cake").unwrap(), 1, None);
    let stone = ItemStack::new(ItemId::from_name("stone").unwrap(), 64, None);
    let input = Container::hopper(TOP);
    let output = Container::hopper(below);
    Container::hopper(side).set(&mut game.world, 0, cake.clone());
    input.set(&mut game.world, 0, stone.clone());
    input.set(&mut game.world, 1, cake.clone());
    for slot in 0..5 {
        output.set(&mut game.world, slot, stone.clone());
    }
    for tick in 0..=21 {
        if tick == 21 {
            output.set(&mut game.world, 0, ItemStack::EMPTY);
        }
        game.world.tick();
        game.run_scheduled_ticks();
        game.tick_block_entities();
        let level = BlockWorld::new(&mut game.world, &game.rules, &mut game.changes);
        let bin = level.block(P);
        let expected = match tick {
            0..20 => 7,
            20 => 8,
            _ => 0,
        };
        assert_eq!(bin.get(LEVEL), Some(expected), "tick {tick}");
        assert_eq!(
            (level.behaviour(bin).comparator_output)(&level, P, bin),
            expected
        );
    }
    assert!(crate::inventory::same_stack(
        Container::hopper(side).get(&game.world, 0),
        &cake
    ));
    assert!(crate::inventory::same_stack(
        input.get(&game.world, 0),
        &stone
    ));
    assert!(input.get(&game.world, 1).is_empty());
    let result = output.get(&game.world, 0);
    assert_eq!(
        (result.item().name(), result.count()),
        ("minecraft:bone_meal", 1)
    );
    assert!(game.world.block_entity(P).is_none());
}

fn state(id: &str) -> BlockState {
    BlockState(id.parse().unwrap())
}

// Keep the measured light constant between samples, even when the crop
// changes height. The level supplies its usual random source for item use.
struct Plot<'a> {
    world: &'a mut World,
    light: [u8; 2],
    // A 3 by 3 field, with room for a bamboo stalk and two new segments.
    cells: [BlockState; 9 * 20],
}

fn plot_index(pos: BlockPos) -> Option<usize> {
    let (x, y, z) = (pos.x - P.x + 1, pos.y - P.y + 16, pos.z - P.z + 1);
    ((0..3).contains(&x) && (0..20).contains(&y) && (0..3).contains(&z))
        .then_some((9 * y + 3 * z + x) as usize)
}

impl Blocks<crate::world::World> for Plot<'_> {
    fn block(&self, pos: BlockPos) -> BlockState {
        plot_index(pos).map_or(block::AIR, |i| self.cells[i])
    }

    fn brightness(&self, pos: BlockPos) -> u8 {
        self.light[usize::from(pos.y > P.y)]
    }

    fn set_block(&mut self, pos: BlockPos, state: BlockState) -> Option<BlockState> {
        Some(std::mem::replace(&mut self.cells[plot_index(pos)?], state))
    }

    fn world_mut(&mut self) -> Option<&mut World> {
        Some(self.world)
    }
}

fn compare(expected: u32, actual: u32, n: u32, case: &str) {
    // Each bin counts trials, including the bins for individual harvest
    // sizes. A mean yield of one need not be a guaranteed drop.
    let p = f64::from(expected) / f64::from(n);
    let tolerance = (5.0 * (2.0 * f64::from(n) * p * (1.0 - p)).sqrt()).ceil() as u32;
    assert!(
        expected.abs_diff(actual) <= tolerance,
        "{case}: vanilla {expected}, Glowberry {actual} of {n}"
    );
}

fn histogram(fields: &[&str], n: u32, mut actual: BTreeMap<String, u32>, case: &str) {
    for field in fields {
        let (key, count) = field.split_once('=').unwrap();
        compare(
            count.parse().unwrap(),
            actual
                .remove(key)
                .unwrap_or_else(|| panic!("{case}: missing {key}")),
            n,
            case,
        );
    }
    assert!(actual.is_empty(), "{case}: unexpected {actual:?}");
}

fn growth(game: &mut Game, f: &[&str], case: &str) {
    let plant = state(f[1]);
    let top = state(f[2]);
    let soil = block::FARMLAND
        .with(MOISTURE, f[3].parse().unwrap())
        .unwrap();
    let mut plot = Plot {
        world: &mut game.world,
        light: [f[6].parse().unwrap(); 2],
        cells: [block::AIR; 9 * 20],
    };
    for x in -1..=1 {
        for z in -1..=1 {
            let cell = BlockPos::new(P.x + x, P.y, P.z + z);
            let tilled = match f[4] {
                "single" => cell == P,
                "soil_pair" => cell == P || (x == 1 && z == 1),
                _ => true,
            };
            plot.set_block(
                BlockPos::new(cell.x, P.y - 1, cell.z),
                if tilled { soil } else { block::DIRT },
            );
            let neighbour = match f[4] {
                "row" if z == 0 => plant,
                "corner" if x == 0 || z == 0 => plant,
                "diagonal" if x == 1 && z == 1 => plant,
                "mixed" if x == 1 && z == 1 => block::CARROTS,
                _ => block::AIR,
            };
            plot.set_block(cell, neighbour);
        }
    }
    let at = if f[5] == "true" { TOP } else { P };
    let meal = ItemStack::new(ItemId::from_name("bone_meal").unwrap(), 1, None);
    plot.set_block(P, plant);
    plot.set_block(TOP, top);
    let initial = plot.cells;
    let n = f[8].parse().unwrap();
    let mut counts = BTreeMap::new();
    for i in 0..n {
        plot.cells = initial;
        let mut level = BlockWorld::new(&mut plot, &game.rules, &mut game.changes);
        if i == 0 {
            assert_eq!(
                (level.behaviour(plant).supported)(&level, P, plant),
                f[7] == "true",
                "{case}"
            );
        }
        let crop = level.block(at);
        let cost = if f[0] == "meal" {
            u8::from(click(&mut level, at, &meal) == UseResult::Consumed)
        } else {
            if crop.data().takes_random_ticks() {
                (level.behaviour(crop).random_tick)(&mut level, at, crop, &mut game.rng);
            }
            0
        };
        let key = format!("{},{},{}", level.block(P).id(), level.block(TOP).id(), cost);
        *counts.entry(key).or_default() += 1;
    }
    println!("{case} -> {counts:?}");
    histogram(&f[9..], n, counts, case);
}

fn loot(game: &mut Game, f: &[&str], case: &str) {
    let plant = state(f[1]);
    let context = Breaking {
        state: plant,
        pos: P,
        tool: &ItemStack::EMPTY,
        metadata: None,
        breaker: true,
        luck: 0.0,
        explosion_radius: None,
        block_at: &|_| plant,
    };
    let n = f[2].parse().unwrap();
    let mut counts = BTreeMap::new();
    for _ in 0..n {
        let mut harvest = BTreeMap::new();
        for stack in block_drops(&context, &mut game.rng) {
            *harvest.entry(stack.item().name()).or_insert(0) += stack.count();
        }
        for (item, count) in harvest {
            *counts.entry(format!("{item},{count}")).or_default() += 1;
        }
    }
    println!("{case} -> {counts:?}");
    histogram(&f[3..], n, counts, case);
}

fn fall(game: &mut Game, f: &[&str], case: &str) {
    let grief = f[2].parse().unwrap();
    game.world
        .set_game_rule(find_rule("mob_griefing").unwrap(), RuleValue::Bool(grief));
    let distance = f[3].parse().unwrap();
    let n = f[4].parse().unwrap();
    let bounds = match f[1] {
        "minecraft:player" => crate::block::bounding_box(FEET, 1.8),
        "minecraft:item" => {
            // Items move without dispatching a living entity landing.
            edit(game, P, block::FARMLAND);
            game.spawn_item(
                [8.5, FEET[1] + distance, 8.5],
                [0.0; 3],
                ItemStack::new(ItemId::from_name("wheat").unwrap(), 1, None),
                10,
                None,
            );
            for _ in 0..15 {
                game.tick_entities();
            }
            assert_eq!(game.world.block(P), block::FARMLAND);
            assert_eq!(f[5], "0");
            return;
        }
        mob => {
            let ty = crate::entity::mob::MobRegistry::vanilla()
                .get(glowberry_data::EntityTypeId::from_name(mob).unwrap())
                .unwrap();
            crate::entity::mob::Mob::new(ty, 1, FEET).bbox()
        }
    };
    let mut changed = 0;
    for _ in 0..n {
        game.world.set_block(P, block::FARMLAND);
        game.land_on_block(bounds, distance, f[1] == "minecraft:player");
        changed += u32::from(game.world.block(P) == block::DIRT);
    }
    println!("{case} -> {changed}");
    compare(f[5].parse().unwrap(), changed, n, case);
}

fn lift(game: &mut Game, f: &[&str]) {
    game.world
        .set_game_rule(find_rule("mob_griefing").unwrap(), RuleValue::Bool(true));
    edit(game, P, block::FARMLAND.with(MOISTURE, 7).unwrap());
    let y = f[1].parse().unwrap();
    let pig = game
        .summon("minecraft:pig", [8.5, y, 8.5], Compound::new())
        .unwrap();
    join_probe(game, [8.1, y, 8.5]);
    game.land_on_block(game.entities.mob(pig).bbox(), 1.5, false);
    assert_eq!(game.world.block(P), state(f[4]));
    assert_eq!(game.entities.mob(pig).pos[1], f[2].parse::<f64>().unwrap());
    assert_eq!(game.players[0].position[1], f[3].parse::<f64>().unwrap());
}

fn fill(game: &mut Game, f: &[&str], case: &str) {
    let item = ItemStack::new(ItemId::from_name(f[1]).unwrap(), 1, None);
    let bin = block::COMPOSTER.with(LEVEL, f[2].parse().unwrap()).unwrap();
    let n = f[3].parse().unwrap();
    let mut used = 0;
    let mut changed = 0;
    let mut level = BlockWorld::new(&mut game.world, &game.rules, &mut game.changes);
    for _ in 0..n {
        level.blocks_mut().set_block(P, bin);
        click(&mut level, P, &item);
        changed += u32::from(level.block(P) != bin);
        used += u32::from(
            level
                .effects
                .iter()
                .any(|effect| matches!(effect, Effect::ChangeHeldItem { .. })),
        );
        level.effects.clear();
    }
    println!("{case} -> {used} {changed}");
    compare(f[4].parse().unwrap(), used, n, case);
    compare(f[5].parse().unwrap(), changed, n, case);
}

fn ready(game: &mut Game, f: &[&str]) {
    edit(game, P, block::COMPOSTER.with(LEVEL, 6).unwrap());
    let mut level = BlockWorld::new(&mut game.world, &game.rules, &mut game.changes);
    click(
        &mut level,
        P,
        &ItemStack::new(ItemId::from_name("cake").unwrap(), 1, None),
    );
    let effects = level.effects;
    game.apply_effects(effects);
    for (tick, id) in f[1..f.len() - 2].iter().enumerate() {
        if tick != 0 {
            game.world.tick();
            game.run_scheduled_ticks();
        }
        assert_eq!(game.world.block(P), state(id), "tick {tick}");
    }
    let mut level = BlockWorld::new(&mut game.world, &game.rules, &mut game.changes);
    click(&mut level, P, &ItemStack::EMPTY);
    assert_eq!(level.block(P), state(f[f.len() - 2]));
    let count: i32 = level
        .effects
        .iter()
        .filter_map(|effect| match effect {
            Effect::DropItem { stack, .. } if stack.item().name() == "minecraft:bone_meal" => {
                Some(stack.count())
            }
            _ => None,
        })
        .sum();
    assert_eq!(count, f.last().unwrap().parse::<i32>().unwrap());
}

#[test]
fn matches_vanilla_farm_trace() {
    let Some(path) = std::env::var_os("GLOWBERRY_FARM_TRACE") else {
        return;
    };
    let (_dir, mut game) = farm();
    let trace = std::fs::read_to_string(path).unwrap();
    let mut outdoor_growth = false;
    for case in trace.lines() {
        let f: Vec<_> = case.split_whitespace().collect();
        match f[0] {
            "dry" => {
                edit(&mut game, TOP, block::AIR);
                edit(&mut game, P, block::FARMLAND.with(MOISTURE, 7).unwrap());
                edit(&mut game, TOP, state(f[1]));
                assert_eq!(game.world.block(P), state(f[2]));
                game.world.tick();
                game.run_scheduled_ticks();
                for (i, id) in f[3..].iter().enumerate() {
                    if i != 0 {
                        tick_plot(&mut game, P);
                    }
                    assert_eq!(game.world.block(P), state(id), "{case} tick {i}");
                }
                edit(&mut game, TOP, block::AIR);
            }
            "water" => {
                let offset = |i: usize| f[i].parse::<i32>().unwrap();
                let at = BlockPos::new(P.x + offset(1), P.y + offset(2), P.z + offset(3));
                edit(&mut game, P, block::FARMLAND);
                game.world.set_block(at, state(f[4]));
                tick_plot(&mut game, P);
                assert_eq!(game.world.block(P), state(f[5]), "{case}");
                game.world.set_block(at, block::AIR);
            }
            "fall" => fall(&mut game, &f, case),
            "lift" => lift(&mut game, &f),
            "tick" | "meal" => {
                if f[4] != "room" {
                    assert_eq!(f[6], "15", "outdoor plot lacks daylight: {case}");
                    outdoor_growth |= f[0] == "tick" && f.len() > 10;
                }
                growth(&mut game, &f, case);
            }
            "loot" => loot(&mut game, &f, case),
            "fill" => fill(&mut game, &f, case),
            "ready" => ready(&mut game, &f),
            _ => panic!("unknown case {case}"),
        }
    }
    assert!(
        trace.lines().count() > 200 && trace.lines().any(|line| line.starts_with("lift ")),
        "incomplete farm trace"
    );
    assert!(outdoor_growth, "no outdoor growth in farm trace");
}

#[test]
fn matches_vanilla_copper_trace() {
    let Some(path) = std::env::var_os("GLOWBERRY_COPPER_TRACE") else {
        return;
    };
    let (_dir, mut game) = farm();
    game.world.set_block(BlockPos::new(8, 79, 8), block::STONE);
    let input = std::fs::read_to_string(path).unwrap();
    let mut count = 0;
    for line in input.lines() {
        if line == "end" {
            break;
        }
        let fields = line
            .split_whitespace()
            .skip(1)
            .map(|v| v.parse::<i32>().unwrap())
            .collect::<Vec<_>>();
        let [
            first,
            second,
            x,
            y,
            z,
            index,
            samples,
            changes,
            after_first,
            after_second,
        ] = fields[..]
        else {
            panic!("{line}")
        };
        let positions = [P, BlockPos::new(x, y, z)];
        let reset = |game: &mut Game| {
            for (pos, id) in positions.into_iter().zip([first, second]) {
                game.world.set_block(pos, BlockState(id as u16));
            }
        };
        reset(&mut game);
        let mut actual = 0;
        for seed in 0..samples {
            game.world.block_random =
                glowberry_terrain::random::Legacy::new(42 + i64::from(seed) * 100003);
            tick_plot(&mut game, positions[index as usize]);
            let result = positions.map(|pos| i32::from(game.world.block(pos).id()));
            if result == [first, second] {
                continue;
            }
            assert_eq!(result, [after_first, after_second], "{line}");
            actual += 1;
            reset(&mut game);
        }
        assert_eq!(actual, changes, "{line}");
        game.world.set_block(positions[1], block::AIR);
        count += 1;
    }
    assert!(count >= 66 && input.ends_with("end\n"));
}

#[test]
fn a_path_turning_to_dirt_breaks_a_frame_under_the_cover() {
    let (_dir, mut game) = farm();
    let _packets = join_probe(&mut game, [8., 80., 10.]);
    edit(&mut game, TOP, block::STONE);
    game.players[0].inventory.set_slot(
        crate::inventory::HOTBAR.start,
        ItemStack::new(ItemId::from_name("glow_item_frame").unwrap(), 1, None),
    );
    assert!(game.place_wall_entity(0, TOP, Direction::Down, Hand::Main));
    assert_eq!(game.entities.frames().count(), 1);
    game.world.set_block(P, block::DIRT_PATH);
    game.world
        .schedule_block_tick(P, block::DIRT_PATH.block(), 1);
    game.world.tick();
    game.run_scheduled_ticks();
    assert_eq!(game.world.block(P), block::DIRT);
    assert_eq!(game.entities.frames().count(), 0);
}
