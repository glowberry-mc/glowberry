use super::*;
use crate::{
    entity::saved::StoredEntity,
    game::{
        commands::saved_compound,
        entity_chunks::tests::{TestWorld, join_probe, load, open_game},
        redstone::tests::state,
    },
};
use glowberry_anvil::{RuleValue, gamerules::find_rule};
use glowberry_data::ItemId;
use glowberry_nbt::{Compound, Tag};

const ORIGIN: ChunkPos = ChunkPos { x: 0, z: 0 };
fn world() -> TestWorld {
    TestWorld(std::env::temp_dir().join(format!("glowberry-carts-{}", Uuid::new_v4())))
}

#[test]
fn mineshaft_cart_rolls_once_and_keeps_the_empty_inventory() {
    use glowberry_anvil::{Compression, EntityChunk, RegionStorage, entities::overworld_folder};
    let dir = world();
    let chest = Compound::new()
        .with("id", "minecraft:chest_minecart")
        .with(
            "Pos",
            vec![Tag::Double(4.5), Tag::Double(-59.5), Tag::Double(8.5)],
        )
        .with("UUID", vec![1_i32, 2, 3, 4])
        .with("Motion", vec![Tag::Double(0.); 3])
        .with("Rotation", vec![Tag::Float(0.); 2])
        .with("HasTicked", true)
        .with("LootTable", "minecraft:chests/abandoned_mineshaft")
        .with("LootTableSeed", 42_i64);
    let chunk = EntityChunk {
        data_version: glowberry_data::WORLD_VERSION,
        position: [0, 0],
        entities: vec![chest],
        extra: Compound::new(),
    };
    let mut storage = RegionStorage::new(overworld_folder(&dir.0), Compression::default(), 1);
    storage.write(0, 0, &chunk.to_bytes().unwrap()).unwrap();
    storage.close_all();
    for first in [true, false] {
        let mut game = open_game(&dir.0);
        load(&mut game, ORIGIN);
        let _out = join_probe(&mut game, [4.5, -60., 6.5]);
        assert_eq!(game.entities.len(), 1);
        let slot = game.entities.at(0);
        let cart = game.entities.cart(slot);
        assert_eq!(cart.kind, Kind::Chest);
        assert!(cart.cargo.items.is_none());
        game.set_game_mode(0, GameMode::Survival);
        game.interact_cart(0, slot, Hand::Main);
        assert_eq!(game.menu_vehicle(0), Some(slot));
        let cart = game.entities.cart(slot);
        assert!(!cart.data().is_some_and(|nbt| nbt.contains("LootTable")));
        let occupied: Vec<_> = cart
            .cargo
            .items
            .as_deref()
            .unwrap_or_default()
            .iter()
            .enumerate()
            .filter(|(_, s)| !s.is_empty())
            .map(|(i, _)| i as i16)
            .collect();
        assert_eq!(!occupied.is_empty(), first);
        for index in occupied {
            crate::game::tests::storage::click(
                &mut game,
                0,
                index,
                glowberry_protocol::packets::inventory::ContainerInput::QuickMove,
            );
        }
        assert!(
            game.entities
                .cart(slot)
                .cargo
                .items
                .as_deref()
                .unwrap_or_default()
                .iter()
                .all(ItemStack::is_empty)
        );
        game.close_open_container(0, false);
        game.shutdown();
    }
}

#[test]
fn seeded_mineshaft_contents_match_vanilla() {
    let Ok(path) = std::env::var("GLOWBERRY_CART_TRACE") else {
        return;
    };
    let trace = std::fs::read_to_string(path).unwrap();
    let dir = world();
    let mut game = open_game(&dir.0);
    load(&mut game, ORIGIN);
    let _out = join_probe(&mut game, [4.5, -60., 6.5]);
    let mut expected = std::collections::BTreeMap::new();
    for line in trace.lines().filter_map(|s| s.strip_prefix("loot ")) {
        let [seed, slot, name, count] = line
            .split_whitespace()
            .collect::<Vec<_>>()
            .try_into()
            .unwrap();
        expected
            .entry(seed.parse::<i64>().unwrap())
            .or_insert_with(Vec::new)
            .push((
                slot.parse::<usize>().unwrap(),
                name,
                count.parse::<i32>().unwrap(),
            ));
    }
    assert_eq!(expected.len(), 8);
    for (seed, slots) in expected {
        let cart = game
            .summon(
                Kind::Chest.name(),
                [4.5, -60., 8.5],
                Compound::new()
                    .with("LootTable", "minecraft:chests/abandoned_mineshaft")
                    .with("LootTableSeed", seed),
            )
            .unwrap();
        game.open_vehicle(0, cart);
        let actual: Vec<_> = game
            .entities
            .cart(cart)
            .cargo
            .items
            .as_deref()
            .unwrap()
            .iter()
            .enumerate()
            .filter(|(_, stack)| !stack.is_empty())
            .map(|(i, stack)| (i, stack.item().name(), stack.count()))
            .collect();
        assert_eq!(actual, slots, "seed {seed}");
        game.close_open_container(0, false);
        game.entities.remove_where(|_, _| true);
    }
    game.world.shutdown();
}

#[test]
fn breaking_a_reloaded_hopper_cart_drops_its_inventory_once() {
    let dir = world();
    let mut game = open_game(&dir.0);
    load(&mut game, ORIGIN);
    let cart = game
        .summon(Kind::Hopper.name(), [4.5, -60., 8.5], Compound::new())
        .unwrap();
    let item = ItemId::from_name("minecraft:emerald").unwrap();
    let hopper = game.entities.cart_mut(cart);
    assert!(hopper.cargo.items.is_none());
    hopper.cargo.slots_mut()[3] = ItemStack::new(item, 64, None);
    hopper.enabled = false;
    game.shutdown();

    let mut game = open_game(&dir.0);
    load(&mut game, ORIGIN);
    let slot = game.entities.at(0);
    let cart = game.entities.cart(slot);
    assert!(!cart.enabled);
    assert_eq!(cart.cargo.items.as_deref().unwrap()[3].count(), 64);
    game.hurt_cart(slot, 4., VehicleHit::Normal, false);
    assert!(!game.entities.removed(slot));
    game.hurt_cart(slot, 1., VehicleHit::Normal, false);
    game.hurt_cart(slot, 5., VehicleHit::Normal, false);
    game.sweep_entities();
    let mut emeralds = 0;
    let mut carts = 0;
    for slot in game.entities.slots() {
        let stack = &game.entities.item(slot).stack;
        match stack.item().name() {
            "minecraft:emerald" => {
                assert!((1..=30).contains(&stack.count()));
                emeralds += stack.count();
            }
            "minecraft:hopper_minecart" => carts += stack.count(),
            other => panic!("unexpected drop {other}"),
        }
    }
    assert_eq!((emeralds, carts), (64, 1));
    game.world.shutdown();
}

#[test]
fn standard_carts_change_ends_only_on_a_near_reversal() {
    let dir = world();
    let mut game = open_game(&dir.0);
    load(&mut game, ORIGIN);
    let slot = game
        .summon(Kind::Rideable.name(), [8.5, 100., 8.5], Compound::new())
        .unwrap();
    for (yaw, expected) in [(-170., 180.), (-169., 0.), (170., 0.), (171., 180.)] {
        let cart = game.entities.cart_mut(slot);
        cart.rotation = [yaw, 5.];
        cart.flipped = false;
        cart.velocity = [-0.2, 0., 0.];
        for _ in 0..2 {
            game.world.tick();
            game.tick_entities();
            assert_eq!(game.entities.cart(slot).rotation, [expected, 0.], "{yaw}");
        }
    }
    game.world.shutdown();
}

#[test]
fn command_cart_obeys_the_game_rule() {
    let dir = world();
    let mut game = open_game(&dir.0);
    load(&mut game, ORIGIN);
    let rail = BlockPos::new(4, 100, 8);
    game.world
        .set_block(rail, state("activator_rail[powered=true,shape=east_west]"));
    let data = Compound::new().with("Command", "setblock ~ ~1 ~ stone");
    let slot = game
        .summon(Kind::Command.name(), [4.5, 100., 8.5], data)
        .unwrap();
    for enabled in [false, true] {
        game.world.set_game_rule(
            find_rule("command_blocks_work").unwrap(),
            RuleValue::Bool(enabled),
        );
        for _ in 0..4 {
            game.world.tick();
            game.tick_entities();
        }
        assert_eq!(
            game.world.block(BlockPos::new(4, 101, 8)) == block::STONE,
            enabled
        );
        assert_eq!(game.entities.cart(slot).signal(), u8::from(enabled));
    }
    game.world.shutdown();
}

/// The cart gives the command on its turn in the list it takes them out of.
#[test]
fn a_command_cart_can_kill_anything_but_players() {
    let dir = world();
    let mut game = open_game(&dir.0);
    game.world
        .set_game_rule(find_rule("spawn_mobs").unwrap(), RuleValue::Bool(false));
    load(&mut game, ORIGIN);
    let rail = BlockPos::new(4, 100, 8);
    game.world
        .set_block(rail, state("activator_rail[powered=true,shape=east_west]"));
    let data = Compound::new().with("Command", "kill @e[type=!command_block_minecart]");
    game.summon(Kind::Command.name(), [4.5, 100., 8.5], data)
        .unwrap();
    for kind in [
        "armor_stand",
        "marker",
        "text_display",
        "interaction",
        "item_frame",
    ] {
        let kind = format!("minecraft:{kind}");
        game.summon(&kind, [6.5, 100., 8.5], Compound::new())
            .unwrap();
    }
    for _ in 0..4 {
        game.world.tick();
        game.tick_entities();
        game.sweep_entities();
    }
    assert_eq!(game.entities.len(), 1);
    game.world.shutdown();
}

fn cart_stack(game: &mut Game, plot: &str) -> (i32, i32) {
    let pos = [4.5, 100., 8.5];
    let base = game
        .summon(
            Kind::Command.name(),
            pos,
            saved_compound("{Tags:['base'],Command:'setblock 6 100 8 stone'}").unwrap(),
        )
        .unwrap();
    let order = match plot {
        "kill_self" => "kill @s",
        "kill_mount" => "kill @e[tag=base]",
        "tp_self" => "tp @s 10 100 8",
        "tp_mount" => "tp @e[tag=base] 10 100 8",
        _ => "execute if block 6 100 8 stone run setblock 6 100 8 gold_block",
    };
    let kind = match plot {
        "furnace" => Kind::Furnace,
        "tnt" => Kind::Tnt,
        "hopper" => Kind::Hopper,
        "spawner" => Kind::Spawner,
        _ => Kind::Command,
    };
    let cart = game
        .summon(
            kind.name(),
            pos,
            Compound::new()
                .with("Command", order)
                .with("Fuel", 30_i16)
                .with("Delay", 30_i16),
        )
        .unwrap();
    game.entities.mount(base, cart);
    let id = game.entities.cart(cart).id;
    match plot {
        "player" => game.board_player(0, id),
        "mob" | "stack" => {
            let top =
                if plot == "mob" {
                    game.summon("minecraft:pig", pos, Compound::new().with("NoAI", true))
                } else {
                    game.summon(kind.name(), pos, Compound::new().with("Command",
                    "execute if block 6 100 8 gold_block run setblock 6 100 8 diamond_block"))
                }
                .unwrap();
            game.entities.mount(cart, top);
        }
        _ => {}
    }
    (game.entities.cart(base).id, id)
}

fn powered_rail(game: &mut Game) {
    game.world
        .set_game_rule(find_rule("spawn_mobs").unwrap(), RuleValue::Bool(false));
    load(game, ORIGIN);
    game.world
        .set_block(BlockPos::new(4, 99, 8), block::REDSTONE_BLOCK);
    game.world.set_block(
        BlockPos::new(4, 100, 8),
        state("activator_rail[powered=true,shape=east_west]"),
    );
}

#[test]
fn passenger_commands_see_their_mounts_work() {
    let dir = world();
    let mut game = open_game(&dir.0);
    powered_rail(&mut game);
    cart_stack(&mut game, "stack");
    for _ in 0..4 {
        game.world.tick();
        game.tick_entities();
    }
    assert_eq!(
        game.world.block(BlockPos::new(6, 100, 8)),
        block::DIAMOND_BLOCK
    );
    game.world.shutdown();
}

fn sibling_turn(player: bool) -> (bool, f64) {
    let dir = world();
    let mut game = open_game(&dir.0);
    powered_rail(&mut game);
    let _alice = join_probe(&mut game, [8.5, 100., 4.5]);
    game.players[0].name = "Alice".into();
    let _bob = join_probe(&mut game, [8.5, 100., 4.5]);
    game.players[1].name = "Bob".into();
    let pos = [4.5, 100., 8.5];
    let (mount, command) = if player {
        game.world
            .set_block(BlockPos::new(4, 103, 8), block::REDSTONE_BLOCK);
        game.world.set_block(
            BlockPos::new(4, 104, 8),
            state("activator_rail[powered=true,shape=east_west]"),
        );
        let ghast = game
            .summon(
                "minecraft:happy_ghast",
                [6.2, 100., 8.5],
                saved_compound("{NoAI:1b,NoGravity:1b,Rotation:[0f,0f]}").unwrap(),
            )
            .unwrap();
        game.board_player(0, game.entities.mob(ghast).id);
        (ghast, "tp @e[name=Bob] 12 100 12")
    } else {
        (
            game.summon("minecraft:oak_boat", pos, Compound::new())
                .unwrap(),
            "ride @e[tag=sib,limit=1] dismount",
        )
    };
    let cart = game
        .summon(
            Kind::Command.name(),
            pos,
            Compound::new().with("Command", command),
        )
        .unwrap();
    game.entities.mount(mount, cart);
    let other = if player {
        game.board_player(1, game.entities.mob(mount).id);
        None
    } else {
        let sibling = game
            .summon(
                Kind::Chest.name(),
                pos,
                saved_compound("{Tags:['sib']}").unwrap(),
            )
            .unwrap();
        game.entities.mount(mount, sibling);
        Some(sibling)
    };
    for _ in 0..4 {
        game.world.tick();
        game.tick_entities();
    }
    let result = if let Some(slot) = other {
        let cart = game.entities.cart(slot);
        (cart.vehicle != 0, f64::from(cart.age))
    } else {
        (
            game.players[1].controls.vehicle != 0,
            game.players[1].position[0],
        )
    };
    game.world.shutdown();
    result
}

#[test]
fn passenger_command_dismounts_a_cart_before_its_turn() {
    assert_eq!(sibling_turn(false), (false, 4.));
}

#[test]
fn passenger_command_leaves_a_teleported_player_at_the_destination() {
    assert_eq!(sibling_turn(true), (false, 12.5));
}

struct RidingTick {
    x: f64,
    speed: f64,
    seat: [f64; 2],
    fall: f64,
    packets: usize,
}

fn riding_motion(improved: bool, course: &str) -> [RidingTick; 5] {
    use glowberry_data::packets::play::clientbound as ids;
    let dir = world();
    let mut game = open_game(&dir.0);
    game.world
        .set_game_rule(find_rule("spawn_mobs").unwrap(), RuleValue::Bool(false));
    game.world.set_cart_experiment(improved);
    load(&mut game, ORIGIN);
    let mut out = join_probe(&mut game, [15., 100., 1.]);
    for x in 3..=10 {
        game.world.set_block(BlockPos::new(x, 99, 8), block::STONE);
        if course != "ground" {
            game.world
                .set_block(BlockPos::new(x, 100, 8), state("rail[shape=east_west]"));
        }
    }
    let pos = [4.5, 100., 8.5];
    let base = game
        .summon(Kind::Rideable.name(), pos, Compound::new())
        .unwrap();
    let rider = game
        .summon(Kind::Chest.name(), pos, Compound::new())
        .unwrap();
    let id = game.entities.cart(rider).id;
    assert!(game.ride(id, game.entities.cart(base).id));
    if course == "offset" {
        game.entities.put(rider, [5.6, 100., 8.5]);
    }
    game.players[0].tracking.insert(id);
    game.entities.cart_mut(base).velocity[0] = 0.4;
    let ticks = std::array::from_fn(|_| {
        game.tick_entities();
        game.sync_cart(rider, true);
        let mut packets = 0;
        while let Ok(body) = out.try_recv() {
            let mut reader = glowberry_protocol::Reader::new(&body);
            if matches!(
                reader.varint().unwrap(),
                ids::MOVE_MINECART_ALONG_TRACK
                    | ids::MOVE_ENTITY_POS
                    | ids::MOVE_ENTITY_POS_ROT
                    | ids::MOVE_ENTITY_ROT
                    | ids::SET_ENTITY_MOTION
            ) && reader.varint().unwrap() == id
            {
                packets += 1;
            }
        }
        let base = game.entities.cart(base);
        let rider = game.entities.cart(rider);
        RidingTick {
            x: base.pos[0],
            speed: base.velocity[0],
            seat: [rider.pos[0], rider.pos[1]],
            fall: rider.fall,
            packets,
        }
    });
    game.world.shutdown();
    ticks
}

#[test]
fn passenger_carts_send_no_travel_packets() {
    for improved in [false, true] {
        for tick in riding_motion(improved, "rail") {
            assert_eq!(tick.packets, 0, "improved={improved}");
        }
    }
}

#[test]
fn passenger_cart_is_not_a_barrier_on_improved_rails() {
    let ticks = riding_motion(true, "offset");
    assert!((ticks[0].x - 4.8988).abs() < 1e-6, "{}", ticks[0].x);
}

#[test]
fn passenger_cart_pushes_its_mount_off_rails() {
    for (improved, expected) in [(false, 0.0206875), (true, 0.08072081)] {
        let ticks = riding_motion(improved, "ground");
        assert!(
            (ticks[4].speed - expected).abs() < 1e-6,
            "improved={improved} {}",
            ticks[4].speed
        );
    }
}

fn passenger_fall(improved: bool) -> (f64, bool, bool) {
    let dir = world();
    let mut game = open_game(&dir.0);
    game.world
        .set_game_rule(find_rule("spawn_mobs").unwrap(), RuleValue::Bool(false));
    game.world.set_cart_experiment(improved);
    load(&mut game, ORIGIN);
    game.world.set_block(BlockPos::new(4, 99, 8), block::STONE);
    let pos = [4.5, 100., 8.5];
    let pig = game
        .summon("minecraft:pig", pos, Compound::new().with("NoAI", true))
        .unwrap();
    let slot = game.summon(Kind::Tnt.name(), pos, Compound::new()).unwrap();
    let id = game.entities.cart(slot).id;
    assert!(game.ride(id, game.entities.mob(pig).id));
    for _ in 0..80 {
        game.tick_entities();
    }
    let fall = game.entities.cart(slot).fall;
    game.unseat(id);
    for _ in 0..12 {
        let cart = game.entities.cart(slot);
        if cart.on_ground || cart.removed {
            break;
        }
        game.tick_cart(slot);
    }
    let cart = game.entities.cart(slot);
    let result = (fall, cart.removed, cart.on_ground);
    game.world.shutdown();
    result
}

fn check_riding_motion(trace: &str) {
    let mut siblings = 0;
    let mut falls = 0;
    let mut runs = 0;
    let mut lines = trace.lines();
    while let Some(line) = lines.next() {
        if !line.starts_with("sibling ")
            && !line.starts_with("riding ")
            && !line.starts_with("unseat ")
        {
            continue;
        }
        let fields: Vec<_> = line.split_whitespace().collect();
        match fields.as_slice() {
            ["sibling", player, seated, value] => {
                assert_eq!(
                    sibling_turn(*player == "true"),
                    (*seated == "true", value.parse().unwrap()),
                    "{line}"
                );
                siblings += 1;
            }
            ["unseat", improved, fall, removed, grounded] => {
                let (distance, gone, landed) = passenger_fall(*improved == "true");
                assert!(
                    (distance - fall.parse::<f64>().unwrap()).abs() < 1e-6,
                    "{line}: {distance}"
                );
                assert_eq!(
                    (gone, landed),
                    (*removed == "true", *grounded == "true"),
                    "{line}"
                );
                falls += 1;
            }
            ["riding", improved, course, "1", ..] => {
                let ticks = riding_motion(*improved == "true", course);
                for (i, tick) in ticks.into_iter().enumerate() {
                    let line = if i == 0 { line } else { lines.next().unwrap() };
                    let mut values = line.split_whitespace().skip(3);
                    assert_eq!(
                        values.next().unwrap().parse::<usize>().unwrap(),
                        i + 1,
                        "{line}"
                    );
                    for actual in [tick.x, tick.speed, tick.seat[0], tick.seat[1], tick.fall] {
                        let expected = values.next().unwrap().parse::<f64>().unwrap();
                        assert!(
                            (actual - expected).abs() < 1e-6,
                            "{line}: {actual} vs {expected}"
                        );
                    }
                    assert_eq!(
                        tick.packets,
                        values.next().unwrap().parse::<usize>().unwrap(),
                        "{line}"
                    );
                }
                runs += 1;
            }
            _ => panic!("unexpected passenger trace row {line}"),
        }
    }
    assert_eq!((siblings, falls, runs), (2, 2, 6));
}

#[test]
fn passenger_carts_match_vanilla() {
    let Ok(path) = std::env::var("GLOWBERRY_CART_TRACE") else {
        return;
    };
    let trace = std::fs::read_to_string(path).unwrap();
    check_riding_motion(&trace);
    let mark = BlockPos::new(6, 100, 8);
    let rows: Vec<_> = trace
        .lines()
        .filter_map(|l| l.strip_prefix("passenger "))
        .collect();
    assert_eq!(rows.len(), 11 * 8);
    for plot in rows.as_chunks::<8>().0 {
        let dir = world();
        let mut game = open_game(&dir.0);
        powered_rail(&mut game);
        let _out = join_probe(&mut game, [8.5, 100., 4.5]);
        let (base, cart) = cart_stack(&mut game, plot[0].split_whitespace().next().unwrap());
        for line in plot {
            let [_, _, block, x, rider_x, seated, occupied, work, age] = line
                .split_whitespace()
                .collect::<Vec<_>>()
                .try_into()
                .unwrap();
            game.world.set_block(mark, block::AIR);
            game.world.tick();
            game.tick_entities();
            game.sweep_entities();
            assert_eq!(game.world.block(mark), state(block), "{line}");
            for (id, expected) in [(base, x), (cart, rider_x)] {
                let actual = game
                    .entities
                    .by_id(id)
                    .map(|s| game.entities.cart(s).pos[0]);
                assert_eq!(actual, expected.parse::<f64>().ok(), "{line}");
            }
            if let Some(slot) = game.entities.by_id(cart) {
                let c = game.entities.cart(slot);
                assert_eq!(c.age, age.parse::<u32>().unwrap(), "{line}");
                assert_eq!(c.vehicle == base, seated == "true", "{line}");
                assert_eq!(
                    game.entities.links.riders(cart).next().is_some(),
                    occupied == "true",
                    "{line}"
                );
                let done = match c.kind {
                    Kind::Tnt => c.fuse,
                    Kind::Furnace => i32::from(c.fuel),
                    Kind::Hopper => i32::from(c.enabled),
                    Kind::Spawner => i32::from(c.data().unwrap().short("Delay").unwrap()),
                    _ => 0,
                };
                assert_eq!(done, work.parse::<i32>().unwrap(), "{line}");
            }
        }
        game.world.shutdown();
    }
}

#[test]
fn command_carts_match_vanilla() {
    let Ok(path) = std::env::var("GLOWBERRY_CART_TRACE") else {
        return;
    };
    let dir = world();
    let mut game = open_game(&dir.0);
    load(&mut game, ORIGIN);
    game.world
        .set_block(BlockPos::new(4, 99, 8), block::REDSTONE_BLOCK);
    game.world.set_block(
        BlockPos::new(4, 100, 8),
        state("activator_rail[powered=true,shape=east_west]"),
    );
    let above = BlockPos::new(4, 101, 8);
    let mut ticks = 0;
    for line in std::fs::read_to_string(path)
        .unwrap()
        .lines()
        .filter(|l| l.starts_with("command "))
    {
        let [_, source, permission, tick, result] = line
            .split_whitespace()
            .collect::<Vec<_>>()
            .try_into()
            .unwrap();
        if tick == "1" {
            game.entities.remove_where(|_, _| true);
            game.world.set_block(above, block::AIR);
            let mut fields = "Command:'setblock ~ ~1 ~ stone'".to_owned();
            if permission != "absent" {
                fields.push_str(&format!(",allow_op_features:{permission}"));
            }
            if source == "summon" {
                let command = format!("summon command_block_minecart ~ ~ ~ {{{fields}}}");
                crate::game::commands::console(
                    &mut game,
                    &format!("execute positioned 4.5 100. 8.5 run {command}"),
                );
                assert!(game.entities.has_carts());
            } else {
                let nbt = saved_compound(&format!(
                    "{{id:'minecraft:command_block_minecart',Pos:[4.5d,100.0625d,8.5d],\
                     Motion:[0d,0d,0d],Rotation:[0f,0f],UUID:[I;1,2,3,4],{fields}}}"
                ))
                .unwrap();
                let cart = StoredEntity::read_counting(
                    nbt,
                    game.world.mob_registry(),
                    &mut Default::default(),
                )
                .unwrap();
                let id = game.next_entity_id;
                game.next_entity_id += 1;
                game.install_entity(cart, id);
            }
        }
        game.tick_entities();
        assert_eq!(
            game.world.block(above) == block::STONE,
            result == "true",
            "{line}"
        );
        ticks += 1;
    }
    assert_eq!(ticks, 45);
    game.world.shutdown();
}

#[test]
fn cart_landings_and_pickups_match_vanilla() {
    let Ok(path) = std::env::var("GLOWBERRY_CART_TRACE") else {
        return;
    };
    let dir = world();
    let mut game = open_game(&dir.0);
    load(&mut game, ORIGIN);
    let floor = BlockPos::new(4, 99, 8);
    let rail = BlockPos::new(4, 100, 8);
    let cover = BlockPos::new(4, 101, 8);
    let mut falls = 0;
    let mut pickups = 0;
    for line in std::fs::read_to_string(path)
        .unwrap()
        .lines()
        .filter(|s| s.starts_with("fall ") || s.starts_with("pickup "))
    {
        let fields: Vec<_> = line.split_whitespace().collect();
        game.world.set_cart_experiment(fields[1] == "true");
        game.world.set_block(floor, block::STONE);
        game.world.set_block(rail, block::AIR);
        game.world.set_block(cover, block::AIR);
        let number = |i: usize| fields[i].parse::<f64>().unwrap();
        if fields[0] == "fall" {
            let data = Compound::new().with("fall_distance", number(3));
            let slot = game
                .summon(Kind::Tnt.name(), [4.5, 100. + number(2), 8.5], data)
                .unwrap();
            let landing = fields[4].parse::<usize>().unwrap();
            for tick in 1..=landing {
                let before = game.entities.cart(slot).fall;
                game.tick_cart(slot);
                let cart = game.entities.cart(slot);
                assert_eq!(cart.on_ground, tick == landing, "{line} at {tick}");
                assert_eq!(
                    cart.removed,
                    tick == landing && fields[6] == "true",
                    "{line} at {tick}"
                );
                if tick == landing {
                    assert!((before - number(5)).abs() < 1e-6, "{line}: {before}");
                    assert_eq!(
                        game.world.block(floor) == block::AIR,
                        fields[7] == "true",
                        "{line}"
                    );
                }
            }
            falls += 1;
        } else {
            game.world.set_block(rail, block::RAIL);
            if fields[2] == "stone" {
                game.world.set_block(cover, block::STONE);
            }
            let slot = game
                .summon(Kind::Hopper.name(), [4.5, 100.0625, 8.5], Compound::new())
                .unwrap();
            game.tick_cart(slot);
            if fields[2] == "priority" {
                let y = game.entities.cart(slot).pos[1];
                game.summon(
                    "minecraft:item",
                    [5.2, y + 0.1, 8.5],
                    saved_compound("{Item:{id:'minecraft:stone',count:1}}").unwrap(),
                )
                .unwrap();
            }
            let item = game
                .summon(
                    "minecraft:item",
                    [number(3), number(4), 8.5],
                    saved_compound("{Item:{id:'minecraft:diamond',count:1}}").unwrap(),
                )
                .unwrap();
            game.tick_cart(slot);
            assert_eq!(game.entities.removed(item), fields[5] == "true", "{line}");
            pickups += 1;
        }
        game.entities.remove_where(|_, _| true);
    }
    assert_eq!((falls, pickups), (24, 50));
    game.world.shutdown();
}

#[test]
fn cart_tracking_range_matches_vanilla() {
    let Ok(path) = std::env::var("GLOWBERRY_CART_TRACE") else {
        return;
    };
    let dir = world();
    let mut game = open_game(&dir.0);
    load(&mut game, ORIGIN);
    let _out = join_probe(&mut game, [4.5, 100., 8.5]);
    game.players[0].view.radius = 12;
    game.players[0].chunks.sent.insert(ORIGIN);
    let mut count = 0;
    for row in std::fs::read_to_string(path)
        .unwrap()
        .lines()
        .filter_map(|l| l.strip_prefix("range "))
    {
        let [kind, chunks, interval] = row
            .split_whitespace()
            .collect::<Vec<_>>()
            .try_into()
            .unwrap();
        let slot = game
            .summon(
                &format!("minecraft:{kind}"),
                [4.5, 100., 8.5],
                Compound::new(),
            )
            .unwrap();
        let id = game.entities.cart(slot).id;
        game.players[0].position[0] = 4.5 + chunks.parse::<f64>().unwrap() * 16.;
        game.sync_entities();
        assert!(game.players[0].tracking.contains(&id), "{kind}");
        game.players[0].position[0] += 0.01;
        game.sync_entities();
        assert!(!game.players[0].tracking.contains(&id), "{kind}");
        assert_eq!(interval.parse::<u32>().unwrap(), tracking::UPDATE_INTERVAL);
        count += 1;
        game.entities.remove_where(|_, _| true);
    }
    assert_eq!(count, crate::entity::cart::KINDS.len());
    game.world.shutdown();
}

#[test]
fn spawner_cart_matches_vanilla() {
    let Ok(path) = std::env::var("GLOWBERRY_SPAWNER_CART_TRACE") else {
        return;
    };
    let dir = world();
    let mut game = open_game(&dir.0);
    load(&mut game, ORIGIN);
    game.world
        .set_game_rule(find_rule("spawn_mobs").unwrap(), RuleValue::Bool(false));
    let _out = join_probe(&mut game, [8.5, 160., 5.]);
    game.world.set_block(BlockPos::new(8, 159, 8), block::STONE);
    game.world.set_block(BlockPos::new(8, 160, 8), block::RAIL);
    game.world
        .set_block(BlockPos::new(10, 159, 8), block::GRASS_BLOCK);
    let mut slot = None;
    let mut ticks = 0;
    for line in std::fs::read_to_string(path).unwrap().lines() {
        let [scenario, tick, delay, pigs] = line
            .split_whitespace()
            .collect::<Vec<_>>()
            .try_into()
            .unwrap();
        if tick == "1" {
            game.entities.remove_where(|_, _| true);
            game.players[0].position[2] = if scenario == "far" { 30. } else { 5. };
            game.world.set_block(
                BlockPos::new(10, 160, 8),
                if scenario == "blocked" {
                    block::STONE
                } else {
                    block::AIR
                },
            );
            game.world.set_game_rule(
                find_rule("spawner_blocks_work").unwrap(),
                RuleValue::Bool(scenario != "disabled"),
            );
            let data = saved_compound(
                "{Delay:2s,SpawnCount:1s,MaxNearbyEntities:1s,MinSpawnDelay:3s,MaxSpawnDelay:3s,\
                 SpawnData:{entity:{id:'minecraft:pig',Pos:[10.5d,160.0d,8.5d]}}}",
            )
            .unwrap();
            slot = Some(
                game.summon(Kind::Spawner.name(), [8.5, 160., 8.5], data)
                    .unwrap(),
            );
        }
        let slot = slot.unwrap();
        game.tick_cart(slot);
        let cart = game.entities.cart(slot);
        assert_eq!(
            cart.data().unwrap().short("Delay"),
            Some(delay.parse().unwrap()),
            "{line}"
        );
        assert_eq!(
            game.entities.mob_slots().count(),
            pigs.parse::<usize>().unwrap(),
            "{line}"
        );
        for pig in game.entities.mob_slots() {
            assert_eq!(game.entities.mob(pig).pos, [10.5, 160., 8.5]);
        }
        ticks += 1;
    }
    assert_eq!(ticks, 32);
    game.world.shutdown();
}

fn start_case(game: &mut Game, shape: &str) -> Slot {
    let kind = match shape {
        "chest" => Kind::Chest,
        "furnace" => Kind::Furnace,
        "tnt" => Kind::Tnt,
        "hopper" => Kind::Hopper,
        "command" => Kind::Command,
        _ => Kind::Rideable,
    };
    let at = if shape == "down" {
        [7.5, 101., 8.5]
    } else {
        [4.5, 100., 8.5]
    };
    let slot = game.summon(kind.name(), at, Compound::new()).unwrap();
    let cart = game.entities.cart_mut(slot);
    cart.velocity[0] = match shape {
        "fast" => 1.3,
        "down" => -0.32,
        "boost" => 0.12,
        "furnace" | "tnt" | "command" | "push" | "still" | "kick" | "glass" => 0.,
        _ => 0.32,
    };
    let id = cart.id;
    game.players[0].position = [2.5, 100., 8.5];
    match shape {
        "impact" => {
            game.summon(Kind::Rideable.name(), [6.5, 100., 8.5], Compound::new())
                .unwrap();
        }
        "rider" | "push" => {
            // CartProbe starts tracking after boarding and discards direct replies.
            game.interact_cart(0, slot, Hand::Main);
            game.players[0].tracking.insert(id);
            if shape == "push" {
                game.players[0].yaw = -90.;
                game.players[0].controls.input.0 = 1;
            }
        }
        "activator" => game.climb_aboard(0, id),
        "pig" | "ghast" => {
            game.players[0].tracking.insert(id);
            game.summon(
                &format!("minecraft:{shape}"),
                [7.5, 100., 8.5],
                Compound::new().with("NoAI", true),
            )
            .unwrap();
        }
        "furnace" => {
            let inv = &mut game.players[0].inventory;
            inv.set_slot(
                crate::inventory::HOTBAR.start + inv.selected(),
                ItemStack::new(ItemId::from_name("coal").unwrap(), 1, None),
            );
            game.interact_cart(0, slot, Hand::Main);
        }
        _ => {}
    }
    slot
}

fn check_steps(packet: &[u8], id: i32, hex: &str, label: &str) {
    use glowberry_protocol::Reader;
    let expected: Vec<_> = (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
        .collect();
    let mut expected = Reader::new(&expected);
    let mut actual = Reader::new(packet);
    assert_eq!(
        actual.varint().unwrap(),
        glowberry_data::packets::play::clientbound::MOVE_MINECART_ALONG_TRACK
    );
    expected.varint().unwrap();
    assert_eq!(actual.varint().unwrap(), id);
    let count = expected.varint().unwrap();
    assert_eq!(actual.varint().unwrap(), count, "{label}");
    for _ in 0..count {
        for _ in 0..6 {
            let a = actual.f64().unwrap();
            let b = expected.f64().unwrap();
            assert!((a - b).abs() < 1e-6, "{label} {a} vs {b}");
        }
        for _ in 0..2 {
            assert_eq!(actual.u8().unwrap(), expected.u8().unwrap(), "{label}");
        }
        let a = actual.f32().unwrap();
        let b = expected.f32().unwrap();
        assert!((a - b).abs() < 1e-6, "{label} weight {a} vs {b}");
    }
    assert_eq!((actual.remaining(), expected.remaining()), (0, 0));
}

#[test]
fn cart_travel_matches_vanilla() {
    let Ok(path) = std::env::var("GLOWBERRY_CART_TRACE") else {
        return;
    };
    let dir = world();
    let mut game = open_game(&dir.0);
    load(&mut game, ORIGIN);
    use glowberry_data::packets::play::clientbound as ids;
    let mut out = join_probe(&mut game, [2.5, 100., 8.5]);
    let trace = std::fs::read_to_string(path).unwrap();
    let mut cases = 0;
    let mut ticks = 0;
    for case in trace.split("case ").skip(1) {
        let mut lines = case.lines().take_while(|line| *line != "end");
        let header = lines.next().unwrap();
        let [improved, shape, limit] = header
            .split_whitespace()
            .collect::<Vec<_>>()
            .try_into()
            .unwrap();
        game.world.set_cart_experiment(improved.parse().unwrap());
        game.world.set_game_rule(
            find_rule("max_minecart_speed").unwrap(),
            RuleValue::Int(limit.parse().unwrap()),
        );
        for x in 1..=14 {
            for z in 8..=14 {
                for (y, state) in [
                    (99, block::STONE),
                    (100, block::AIR),
                    (101, block::AIR),
                    (102, block::AIR),
                ] {
                    game.world.set_block(BlockPos::new(x, y, z), state);
                }
            }
        }
        let mut slot = None;
        let mut tick = 0;
        let mut label = String::new();
        let mut packets = std::collections::VecDeque::new();
        for line in lines {
            let row: Vec<_> = line.split_whitespace().collect();
            let number = |i: usize| row[i].parse::<f64>().unwrap();
            match row[0] {
                "block" => {
                    let [x, y, z] = [1, 2, 3].map(|i| row[i].parse::<i32>().unwrap());
                    for below in 100..y {
                        game.world
                            .set_block(BlockPos::new(x, below, z), block::STONE);
                    }
                    game.world.set_block(BlockPos::new(x, y, z), state(row[4]));
                }
                "tick" => {
                    let slot = *slot.get_or_insert_with(|| start_case(&mut game, shape));
                    tick += 1;
                    ticks += 1;
                    assert_eq!(tick, row[1].parse::<usize>().unwrap());
                    assert!(
                        packets.is_empty(),
                        "extra packet after {label}: {packets:?}"
                    );
                    label = format!("{header} tick {tick}");
                    game.tick_entities();
                    let id = game.entities.cart(slot).id;
                    game.players[0].tracking.insert(id);
                    game.sync_seats();
                    game.sync_cart(slot, true);
                    while let Ok(body) = out.try_recv() {
                        let mut reader = glowberry_protocol::Reader::new(&body);
                        let kind = reader.varint().unwrap();
                        if matches!(
                            kind,
                            ids::MOVE_ENTITY_POS
                                | ids::MOVE_ENTITY_POS_ROT
                                | ids::MOVE_MINECART_ALONG_TRACK
                                | ids::SET_ENTITY_MOTION
                                | ids::SET_ENTITY_DATA
                                | ids::SET_PASSENGERS
                        ) && reader.varint().unwrap() == id
                        {
                            packets.push_back((kind, body));
                        }
                    }
                    let cart = game.entities.cart(slot);
                    for (axis, a) in cart.pos.into_iter().chain(cart.velocity).enumerate() {
                        let b = number(axis + 2);
                        assert!((a - b).abs() < 1e-6, "{label} axis {axis}: {a} vs {b}");
                    }
                    let player = &game.players[0];
                    assert_eq!(
                        player.controls.vehicle == cart.id,
                        row[10] != "-",
                        "{label}"
                    );
                    if row[10] != "-" {
                        assert!((player.position[1] - number(10)).abs() < 1e-6, "{label}");
                    }
                }
                "other" => {
                    let other = game.entities.cart(game.entities.at(1));
                    assert!(
                        (other.pos[0] - number(1)).abs() < 1e-6
                            && (other.velocity[0] - number(2)).abs() < 1e-6,
                        "{label} {line} {:?} {:?}",
                        other.pos,
                        other.velocity
                    );
                }
                "mob" => {
                    let mob = game.entities.mob_slots().next().unwrap();
                    assert_eq!(
                        game.entities.parent(mob).is_some(),
                        row[1] == "true",
                        "{label}"
                    );
                }
                "steps" => {
                    let (_, body) = packets
                        .pop_front()
                        .unwrap_or_else(|| panic!("{label}: missing steps"));
                    check_steps(&body, game.entities.cart(slot.unwrap()).id, row[1], &label);
                }
                "packet" => {
                    let expected = match row[1] {
                        "Pos" => ids::MOVE_ENTITY_POS,
                        "PosRot" => ids::MOVE_ENTITY_POS_ROT,
                        "ClientboundSetEntityMotionPacket" => ids::SET_ENTITY_MOTION,
                        "ClientboundSetEntityDataPacket" => ids::SET_ENTITY_DATA,
                        "ClientboundSetPassengersPacket" => ids::SET_PASSENGERS,
                        _ => panic!("{label}: {line}"),
                    };
                    assert_eq!(
                        packets.pop_front().map(|(kind, _)| kind),
                        Some(expected),
                        "{label}: {line}"
                    );
                }
                "save" => {
                    let cart = game.entities.cart(slot.unwrap());
                    let nbt = StoredEntity::Cart(cart.clone()).into_nbt().unwrap();
                    match cart.kind {
                        Kind::Command => assert_eq!(
                            line.contains(",LastExecution:"),
                            nbt.contains("LastExecution"),
                            "{label}"
                        ),
                        Kind::Furnace => {
                            assert!(line.contains(&format!("Fuel:{}s", nbt.short("Fuel").unwrap())))
                        }
                        Kind::Tnt => {
                            assert!(line.contains(&format!("fuse:{}", nbt.int("fuse").unwrap())))
                        }
                        Kind::Hopper => assert!(line.contains(&format!(
                            "Enabled:{}b",
                            u8::from(nbt.bool("Enabled").unwrap())
                        ))),
                        _ => {}
                    }
                }
                _ => panic!("{line}"),
            }
        }
        assert!(
            packets.is_empty(),
            "extra packet after {label}: {packets:?}"
        );
        game.players[0].controls.input.0 = 0;
        game.players[0].tracking.clear();
        game.unseat(game.players[0].entity_id);
        game.entities.remove_where(|_, _| true);
        cases += 1;
    }
    assert_eq!((cases, ticks), (50, 1476));
    game.world.shutdown();
}
