use super::*;
use crate::{
    block_entity::BlockEntityData,
    game::commands,
    game::entity_chunks::tests::{TestWorld, join_probe, load, open_game},
    inventory::HOTBAR,
    rng::Rng,
    world::chunk::ChunkPos,
};
use glowberry_anvil::{Difficulty, RuleValue, gamerules::find_rule};
use glowberry_data::{ItemId, block as blocks, property::HONEY_LEVEL};
use glowberry_nbt::{Compound, Tag};
use glowberry_protocol::{
    item::ItemStack,
    packets::{
        block::{BlockHit, Hand},
        play::{ENTITY_NO_GRAVITY, GameMode},
    },
};

const HIVE: BlockPos = BlockPos::new(8, 81, 4);
const FLOWER: BlockPos = BlockPos::new(8, 80, 9);
const ORIGIN: ChunkPos = ChunkPos { x: 0, z: 0 };

fn plot() -> (TestWorld, Game) {
    let dir =
        TestWorld(std::env::temp_dir().join(format!("glowberry-bees-{}", uuid::Uuid::new_v4())));
    let mut game = open_game(&dir.0);
    load(&mut game, ORIGIN);
    game.world.finish_inventory_ticks();
    game.world
        .set_game_rule(find_rule("spawn_mobs").unwrap(), RuleValue::Bool(false));
    game.world.set_day_time(6000);
    game.rng = Rng::seeded(42);
    game.world.rng = Rng::seeded(43);
    (dir, game)
}

fn fill(game: &mut Game, hive: BlockState, honey: u8, nectar: bool, clocks: &[i32]) {
    let state = hive
        .with(FACING, Direction::South)
        .unwrap()
        .with(HONEY_LEVEL, honey)
        .unwrap();
    game.world.set_block(HIVE, state);
    stock(game, HIVE, nectar, clocks);
}

fn stock(game: &mut Game, pos: BlockPos, nectar: bool, clocks: &[i32]) {
    let bees: Vec<Tag> = clocks
        .iter()
        .map(|&ticks| {
            Tag::compound(
                Compound::new()
                    .with(
                        "entity_data",
                        Compound::new()
                            .with("id", bee::NAME)
                            .with("HasNectar", nectar),
                    )
                    .with("min_ticks_in_hive", 600)
                    .with("ticks_in_hive", ticks),
            )
        })
        .collect();
    game.world.set_block_entity(
        pos,
        BlockEntityData::from_nbt(Box::new(hive_data(pos).with("bees", bees))),
    );
}

fn saved(game: &Game, pos: BlockPos) -> Compound {
    game.world
        .block_entity(pos)
        .unwrap()
        .data
        .save_nbt(pos, game.world.inventory_clock())
}

fn tick(game: &mut Game) {
    game.world.tick();
    game.tick_entities();
    game.sweep_entities();
    game.tick_block_entities();
}

fn generated_nest(world: &World) -> BlockPos {
    nearest(world, BlockPos::new(8, 80, 8), [24; 2], is_hive, |p| {
        Some(distance_squared([8., 80., 8.], centre(p)))
    })
    .unwrap()
}

#[test]
fn a_bee_without_ai_does_not_take_the_swimming_damage() {
    let (_dir, mut game) = plot();
    let pos = BlockPos::new(8, 80, 8);
    game.world.set_block(pos, blocks::WATER);
    let slot = game
        .summon(
            bee::NAME,
            [8.5, 80., 8.5],
            Compound::new().with("NoAI", true),
        )
        .unwrap();
    let health = game.entities.mob(slot).health;
    for _ in 0..21 {
        game.tick_mob(slot, 0);
    }
    assert_eq!(game.entities.mob(slot).health, health);
    game.world.shutdown();
}

#[test]
fn a_generated_nest_and_its_forager_survive_separate_saves() {
    let (dir, mut game) = plot();
    let tree =
        glowberry_features::Worldgen::load().configured_feature("minecraft:super_birch_bees");
    game.world.set_block(BlockPos::new(8, 79, 8), blocks::DIRT);
    let mut level = blocks!(game);
    crate::block::grow_test_tree(&mut level, BlockPos::new(8, 80, 8), &tree, 0);
    let pos = generated_nest(&game.world);
    let before = hive::occupants(&game.world, pos).to_vec();
    assert!((2..=3).contains(&before.len()));
    game.shutdown_entities();
    game.world.shutdown();

    let mut game = open_game(&dir.0);
    load(&mut game, ORIGIN);
    assert_eq!(hive::occupants(&game.world, pos), before);
    game.world.set_day_time(6000);
    for _ in 0..602 {
        game.world.tick();
        game.tick_block_entities();
        if game.entities.mob_slots().next().is_some() {
            break;
        }
    }
    let worker = game.entities.mob_slots().next().unwrap();
    let uuid = game.entities.mob(worker).uuid;
    let remaining = saved(&game, pos).list("bees").unwrap().to_vec();
    assert_eq!(remaining.len() + 1, before.len());
    bee::set_flower(game.entities.mob_mut(worker), Some(FLOWER));
    game.shutdown_entities();
    game.world.shutdown();

    let mut game = open_game(&dir.0);
    load(&mut game, ORIGIN);
    assert_eq!(hive::occupants(&game.world, pos), remaining);
    assert_eq!(game.entities.mob_slots().count(), 1);
    let mob = game.entities.mob(game.entities.mob_slots().next().unwrap());
    assert_eq!(
        (mob.uuid, bee::home(mob), bee::flower(mob)),
        (uuid, Some(pos), Some(FLOWER))
    );
}

#[test]
fn a_worker_reroutes_through_the_new_opening_and_returns_with_nectar() {
    let (_dir, mut game) = plot();
    for x in 6..=10 {
        for y in 79..=83 {
            for z in 3..=7 {
                if x == 6 || x == 10 || y == 79 || y == 83 || z == 3 || z == 7 {
                    game.world.set_block(BlockPos::new(x, y, z), blocks::GLASS);
                }
            }
        }
    }
    let old = BlockPos::new(8, 81, 7);
    let new = BlockPos::new(9, 80, 7);
    game.world.set_block(old, blocks::AIR);
    game.world.set_block(FLOWER, blocks::POPPY);
    fill(&mut game, blocks::BEEHIVE, 0, false, &[]);
    let worker = game
        .summon(
            bee::NAME,
            [8.5, 81.25, 5.5],
            Compound::new()
                .with("hive_pos", bee::coordinates(HIVE))
                .with("flower_pos", bee::coordinates(FLOWER)),
        )
        .unwrap();
    let mut changed = false;
    let mut crossed = [false; 2];
    // Glass can hold up each approach to the flower for 600 ticks.
    for _ in 0..6000 {
        tick(&mut game);
        if game.entities.mob_slots().next().is_none() {
            break;
        }
        let mob = game.entities.mob(worker);
        if !changed && mob.path_doorway().is_some_and(|(_, next)| next == old) {
            game.world.set_block(old, blocks::GLASS);
            game.world.set_block(new, blocks::AIR);
            changed = true;
        }
        if block_at(mob.pos) == new {
            crossed[usize::from(bee::has(mob, bee::NECTAR))] = true;
        }
    }
    assert!(changed);
    assert_eq!(crossed, [true, true]);
    assert_eq!(hive::occupants(&game.world, HIVE).len(), 1);
}

#[test]
fn hive_clocks_are_independent_and_nectar_is_deposited_on_exit() {
    let (_dir, mut game) = plot();
    fill(&mut game, blocks::BEE_NEST, 3, true, &[601, 600, 0]);
    for (outside, level) in [(1, 4), (2, 5)] {
        tick(&mut game);
        assert_eq!(game.entities.mob_slots().count(), outside);
        assert_eq!(hive::occupants(&game.world, HIVE).len(), 3 - outside);
        assert_eq!(game.world.block(HIVE).get(HONEY_LEVEL), Some(level));
        assert!(
            game.entities
                .mob_slots()
                .all(|slot| !bee::has(game.entities.mob(slot), bee::NECTAR))
        );
    }
}

#[test]
fn breeding_and_stinging_use_the_animal_and_damage_ticks() {
    let (_dir, mut game) = plot();
    let _packets = join_probe(&mut game, [8.5, 80., 8.5]);
    game.set_game_mode(0, GameMode::Survival);
    game.world.set_difficulty(Difficulty::Normal);
    let flower = ItemId::from_name("poppy").unwrap();
    game.players[0]
        .inventory
        .set_slot(HOTBAR.start, ItemStack::new(flower, 2, None));
    for x in [8., 9.] {
        let slot = game
            .summon(bee::NAME, [x, 81., 8.5], Compound::new())
            .unwrap();
        game.feed_mob(0, slot, false, flower);
    }
    for _ in 0..80 {
        tick(&mut game);
    }
    assert_eq!(
        game.entities
            .mob_slots()
            .filter(|&s| game.entities.mob(s).age < 0)
            .count(),
        1
    );
    game.discard_entities_for_trace();
    fill(&mut game, blocks::BEE_NEST, 5, false, &[24]);
    game.players[0].position = [8.5, 81., 5.5];
    game.players[0].spawn_protection = 0;
    game.disturb_hive(HIVE, Some(0));
    let slot = game.entities.mob_slots().next().unwrap();
    assert!(anger(game.entities.mob(slot)).is_some());
    // The attack waits for the bee's next check, up to 20 ticks.
    let mut ticks = 0;
    while !bee::has(game.entities.mob(slot), bee::STUNG) {
        assert!(ticks < 200, "no sting");
        tick(&mut game);
        ticks += 1;
    }
    assert!(ticks > 1, "stung after {ticks} ticks");
    assert_eq!(game.players[0].effects.level("minecraft:poison"), 1);
    assert!(anger(game.entities.mob(slot)).is_none());
    for _ in 0..1225 {
        let Some(worker) = game.entities.mob_slots().next() else {
            break;
        };
        // Keep the bee ticking even if it crosses a chunk boundary.
        let [x, _, z] = game.entities.mob(worker).pos;
        load(&mut game, ChunkPos::containing(x, z));
        tick(&mut game);
    }
    assert_eq!(game.entities.mob_slots().count(), 0);
}

fn silk_axe() -> ItemStack {
    ItemStack::from_nbt(&commands::probe_tag(r#"{id:"minecraft:diamond_axe",count:1,components:{"minecraft:enchantments":{"minecraft:silk_touch":1}}}"#)).unwrap()
}

#[test]
fn only_empty_dry_hives_stack_with_plain_hives() {
    let (_dir, mut game) = plot();
    let _packets = join_probe(&mut game, [8.5, 81., 7.5]);
    game.set_game_mode(0, GameMode::Survival);
    let mut trace = String::new();
    for state in [blocks::BEEHIVE, blocks::BEE_NEST] {
        let plain = ItemStack::new(state.block().as_item(), 1, None);
        for honey in [0, 5] {
            for occupants in [&[][..], &[123][..]] {
                use std::fmt::Write;
                fill(&mut game, state, honey, false, occupants);
                game.players[0].inventory.set_slot(HOTBAR.start, silk_axe());
                assert!(game.destroy_block(0, HIVE));
                let drop = &game
                    .entities
                    .item(game.entities.at(game.entities.len() - 1))
                    .stack;
                let stacks = crate::inventory::same_kind(drop, &plain);
                assert_eq!(stacks, honey == 0 && occupants.is_empty());
                writeln!(
                    trace,
                    "hive {} {honey} {} {stacks}",
                    state.block().name(),
                    !occupants.is_empty()
                )
                .unwrap();
            }
        }
    }
    if let Some(dir) = std::env::var_os("GLOWBERRY_VANILLA_DUMP") {
        let mining =
            std::fs::read_to_string(std::path::Path::new(&dir).join("mining.txt")).unwrap();
        assert_eq!(
            trace.trim_end(),
            mining
                .lines()
                .filter(|line| line.starts_with("hive "))
                .collect::<Vec<_>>()
                .join("\n")
        );
    }
}

#[test]
fn silk_touch_carries_the_bees_and_honey_through_the_item() {
    let (_dir, mut game) = plot();
    game.world
        .set_game_rule(find_rule("spawn_mobs").unwrap(), RuleValue::Bool(false));
    let _packets = join_probe(&mut game, [8.5, 81., 7.5]);
    game.set_game_mode(0, GameMode::Survival);
    fill(&mut game, blocks::BEE_NEST, 4, true, &[123, 456]);
    for _ in 0..5 {
        tick(&mut game);
    }
    let before = saved(&game, HIVE).list("bees").unwrap().to_vec();
    let tool = silk_axe();
    game.players[0].inventory.set_slot(HOTBAR.start, tool);
    assert!(game.destroy_block(0, HIVE));
    assert_eq!(game.entities.len(), 1);
    let stack = game.entities.item(game.entities.at(0)).stack.clone();
    let saved = stack.to_nbt(|_| panic!("lost component")).unwrap();
    let components = saved.compound("components").unwrap();
    assert_eq!(
        components
            .compound("minecraft:block_state")
            .unwrap()
            .str("honey_level"),
        Some("4")
    );
    assert_eq!(components.list("minecraft:bees").unwrap(), before);
    game.world.set_block(HIVE, blocks::BEE_NEST);
    game.place_container(HIVE, Some(&stack));
    assert_eq!(hive::occupants(&game.world, HIVE), before);
    game.world
        .set_game_rule(find_rule("universal_anger").unwrap(), RuleValue::Bool(true));
    game.players[0]
        .inventory
        .set_slot(HOTBAR.start, ItemStack::EMPTY);
    assert!(game.destroy_block(0, HIVE));
    assert_eq!(game.entities.mob_slots().count(), 2);
    for slot in game.entities.mob_slots() {
        let worker = game.entities.mob(slot);
        assert_eq!(worker.goal_target, game.players[0].entity_id);
        assert!(anger(worker).is_none());
    }
    tick(&mut game);
    assert_eq!(game.entities.mob_slots().count(), 2);
    for slot in game.entities.mob_slots() {
        assert_eq!(
            anger(game.entities.mob(slot)).unwrap().target,
            Some(game.players[0].uuid.as_u128())
        );
    }
}

#[test]
fn matches_vanilla_bee_spawns_and_harvests() {
    let Some(path) = std::env::var_os("GLOWBERRY_BEE_SPAWNS") else {
        return;
    };
    let (_dir, mut game) = plot();
    let _out = join_probe(&mut game, [8.5, 81., 7.5]);
    game.set_game_mode(0, GameMode::Survival);
    game.world
        .set_game_rule(find_rule("spawn_mobs").unwrap(), RuleValue::Bool(false));
    let front = block::relative(HIVE, Direction::South);
    let mut exits = 0;
    let mut harvests = 0;
    let mut bottles = 0;
    let mut dispensing = Vec::new();
    for line in std::fs::read_to_string(path).unwrap().lines() {
        let f: Vec<_> = line.split_ascii_whitespace().collect();
        match f[0] {
            "packs" => assert_eq!(f[1], "0"),
            "exit" => {
                let scenario = f[1];
                if f[2] == "1" {
                    game.discard_entities_for_trace();
                    fill(&mut game, blocks::BEE_NEST, 4, true, &[598]);
                    game.world.set_block(
                        front,
                        if scenario == "blocked" {
                            blocks::GLASS
                        } else {
                            blocks::AIR
                        },
                    );
                    if scenario == "night" {
                        game.world.set_day_time(18000);
                    }
                    if scenario == "rain" {
                        game.world.set_weather(0, 500, true, false);
                        for _ in 0..100 {
                            game.world.step_time_and_weather();
                        }
                    }
                }
                if f[2] == "7" {
                    game.world.set_block(front, blocks::AIR);
                    game.world.set_day_time(6000);
                    game.world.set_weather(500, 0, false, false);
                    for _ in 0..100 {
                        game.world.step_time_and_weather();
                    }
                }
                game.world.tick();
                game.tick_block_entities();
                let clock = saved(&game, HIVE)
                    .list("bees")
                    .unwrap()
                    .first()
                    .and_then(Tag::as_compound)
                    .and_then(|bee| bee.int("ticks_in_hive"))
                    .unwrap_or(-1);
                let outside = game.entities.mob_slots().count();
                let honey = game.world.block(HIVE).get(HONEY_LEVEL).unwrap();
                assert_eq!(
                    format!("{clock} {outside} {honey}"),
                    f[3..6].join(" "),
                    "{line}"
                );
                if let Some(slot) = game.entities.mob_slots().next() {
                    let [x, y, z] = game.entities.mob(slot).pos;
                    assert_eq!(format!("{x:.5} {y:.5} {z:.5}"), f[6..].join(" "));
                    exits += 1;
                }
            }
            "daylight" => {
                game.discard_entities_for_trace();
                fill(&mut game, blocks::BEE_NEST, 5, true, &[601]);
                game.world.set_day_time(f[1].parse().unwrap());
                game.world.tick();
                game.tick_block_entities();
                assert_eq!(
                    game.entities.mob_slots().count().to_string(),
                    f[2],
                    "{line}"
                );
            }
            "bottles" => {
                check_bottles(&mut game, &f);
                bottles += 1;
            }
            "dispense" => dispensing.push(line),
            "remove" => {
                check_removal(&mut game, &f, &dispensing);
                dispensing.clear();
            }
            "harvest" => {
                game.discard_entities_for_trace();
                fill(&mut game, blocks::BEE_NEST, 5, true, &[601]);
                let depth: i32 = f[2].parse().unwrap();
                for dy in 1..=6 {
                    let state = if dy == depth {
                        blocks::CAMPFIRE
                    } else if dy == 1 && depth >= 2 {
                        glowberry_data::BlockId::from_name(f[1])
                            .unwrap()
                            .default_state()
                    } else {
                        blocks::AIR
                    };
                    game.world.set_block(BlockPos::new(8, 81 - dy, 4), state);
                }
                let bottle = ItemStack::new(ItemId::from_name("glass_bottle").unwrap(), 1, None);
                game.players[0].inventory.set_slot(HOTBAR.start, bottle);
                let actor = game.players[0].actor();
                let mut level = blocks!(game);
                let smoked = block::hive::smoked(&level, HIVE);
                block::use_item_on(
                    &mut level,
                    &actor,
                    actor.main_hand,
                    Hand::Main,
                    BlockHit {
                        pos: HIVE,
                        face: Direction::South,
                        cursor: [0.5; 3],
                        inside: false,
                        world_border: false,
                    },
                    &[],
                );
                let effects = level.effects;
                game.apply_effects(effects);
                let outside = game.entities.mob_slots().count();
                let angry = game
                    .entities
                    .mob_slots()
                    .any(|s| anger(game.entities.mob(s)).is_some());
                let held = game.players[0].inventory.main_hand().item().name();
                let honey = game.world.block(HIVE).get(HONEY_LEVEL).unwrap();
                assert_eq!(
                    format!("{smoked} {outside} {held} {honey} {angry}"),
                    f[3..].join(" "),
                    "{line}"
                );
                harvests += 1;
            }
            _ => {}
        }
    }
    assert_eq!((exits, harvests, bottles), (4, 21, 6));
}

fn check_bottles(game: &mut Game, fields: &[&str]) {
    use crate::block_entity::{StorageBlockEntity, StorageKind};
    let pos = block::relative(HIVE, Direction::West);
    let dispenser = blocks::DISPENSER.with(FACING, Direction::East).unwrap();
    fill(game, blocks::BEEHIVE, 5, false, &[]);
    game.world.set_block(pos, dispenser);
    let mut contents = StorageBlockEntity::new(StorageKind::Dispenser);
    let slot = fields[1].parse::<usize>().unwrap();
    let glass = ItemId::from_name("glass_bottle").unwrap();
    let honey = ItemId::from_name("honey_bottle").unwrap();
    contents.items[0] = ItemStack::new(glass, 64, None);
    contents.items[slot] = ItemStack::new(honey, fields[2].parse().unwrap(), None);
    game.world
        .set_block_entity(pos, BlockEntityData::Storage(contents));
    // Select the glass bottles, as in each recorded harvest.
    game.world.rng = Rng::seeded(0);
    let mut level = blocks!(game);
    (level.behaviour(dispenser).scheduled_tick)(&mut level, pos, dispenser);
    let effects = level.effects;
    game.apply_effects(effects);
    let items = &game
        .world
        .block_entity(pos)
        .unwrap()
        .as_storage()
        .unwrap()
        .items;
    assert_eq!(items[0].count(), 63);
    for (item, expected) in items[1..=2].iter().zip(&fields[3..]) {
        assert_eq!(item.count().to_string(), *expected, "{fields:?}");
        assert!(item.is_empty() || item.item() == honey);
    }
}

fn check_removal(game: &mut Game, f: &[&str], dispensing: &[&str]) {
    use crate::block_entity::{StorageBlockEntity, StorageKind};
    game.discard_entities_for_trace();
    let hive = glowberry_data::BlockId::from_name(f[1])
        .unwrap()
        .default_state();
    fill(game, hive, 5, true, &[0]);
    game.world.set_block(
        block::relative(HIVE, Direction::Down),
        if f[2] == "smoke" {
            blocks::CAMPFIRE
        } else {
            blocks::AIR
        },
    );
    match f[2] {
        "shears" | "glass_bottle" => {
            let pos = block::relative(HIVE, Direction::West);
            let dispenser = blocks::DISPENSER.with(FACING, Direction::East).unwrap();
            game.world.set_block(pos, dispenser);
            let mut contents = StorageBlockEntity::new(StorageKind::Dispenser);
            contents.items[0] = ItemStack::new(ItemId::from_name(f[2]).unwrap(), 1, None);
            game.world
                .set_block_entity(pos, BlockEntityData::Storage(contents));
            // The dispenser fires before entities on tick four. A worker
            // carrying nectar can go straight back in during that same tick.
            assert_eq!(dispensing.len(), 5);
            for (tick, expected) in (1..=5).zip(dispensing) {
                game.world.tick();
                if tick == 4 {
                    let mut level = blocks!(game);
                    (level.behaviour(dispenser).scheduled_tick)(&mut level, pos, dispenser);
                    let effects = level.effects;
                    game.apply_effects(effects);
                }
                game.tick_entities();
                game.sweep_entities();
                game.tick_block_entities();
                let data = saved(game, HIVE);
                let residents = data.list("bees").unwrap();
                let clock = residents
                    .first()
                    .and_then(Tag::as_compound)
                    .and_then(|bee| bee.int("ticks_in_hive"))
                    .unwrap_or(-1);
                let outside = game.entities.mob_slots().count();
                assert_eq!(
                    format!(
                        "dispense {} {} {tick} {} {outside} {clock}",
                        f[1],
                        f[2],
                        residents.len()
                    ),
                    *expected
                );
            }
            let slot = &game
                .world
                .block_entity(pos)
                .unwrap()
                .as_storage()
                .unwrap()
                .items[0];
            if f[2] == "shears" {
                assert_eq!(slot.integer_component("minecraft:damage", None), Some(1));
            } else {
                assert_eq!(slot.item().name(), "minecraft:honey_bottle");
            }
            game.world.remove_block_entity(pos);
            game.world.set_block(pos, blocks::AIR);
        }
        _ => {
            let tool = if f[2] == "silk" {
                silk_axe()
            } else {
                ItemStack::new(ItemId::from_name("diamond_axe").unwrap(), 1, None)
            };
            game.players[0].inventory.set_slot(HOTBAR.start, tool);
            assert!(game.destroy_block(0, HIVE));
        }
    }
    let outside = game.entities.mob_slots().count();
    let worker = game
        .entities
        .mob_slots()
        .next()
        .map(|s| game.entities.mob(s));
    let targeting = worker.is_some_and(|m| m.goal_target == game.players[0].entity_id);
    let delay = worker.map_or(-1, |m| i32::from(Flight::of(m).excluded));
    let honey = game
        .world
        .block(HIVE)
        .get_str("honey_level")
        .unwrap_or("-1");
    let mut actual = format!("{outside} {targeting} {delay} {honey}");
    for s in game
        .entities
        .all_slots()
        .filter(|s| s.pool() == crate::entity::ITEMS)
    {
        let stack = &game.entities.item(s).stack;
        use std::fmt::Write;
        write!(actual, " {} {}", stack.item().name(), stack.count()).unwrap();
    }
    assert_eq!(actual, f[3..].join(" "), "{f:?}");
}

#[test]
fn matches_vanilla_nest_population() {
    let Some(path) = std::env::var_os("GLOWBERRY_BEE_SPAWNS") else {
        return;
    };
    let (_dir, mut game) = plot();
    game.world.set_block(BlockPos::new(8, 79, 8), blocks::DIRT);
    let tree =
        glowberry_features::Worldgen::load().configured_feature("minecraft:super_birch_bees");
    let mut reference = Vec::new();
    let mut observed = Vec::new();
    for line in std::fs::read_to_string(path)
        .unwrap()
        .lines()
        .filter(|s| s.starts_with("tree "))
    {
        let f: Vec<_> = line.split_ascii_whitespace().collect();
        let mut level = blocks!(game);
        crate::block::grow_test_tree(
            &mut level,
            BlockPos::new(8, 80, 8),
            &tree,
            f[1].parse().unwrap(),
        );
        let pos = generated_nest(&game.world);
        assert_eq!(game.world.block(pos).get_str("facing"), Some(f[2]));
        for pair in f[4..].as_chunks::<2>().0 {
            reference.push(pair[0].parse::<i32>().unwrap());
        }
        let occupants = hive::occupants(&game.world, pos);
        assert!((2..=3).contains(&occupants.len()));
        for tag in occupants {
            let entry = tag.as_compound().unwrap();
            assert_eq!(entry.int("min_ticks_in_hive"), Some(600));
            observed.push(entry.int("ticks_in_hive").unwrap());
        }
        game.world.remove_block_entity(pos);
        for y in 80..104 {
            for x in 4..=12 {
                for z in 4..=12 {
                    let p = BlockPos::new(x, y, z);
                    if !game.world.block(p).data().is_air() {
                        game.world.set_block(p, blocks::AIR);
                    }
                }
            }
        }
    }
    let mean = |clocks: &[i32]| clocks.iter().sum::<i32>() as f64 / clocks.len() as f64;
    assert!(observed.len().abs_diff(reference.len()) < 16);
    assert!((mean(&observed) - mean(&reference)).abs() < 60.);
}

fn snapshot(game: &Game) -> String {
    let saved = saved(game, HIVE);
    let residents = saved.list("bees").unwrap();
    let first = residents.first().and_then(Tag::as_compound);
    let clock = first
        .and_then(|entry| entry.int("ticks_in_hive"))
        .unwrap_or(-1);
    let minimum = first
        .and_then(|entry| entry.int("min_ticks_in_hive"))
        .unwrap_or(-1);
    let honey = game.world.block(HIVE).get(HONEY_LEVEL).unwrap();
    format!(
        "{} {} {clock} {minimum} {honey}",
        residents.len(),
        game.entities.mob_slots().count()
    )
}

#[test]
fn matches_vanilla_bee_cycle() {
    let Some(path) = std::env::var_os("GLOWBERRY_BEE_TRACE") else {
        return;
    };
    let text = std::fs::read_to_string(path).unwrap();
    let (_dir, mut game) = plot();
    bee_ground(&mut game);
    fill(&mut game, blocks::BEE_NEST, 0, false, &[598]);
    game.world.set_block(BlockPos::new(8, 79, 9), blocks::DIRT);
    game.world.set_block(FLOWER, blocks::POPPY);
    let mut entered = false;
    let mut clocks = 0;
    for line in text.lines() {
        let fields: Vec<_> = line.split_ascii_whitespace().collect();
        match fields[0] {
            "hive" => {
                let t: usize = fields[1].parse().unwrap();
                // After takeoff the random paths diverge. Synchronise at
                // entry, then compare every tick until the next exit.
                if t > 11 && !entered {
                    if fields[2] == "0" {
                        continue;
                    }
                    let slot = game.entities.mob_slots().next().unwrap();
                    let mut gathered = false;
                    for _ in 0..1200 {
                        let mob = game.entities.mob(slot);
                        if !gathered && bee::has(mob, bee::NECTAR) {
                            assert_eq!(bee::flower(mob), Some(FLOWER));
                            assert!(distance_squared(mob.pos, centre(FLOWER)) < 0.5);
                            gathered = true;
                        }
                        tick(&mut game);
                        if game.entities.mob_slots().next().is_none() {
                            break;
                        }
                    }
                    assert!(gathered);
                    entered = true;
                } else if t > 0 {
                    tick(&mut game);
                }
                assert_eq!(snapshot(&game), fields[2..].join(" "), "{line}");
                clocks += 1;
            }
            "flight" if entered || fields[1].parse::<usize>().unwrap() <= 11 => {
                let worker = game.entities.mob(game.entities.mob_slots().next().unwrap());
                let [x, y, z] = worker.pos;
                assert_eq!(
                    format!("{x:.5} {y:.5} {z:.5}"),
                    fields[2..5].join(" "),
                    "{line}"
                );
                assert_eq!(bee::has(worker, bee::NECTAR), fields[6] == "true");
            }
            "sting" => {
                let difficulty = match fields[1] {
                    "PEACEFUL" => Difficulty::Peaceful,
                    "EASY" => Difficulty::Easy,
                    "NORMAL" => Difficulty::Normal,
                    "HARD" => Difficulty::Hard,
                    _ => unreachable!(),
                };
                game.world.set_difficulty(difficulty);
                let bee = game.entities.mob_slots().next().unwrap();
                let pig = game
                    .summon("minecraft:pig", [3.5, 80., 2.5], Compound::new())
                    .unwrap();
                assert!(game.strike_living(bee, Living::Mob(pig), 2.));
                let victim = game.entities.mob(pig);
                let effect = victim
                    .effects
                    .iter()
                    .find(|e| e.id.name() == "minecraft:poison");
                assert_eq!(victim.health, fields[2].parse::<f32>().unwrap());
                assert_eq!(
                    effect.map_or(0, |e| e.duration),
                    fields[3].parse::<i32>().unwrap()
                );
            }
            "entry" => {
                game.discard_entities_for_trace();
                let home = BlockPos::new(8, 84, 3);
                game.world.set_block(
                    home,
                    blocks::BEEHIVE.with(FACING, Direction::South).unwrap(),
                );
                stock(&mut game, home, false, &[]);
                let mut pos = centre(home);
                for (axis, field) in pos.iter_mut().zip(&fields[1..4]) {
                    *axis += field.parse::<f64>().unwrap();
                }
                game.summon(
                    bee::NAME,
                    pos,
                    Compound::new()
                        .with("hive_pos", bee::coordinates(home))
                        .with("HasNectar", true),
                )
                .unwrap();
                tick(&mut game);
                let entered = !hive::occupants(&game.world, home).is_empty();
                assert_eq!(entered, fields[4].parse::<bool>().unwrap(), "{line}");
            }
            "capacity" => {
                if fields[1] == "1" {
                    game.discard_entities_for_trace();
                    game.world.set_day_time(18000);
                    fill(&mut game, blocks::BEE_NEST, 0, false, &[]);
                    for _ in 0..4 {
                        game.summon(
                            bee::NAME,
                            [8.5, 81.25, 5.5],
                            Compound::new().with("hive_pos", bee::coordinates(HIVE)),
                        )
                        .unwrap();
                    }
                }
                tick(&mut game);
                assert_eq!(
                    snapshot(&game),
                    format!("{} {} {} {} 0", fields[2], fields[3], fields[1], fields[4])
                );
            }
            _ => {}
        }
    }
    assert_eq!(clocks, 2414);
}

#[test]
fn matches_vanilla_hive_entry_with_leads_and_passengers() {
    use crate::entity::saved::uuid_words;
    use glowberry_protocol::{encode, packets::play};

    let Some(path) = std::env::var_os("GLOWBERRY_BEE_TRACE") else {
        return;
    };
    let trace = std::fs::read_to_string(path).unwrap();
    let (_dir, mut game) = plot();
    let mut observer = join_probe(&mut game, [8.5, 81., 8.5]);
    game.world
        .set_block(BlockPos::new(11, 81, 4), blocks::OAK_FENCE);
    let mut cases = 0;
    for line in trace.lines().filter(|line| line.starts_with("linked ")) {
        game.discard_entities_for_trace();
        fill(&mut game, blocks::BEEHIVE, 0, false, &[]);
        let role = line.split_whitespace().nth(1).unwrap();
        // Install the pig first. A worker leaving its seat must not get
        // another turn when the loop reaches the worker's own slot.
        let pig = game
            .summon(
                "minecraft:pig",
                [8.5, 81., 5.5],
                Compound::new().with("NoAI", true).with("NoGravity", true),
            )
            .unwrap();
        let owner = game.entities.mob(pig);
        let pig_id = owner.id;
        let tag = Compound::new()
            .with("hive_pos", bee::coordinates(HIVE))
            .with("HasNectar", true);
        let tag = match role {
            "leashed" => tag.with(
                "leash",
                Compound::new().with("UUID", uuid_words(owner.uuid.as_u128())),
            ),
            "fence" => tag.with("leash", vec![11_i32, 81, 4]),
            _ => tag,
        };
        let worker = game.summon(bee::NAME, [8.5, 81.5, 5.5], tag).unwrap();
        let id = game.entities.mob(worker).id;
        game.players[0].tracking.extend([pig_id, id]);
        let update = match role {
            "free" => None,
            "leashed" | "fence" => Some(encode(&play::SetEntityLink {
                entity: id,
                holder: 0,
            })),
            "passenger" => {
                game.entities.mount(pig, worker);
                Some(encode(&play::SetPassengers {
                    vehicle: pig_id,
                    passengers: &[],
                }))
            }
            "vehicle" => {
                game.entities.mount(worker, pig);
                Some(encode(&play::SetPassengers {
                    vehicle: id,
                    passengers: &[],
                }))
            }
            _ => panic!("{line}"),
        };
        game.tick_entities();
        let residents = hive::occupants(&game.world, HIVE);
        let drops: i32 = game
            .entities
            .slots()
            .map(|s| &game.entities.item(s).stack)
            .filter(|s| s.item().name() == "minecraft:lead")
            .map(ItemStack::count)
            .sum();
        assert_eq!(
            format!(
                "linked {role} {} {} {} {} {} {drops}",
                residents.len(),
                game.entities.removed(worker),
                game.entities.mob(worker).flags.leashed(),
                game.entities.parent(worker).is_some(),
                game.entities.parent(pig).is_some()
            ),
            line
        );
        if let Some(packet) = update {
            assert!(
                std::iter::from_fn(|| observer.try_recv().ok()).any(|body| body == packet),
                "{line}"
            );
        }
        assert!(game.entities.knots().next().is_none());
        game.sweep_entities();
        assert_eq!(game.entities.mob_slots().count(), 1);
        cases += 1;
    }
    assert_eq!(cases, 5);
}

#[test]
fn matches_vanilla_flower_search() {
    let Some(path) = std::env::var_os("GLOWBERRY_BEE_TRACE") else {
        return;
    };
    let text = std::fs::read_to_string(path).unwrap();
    let (_dir, mut game) = plot();
    fill(&mut game, blocks::BEE_NEST, 0, false, &[]);
    for x in 0..16 {
        for z in 0..16 {
            game.world
                .set_block(BlockPos::new(x, 79, z), blocks::GRASS_BLOCK);
        }
    }
    game.world.set_block(FLOWER, blocks::POPPY);
    // Hold the worker still so only flower discovery advances.
    let search = |game: &mut Game, pos| {
        let slot = game.summon(bee::NAME, pos, Compound::new()).unwrap();
        let mut result = None;
        for _ in 0..200 {
            let worker = game.entities.mob_mut(slot);
            worker.pos = pos;
            worker.vel = [0.; 3];
            game.tick_entities();
            let worker = game.entities.mob(slot);
            if let Some(plant) = bee::flower(worker) {
                result = Some((plant, Flight::of(worker).elapsed));
                break;
            }
        }
        game.discard_entities_for_trace();
        result
    };
    let mut counts = [0; 3];
    for line in text.lines() {
        let mut fields = line.split_ascii_whitespace();
        let Some(case) = fields.next() else { continue };
        match case {
            "find" => {
                let mut offset = || fields.next().unwrap().parse::<f64>().unwrap();
                let pos = [8.5 - offset(), 80.25 + offset(), 9.5 - offset()];
                let found = search(&mut game, pos).map(|(p, _)| p);
                let expected = (fields.next() == Some("true")).then_some(FLOWER);
                assert_eq!(found, expected, "{line}");
                counts[0] += 1;
            }
            "choice" => {
                for x in [6, 10] {
                    game.world.set_block(BlockPos::new(x, 80, 8), blocks::POPPY);
                }
                let mut numbers = fields.map(|s| s.parse::<i32>().unwrap());
                let z = f64::from(numbers.next().unwrap()) + 0.5;
                let expected = BlockPos::new(numbers.next().unwrap(), 80, numbers.next().unwrap());
                let found = search(&mut game, [8.5, 82.25, z]).map(|(p, _)| p);
                assert_eq!(found, Some(expected), "{line}");
                counts[1] += 1;
            }
            "route" => {
                let gap = fields.next() == Some("true");
                for x in [6, 10] {
                    game.world.set_block(BlockPos::new(x, 80, 8), blocks::AIR);
                }
                game.world.set_block(FLOWER, blocks::AIR);
                let behind = BlockPos::new(6, 80, 11);
                game.world.set_block(behind, blocks::POPPY);
                for x in 0..16 {
                    for y in 80..=86 {
                        let hole = gap && (x, y) == (8, 81);
                        game.world.set_block(
                            BlockPos::new(x, y, 7),
                            if hole { blocks::AIR } else { blocks::GLASS },
                        );
                    }
                }
                let expected = match fields.next().unwrap() {
                    "-1" => None,
                    clock => Some((behind, clock.parse().unwrap())),
                };
                assert_eq!(search(&mut game, [6.5, 80.6, 6.725]), expected, "{line}");
                counts[2] += 1;
            }
            _ => {}
        }
    }
    assert_eq!(counts, [5, 2, 2]);
}

#[test]
fn bees_gather_nectar_less_than_a_block_from_the_hover_point() {
    let (_dir, mut game) = plot();
    game.world.set_block(BlockPos::new(8, 79, 9), blocks::DIRT);
    game.world.set_block(FLOWER, blocks::POPPY);
    let trace =
        std::env::var_os("GLOWBERRY_BEE_TRACE").map(|path| std::fs::read_to_string(path).unwrap());
    for (offset, expected) in [(0.999, true), (1., false)] {
        game.discard_entities_for_trace();
        let pos = [8.5 + offset, 80.6, 9.5];
        let tag = Compound::new().with("flower_pos", bee::coordinates(FLOWER));
        let slot = game.summon(bee::NAME, pos, tag).unwrap();
        let gathered = (0..1200).any(|_| {
            let worker = game.entities.mob_mut(slot);
            worker.pos = pos;
            worker.vel = [0.; 3];
            tick(&mut game);
            bee::has(game.entities.mob(slot), bee::NECTAR)
        });
        assert_eq!(gathered, expected, "offset {offset}");
        if let Some(trace) = &trace {
            let row = format!("radius {offset:?} {gathered}");
            assert!(trace.lines().any(|line| line == row), "{row}");
        }
    }
}

#[test]
fn matches_vanilla_bee_distributions() {
    let Some(path) = std::env::var_os("GLOWBERRY_BEE_TRACE") else {
        return;
    };
    let text = std::fs::read_to_string(path).unwrap();
    let (_dir, mut game) = plot();
    fill(&mut game, blocks::BEE_NEST, 0, false, &[]);
    game.world
        .set_block(BlockPos::new(8, 79, 8), blocks::FARMLAND);
    game.world.set_block(BlockPos::new(8, 79, 9), blocks::DIRT);
    game.world.set_block(FLOWER, blocks::POPPY);
    let crop = BlockPos::new(8, 80, 8);
    for (trial, runs, limit, tolerance) in [
        ("visits", 128, 240, 0.9),
        ("pitcher", 64, 600, 0.0),
        ("hover", 64, 1200, 8.0),
        ("lifespan", 128, 1500, 85.0),
    ] {
        let mut reference = Vec::new();
        let mut observed = Vec::new();
        for line in text.lines().filter(|line| line.starts_with(trial)) {
            let f: Vec<_> = line.split_ascii_whitespace().collect();
            let seed = f[1].parse().unwrap();
            game.rng = Rng::seeded(seed);
            let (pos, tag) = if trial == "lifespan" {
                ([2.5, 80., 2.5], Compound::new().with("HasStung", true))
            } else if matches!(trial, "visits" | "pitcher") {
                (
                    [8.5, 81., 8.5],
                    Compound::new()
                        .with("HasNectar", true)
                        .with("hive_pos", bee::coordinates(HIVE)),
                )
            } else {
                (
                    [8.5, 80.6, 9.5],
                    Compound::new().with("flower_pos", bee::coordinates(FLOWER)),
                )
            };
            let slot = game.summon(bee::NAME, pos, tag).unwrap();
            let mut value = 0;
            game.world.set_block(
                crop,
                if trial == "pitcher" {
                    blocks::PITCHER_CROP
                } else {
                    blocks::WHEAT
                },
            );
            for t in 1..=limit {
                let worker = game.entities.mob_mut(slot);
                worker.pos = pos;
                worker.vel = [0.; 3];
                game.tick_entities();
                if trial == "visits" {
                    if game.world.block(crop) != blocks::WHEAT {
                        assert_eq!(game.world.block(crop).get_str("age"), Some("1"));
                        value += 1;
                        game.world.set_block(crop, blocks::WHEAT);
                    }
                } else if (trial == "lifespan" && game.entities.mob(slot).health <= 0.0)
                    || (trial == "hover" && bee::has(game.entities.mob(slot), bee::NECTAR))
                {
                    value = t;
                    break;
                }
            }
            if trial == "pitcher" {
                value = game
                    .world
                    .block(crop)
                    .get_str("age")
                    .unwrap()
                    .parse()
                    .unwrap();
            } else if trial == "visits" {
                assert!(value <= 10);
                assert_eq!(i32::from(Flight::of(game.entities.mob(slot)).crops), value);
            } else if trial == "hover" {
                assert!(value > 400);
            } else {
                assert!((1..=1200).contains(&value) && value % 5 == 0);
            }
            reference.push(f[2].parse::<i32>().unwrap());
            observed.push(value);
            game.discard_entities_for_trace();
        }
        assert_eq!(reference.len(), runs);
        compare_samples(trial, reference, observed, tolerance);
    }
}

/// Mean distance between matching quantiles checks the spread too.
fn compare_samples(trial: &str, mut reference: Vec<i32>, mut observed: Vec<i32>, tolerance: f64) {
    let runs = reference.len();
    assert_eq!(observed.len(), runs);
    reference.sort_unstable();
    observed.sort_unstable();
    let error = reference
        .iter()
        .zip(&observed)
        .map(|(a, b)| (a - b).abs())
        .sum::<i32>() as f64
        / runs as f64;
    eprintln!(
        "{trial} over {runs} trials: vanilla {}, Glowberry {}, mean quantile error {error}",
        reference.iter().sum::<i32>() as f64 / runs as f64,
        observed.iter().sum::<i32>() as f64 / runs as f64
    );
    assert!(error <= tolerance, "{trial} mean quantile error {error}");
}

fn bee_ground(game: &mut Game) {
    for x in -3..=3 {
        for z in -3..=3 {
            load(game, ChunkPos { x, z });
        }
    }
    game.world.finish_inventory_ticks();
    for x in -48..64 {
        for z in -48..64 {
            game.world.set_block(BlockPos::new(x, 78, z), blocks::DIRT);
            game.world
                .set_block(BlockPos::new(x, 79, z), blocks::GRASS_BLOCK);
        }
    }
}

#[derive(Default)]
struct Farm {
    honey: Vec<i32>,
    returns: Vec<i32>,
    trips: Vec<u32>,
    range: Vec<f64>,
}

impl Farm {
    fn run(&mut self, game: &mut Game, pos: BlockPos, seed: u64) {
        game.discard_entities_for_trace();
        game.rng = Rng::seeded(seed * 7919 + 11);
        game.world.rng = Rng::seeded(seed * 104_729 + 3);
        game.world.set_day_time(6000);
        stock(game, pos, false, &[590, 595, 600]);
        let mut deliveries = 0;
        let mut farthest = 0.0_f64;
        let start = self.trips.len();
        for _ in 0..12_000 {
            game.world.tick();
            game.tick_entities();
            // A worker is removed on entry, before the hive can release another.
            for slot in game.entities.mob_slots() {
                let mob = game.entities.mob(slot);
                farthest = farthest.max(distance_squared(mob.pos, centre(pos)));
                if mob.death_ticks == 20 {
                    self.trips.push(mob.ticks + 1);
                }
            }
            game.sweep_entities();
            game.tick_block_entities();
            let hive = game.world.block(pos);
            let honey = hive.get(HONEY_LEVEL).unwrap();
            if honey > 0 {
                deliveries += i32::from(honey);
                game.world
                    .set_block(pos, hive.with(HONEY_LEVEL, 0).unwrap());
            }
        }
        self.honey.push(deliveries);
        self.returns.push((self.trips.len() - start) as i32);
        self.range.push(farthest.sqrt());
    }

    fn compare(mut self, mut vanilla: Self, name: &str) {
        // Trips round the wall vary too much for 12 farms to settle on a middle.
        let farms = if name == "wall" { 60 } else { 12 };
        assert_eq!(vanilla.returns.len(), farms);
        assert_eq!(
            vanilla.trips.len() as i32,
            vanilla.returns.iter().sum::<i32>()
        );
        compare_samples(&format!("{name} honey"), vanilla.honey, self.honey, 2.0);
        compare_samples(
            &format!("{name} returns"),
            vanilla.returns,
            self.returns,
            2.0,
        );

        // Workers can overtake each other. Compare individual flights,
        // including long trips, even when the total number of entries differs.
        self.trips.sort_unstable();
        vanilla.trips.sort_unstable();
        let percentile = |trips: &[u32], p: usize| trips[p * trips.len() / 100];
        for p in [10, 50, 90] {
            let expected = percentile(&vanilla.trips, p);
            let actual = percentile(&self.trips, p);
            eprintln!("{name} p{p} vanilla {expected}, Glowberry {actual}");
            // A few long searches can move the 90th percentile between
            // groups of trips. Allow five percentile points either side
            // and up to one initial flower search (60 ticks).
            let low = percentile(&vanilla.trips, p - 5);
            let high = percentile(&vanilla.trips, p + 5);
            assert!(
                percentile(&self.trips, p + 5) + 60 >= low
                    && percentile(&self.trips, p - 5) <= high + 60,
                "{name} p{p} vanilla {expected}, Glowberry {actual}"
            );
        }
        eprintln!(
            "{name} range vanilla {:.1?}, Glowberry {:.1?}",
            vanilla.range, self.range
        );
        if vanilla.range.iter().any(|&d| d > 24.) {
            assert!(
                self.range.iter().any(|&d| d > 24.),
                "{name}: no long flights"
            );
        }
    }
}

#[test]
fn matches_vanilla_bee_farms() {
    let Some(path) = std::env::var_os("GLOWBERRY_BEE_FARMS") else {
        return;
    };
    let text = std::fs::read_to_string(path).unwrap();
    let mut plots = Vec::new();
    for section in text.split("plot ").skip(1) {
        let mut lines = section.lines();
        let name = lines.next().unwrap();
        let (_dir, mut game) = plot();
        bee_ground(&mut game);
        let mut hive = None;
        let mut reference = Farm::default();
        let mut observed = Farm::default();
        for line in lines {
            let f: Vec<_> = line.split_ascii_whitespace().collect();
            match f[0] {
                "block" => {
                    let pos = BlockPos::new(
                        f[1].parse().unwrap(),
                        f[2].parse().unwrap(),
                        f[3].parse().unwrap(),
                    );
                    let state = BlockState(f[4].parse().unwrap());
                    game.world.set_block(pos, state);
                    if is_hive(state) {
                        hive = Some(pos);
                    }
                }
                "trip" => reference.trips.push(f[2].parse().unwrap()),
                "farm" => {
                    assert_eq!(f[1], name);
                    reference.honey.push(f[3].parse().unwrap());
                    reference.returns.push(f[4].parse().unwrap());
                    reference.range.push(f[5].parse().unwrap());
                    observed.run(&mut game, hive.unwrap(), f[2].parse().unwrap());
                }
                _ => panic!("{line}"),
            }
        }
        observed.compare(reference, name);
        plots.push(name);
    }
    assert_eq!(plots, ["open", "box", "hole", "wall", "tree"]);
}

#[test]
fn workers_leaving_a_high_nest_sometimes_fly_on_above_the_flowers() {
    let (_dir, mut game) = plot();
    for x in 0..16 {
        for z in 0..16 {
            game.world
                .set_block(BlockPos::new(x, 79, z), blocks::GRASS_BLOCK);
        }
    }
    let home = BlockPos::new(8, 85, 7);
    game.world.set_block(
        home,
        blocks::BEE_NEST.with(FACING, Direction::South).unwrap(),
    );
    let mut high = 0;
    for seed in 0..64 {
        game.rng = Rng::seeded(seed);
        stock(&mut game, home, false, &[601]);
        game.tick_hive(home);
        let slot = game.entities.mob_slots().next().unwrap();
        let destination = (0..200)
            .find_map(|_| {
                tick(&mut game);
                game.entities.mob(slot).path_target()
            })
            .expect("first flight");
        high += usize::from(destination.y >= home.y);
        game.discard_entities_for_trace();
    }
    // At this height 38 of 256 vanilla workers aimed at least as high
    // as the nest. Most descend, but a flight can continue in open sky.
    assert!((4..32).contains(&high), "{high} high flights");
}

#[test]
fn a_worker_returns_through_a_single_opening_beyond_the_hive() {
    let (_dir, mut game) = plot();
    let home = BlockPos::new(3, 80, 5);
    for x in 0..16 {
        for z in 0..16 {
            game.world
                .set_block(BlockPos::new(x, 79, z), blocks::GRASS_BLOCK);
        }
    }
    for x in 5..=11 {
        for z in 1..=7 {
            for y in 80..=84 {
                if x == 5 || x == 11 || z == 1 || z == 7 || y == 84 {
                    game.world.set_block(BlockPos::new(x, y, z), blocks::GLASS);
                }
            }
        }
    }
    game.world.set_block(BlockPos::new(8, 81, 7), blocks::AIR);
    let hive = blocks::BEEHIVE.with(FACING, Direction::South).unwrap();
    game.world.set_block(BlockPos::new(8, 80, 3), hive);
    game.world.set_block(home, hive);
    let worker = game
        .summon(
            bee::NAME,
            [8.5, 80.25, 4.325],
            Compound::new()
                .with("hive_pos", bee::coordinates(home))
                .with("HasNectar", true)
                .with("NoGravity", true),
        )
        .unwrap();
    tick(&mut game);
    assert_eq!(bee::home(game.entities.mob(worker)), Some(home));
    // Vanilla reached this hive on ticks 104 and 105, before a failed
    // search could retry after 200 ticks.
    assert!((1..200).any(|_| {
        tick(&mut game);
        hive::occupants(&game.world, home).len() == 1
    }));
}

#[test]
fn an_unreachable_hive_is_forgotten_before_the_worker_searches_again() {
    let (_dir, mut game) = plot();
    let home = BlockPos::new(8, 84, 3);
    game.world.set_block(
        home,
        blocks::BEEHIVE.with(FACING, Direction::South).unwrap(),
    );
    let floor = |game: &mut Game, state| {
        for x in 0..16 {
            for z in 0..16 {
                game.world.set_block(BlockPos::new(x, 83, z), state);
            }
        }
    };
    let trace =
        std::env::var_os("GLOWBERRY_BEE_TRACE").map(|path| std::fs::read_to_string(path).unwrap());
    // The first attempt runs immediately. The retry waits for this
    // worker's next goal update, staggered by entity id.
    for _ in 0..2 {
        floor(&mut game, blocks::GLASS);
        let pos = [8.5, 82.25, 4.5];
        let slot = game
            .summon(
                bee::NAME,
                pos,
                Compound::new()
                    .with("hive_pos", bee::coordinates(home))
                    .with("HasNectar", true),
            )
            .unwrap();
        // Remove the obstacle after the first attempt. Holding the bee at
        // the same place separates the search delay from the flight time.
        let mut forgot = None;
        let mut found = None;
        for t in 1..=600 {
            let worker = game.entities.mob_mut(slot);
            worker.pos = pos;
            worker.vel = [0.; 3];
            tick(&mut game);
            let worker = game.entities.mob(slot);
            if bee::home(worker).is_none() {
                if forgot.is_none() {
                    assert!(!worker.has_path());
                    forgot = Some(t);
                    floor(&mut game, blocks::AIR);
                }
            } else if forgot.is_some() {
                found = Some(t);
                break;
            }
        }
        let phase = game.entities.mob(slot).id & 1;
        assert_eq!(forgot, Some(1));
        assert_eq!(found, Some(202 - phase));
        if let Some(text) = &trace {
            let timings = format!("blocked {} {} {phase}", forgot.unwrap(), found.unwrap());
            assert!(text.lines().any(|line| line == timings), "{timings}");
        }
        game.discard_entities_for_trace();
    }
}

fn attacking(game: &Game, slot: Slot) -> bool {
    bee::has(game.entities.mob(slot), bee::ATTACKING)
}

/// A plot with a survival player at (8.5, 80, 8.5) and a bee six blocks east.
fn sting_plot() -> (TestWorld, Game, impl Sized, Slot) {
    let (dir, mut game) = plot();
    bee_ground(&mut game);
    let packets = join_probe(&mut game, [8.5, 80., 8.5]);
    game.set_game_mode(0, GameMode::Survival);
    game.players[0].spawn_protection = 0;
    game.world.set_difficulty(Difficulty::Normal);
    let slot = game
        .summon(bee::NAME, [14.5, 81.5, 8.5], Compound::new())
        .unwrap();
    (dir, game, packets, slot)
}

/// Holds the bee in place until its attack starts, which must be on one of
/// its checks, or until it stings on that same tick.
fn await_attack(game: &mut Game, slot: Slot, mut each_tick: impl FnMut(&mut Game)) {
    let pos = game.entities.mob(slot).pos;
    for _ in 0..22 {
        each_tick(game);
        let mob = game.entities.mob_mut(slot);
        mob.pos = pos;
        mob.vel = [0.; 3];
        let check = attack_check(mob);
        tick(game);
        if attacking(game, slot) || bee::has(game.entities.mob(slot), bee::STUNG) {
            assert!(check, "attack started off its check");
            return;
        }
    }
    panic!("no attack within 22 ticks");
}

/// Vanilla never drops an attack for another hit, nor puts off its start.
/// Queue the anger directly, since a bee can't be hurt on every tick.
#[test]
fn hitting_a_bee_again_neither_stops_nor_delays_its_attack() {
    let (_dir, mut game, _packets, slot) = sting_plot();
    // The bee's age decides its checks, so start from all 20 phases.
    for phase in 0..20 {
        let mob = game.entities.mob_mut(slot);
        mob.pos = [14.5, 81.5, 8.5];
        mob.ticks = 100 + phase;
        bee::set(mob, bee::STUNG, false);
        game.players[0].vitals.health = 20.;
        game.players[0].vitals.invulnerable_ticks = 0;
        await_attack(&mut game, slot, |game| {
            game.queue_neutral_anger(slot, 0);
        });
        let mut ticks = 0;
        while !bee::has(game.entities.mob(slot), bee::STUNG) {
            assert!(attacking(&game, slot), "phase {phase}: attack dropped");
            assert!(ticks < 300, "phase {phase}: no sting");
            game.queue_neutral_anger(slot, 0);
            tick(&mut game);
            ticks += 1;
        }
        assert!(!attacking(&game, slot), "attack outlived the sting");
    }
}

/// Hovering at a flower must not pass for an attack while the player who
/// angered the bee is out of its range.
#[test]
fn an_angry_bee_at_a_flower_still_waits_for_its_attack_check() {
    let (_dir, mut game, _packets, slot) = sting_plot();
    game.world.set_block(FLOWER, blocks::POPPY);
    game.players[0].position = [40.5, 80., 8.5];
    let mut ticks = 0;
    loop {
        assert!(ticks < 1200, "the bee never hovered at the flower");
        // Keep the anger from running out before the bee finds the flower.
        if ticks % 200 == 0 {
            game.start_neutral_anger(slot, 0);
        }
        tick(&mut game);
        ticks += 1;
        let mob = game.entities.mob(slot);
        assert!(!attacking(&game, slot), "attack without a target");
        // Bring the player up on a tick that isn't followed by a check.
        if Flight::of(mob).hovering == 1 {
            break;
        }
    }
    let pos = game.entities.mob(slot).pos;
    game.players[0].position = [pos[0] + 0.5, 80., pos[2]];
    assert!(anger(game.entities.mob(slot)).is_some());
    await_attack(&mut game, slot, |_| {});
}

#[test]
fn losing_the_target_ends_a_bees_attack() {
    for loss in ["range", "death", "peaceful"] {
        let (_dir, mut game, _packets, slot) = sting_plot();
        game.world.set_game_rule(
            find_rule("forgive_dead_players").unwrap(),
            RuleValue::Bool(false),
        );
        game.queue_neutral_anger(slot, 0);
        await_attack(&mut game, slot, |_| {});
        let health = game.players[0].vitals.health;
        match loss {
            "range" => game.players[0].position = [40.5, 80., 8.5],
            "death" => game.players[0].vitals.health = 0.,
            _ => game.world.set_difficulty(Difficulty::Peaceful),
        }
        tick(&mut game);
        assert!(anger(game.entities.mob(slot)).is_some(), "{loss}");
        assert!(!attacking(&game, slot), "{loss}: attack without a target");

        // Anger at a player the bee can't target changes nothing.
        while !(game.entities.mob(slot).has_path() && attack_check(game.entities.mob(slot))) {
            tick(&mut game);
        }
        let route = game.entities.mob(slot).path_target();
        if loss != "death" {
            assert!(game.start_neutral_anger(slot, 0));
        }
        assert_eq!(game.entities.mob(slot).path_target(), route, "{loss}");
        assert!(!bee::has(game.entities.mob(slot), bee::ATTACK), "{loss}");
        tick(&mut game);

        game.players[0].position = [8.5, 80., 8.5];
        game.players[0].vitals.health = health;
        game.world.set_difficulty(Difficulty::Normal);
        await_attack(&mut game, slot, |_| {});
    }
}

/// Vanilla flies as near as it can to a player it can't reach. Around a
/// glass box that is the cell beside the glass.
#[test]
fn an_attack_flies_up_to_a_player_behind_glass() {
    let (_dir, mut game, _packets, slot) = sting_plot();
    for x in 7..=9 {
        for y in 80..=82 {
            for z in 7..=9 {
                if (x, z) != (8, 8) || y == 82 {
                    game.world.set_block(BlockPos::new(x, y, z), blocks::GLASS);
                }
            }
        }
    }
    game.queue_neutral_anger(slot, 0);
    await_attack(&mut game, slot, |_| {});
    for _ in 0..100 {
        tick(&mut game);
        let mob = game.entities.mob(slot);
        assert!(!bee::has(mob, bee::STUNG), "stung through glass");
        if block_at(mob.pos) == BlockPos::new(10, 80, 8) {
            return;
        }
    }
    panic!("the bee never came up to the glass");
}

/// Notes where an attack's route leads on `tick`. Each change after the
/// first adds the ticks since the last one to `replans`.
fn see_target<T: PartialEq>(
    seen: &mut Option<(T, Option<i32>)>,
    tick: i32,
    target: T,
    replans: &mut Vec<i32>,
) {
    match seen {
        Some((old, changed)) if *old != target => {
            *old = target;
            replans.extend(changed.replace(tick).map(|last| tick - last));
        }
        Some(_) => {}
        None => *seen = Some((target, None)),
    }
}

/// One `bee-stings` trial: a player at (8.5, 80, 8.5) hits a bee `d` blocks
/// east, held in the air (`fly`) or on the grass (`rest`) until it has had
/// a wander route for `seed % 20` ticks. The player stands still
/// or strafes south at 0.1 blocks a tick. Returns the tick the sting lands,
/// or -1, and adds the attack's replans to `replans`.
fn sting_trial(
    game: &mut Game,
    start: &str,
    walk: &str,
    d: u32,
    seed: u64,
    replans: &mut Vec<i32>,
) -> i32 {
    game.discard_entities_for_trace();
    let player = &mut game.players[0];
    player.position = [8.5, 80., 8.5];
    player.vitals.health = 20.;
    // Player ticks don't run here, so clear the last sting's grace period.
    player.vitals.invulnerable_ticks = 0;
    player.last_attack = None;
    player.awaiting_teleport = None;
    let y = if start == "rest" { 80. } else { 81.5 };
    let at = [8.5 + f64::from(d), y, 8.5];
    let facing = || Compound::new().with("Rotation", Tag::list([Tag::Float(90.), Tag::Float(0.)]));
    let mut slot = game.summon(bee::NAME, at, facing()).unwrap();
    // Goals update every other tick by entity id. In the recording a bee with
    // an even seed updates on even ticks, so take another id if ours doesn't.
    if !(game.entities.mob(slot).id as u64 + seed).is_multiple_of(2) {
        game.discard_entities_for_trace();
        slot = game.summon(bee::NAME, at, facing()).unwrap();
    }
    // Each seed waits a different number of ticks after the route appears,
    // which spreads the hit over the bee's 20 tick cycle.
    let mut extra = (seed % 20) as i32;
    let seed = seed * 31 + u64::from(d);
    game.rng = Rng::seeded(seed * 7919 + 17);
    game.world.rng = Rng::seeded(seed * 104_729 + 5);
    let mut held = 0;
    while held < 200 && extra >= 0 {
        let mob = game.entities.mob_mut(slot);
        if mob.has_path() {
            extra -= 1;
        }
        mob.pos = at;
        mob.vel = [0.; 3];
        tick(game);
        held += 1;
    }
    let id = game.entities.mob(slot).id;
    game.players[0].tracking.insert(id);
    game.attack(0, id);
    let mut route = None;
    for t in 1..=300 {
        if walk == "strafe" {
            game.players[0].position[2] += 0.1;
        }
        tick(game);
        let mob = game.entities.mob(slot);
        if bee::has(mob, bee::STUNG) {
            return t;
        }
        if attacking(game, slot)
            && let Some(target) = mob.path_target()
        {
            see_target(&mut route, t, target, replans);
        }
    }
    -1
}

#[derive(Default)]
struct Stings {
    vanilla: Vec<i32>,
    observed: Vec<i32>,
    vanilla_replans: Vec<i32>,
    replans: Vec<i32>,
}

/// Replays the `bee-stings` recording. A hit bee keeps wandering until its
/// next attack check, and an attack on a still player can keep flying the
/// route the bee already had. So even a bee one block away stings over a
/// second later. Vanilla's own paths vary, so compare the spread of sting
/// ticks over every distance, for each start and player.
#[test]
fn matches_vanilla_sting_delays() {
    let Some(path) = std::env::var_os("GLOWBERRY_BEE_STINGS") else {
        return;
    };
    let text = std::fs::read_to_string(path).unwrap();
    let mut cases = std::collections::BTreeMap::<(&str, &str, u32), Vec<i32>>::new();
    let mut groups = std::collections::BTreeMap::<(&str, &str), Stings>::new();
    let mut route = None;
    for line in text.lines() {
        let f: Vec<&str> = line.split(' ').collect();
        match f[0] {
            "bsting" => {
                cases
                    .entry((f[1], f[2], f[3].parse().unwrap()))
                    .or_default()
                    .push(f[5].parse().unwrap());
                route = None;
            }
            // An attack flies at speed 1.4 and a wandering bee at 1.
            "btick" if f[21] == "1.4000" => {
                let group = groups.entry((f[1], f[2])).or_default();
                let tick = f[5].parse().unwrap();
                see_target(&mut route, tick, f[17], &mut group.vanilla_replans);
            }
            _ => {}
        }
    }
    assert!(!cases.is_empty(), "no bsting lines");
    let (_dir, mut game, _packets, _) = sting_plot();
    for (&(start, walk, d), vanilla) in &cases {
        assert!(!vanilla.contains(&-1), "{start} {walk} {d}: vanilla missed");
        let group = groups.entry((start, walk)).or_default();
        for seed in 0..vanilla.len() as u64 {
            let sting = sting_trial(&mut game, start, walk, d, seed, &mut group.replans);
            group.observed.push(sting);
        }
        group.vanilla.extend(vanilla);
    }
    for ((start, walk), mut group) in groups {
        let name = format!("{start} {walk} stings");
        assert!(!group.observed.contains(&-1), "{name}: Glowberry missed");
        group.vanilla.sort_unstable();
        group.observed.sort_unstable();
        let tenth = |ticks: &[i32]| ticks[ticks.len() / 10];
        let (expected_first, first) = (group.vanilla[0], group.observed[0]);
        let (expected_tenth, tenth) = (tenth(&group.vanilla), tenth(&group.observed));
        eprintln!(
            "{name} first and 10th percentile: vanilla {expected_first} {expected_tenth}, Glowberry {first} {tenth}"
        );
        // A sting without the wait shows up at the early end. The first is
        // a single trial, so it gets more room.
        assert!(
            first.abs_diff(expected_first) <= 12 && tenth.abs_diff(expected_tenth) <= 8,
            "{name} start too early or late"
        );
        // A bee that takes its target on a check tick flies the rest of its
        // old route first, which gives the long stings.
        let long = |ticks: &[i32]| ticks.iter().filter(|&&t| t > 110).count();
        let (expected, actual) = (long(&group.vanilla), long(&group.observed));
        eprintln!("{name} over 110 ticks: vanilla {expected}, Glowberry {actual}");
        assert!(
            actual.abs_diff(expected) <= 4 + expected / 3,
            "{name}: {actual} long stings, vanilla {expected}"
        );
        // A strafing player takes 10 ticks to move a block. Only the 1 in 20
        // roll plans again sooner.
        if walk == "strafe" {
            let rolled =
                |ticks: &[i32]| 100 * ticks.iter().filter(|&&t| t < 10).count() / ticks.len();
            let (expected, actual) = (rolled(&group.vanilla_replans), rolled(&group.replans));
            eprintln!("{name} early replans: vanilla {expected}%, Glowberry {actual}%");
            assert!(
                actual.abs_diff(expected) <= 6,
                "{name}: {actual}% early replans, vanilla {expected}%"
            );
        }
        // Two vanilla recordings can differ enough to read 3.0, and a bee on
        // a 10 tick replan cycle reads 3.47.
        compare_samples(&name, group.vanilla, group.observed, 3.4);
    }
}

fn set_surface(game: &mut Game, surface: &str) {
    let (block, height) = match surface {
        "air" => (blocks::AIR, 80.),
        "white_carpet" => (blocks::WHITE_CARPET, 80.0625),
        "moss_carpet" => (blocks::MOSS_CARPET, 80.0625),
        "pale_moss_carpet" => (blocks::PALE_MOSS_CARPET, 80.0625),
        "stone_slab" => (blocks::STONE_SLAB, 80.5),
        _ => panic!("{surface}"),
    };
    game.world.set_block(BlockPos::new(8, 80, 8), block);
    game.players[0].position = [8.5, height, 8.5];
}

fn first_step(game: &mut Game, x: f64, y: f64) -> Slot {
    game.discard_entities_for_trace();
    let slot = game
        .summon(bee::NAME, [x, y, 8.5], Compound::new())
        .unwrap();
    assert!(game.start_neutral_anger(slot, 0));
    let mob = game.entities.mob_mut(slot);
    mob.on_ground = y == 80.;
    bee::set_attack(mob, bee::ATTACK_WAITING);
    tick(game);
    slot
}

#[test]
fn an_attacking_bee_starts_below_a_low_ceiling() {
    let (_dir, mut game, _packets, _) = sting_plot();
    for x in 11..=16 {
        for z in 7..=9 {
            game.world.set_block(BlockPos::new(x, 81, z), blocks::STONE);
        }
    }
    let slot = first_step(&mut game, 14.5, 80.5);
    let (route, _) = game.entities.mob(slot).route().unwrap();
    assert_eq!(
        route,
        [14, 13, 12, 11, 10, 9, 8].map(|x| BlockPos::new(x, 80, 8).packed())
    );
}

#[test]
fn an_attacking_bee_flies_onto_carpet_but_stops_beside_a_slab() {
    let (_dir, mut game, _packets, _) = sting_plot();
    for (surface, end) in [("stone_slab", 9), ("white_carpet", 8)] {
        set_surface(&mut game, surface);
        let slot = first_step(&mut game, 14.5, 81.5);
        let (route, _) = game.entities.mob(slot).route().unwrap();
        assert_eq!(route[0], BlockPos::new(14, 82, 8).packed());
        assert_eq!(*route.last().unwrap(), BlockPos::new(end, 80, 8).packed());
    }
    // Even at close range, the attack aims for the player's own cell.
    set_surface(&mut game, "air");
    let slot = first_step(&mut game, 10.5, 80.);
    let (route, _) = game.entities.mob(slot).route().unwrap();
    assert_eq!(route, [10, 9, 8].map(|x| BlockPos::new(x, 80, 8).packed()));
}

#[test]
fn bee_routes_match_vanilla() {
    let Some(path) = std::env::var_os("GLOWBERRY_BEE_ROUTES") else {
        return;
    };
    let (_dir, mut game, _packets, mut slot) = sting_plot();
    let mut paths = 0;
    let mut stings = std::collections::BTreeMap::new();
    for line in std::fs::read_to_string(path).unwrap().lines() {
        let fields: Vec<_> = line.split_whitespace().collect();
        let surface = fields[1];
        set_surface(&mut game, surface);
        match fields[..] {
            ["path", _, x, y, reachable, ref nodes @ ..] => {
                slot = first_step(&mut game, x.parse().unwrap(), y.parse().unwrap());
                let (route, _) = game.entities.mob(slot).route().unwrap();
                let actual: Vec<_> = route
                    .iter()
                    .map(|&v| {
                        let BlockPos { x, y, z } = BlockPos::from_packed(v);
                        format!("{x},{y},{z}")
                    })
                    .collect();
                assert_eq!(actual, nodes, "{line}");
                let end = BlockPos::from_packed(*route.last().unwrap());
                assert_eq!(
                    end == BlockPos::new(8, 80, 8),
                    reachable == "true",
                    "{line}"
                );
                paths += 1;
            }
            ["push", _, x, y, dy, horizontal] => {
                let pos = game.entities.mob(slot).pos;
                let rise = pos[1] - y.parse::<f64>().unwrap();
                let across = (pos[0] - x.parse::<f64>().unwrap()).hypot(pos[2] - 8.5);
                assert!(
                    (rise - dy.parse::<f64>().unwrap()).abs() < 1e-6,
                    "{line}: {rise}"
                );
                assert!(
                    (across - horizontal.parse::<f64>().unwrap()).abs() < 1e-6,
                    "{line}: {across}"
                );
            }
            ["sting", _, seed, t] => {
                let (_, _, sting) = hit_worker(&mut game, true, seed.parse().unwrap(), 14.5);
                let counts = stings.entry(surface.to_owned()).or_insert([0usize; 3]);
                counts[0] += 1;
                counts[1] += usize::from(t != "-1");
                counts[2] += usize::from(sting > 0);
            }
            _ => panic!("{line}"),
        }
    }
    assert_eq!(paths, 50);
    assert_eq!(stings.len(), 5);
    for (surface, [n, vanilla, observed]) in stings {
        assert_eq!(n, 40);
        eprintln!("{surface}: {observed} stings, vanilla {vanilla}");
        if surface == "stone_slab" {
            // The two new recordings gave 7/40, the earlier ones 6 and 7.
            assert!(vanilla.abs_diff(observed) <= 3, "{surface}");
        } else {
            assert_eq!([vanilla, observed], [n, n], "{surface}");
        }
    }
}

fn hit_worker(game: &mut Game, awake: bool, seed: u64, x: f64) -> (f32, i32, i32) {
    game.discard_entities_for_trace();
    let player = &mut game.players[0];
    player.vitals.health = 20.;
    player.vitals.invulnerable_ticks = 0;
    player.last_attack = None;
    player.awaiting_teleport = None;
    game.rng = Rng::seeded(seed);
    let slot = game
        .summon(bee::NAME, [x, 80., 8.5], Compound::new())
        .unwrap();
    if awake {
        tick(game);
    }
    let id = game.entities.mob(slot).id;
    game.players[0].tracking.insert(id);
    game.attack(0, id);
    let hp = game.entities.mob(slot).health;
    let mut target = -1;
    for t in 1..=250 {
        tick(game);
        let mob = game.entities.mob(slot);
        if target < 0 && mob.goal_target == game.players[0].entity_id {
            target = t;
        }
        if bee::has(mob, bee::STUNG) {
            return (hp, target, t);
        }
    }
    (hp, target, -1)
}

#[test]
fn a_new_bee_falls_and_takes_damage_before_it_can_retaliate() {
    let (_dir, mut game, _packets, slot) = sting_plot();
    // Clients already watching a bee only learn from this that it can fly.
    let tells_viewers = |mob: &Mob| {
        let mut values = Default::default();
        mob.ty.hooks.metadata.unwrap()(mob, &mut values);
        values.iter().any(|(id, _)| *id == ENTITY_NO_GRAVITY)
    };
    assert!(!tells_viewers(game.entities.mob(slot)));
    let mut flying = game.entities.mob(slot).clone();
    approach(&mut flying, [8.5, 84., 8.5], Aim::Hover);
    assert!(flying.sync.dirty && tells_viewers(&flying));
    tick(&mut game);
    assert!((game.entities.mob(slot).vel[1] + 0.072800002098).abs() < 1e-10);
    tick(&mut game);
    assert!(game.entities.mob(slot).pos[1] < 81.5);
    assert_eq!(hit_worker(&mut game, false, 0, 10.5), (9., -1, -1));
    let (hp, target, sting) = hit_worker(&mut game, true, 0, 10.5);
    assert_eq!(hp, 9.);
    assert!((1..=2).contains(&target) && sting > target);
    game.world.shutdown();
}

#[test]
fn first_bees_match_vanilla() {
    let Some(path) = std::env::var_os("GLOWBERRY_FIRST_BEES") else {
        return;
    };
    let trace = std::fs::read_to_string(path).unwrap();
    let (_dir, mut game, _packets, _) = sting_plot();
    let mut fall = [None; 12];
    let mut fresh = 0;
    let (mut observed, mut recorded) = (Vec::new(), Vec::new());
    let mut idle = 0;
    for line in trace.lines() {
        let fields: Vec<_> = line.split_whitespace().collect();
        match fields[..] {
            ["idle", _, _, "true", ..] => idle += 1,
            ["fall", _, t, y, vy] => {
                let index = t.parse::<usize>().unwrap() - 1;
                let sample = [y, vy].map(|v| v.parse::<f64>().unwrap());
                if let Some(last) = fall[index].replace(sample) {
                    assert_eq!(last, sample);
                }
            }
            [plot @ ("fresh" | "awake"), seed, hp, target, sting] => {
                let awake = plot == "awake";
                let (health, t, s) = hit_worker(&mut game, awake, seed.parse().unwrap(), 10.5);
                assert_eq!(health, hp.parse::<f32>().unwrap(), "{line}");
                if awake {
                    assert!((1..=2).contains(&t) && s > t, "{line}: {t} {s}");
                    observed.push([f64::from(t), f64::from(s)]);
                    recorded.push([target, sting].map(|n| n.parse().unwrap()));
                } else {
                    assert_eq!((target, sting), ("-1", "-1"));
                    assert_eq!((t, s), (-1, -1), "{line}");
                    fresh += 1;
                }
            }
            _ => panic!("{line}"),
        }
    }
    assert_eq!((fresh, recorded.len()), (64, 64));
    let mut wrong = Vec::new();
    super::super::replay::compare(
        "awake",
        ["target", "sting"],
        [observed, recorded],
        1,
        &mut wrong,
    );
    assert!(wrong.is_empty(), "{wrong:?}");
    assert!(idle > 0);
    let mut longest = 0;
    let mut coasted = false;
    for seed in 0..64 {
        game.discard_entities_for_trace();
        game.rng = Rng::seeded(seed);
        let slot = game
            .summon(bee::NAME, [10.5, 83., 8.5], Compound::new())
            .unwrap();
        let mut flew = false;
        for t in 0..200 {
            tick(&mut game);
            let mob = game.entities.mob(slot);
            if mob.has_path() {
                flew = true;
            } else if flew {
                assert!(mob.flags.no_gravity());
                coasted = true;
                break;
            } else if let Some(sample) = fall.get(t) {
                let [y, vy] = sample.unwrap();
                assert!(
                    (mob.pos[1] - y).abs() < 1e-10 && (mob.vel[1] - vy).abs() < 1e-10,
                    "tick {}: {:?} {:?}",
                    t + 1,
                    mob.pos,
                    mob.vel
                );
                longest = longest.max(t + 1);
            }
        }
        if longest == 12 && coasted {
            break;
        }
    }
    assert_eq!(longest, 12);
    assert!(coasted);
    game.world.shutdown();
}
