use super::*;
use crate::{
    entity::saved::StoredEntity,
    game::commands,
    game::{
        entity_chunks::tests::{TestWorld, join_probe, load, open_game},
        redstone::tests::state,
    },
    inventory::HOTBAR,
    world::chunk::ChunkPos,
};
use glowberry_data::ItemId;
use glowberry_protocol::packets::{
    block::{BlockHit, UseItemOn},
    play::GameMode,
};
use glowberry_terrain::random::Legacy;

const HERE: BlockPos = BlockPos::new(8, 80, 8);
const THERE: BlockPos = BlockPos::new(10, 80, 8);
const DELIVERY: BlockPos = BlockPos::new(8, 80, 10);
const ACTIONS: [&str; 5] = [
    "IDLE",
    "GETTING_ITEM",
    "GETTING_NO_ITEM",
    "DROPPING_ITEM",
    "DROPPING_NO_ITEM",
];

fn plot() -> (TestWorld, Game) {
    let dir =
        TestWorld(std::env::temp_dir().join(format!("glowberry-copper-{}", uuid::Uuid::new_v4())));
    let mut game = open_game(&dir.0);
    load(&mut game, ChunkPos::of_block(HERE));
    for pos in [HERE, THERE] {
        game.world
            .set_block(relative(pos, Direction::Down), block::STONE);
        game.world.set_block(pos, block::AIR);
        game.world
            .set_block(relative(pos, Direction::Up), block::AIR);
    }
    (dir, game)
}

fn stack(name: &str, count: i32) -> ItemStack {
    ItemStack::new(ItemId::from_name(name).unwrap(), count, None)
}

fn reload(game: &mut Game, slot: Slot) -> Mob {
    let nbt = game.entities.snapshot(slot).unwrap().into_nbt().unwrap();
    let StoredEntity::Mob(mob) =
        StoredEntity::read_counting(nbt, game.world.mob_registry(), &mut Default::default())
            .unwrap()
    else {
        panic!("golem did not load")
    };
    mob
}

#[test]
fn copper_sorter_keeps_its_hand_and_weather_clock_but_releases_the_lid() {
    let (_dir, mut game) = plot();
    game.world.set_block(HERE, block::COPPER_CHEST);
    let source = Container::at(&game.world, &game.rules, HERE).unwrap();
    assert!(source.set(&mut game.world, 4, stack("stone", 45)));
    let slot = game.summon(NAME, [9.5, 80., 8.5], Compound::new()).unwrap();
    game.entities.mob_mut(slot).ticks = 1;
    game.golem_goal(slot);
    assert_eq!(game.world.open_inventories.viewers(HERE), 1);
    assert_eq!(reload(&mut game, slot).golem().visited.len(), 1);
    game.world
        .set_block(HERE, block::WAXED_WEATHERED_COPPER_CHEST);
    for _ in 0..59 {
        game.golem_goal(slot);
    }
    assert_eq!(game.world.open_inventories.viewers(HERE), 0);
    let nbt = game
        .world
        .block_entity(HERE)
        .unwrap()
        .data
        .save_nbt(HERE, 0);
    assert_eq!(nbt.str("id"), Some("minecraft:chest"));
    game.world
        .set_block_entity(HERE, BlockEntityData::from_nbt(Box::new(nbt)));
    assert_eq!(source.get(&game.world, 4).count(), 29);
    for (stage, next) in [(0, -1), (1, 1234567), (2, WAXED), (3, 0)] {
        let mob = game.entities.mob_mut(slot);
        mob.state[0] = stage;
        mob.golem_mut().next = next;
        let saved = reload(&mut game, slot);
        assert_eq!(saved.state[0], stage);
        assert_eq!(saved.golem().next, next);
        let hand = saved.equipment("mainhand");
        assert_eq!((hand.item().name(), hand.count()), ("minecraft:stone", 16));
        assert_eq!(saved.state[1], 0);
    }
}

#[test]
fn a_mined_statue_keeps_its_pose_and_name_when_replaced_and_revived() {
    let (_dir, mut game) = plot();
    let _packets = join_probe(&mut game, [8.5, 80., 11.]);
    game.players[0].awaiting_teleport = None;
    game.set_game_mode(0, GameMode::Survival);
    game.world.set_block(
        HERE,
        block::COPPER_GOLEM_STATUE
            .with(COPPER_GOLEM_POSE, CopperGolemPose::Running)
            .unwrap(),
    );
    game.name_statue(HERE, Tag::from("Pat"));
    game.players[0]
        .inventory
        .set_slot(HOTBAR.start, stack("diamond_pickaxe", 1));
    assert!(game.destroy_block(0, HERE));
    assert_eq!(game.entities.len(), 1);
    let packed = game.entities.item(game.entities.at(0)).stack.clone();
    assert_eq!(packed.item().name(), "minecraft:copper_golem_statue");
    game.players[0].inventory.set_slot(HOTBAR.start, packed);
    game.use_item_on(
        0,
        UseItemOn {
            hand: Hand::Main,
            sequence: 1,
            hit: BlockHit {
                pos: relative(HERE, Direction::Down),
                face: Direction::Up,
                cursor: [0.5, 1., 0.5],
                inside: false,
                world_border: false,
            },
        },
    );
    assert_eq!(
        game.world.block(HERE).get(COPPER_GOLEM_POSE),
        Some(CopperGolemPose::Running)
    );
    click(&mut game, "iron_axe");
    assert_eq!(game.world.block(HERE), block::AIR);
    let slot = game.entities.mob_slots().next().unwrap();
    assert_eq!(
        game.entities.description(slot).1.and_then(Tag::as_str),
        Some("Pat")
    );
}

fn parse_block(text: &str) -> BlockState {
    state(&text.replace("Block{", "").replace('}', ""))
}

fn click(game: &mut Game, item: &str) {
    game.players[0]
        .inventory
        .set_slot(HOTBAR.start, stack(item, 1));
    game.use_item_on(
        0,
        UseItemOn {
            hand: Hand::Main,
            sequence: 1,
            hit: BlockHit {
                pos: HERE,
                face: Direction::Up,
                cursor: [0.5; 3],
                inside: false,
                world_border: false,
            },
        },
    );
}

fn setup_sort(game: &mut Game, plot: &str) -> Slot {
    game.world.set_block(HERE, block::AIR);
    game.world.set_block(THERE, block::AIR);
    game.world.set_block(
        relative(HERE, Direction::Up),
        if plot == "blocked" {
            block::STONE
        } else {
            block::AIR
        },
    );
    game.world.set_block(HERE, block::COPPER_CHEST);
    if plot == "locked" {
        let tag = commands::probe_tag("{id:'minecraft:chest',lock:{items:'stick'}}");
        game.world
            .set_block_entity(HERE, BlockEntityData::from_nbt(Box::new(tag)));
    }
    let target = match plot {
        "barrel" | "hopper" | "trapped_chest" | "shulker_box" => plot,
        _ => "chest",
    };
    game.world.set_block(THERE, state(target));
    if plot != "empty" {
        let source = Container::at(&game.world, &game.rules, HERE).unwrap();
        assert!(source.set(&mut game.world, 4, stack("stone", 45)));
    }
    if matches!(plot, "wrong" | "merge") {
        let dest = Container::at(&game.world, &game.rules, THERE).unwrap();
        let fill = if plot == "wrong" {
            stack("diamond", 12)
        } else {
            stack("stone", 62)
        };
        assert!(dest.set(&mut game.world, 3, fill));
    }
    let x = match plot {
        "edge" => 7.,
        "outside" => 6.99,
        _ => 9.5,
    };
    let slot = game
        .summon(NAME, [x, 80., 8.5], Compound::new().with("OnGround", true))
        .unwrap();
    game.entities.mob_mut(slot).ticks = 1;
    slot
}

fn start_trip(game: &mut Game, source: BlockPos) -> Slot {
    game.discard_entities_for_trace();
    let corner = ChunkPos::of_block(source);
    for x in 0..=corner.x {
        for z in corner.z.min(0)..=corner.z.max(0) {
            load(game, ChunkPos { x, z });
        }
    }
    for x in 7..=source.x + 1 {
        for z in source.z.min(8) - 1..=source.z.max(10) + 1 {
            game.world
                .set_block(BlockPos::new(x, 79, z), block::GRASS_BLOCK);
        }
    }
    if source.y != HERE.y {
        for x in HERE.x + 1..=source.x + 1 {
            let step = x - HERE.x;
            let height = HERE.y + (source.y - HERE.y).clamp(-step, step);
            for y in 70..=89 {
                game.world.set_block(
                    BlockPos::new(x, y, HERE.z),
                    if y < height { block::STONE } else { block::AIR },
                );
            }
        }
    }
    game.world.set_block(DELIVERY, block::AIR);
    game.world.set_block(DELIVERY, block::CHEST);
    game.world.set_block(source, block::COPPER_CHEST);
    let chest = Container::at(&game.world, &game.rules, source).unwrap();
    assert!(chest.set(&mut game.world, 0, stack("stone", 45)));
    let slot = game
        .summon(
            NAME,
            [8.5, 80., 8.5],
            Compound::new().with("OnGround", true),
        )
        .unwrap();
    // Start with the search due, before an idle stroll can move the origin.
    game.entities.mob_mut(slot).ticks = 1;
    slot
}

fn next_action(game: &mut Game, slot: Slot) -> u32 {
    let before = game.entities.mob(slot).state[1];
    for elapsed in 1..=700 {
        game.world.tick();
        game.tick_entities();
        game.sweep_entities();
        game.tick_block_entities();
        if game.entities.mob(slot).state[1] != before {
            return elapsed;
        }
    }
    panic!("golem stalled at {:?}", game.entities.mob(slot).pos);
}

#[test]
fn matches_vanilla_copper_golem_trace() {
    let Some(path) = std::env::var_os("GLOWBERRY_COPPER_GOLEM_TRACE") else {
        return;
    };
    let (_dir, mut game) = plot();
    let _packets = join_probe(&mut game, [8.5, 80., 12.]);
    game.players[0].awaiting_teleport = None;
    game.set_game_mode(0, GameMode::Survival);
    let mut rows = 0;
    let mut source_pos = HERE;
    let mut walks = 0;
    let mut strikes = 0;
    let mut slot = None;
    for line in std::fs::read_to_string(path).unwrap().lines() {
        let f: Vec<_> = line.split_whitespace().collect();
        match f[..] {
            ["built", base, chest, top, age, deadline, y] => {
                game.world.set_block(HERE, state(base));
                let mut level = blocks!(game);
                level.set_block(
                    relative(HERE, Direction::Up),
                    state("carved_pumpkin[facing=east]"),
                    flags::DEFAULT,
                );
                let effects = level.effects;
                game.apply_effects(effects);
                assert_eq!(game.world.block(HERE), parse_block(chest), "{line}");
                assert_eq!(
                    game.world.block(relative(HERE, Direction::Up)),
                    parse_block(top)
                );
                slot = game.entities.mob_slots().last();
                let mob = game.entities.mob(slot.unwrap());
                assert_eq!(AGES[mob.state[0] as usize], age);
                assert_eq!(mob.golem().next.to_string(), deadline);
                assert_eq!(mob.pos[1], y.parse::<f64>().unwrap());
            }
            ["tool", item, age, deadline, count, wear] => {
                let slot = slot.unwrap();
                game.players[0]
                    .inventory
                    .set_slot(HOTBAR.start, stack(item, 1));
                game.players[0].tracking.insert(game.entities.mob(slot).id);
                game.interact_mob(0, game.entities.mob(slot).id, Hand::Main);
                let mob = game.entities.mob(slot);
                let tool = game.players[0].inventory.main_hand();
                assert_eq!(AGES[mob.state[0] as usize], age, "{line}");
                assert_eq!(mob.golem().next.to_string(), deadline, "{line}");
                assert_eq!(tool.count().to_string(), count);
                assert_eq!(
                    tool.integer_component("minecraft:damage", Some(0))
                        .unwrap()
                        .to_string(),
                    wear
                );
            }
            ["clock", seed, delay] => {
                let slot = slot.unwrap();
                let mob = game.entities.mob_mut(slot);
                mob.state[0] = 0;
                mob.golem_mut().next = -1;
                game.world.block_random = Legacy::new(seed.parse().unwrap());
                assert!(!game.weather_golem(slot));
                assert_eq!(
                    (game.entities.mob(slot).golem().next - game.world.game_time()).to_string(),
                    delay,
                    "{line}"
                );
            }
            ["age", before, offset, after, delay] => {
                let slot = slot.unwrap();
                while game.world.game_time() < 20 {
                    game.world.tick();
                }
                let mob = game.entities.mob_mut(slot);
                mob.state[0] = AGES.iter().position(|&age| age == before).unwrap() as u8;
                mob.golem_mut().next = if before == "oxidized" {
                    WAXED
                } else {
                    game.world.game_time() + offset.parse::<i64>().unwrap()
                };
                game.world.block_random = Legacy::new(43);
                assert!(!game.weather_golem(slot));
                let saved = reload(&mut game, slot);
                assert_eq!(AGES[saved.state[0] as usize], after, "{line}");
                let next = saved.golem().next;
                let remaining = if next > 0 {
                    next - game.world.game_time()
                } else {
                    next
                };
                assert_eq!(remaining.to_string(), delay, "{line}");
            }
            ["statue", ticks, statue, count, item] => {
                game.world.set_block(HERE, block::AIR);
                let tag = commands::probe_tag(
                    "{NoAI:1b,OnGround:1b,CustomName:'Pat',Rotation:[90f,0f],weather_state:'oxidized',next_weather_age:0L,equipment:{mainhand:{id:'minecraft:stone',count:12}},drop_chances:{mainhand:2f}}",
                );
                let slot = game.summon(NAME, [8.5, 80., 8.5], tag).unwrap();
                game.world.block_random = Legacy::new(43);
                let tick = (1..=500).find(|_| game.weather_golem(slot)).unwrap();
                assert_eq!(tick.to_string(), ticks);
                let expected = parse_block(statue);
                // The initial pose uses an independent random source. Replay
                // the four clicks from the pose in the recording.
                assert_eq!(
                    game.world
                        .block(HERE)
                        .with(COPPER_GOLEM_POSE, expected.get(COPPER_GOLEM_POSE).unwrap()),
                    Some(expected)
                );
                game.world.set_block(HERE, expected);
                let nbt = game
                    .world
                    .block_entity(HERE)
                    .unwrap()
                    .data
                    .save_nbt(HERE, 0);
                game.world
                    .set_block_entity(HERE, BlockEntityData::from_nbt(Box::new(nbt)));
                let drop = game
                    .entities
                    .item(game.entities.at(game.entities.len() - 1));
                assert_eq!(
                    (drop.stack.item().name(), drop.stack.count().to_string()),
                    (item, count.to_owned())
                );
            }
            ["pose", item, expected, wear, signal] => {
                click(&mut game, item);
                let state = game.world.block(HERE);
                assert_eq!(state, parse_block(expected), "{line}");
                let level = blocks!(game);
                let power = (game.rules.behaviour(state).comparator_output)(
                    &level,
                    HERE,
                    state,
                    Direction::North,
                );
                assert_eq!(power.to_string(), signal);
                let tool = game.players[0].inventory.main_hand();
                assert_eq!(
                    tool.integer_component("minecraft:damage", Some(0))
                        .unwrap()
                        .to_string(),
                    wear,
                    "{line}"
                );
            }
            ["back", name, age] => {
                let slot = game.entities.mob_slots().last().unwrap();
                assert_eq!(
                    game.entities.description(slot).1.and_then(Tag::as_str),
                    Some(name)
                );
                assert_eq!(AGES[game.entities.mob(slot).state[0] as usize], age);
            }
            ["sort", plot, tick, action, held, source, dest] => {
                if tick == "0" {
                    slot = Some(setup_sort(&mut game, plot));
                }
                let slot = slot.unwrap();
                if tick == "75" {
                    if plot == "remove" {
                        game.world.set_block(THERE, block::AIR);
                    }
                    if plot == "interrupt" {
                        game.players[0]
                            .inventory
                            .set_slot(HOTBAR.start, ItemStack::EMPTY);
                        game.players[0].tracking.insert(game.entities.mob(slot).id);
                        game.interact_mob(0, game.entities.mob(slot).id, Hand::Main);
                    }
                }
                game.golem_goal(slot);
                let mob = game.entities.mob(slot);
                assert_eq!(ACTIONS[mob.state[1] as usize], action, "{line}");
                assert_eq!(
                    mob.equipment("mainhand").count().to_string(),
                    held,
                    "{line}"
                );
                let count = |at, index| {
                    Container::at(&game.world, &game.rules, at)
                        .map_or(-1, |c| c.get(&game.world, index).count())
                };
                assert_eq!(count(HERE, 4).to_string(), source, "{line}");
                assert_eq!(count(THERE, 0).to_string(), dest, "{line}");
                rows += 1;
            }
            ["range", dx, dy, dz, found] => {
                game.world.set_block(source_pos, block::AIR);
                game.world.set_block(THERE, block::AIR);
                source_pos = BlockPos::new(
                    HERE.x + dx.parse::<i32>().unwrap(),
                    HERE.y + dy.parse::<i32>().unwrap(),
                    HERE.z + dz.parse::<i32>().unwrap(),
                );
                let worker = start_trip(&mut game, source_pos);
                assert_eq!(
                    game.next_chest(worker),
                    (found == "true").then_some(source_pos),
                    "{line}"
                );
                slot = Some(worker);
            }
            ["walk", duration, action, held, source, dest] => {
                let slot = slot.unwrap();
                let elapsed = next_action(&mut game, slot);
                let mob = game.entities.mob(slot);
                assert_eq!(ACTIONS[mob.state[1] as usize], action, "{line}");
                let expected = duration.parse::<u32>().unwrap();
                if action == "IDLE" {
                    assert_eq!(elapsed, expected, "{line}");
                } else {
                    // The walk can take a different route. Lid timing is exact.
                    assert!(elapsed.abs_diff(expected) <= 8, "{line}: {elapsed}");
                }
                assert_eq!(
                    mob.equipment("mainhand").count().to_string(),
                    held,
                    "{line}"
                );
                for (at, count) in [(source_pos, source), (DELIVERY, dest)] {
                    let chest = Container::at(&game.world, &game.rules, at).unwrap();
                    assert_eq!(
                        chest.get(&game.world, 0).count().to_string(),
                        count,
                        "{line}"
                    );
                }
                walks += 1;
            }
            ["bolt", before, deadline, after, next, health] => {
                game.discard_entities_for_trace();
                let tag = Compound::new()
                    .with("NoAI", true)
                    .with("weather_state", before)
                    .with("next_weather_age", deadline.parse::<i64>().unwrap());
                let pos = [8.5, 80., 8.5];
                let worker = game.summon(NAME, pos, tag).unwrap();
                game.strike(pos, false, None);
                game.tick_lightning();
                game.tick_lightning();
                game.bolts.clear();
                let mob = reload(&mut game, worker);
                assert_eq!(AGES[mob.state[0] as usize], after, "{line}");
                assert_eq!(mob.golem().next.to_string(), next, "{line}");
                assert_eq!(mob.health, health.parse::<f32>().unwrap(), "{line}");
                strikes += 1;
            }
            _ => panic!("bad copper recording: {line}"),
        }
    }
    assert_eq!(rows, 14 * 121);
    assert_eq!(walks, 16);
    assert_eq!(strikes, 12);
}

fn reach_floor(game: &mut Game, chest: BlockPos, slabs: bool) {
    let floor = if slabs { block::STONE_SLAB } else { block::AIR };
    for x in 5..=11 {
        for z in 5..=11 {
            game.world.set_block(BlockPos::new(x, 79, z), block::STONE);
            game.world.set_block(BlockPos::new(x, 80, z), floor);
        }
    }
    for y in 80..=83 {
        let state = if y < chest.y {
            block::STONE
        } else {
            block::AIR
        };
        game.world.set_block(BlockPos { y, ..chest }, state);
    }
    game.world.set_block(chest, block::COPPER_CHEST);
    let source = Container::at(&game.world, &game.rules, chest).unwrap();
    assert!(source.set(&mut game.world, 0, stack("stone", 45)));
}

#[test]
fn matches_vanilla_copper_reach_trace() {
    let Some(path) = std::env::var_os("GLOWBERRY_COPPER_REACH_TRACE") else {
        return;
    };
    let (_dir, mut game) = plot();
    let mut rows = [0; 2];
    let mut height = None;
    for line in std::fs::read_to_string(path).unwrap().lines() {
        let fields: Vec<_> = line.split_whitespace().collect();
        let ["reach", seed, dx, dy, dz, action] = fields[..] else {
            panic!("bad reach recording: {line}");
        };
        let [dx, dy, dz] = [dx, dy, dz].map(|n| n.parse::<f64>().unwrap());
        let chest = BlockPos::new(8, 80 + (-dy).max(0.).ceil() as i32, 8);
        let pos = [8.5 + dx, f64::from(chest.y) + dy, 8.5 + dz];
        if height != Some(dy) {
            height = Some(dy);
            reach_floor(&mut game, chest, pos[1] == 80.5);
        }
        let feet = block_at(pos);
        let pillar = if dy >= 1. {
            80..pos[1].ceil() as i32
        } else {
            80..80
        };
        for y in pillar.clone() {
            let support = if y == feet.y {
                block::STONE_SLAB
            } else {
                block::STONE
            };
            game.world.set_block(BlockPos { y, ..feet }, support);
        }
        let seed = seed.parse().unwrap();
        game.rng = crate::rng::Rng::seeded(seed);
        let slot = game
            .summon(NAME, pos, Compound::new().with("OnGround", true))
            .unwrap();
        // Tick the sorting goal alone to keep the golem stationary.
        for tick in 0..280 {
            game.entities.mob_mut(slot).ticks = tick;
            game.golem_goal(slot);
            if game.entities.mob(slot).state[1] != 0 {
                break;
            }
        }
        assert_eq!(
            ACTIONS[game.entities.mob(slot).state[1] as usize],
            action,
            "{line}"
        );
        game.stop_sorting(slot);
        game.discard_entities_for_trace();
        for y in pillar {
            game.world.set_block(BlockPos { y, ..feet }, block::AIR);
        }
        rows[match seed {
            42 => 0,
            7 => 1,
            _ => panic!("unknown seed: {line}"),
        }] += 1;
    }
    assert_eq!(rows, [1749; 2]);
}
