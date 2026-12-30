use bytes::Bytes;
use glowberry_anvil::{Compression, RegionStorage, entities::overworld_folder};
use glowberry_data::SyncedRegistry;

use super::*;
use crate::{
    game::entity_chunks::tests::{join_probe, load, open_game},
    net::play_channel,
    world::chunk::ChunkPos,
};

fn operator() -> (tempfile::TempDir, Game) {
    let dir = tempfile::tempdir().unwrap();
    let mut game = open_game(dir.path());
    load(&mut game, ChunkPos { x: 0, z: 0 });
    join_probe(&mut game, [0.5, -60.0, 0.5]);
    let player = &game.players[0];
    game.shared
        .admin
        .write()
        .unwrap()
        .op(player.uuid, player.name.clone());
    (dir, game)
}

fn run(game: &mut Game, command: &str, expected: Text) -> Vec<Bytes> {
    let (out, mut packets) = play_channel();
    game.players[0].out = out;
    execute(game, 0, command);
    let packets: Vec<_> = std::iter::from_fn(|| packets.try_recv().ok()).collect();
    let message = encode(&play::SystemChat {
        text: &expected,
        overlay: false,
    });
    assert!(
        packets.contains(&message),
        "{command} did not send {expected:?}: {packets:?}"
    );
    packets
}

fn killed(kind: &'static str, uuid: Uuid, name: Text) -> Text {
    let display = name
        .clone()
        .hover_entity(kind, uuid, name)
        .insertion(uuid.to_string());
    Text::translate("commands.kill.success.single", [display.into()])
}

fn no_targets() -> Text {
    Text::default()
        .color("red")
        .append(Text::translate("argument.entity.notfound.entity", []))
}

#[test]
fn scoreboard_team_decorates_kill_feedback_but_not_selector_names() {
    let (_dir, mut game) = operator();
    for command in [
        "summon zombie",
        "team add red",
        "team modify red prefix '[Red]'",
        "team modify red color red",
        "team join red @e[type=zombie]",
    ] {
        execute(&mut game, 0, command);
    }
    let uuid = Uuid::from_u128(game.entities.identity(game.entities.at(0)).1);
    let zombie = Text::translate("entity.minecraft.zombie", []);
    let display = Text::default()
        .append(Text::plain("[Red]"))
        .append(zombie.clone())
        .append(Text::default())
        .color("red")
        .hover_entity("minecraft:zombie", uuid, zombie)
        .insertion(uuid.to_string());
    run(
        &mut game,
        "kill @e[type=zombie,name=Zombie,limit=1]",
        Text::translate("commands.kill.success.single", [display.into()]),
    );
    game.world.shutdown();
}

#[test]
fn kill_pigs_sends_death_and_drops_loot_once() {
    let (_dir, mut game) = operator();
    execute(&mut game, 0, "summon pig");
    execute(&mut game, 0, "summon pig ~ ~ ~1 {Invulnerable:1b}");
    execute(&mut game, 0, "summon zombie");
    let pigs = [game.entities.at(0), game.entities.at(1)];
    let zombie = game.entities.at(2);
    let id = game.entities.mob(pigs[0]).id;
    game.players[0].tracking.insert(id);

    let packets = run(
        &mut game,
        "kill @e[type=pig]",
        Text::translate("commands.kill.success.multiple", [2.into()]),
    );
    assert!(
        pigs.iter()
            .all(|&slot| game.entities.mob(slot).health == 0.0)
    );
    assert!(game.entities.mob(zombie).health > 0.0);
    assert!(!game.players[0].vitals.is_dead());
    let damage = encode(&play::DamageEvent {
        entity_id: id,
        source_type: SyncedRegistry::get("minecraft:damage_type")
            .unwrap()
            .id_of("minecraft:generic_kill")
            .unwrap() as i32,
        source_cause_id: None,
        source_direct_id: None,
        source_position: None,
    });
    let death = encode(&play::EntityEvent {
        entity_id: id,
        event: 3,
    });
    let hit = packets.iter().position(|p| *p == damage).unwrap();
    assert!(packets[hit + 1..].contains(&death));

    run(&mut game, "kill @e[type=pig]", no_targets());
    assert_eq!(game.entities.slots().count(), 2);
    for slot in game.entities.slots() {
        assert_eq!(
            game.entities.item(slot).stack.item().name(),
            "minecraft:porkchop"
        );
    }
    assert_eq!(game.entities.orb_slots().count(), 0);
    game.world.shutdown();
}

#[test]
fn kill_by_uuid_preserves_credit_for_a_recent_player_hit() {
    let (_dir, mut game) = operator();
    execute(&mut game, 0, "summon pig ~ ~ ~2");
    let pig = game.entities.at(0);
    let uuid = game.entities.mob(pig).uuid;
    let attacker = (game.players[0].entity_id, game.players[0].position);
    game.damage_mob(
        pig,
        1.0,
        "minecraft:player_attack",
        Some(attacker),
        0,
        false,
    );
    let command = format!("kill {uuid}");
    let success = killed(
        "minecraft:pig",
        uuid,
        Text::translate("entity.minecraft.pig", []),
    );
    run(&mut game, &command, success.clone());
    let xp: i32 = game
        .entities
        .orb_slots()
        .map(|slot| {
            let orb = game.entities.orb(slot);
            orb.points * orb.count
        })
        .sum();
    assert!((1..=3).contains(&xp));
    let drops = game.entities.len();
    run(&mut game, "kill @e[type=pig]", no_targets());
    let second = run(&mut game, &command, success);
    assert_eq!(second.len(), 1, "only the success message is repeated");
    assert_eq!(game.entities.len(), drops);
    for _ in 0..20 {
        game.tick_entities();
        game.sweep_entities();
    }
    run(&mut game, &command, no_targets());
    game.world.shutdown();
}

#[test]
fn kill_self_and_nearest_select_the_player_even_with_a_mob_present() {
    for command in ["kill", "kill @s", "kill @e[sort=nearest,limit=1]"] {
        let (_dir, mut game) = operator();
        game.acknowledge_spawn(0);
        execute(&mut game, 0, "summon pig ~ ~ ~1");
        let player = display_name(game.world.board(), &game.players[0]);
        run(
            &mut game,
            command,
            Text::translate("commands.kill.success.single", [player.into()]),
        );
        assert!(game.players[0].vitals.is_dead());
        assert!(game.entities.mob(game.entities.at(0)).health > 0.0);
        game.world.shutdown();
    }
}

#[test]
fn kill_clears_the_saved_chunk_after_its_last_entity_is_removed() {
    let (dir, mut game) = operator();
    execute(&mut game, 0, "summon arrow");
    let saved = || {
        RegionStorage::new(overworld_folder(dir.path()), Compression::default(), 1)
            .read(0, 0)
            .unwrap()
    };
    game.save_and_flush();
    assert!(saved().is_some());
    execute(&mut game, 0, "kill @e[type=arrow]");
    game.save_and_flush();
    assert!(saved().is_none());
    game.world.shutdown();
}

#[test]
fn kill_matches_item_names_in_the_same_order_as_feedback() {
    let (_dir, mut game) = operator();
    for (nbt, filter, name) in [
        (
            r#"{Item:{id:"minecraft:player_head",count:1,components:{"minecraft:profile":{name:"Steve",id:[I;1,2,3,4]},"minecraft:item_name":"Mask"}}}"#,
            "Steve's Head",
            Text::translate("block.minecraft.player_head.named", ["Steve".into()]),
        ),
        (
            r#"{Item:{id:"minecraft:potion",count:1,components:{"minecraft:item_name":"Fizz","minecraft:potion_contents":{potion:"minecraft:water"}}}}"#,
            "Water Bottle",
            Text::translate("item.minecraft.potion.effect.water", []),
        ),
        (
            r#"{Item:{id:"minecraft:redstone",count:1}}"#,
            "Redstone Dust",
            Text::translate("item.minecraft.redstone", []),
        ),
        (
            r#"{Item:{id:"minecraft:stone",count:1,components:{"minecraft:custom_name":"Pebble"}}}"#,
            "Stone",
            Text::translate("block.minecraft.stone", []),
        ),
        (
            r#"{Item:{id:"minecraft:stone",count:1,components:{"minecraft:item_name":"Rock","minecraft:custom_name":"Pebble"}}}"#,
            "Rock",
            Text::plain("Rock"),
        ),
        (
            r#"{CustomName:"Boulder",Item:{id:"minecraft:stone",count:1,components:{"minecraft:item_name":"Rock"}}}"#,
            "Boulder",
            Text::plain("Boulder"),
        ),
    ] {
        execute(&mut game, 0, &format!("summon item ~ ~ ~ {nbt}"));
        let uuid = Uuid::from_u128(game.entities.item(game.entities.at(0)).uuid);
        run(&mut game, "kill @e[name=Pebble]", no_targets());
        run(&mut game, "kill @e[name=Item]", no_targets());
        run(
            &mut game,
            &format!(r#"kill @e[name="{filter}"]"#),
            killed("minecraft:item", uuid, name),
        );
        assert!(game.entities.is_empty());
    }
    game.world.shutdown();
}

#[test]
fn inverted_name_filter_excludes_only_the_full_name() {
    let (_dir, mut game) = operator();
    for name in ["Rose", "Rosebud"] {
        game.summon(
            "minecraft:pig",
            [0.5, -58.0, 0.5],
            glowberry_nbt::Compound::new().with("CustomName", name),
        )
        .unwrap();
    }
    let uuid = game.entities.mob(game.entities.at(1)).uuid;
    run(
        &mut game,
        "kill @e[type=pig,name=!Rose]",
        killed("minecraft:pig", uuid, Text::plain("Rosebud")),
    );
    assert!(game.entities.mob(game.entities.at(0)).health > 0.0);
    game.world.shutdown();
}

#[test]
fn kill_uses_english_entity_and_falling_block_names() {
    let (_dir, mut game) = operator();
    execute(&mut game, 0, "summon tnt");
    execute(&mut game, 0, "summon falling_block");
    game.summon(
        "minecraft:eye_of_ender",
        [0.5, -58.0, 0.5],
        Default::default(),
    )
    .unwrap();
    run(&mut game, "kill @e[name=Tnt]", no_targets());
    for (kind, filter, name) in [
        (
            "minecraft:tnt",
            "Primed TNT",
            Text::translate("entity.minecraft.tnt", []),
        ),
        (
            "minecraft:falling_block",
            "Falling Sand",
            Text::translate(
                "entity.minecraft.falling_block_type",
                [Text::translate("block.minecraft.sand", []).into()],
            ),
        ),
        (
            "minecraft:eye_of_ender",
            "Eye of Ender",
            Text::translate("entity.minecraft.eye_of_ender", []),
        ),
    ] {
        let uuid = Uuid::from_u128(game.entities.identity(game.entities.at(0)).1);
        run(
            &mut game,
            &format!(r#"kill @e[name="{filter}"]"#),
            killed(kind, uuid, name),
        );
    }
    assert!(game.entities.is_empty());
    game.world.shutdown();
}

#[test]
fn kill_combines_type_tags_and_exclusions() {
    let (_dir, mut game) = operator();
    execute(&mut game, 0, "summon zombie");
    execute(&mut game, 0, "summon pig");
    execute(&mut game, 0, "summon arrow");
    let zombie = game.entities.mob(game.entities.at(0)).uuid;
    let pig = game.entities.mob(game.entities.at(1)).uuid;
    run(&mut game, "kill @e[type=#missing]", no_targets());
    run(
        &mut game,
        "kill @e[type=!player,type=!arrow,type=!#undead]",
        killed(
            "minecraft:pig",
            pig,
            Text::translate("entity.minecraft.pig", []),
        ),
    );
    run(
        &mut game,
        "kill @e[type=#minecraft:undead]",
        killed(
            "minecraft:zombie",
            zombie,
            Text::translate("entity.minecraft.zombie", []),
        ),
    );
    assert!(!game.players[0].vitals.is_dead());
    game.world.shutdown();
}

#[test]
fn kill_all_removes_the_original_entities_and_leaves_new_drops() {
    let (_dir, mut game) = operator();
    game.acknowledge_spawn(0);
    for kind in [
        "pig",
        "experience_orb",
        "arrow",
        "fireball",
        "small_fireball",
        "ice_ball",
        "falling_block",
        "tnt",
    ] {
        execute(&mut game, 0, &format!("summon {kind}"));
    }
    execute(
        &mut game,
        0,
        r#"summon item ~ ~ ~ {Item:{id:"minecraft:stone",count:1}}"#,
    );
    assert_eq!(game.entities.len(), 9);
    let arrow = game.entities.arrow(game.entities.at(2)).id;
    game.players[0].tracking.insert(arrow);
    let packets = run(
        &mut game,
        "kill @e",
        Text::translate("commands.kill.success.multiple", [10.into()]),
    );
    assert!(game.players[0].vitals.is_dead());
    assert!(packets.contains(&encode(&play::RemoveEntities(&[arrow]))));
    assert_eq!(game.entities.len(), 2);
    assert_eq!(game.entities.mob(game.entities.at(0)).health, 0.0);
    assert_eq!(
        game.entities.item(game.entities.at(1)).stack.item().name(),
        "minecraft:porkchop"
    );
    game.world.shutdown();
}

#[test]
fn kill_limits_the_combined_selection_and_respects_distance_across_dimensions() {
    let (_dir, mut game) = operator();
    execute(&mut game, 0, "summon pig ~ ~ ~5");
    execute(&mut game, 0, "summon arrow ~ ~ ~2");
    let pig = game.entities.mob(game.entities.at(0)).uuid;
    let arrow = Uuid::from_u128(game.entities.arrow(game.entities.at(1)).uuid);
    game.enter(Dimension::End);
    game.world.add_test_chunk(ChunkPos { x: 0, z: 0 }, 0);
    let slot = game
        .summon(
            "minecraft:pig",
            [0.5, 64.0, 0.5],
            glowberry_nbt::Compound::new().with("CustomName", "Rose"),
        )
        .unwrap();
    let rose = game.entities.mob(slot).uuid;
    game.enter(Dimension::Overworld);

    run(
        &mut game,
        "kill @e[z=2.5,sort=nearest,limit=1]",
        killed(
            "minecraft:arrow",
            arrow,
            Text::translate("entity.minecraft.arrow", []),
        ),
    );
    assert!(!game.players[0].vitals.is_dead());
    assert_eq!(game.entities.len(), 1);
    run(
        &mut game,
        "kill @e[type=pig,distance=0..]",
        killed(
            "minecraft:pig",
            pig,
            Text::translate("entity.minecraft.pig", []),
        ),
    );
    run(
        &mut game,
        "kill @e[type=minecraft:pig,name=Rose]",
        killed("minecraft:pig", rose, Text::plain("Rose")),
    );
    assert_eq!(game.dimension(), Dimension::Overworld);
    game.enter(Dimension::End);
    assert_eq!(game.entities.mob(game.entities.at(0)).health, 0.0);
    game.shutdown();
}

#[test]
fn kill_without_mob_drops_still_splits_cubes_after_twenty_ticks() {
    for (kind, name, translation) in [
        ("minecraft:slime", "Slime", "entity.minecraft.slime"),
        (
            "minecraft:magma_cube",
            "Magma Cube",
            "entity.minecraft.magma_cube",
        ),
    ] {
        let (_dir, mut game) = operator();
        execute(&mut game, 0, "difficulty normal");
        execute(&mut game, 0, "gamerule mob_drops false");
        execute(&mut game, 0, "summon pig");
        execute(&mut game, 0, &format!("summon {kind} ~3 ~ ~3 {{Size:3}}"));
        let pig = game.entities.mob(game.entities.at(0)).uuid;
        let cube = game.entities.mob(game.entities.at(1)).uuid;
        run(
            &mut game,
            "kill @e[name=Pig]",
            killed(
                "minecraft:pig",
                pig,
                Text::translate("entity.minecraft.pig", []),
            ),
        );
        run(
            &mut game,
            &format!(r#"kill @e[name="{name}"]"#),
            killed(kind, cube, Text::translate(translation, [])),
        );
        for _ in 0..19 {
            game.tick_entities();
            game.sweep_entities();
        }
        assert_eq!(game.entities.len(), 2);
        assert!(
            game.entities
                .mob_slots()
                .all(|slot| game.entities.mob(slot).death_ticks == 19)
        );
        game.tick_entities();
        game.sweep_entities();
        assert!((2..=4).contains(&game.entities.len()));
        for slot in game.entities.all_slots() {
            let child = game.entities.mob(slot);
            assert_eq!(child.type_id.name(), kind);
            assert!(child.health > 0.0);
        }
        game.world.shutdown();
    }
}

#[test]
fn replay_vanilla_loot_commands() {
    let Some(dir) = std::env::var_os("GLOWBERRY_LOOT_TRACE") else {
        return;
    };
    let trace =
        std::fs::read_to_string(std::path::PathBuf::from(dir).join("commands.tsv")).unwrap();
    let (_dir, mut game) = operator();
    execute(&mut game, 0, "setblock 0 140 0 chest");
    execute(&mut game, 0, "setblock 1 140 0 diamond_ore");
    execute(
        &mut game,
        0,
        "setblock 2 140 0 decorated_pot[cracked=true]{sherds:{back:{id:'minecraft:angler_pottery_sherd'},front:{id:'minecraft:archer_pottery_sherd'}}}",
    );
    for row in trace.lines() {
        let mut parts = row.split('\t');
        let command = parts.next().unwrap();
        execute(&mut game, 0, command);
        let chest = game
            .world
            .block_entity(glowberry_protocol::packets::block::BlockPos::new(0, 140, 0))
            .unwrap()
            .as_storage()
            .unwrap();
        let actual = chest.items[..4]
            .iter()
            .map(|s| format!("{}={}", s.item().name(), s.count()))
            .collect::<Vec<_>>();
        assert_eq!(actual, parts.collect::<Vec<_>>(), "{command}");
    }
    game.world.shutdown();
}

#[test]
fn loot_replaces_player_slots_and_resumes_a_named_sequence() {
    let (dir, mut game) = operator();
    let table = "minecraft:gameplay/fishing/fish";
    let before = game.world.sequence(table).state();
    execute(
        &mut game,
        0,
        "loot replace entity @s hotbar.2 2 loot gameplay/fishing/fish",
    );
    assert!(!game.players[0].inventory.slot(38).is_empty());
    let after = game.world.sequence(table).state();
    assert_ne!(after, before);
    game.world.save_level_files();
    game.world.shutdown();
    let game = open_game(dir.path());
    assert_eq!(game.world.sequence(table).state(), after);
    game.world.shutdown();
}

#[test]
fn loot_unpacks_a_remote_chest_cart_before_replacing_a_slot() {
    use crate::entity::cart::{Cart, Kind};

    let (_dir, mut game) = operator();
    game.enter(Dimension::End);
    game.world.add_test_chunk(ChunkPos { x: 0, z: 0 }, 0);
    let mut cart = Cart::new(Kind::Chest, 42, [0.5, 64., 0.5]);
    let pending = cart.cargo.data_mut();
    pending.insert("LootTable", "minecraft:chests/abandoned_mineshaft");
    pending.insert("LootTableSeed", 42_i64);
    let slot = game.entities.add_cart(cart);
    game.enter(Dimension::Overworld);
    execute(
        &mut game,
        0,
        "loot replace entity @e[type=chest_minecart] container.0 loot charged_creeper/zombie",
    );
    assert_eq!(game.dimension(), Dimension::Overworld);
    game.enter(Dimension::End);
    let cargo = game.entities.cargo(slot);
    assert!(!cargo.data().is_some_and(|nbt| nbt.contains("LootTable")));
    let items = cargo.items.as_ref().unwrap();
    assert_eq!(items[0].item().name(), "minecraft:zombie_head");
    assert!(items[1..].iter().any(|stack| !stack.is_empty()));
    game.world.shutdown();
}

#[test]
fn replay_vanilla_loot_destinations() {
    use glowberry_nbt::{Compound, Limits};
    use glowberry_protocol::{Clientbound, Reader, packets::block::BlockPos};

    fn translation(message: &Compound) -> &Compound {
        if message.contains("translate") {
            message
        } else {
            message.list("extra").unwrap()[0].as_compound().unwrap()
        }
    }

    let Some(dir) = std::env::var_os("GLOWBERRY_LOOT_TRACE") else {
        return;
    };
    let trace =
        std::fs::read_to_string(std::path::PathBuf::from(dir).join("destinations.tsv")).unwrap();
    let (_dir, mut game) = operator();
    for row in trace.lines() {
        let mut fields = row.split('\t');
        let setup = fields.next().unwrap();
        let command = fields.next().unwrap();
        for step in [
            "setblock 0 140 0 air",
            "setblock 0 140 0 chest",
            "setblock 1 140 0 air",
            setup,
        ] {
            execute(&mut game, 0, step);
        }
        let (out, mut packets) = play_channel();
        game.players[0].out = out;
        execute(&mut game, 0, command);
        let chest = game
            .world
            .block_entity(BlockPos::new(0, 140, 0))
            .and_then(|e| e.as_storage());
        let empty = [const { ItemStack::EMPTY }; 27];
        let slots = chest.map_or(empty.as_slice(), |chest| &chest.items);
        crate::loot::recording::check_slots(
            slots,
            fields.clone().take_while(|s| !s.starts_with("MSG ")),
            row,
        );
        let msg = fields.find_map(|s| s.strip_prefix("MSG ")).unwrap();
        // Vanilla throws on a range crossing the chest boundary and when
        // synchronising a crafting grid without a connected client.
        if msg.contains("\"command.failed\"") {
            if command.contains("entity @s") {
                let slot = if command.contains("crafting.3") { 4 } else { 1 };
                assert_eq!(
                    game.players[0].inventory.slot(slot).item().name(),
                    "minecraft:zombie_head"
                );
            }
            continue;
        }
        let expected = saved_compound(msg).unwrap_or_else(|| panic!("{msg}"));
        let expected = translation(&expected);
        let actual = std::iter::from_fn(|| packets.try_recv().ok())
            .find_map(|packet| {
                let mut reader = Reader::new(&packet);
                if reader.varint().ok()? != play::SystemChat::ID {
                    return None;
                }
                glowberry_nbt::read_network(
                    reader.bytes(reader.remaining()).ok()?,
                    Limits::network(),
                )
                .ok()?
                .into_compound()
            })
            .unwrap_or_else(|| panic!("{row}"));
        let actual = translation(&actual);
        assert_eq!(
            actual.str("translate"),
            expected.str("translate"),
            "{row}: {actual:?}"
        );
        let args = expected.list("with").unwrap_or_default();
        let got = actual.list("with").unwrap_or_default();
        assert_eq!(got, args, "{row}");
    }
    assert_eq!(trace.lines().count(), 51);
    game.world.shutdown();
}

#[test]
fn scoreboard_locator_combines_equipment_before_clamping() {
    let (_dir, mut game) = operator();
    let player = &mut game.players[0];
    for (slot, operation, amount) in [(8, "add_multiplied_total", -0.5), (5, "add_value", 10.)] {
        let item = format!(
            "stone[attribute_modifiers=[{{type:'minecraft:waypoint_transmit_range',id:'test:slot{slot}',operation:{operation},amount:{amount}d}}]]"
        );
        let stack = arguments::parse_item_stack(&mut Cursor::new(&item, 0))
            .ok()
            .unwrap();
        player.inventory.set_slot(slot, stack);
    }
    assert_eq!(player.waypoint_range(true), 30_000_005.);
    game.world.shutdown();
}

#[test]
fn execute_branches() {
    let (_dir, mut game) = operator();
    for command in [
        "scoreboard objectives add probe dummy",
        "summon pig 1 140 2 {NoAI:1b}",
        "summon pig 3 140 2 {NoAI:1b}",
        "execute as @e[type=pig] at @s run summon cow ~ ~1 ~",
        "execute store result score count probe if entity @e[type=cow]",
        "execute store success score passed probe if score count probe matches 2 run execute if entity @a",
        "execute in minecraft:the_nether store result score there probe if dimension minecraft:the_nether",
        "execute positioned 1.7 140 2.5 align xz rotated 0 0 positioned ^ ^ ^1 run setblock ~ ~ ~ stone",
        "execute store success score stone probe if block 1 140 3 stone",
    ] {
        execute(&mut game, 0, command);
    }
    let board = game.world.board();
    let id = board.objective("probe").unwrap();
    for (name, value) in [("count", 2), ("passed", 1), ("there", 1), ("stone", 1)] {
        assert_eq!(
            board.score(name, id).map(|s| s.value),
            Some(value),
            "{name}"
        );
    }
    assert_eq!(game.dimension(), Dimension::Overworld);
    let cows: Vec<_> = game
        .entities
        .mob_slots()
        .filter(|s| game.entities.description(*s).0 == "minecraft:cow")
        .map(|s| game.entities.identity(s).2)
        .collect();
    assert_eq!(cows, [[1.5, 141., 2.5], [3.5, 141., 2.5]]);
}

#[test]
fn command_values_include_successful_zero_and_negative_results() {
    let (_dir, mut game) = operator();
    for (line, expected) in [
        ("experience set @a 13 levels", 1),
        ("experience query @p levels", 13),
        ("team list", 0),
        ("team add a", 1),
        ("team add b", 2),
        ("team join a @a", 1),
        ("team modify a color red", 0),
        ("team leave @a", 1),
        ("team leave @a", 0),
        ("bossbar add a \"a\"", 1),
        ("bossbar set a visible false", 0),
        ("bossbar remove a", 0),
        ("gamemode creative @a", 1),
        ("gamemode creative @a", 0),
        ("defaultgamemode creative", 0),
        ("weather thunder 37", 37),
        ("weather clear", -1),
        ("banlist", 0),
        ("whitelist list", 0),
        ("scoreboard objectives add out dummy", 1),
        (
            "execute store result score x out store success score y out run weather clear",
            -1,
        ),
        ("scoreboard players get x out", -1),
        ("scoreboard players get y out", 1),
        ("scoreboard players list", 2),
    ] {
        assert_eq!(probe_run(&mut game, line), [Some(expected)], "{line}");
    }
}

#[test]
fn oversized_fill_reports_the_limit_only_inside_the_player_chunk_border() {
    let (_dir, mut game) = operator();
    game.shared.config.view_distance.set(5);
    game.shared.config.simulation_distance.set(5);
    for (end, error) in [
        (
            100,
            Text::translate("commands.fill.toobig", [32768.into(), 826281i64.into()]),
        ),
        (132, Text::translate("argument.pos.unloaded", [])),
    ] {
        run(
            &mut game,
            &format!("fill 0 20 0 {end} 100 {end} air"),
            Text::default().color("red").append(error),
        );
    }
}

#[test]
fn invalid_arguments_precede_execution_and_later_errors() {
    let (_dir, mut game) = operator();
    for (line, key) in [
        ("summon unknown ~ ~ bad", "argument.resource.not_found"),
        (
            "scoreboard objectives add x fake extra",
            "argument.criteria.invalid",
        ),
    ] {
        let parsed = game.commands.dispatcher.parse(line, 0, 4);
        assert_eq!(parsed.error(line).key, key);
        assert!(
            probe_run(
                &mut game,
                &format!("execute store result score x out run {line}")
            )
            .is_empty()
        );
    }
    assert_eq!(probe_run(&mut game, "summon player"), [None]);
}

#[test]
fn server_completes_modes_and_item_words_with_vanilla_limits() {
    let (_dir, mut game) = operator();
    let (out, mut packets) = play_channel();
    game.players[0].out = out;
    for (input, count) in [
        ("/gamemode ", 4),
        ("/gamemode c", 1),
        ("/give Bob dia", 16),
        ("/give Bob minecraft:dia", 15),
        ("/give Bob ", 1000),
        ("/clear Bob #log", 12),
    ] {
        complete(&mut game, 0, 7, input);
        let packet = packets.try_recv().unwrap();
        let mut reader = glowberry_protocol::codec::Reader::new(&packet);
        let [_, id, _, _, entries] = [(); 5].map(|()| reader.varint().unwrap());
        assert_eq!((id, entries), (7, count), "{input}");
    }

    let uuid = game.players[0].uuid;
    game.shared.admin.write().unwrap().deop(uuid);
    for (input, count) in [
        ("/ba", 3),
        ("/ban ", 0),
        ("/gamemode ", 0),
        ("/give Bob dia", 0),
    ] {
        complete(&mut game, 0, 7, input);
        let packet = packets.try_recv().unwrap();
        let mut reader = glowberry_protocol::codec::Reader::new(&packet);
        let [_, _, _, _, entries] = [(); 5].map(|()| reader.varint().unwrap());
        assert_eq!(entries, count, "{input}");
    }
    assert!(game.commands.dispatcher.check("ban Bob", 0).is_err());
}

#[test]
fn empty_names_keep_their_parsed_arguments() {
    let (_dir, mut game) = operator();
    for (line, result) in [
        ("scoreboard objectives add  dummy fake", 1),
        ("scoreboard players set Bob  5", 5),
        ("execute if score Bob  matches 5", 1),
        ("team add  \"foo\"", 1),
        ("team join  Bob", 1),
    ] {
        assert_eq!(probe_run(&mut game, line), [Some(result)], "{line}");
    }
    let board = game.world.board();
    assert_eq!(board.name(0), "");
    assert_eq!(board.objectives[0].str("CriteriaName"), Some("dummy"));
    assert_eq!(board.teams[0].name(), "");
}
