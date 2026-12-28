use super::*;
use crate::{
    block_entity::BlockEntityData,
    game::commands::{self, probe_item, probe_tag},
    game::entity_chunks::tests::{TestWorld, join_probe, load, open_game},
};
use glowberry_protocol::packets::block::{BlockHit, UseItem, UseItemOn};
use std::fmt::Write;

#[test]
fn utility_matches_vanilla() {
    replay("GLOWBERRY_UTILITY_TRACE");
}

#[test]
fn egg_spawners_match_vanilla() {
    replay("GLOWBERRY_EGG_SPAWNERS");
}

#[test]
fn a_name_tag_leaves_the_lead_on() {
    let (_dir, mut game) = fixture();
    let cow = game
        .summon("minecraft:cow", [8.5, 81., 8.5], Compound::new())
        .unwrap();
    let id = game.entities.mob(cow).id;
    game.players[0].tracking.insert(id);
    for item in ["lead", "name_tag[custom_name='Pip']"] {
        let slot = hand_slot(&game.players[0], Hand::Main);
        game.players[0].inventory.set_slot(slot, probe_item(item));
        game.interact_mob(0, id, Hand::Main);
    }
    let cow = game.entities.mob(cow);
    assert!(cow.flags.leashed() && custom_name(cow).is_some());
}

fn replay(key: &str) {
    let Some(path) = std::env::var_os(key) else {
        return;
    };
    let trace = std::fs::read_to_string(path).unwrap();
    let (_dir, mut game) = fixture();
    let start = game.players[0].position;
    let pos = BlockPos::new(8, 80, 8);
    assert!(!trace.is_empty());
    for line in trace.lines() {
        game.close_open_container(0, false);
        game.entities.remove_where(|_, _| true);
        let mut fields = line.split_whitespace();
        let mode = fields.next().unwrap();
        let arm = fields.next().unwrap();
        let case = fields.next().unwrap();
        let hand = match arm {
            "MAIN_HAND" => Hand::Main,
            "OFF_HAND" => Hand::Off,
            _ => panic!("{line}"),
        };
        let player = &mut game.players[0];
        player.position = start;
        player.cooldowns = Default::default();
        player.game_mode = match mode {
            "SURVIVAL" => GameMode::Survival,
            "CREATIVE" => GameMode::Creative,
            "ADVENTURE" => GameMode::Adventure,
            _ => panic!("{line}"),
        };
        let item = fields.next().unwrap();
        let target = fields.next().unwrap();
        let spawner = matches!(case, "spawner" | "cooldown-spawner");
        let slot = hand_slot(player, hand);
        let held = probe_item(item).with_count(2);
        let used = |game: &Game| {
            game.players[0]
                .statistics
                .get(glowberry_data::stat_type::USED, held.item().0)
        };
        player.inventory.set_slot(slot, held.clone());
        let before = used(&game);
        let state = match case {
            "water" | "cooldown-water" => blocks::WATER,
            "lava" => blocks::LAVA,
            "flowing" => "water[level=1]".parse().unwrap(),
            "top-fence" => blocks::OAK_FENCE,
            "top-snow3" => "snow[layers=3]".parse().unwrap(),
            "slab" => "stone_slab[type=bottom]".parse().unwrap(),
            _ if spawner => blocks::SPAWNER,
            _ => blocks::STONE,
        };
        game.world.set_block(BlockPos::new(8, 79, 8), blocks::STONE);
        game.world.set_block(pos, state);
        let above = BlockPos::new(8, 81, 8);
        game.world.set_block(
            above,
            match case {
                "blocked" => blocks::STONE,
                "top-grass" => blocks::SHORT_GRASS,
                _ => blocks::AIR,
            },
        );
        game.world.set_block(
            BlockPos::new(9, 79, 8),
            match case {
                "side-air" => blocks::AIR,
                "side-fence" => blocks::OAK_FENCE,
                _ => blocks::STONE,
            },
        );
        game.world.set_block(
            BlockPos::new(9, 80, 8),
            if case == "side-slab" {
                blocks::STONE_SLAB
            } else {
                blocks::AIR
            },
        );
        if spawner {
            let tag = probe_tag(
                "{id:'minecraft:mob_spawner',Delay:45s,SpawnPotentials:[{weight:2,data:{entity:{id:'minecraft:sheep'}}},{weight:1,data:{entity:{id:'minecraft:pig'}}}],SpawnData:{entity:{id:'minecraft:pig',NoAI:1b}}}",
            );
            game.world
                .set_block_entity(pos, BlockEntityData::Unmodelled(Box::new(tag)));
        }
        let mut skip = None;
        if target != "-" {
            let data = match case {
                "rename" => probe_tag("{CustomName:'Old'}"),
                "same-name" => probe_tag("{CustomName:'Pip'}"),
                "saddled-pig" => probe_tag("{equipment:{saddle:{id:'minecraft:saddle'}}}"),
                _ if target == "minecraft:villager" => probe_tag(
                    "{VillagerData:{profession:'minecraft:farmer',level:1,type:'minecraft:plains'}}",
                ),
                _ => Compound::new(),
            };
            let parent = game.summon(target, [8.5, 81., 8.5], data).unwrap();
            let id = game.entities.mob(parent).id;
            game.players[0].tracking.insert(id);
            match case {
                "baby" => game.entities.mob_mut(parent).set_age(-100),
                "wolf" => {
                    vanilla::companions::tame(game.entities.mob_mut(parent), game.players[0].uuid)
                }
                "leashed" => {
                    game.players[0].inventory.set_slot(slot, probe_item("lead"));
                    assert!(game.lead_interaction(0, parent, hand));
                    game.players[0].inventory.set_slot(slot, held.clone());
                }
                "villager-cooldown" => game.players[0].start_cooldown(held.item().name(), 100),
                _ => {}
            }
            game.interact_mob(0, id, hand);
            if matches!(case, "cooldown-tag" | "cooldown-offspring") {
                game.interact_mob(0, id, hand);
            }
            if !item.starts_with("name_tag") {
                skip = Some(parent);
            }
        } else if matches!(
            case,
            "water" | "cooldown-water" | "lava" | "flowing" | "miss"
        ) {
            game.use_equipped_item(
                0,
                UseItem {
                    hand,
                    sequence: 1,
                    yaw: 0.,
                    pitch: 90.,
                },
            );
        } else {
            let click = UseItemOn {
                hand,
                sequence: 1,
                hit: BlockHit {
                    pos: if case == "top-grass" { above } else { pos },
                    face: if case.starts_with("side-") {
                        Direction::East
                    } else {
                        Direction::Up
                    },
                    cursor: [0.5; 3],
                    inside: false,
                    world_border: false,
                },
            };
            game.use_item_on(0, click);
            if case == "cooldown" {
                game.use_item_on(0, click);
            } else if case == "cooldown-mixed" && !game.entities.is_empty() {
                let id = game.entities.mob(game.entities.at(0)).id;
                game.players[0].tracking.insert(id);
                game.interact_mob(0, id, hand);
            }
        }
        if matches!(case, "tag" | "blank" | "named-zombie" | "plain-zombie")
            && !game.entities.is_empty()
        {
            let mob = game.entities.at(0);
            game.players[0].position = [200., 82., 8.];
            if (0..650).any(|_| game.check_despawn(mob, 0)) {
                skip = Some(mob);
            }
        }
        assert_eq!(game.world.block(pos), state);
        let after = game.players[0].inventory.slot(slot);
        assert!(
            after.is_empty() || crate::inventory::same_kind(after, &held),
            "{line}"
        );
        let mut got = format!(
            "{mode} {arm} {case} {item} {target} {} {}",
            after.count(),
            used(&game) - before
        );
        let player = &game.players[0];
        if case.starts_with("cooldown") {
            write!(got, " cooldown={}", player.cooldowns.blocks(&held)).unwrap();
        }
        if target != "-" {
            write!(
                got,
                " riding={} trading={}",
                game.entities.links.vehicle(player.entity_id).is_some(),
                player.open_container.is_some()
            )
            .unwrap();
        }
        if spawner {
            let nbt = game
                .world
                .ticker_nbt(pos, crate::block_entity::TickerKind::Spawner)
                .unwrap();
            let entity = nbt
                .compound("SpawnData")
                .unwrap()
                .compound("entity")
                .unwrap();
            let choices = nbt.list("SpawnPotentials").unwrap();
            let first = choices[0]
                .as_compound()
                .unwrap()
                .compound("data")
                .unwrap()
                .compound("entity")
                .unwrap();
            write!(
                got,
                " {} {} {} {} {}",
                entity.str("id").unwrap(),
                entity.bool("NoAI").unwrap(),
                nbt.short("Delay").unwrap(),
                choices.len(),
                first.str("id").unwrap()
            )
            .unwrap();
        }
        for i in 0..game.entities.len() {
            let slot = game.entities.at(i);
            if Some(slot) == skip {
                continue;
            }
            let tag = game.entities.snapshot(slot).unwrap().into_nbt().unwrap();
            let mob = game.entities.mob(slot);
            write!(
                got,
                " {} {:.2} {} {} {} {} {:.1}",
                mob.type_id.name(),
                mob.pos[1],
                tag.str("CustomName").unwrap_or("-"),
                mob.age < 0,
                tag.bool("PersistenceRequired").unwrap_or(false),
                mob.no_ai,
                mob.health
            )
            .unwrap();
            match case {
                "data-rot" => write!(got, " yaw={:.0}", mob.yaw).unwrap(),
                "leashed" => write!(
                    got,
                    " leashed={}",
                    game.entities.links.lead(mob.id).is_some()
                )
                .unwrap(),
                "wolf" => write!(got, " sitting={}", vanilla::companions::sitting(mob)).unwrap(),
                _ => {}
            }
        }
        assert_eq!(got, line);
    }
}

fn fixture() -> (TestWorld, Game) {
    let dir =
        TestWorld(std::env::temp_dir().join(format!("glowberry-utility-{}", uuid::Uuid::new_v4())));
    let mut game = open_game(&dir.0);
    load(&mut game, ChunkPos { x: 0, z: 0 });
    let start = [8.5, 82., 8.5];
    let _rx = join_probe(&mut game, start);
    game.world
        .set_difficulty(glowberry_anvil::Difficulty::Normal);
    game.players[0].awaiting_teleport = None;
    (dir, game)
}

#[test]
fn a_coloured_shulker_egg_keeps_the_same_heading_as_a_plain_one() {
    let (_dir, mut game) = fixture();
    crate::game::commands::console(&mut game, "gamerule spawn_mobs false");
    for (x, item, colour) in [
        (7, "shulker_spawn_egg", 16),
        (8, "shulker_spawn_egg[shulker/color=red]", 14),
    ] {
        let pos = BlockPos::new(x, 80, 8);
        game.world.set_block(pos, blocks::STONE);
        assert!(game.apply_egg(&probe_item(item), pos, Some(Direction::Up), blocks::STONE));
        let shell = game.entities.mob(game.entities.at((x - 7) as usize));
        assert_eq!(
            (shell.yaw, shell.head_yaw, shell.state[2]),
            (0., 0., colour)
        );
    }
}

#[test]
fn registered_egg_respects_reach_and_spectator_mode() {
    let (_dir, mut game) = fixture();
    let stack = probe_item("stick[entity_data={id:'minecraft:cow'}]");
    let mut rules = block::Rules::vanilla();
    rules.register_item(
        stack.item(),
        block::ItemPlacement::Action(ItemAction::SpawnEgg),
    );
    game.rules = Arc::new(rules);
    let slot = hand_slot(&game.players[0], Hand::Off);
    game.players[0].inventory.set_slot(slot, stack.clone());
    let pos = BlockPos::new(8, 80, 8);
    game.world.set_block(pos, blocks::STONE);
    let click = |game: &mut Game, mode, y| {
        game.players[0].position[1] = y;
        game.players[0].game_mode = mode;
        game.use_item_on(
            0,
            UseItemOn {
                hand: Hand::Off,
                sequence: 1,
                hit: BlockHit {
                    pos,
                    face: Direction::Up,
                    cursor: [0.5; 3],
                    inside: false,
                    world_border: false,
                },
            },
        );
    };
    for (mode, y) in [(GameMode::Survival, 100.), (GameMode::Spectator, 82.)] {
        click(&mut game, mode, y);
        assert_eq!(game.entities.len(), 0);
        assert!(crate::inventory::same_kind(
            game.players[0].inventory.off_hand(),
            &stack
        ));
    }
    game.world.set_block(pos, blocks::TRIAL_SPAWNER);
    click(&mut game, GameMode::Survival, 82.);
    // The egg goes into the block, which `trials_match_vanilla` compares.
    assert_ne!(game.world.block(pos), blocks::TRIAL_SPAWNER);
    assert_eq!(game.entities.len(), 0);
    assert!(game.players[0].inventory.off_hand().is_empty());
    game.players[0].inventory.set_slot(slot, stack.clone());
    game.world.set_block(pos, blocks::STONE);
    click(&mut game, GameMode::Survival, 82.);
    assert!(game.players[0].inventory.off_hand().is_empty());
    assert_eq!(game.entities.len(), 1);
    assert_eq!(
        game.entities.mob(game.entities.at(0)).type_id.name(),
        "minecraft:cow"
    );
}

/// Unlike an egg, even an empty compound skips the command's initial gear.
fn armed(game: &mut Game, kind: &str, data: &str) -> bool {
    game.entities.remove_where(|_, _| true);
    let slot = if data == "egg" {
        let hand = hand_slot(&game.players[0], Hand::Main);
        game.players[0].game_mode = GameMode::Creative;
        let egg = probe_item("skeleton_spawn_egg[entity_data={id:'minecraft:skeleton',NoAI:1b}]");
        game.players[0].inventory.set_slot(hand, egg);
        let at = BlockPos::new(8, 80, 8);
        game.world.set_block(at, blocks::STONE);
        game.use_egg(0, Hand::Main, at, Some(Direction::Up));
        game.entities.mob_slots().next().unwrap()
    } else {
        let nbt = (data != "plain").then(|| probe_tag(data));
        game.summon_command(&format!("minecraft:{kind}"), [8.5, 81., 8.5], nbt)
            .unwrap()
    };
    let mob = game.entities.mob(slot);
    let hand = mob.equipment("mainhand");
    if data.contains("stick") {
        assert_eq!(hand.item().name(), "minecraft:stick");
    }
    !hand.is_empty()
}

#[test]
fn only_plain_summons_get_default_weapons() {
    let (_dir, mut game) = fixture();
    crate::game::commands::console(&mut game, "gamerule spawn_mobs false");
    for kind in [
        "skeleton",
        "stray",
        "parched",
        "bogged",
        "wither_skeleton",
        "piglin_brute",
        "zombified_piglin",
        "vindicator",
        "pillager",
        "illusioner",
        "vex",
    ] {
        assert!(armed(&mut game, kind, "plain"), "{kind}");
        assert!(!armed(&mut game, kind, "{}"), "{kind}");
        assert!(!armed(&mut game, kind, "{NoAI:1b}"), "{kind}");
    }
    assert!(armed(&mut game, "skeleton", "egg"));
}

#[test]
fn starting_weapons_match_vanilla() {
    let Some(dir) = std::env::var_os("GLOWBERRY_STEP_TRACE") else {
        return;
    };
    let trace = std::fs::read_to_string(std::path::Path::new(&dir).join("weapons.txt")).unwrap();
    let (_dir, mut game) = fixture();
    crate::game::commands::console(&mut game, "gamerule spawn_mobs false");
    let mut rows = 0;
    for line in trace.lines().filter_map(|line| line.strip_prefix("hand ")) {
        let mut fields = line.split_whitespace();
        let kind = fields.next().unwrap();
        let data = fields.next().unwrap();
        let want: i32 = fields.next().unwrap().parse().unwrap();
        let tries: i32 = fields.next().unwrap().parse().unwrap();
        let got = (0..tries).filter(|_| armed(&mut game, kind, data)).count() as i32;
        if want == 0 || want == tries {
            assert_eq!(got, want, "{line}");
        } else {
            // The two counts have independent age and equipment rolls.
            let p = f64::from(want + got) / (2. * f64::from(tries));
            let spread = (2. * f64::from(tries) * p * (1. - p)).sqrt();
            assert!(
                f64::from((got - want).abs()) <= 5. * spread,
                "{line}: {got}"
            );
        }
        rows += 1;
    }
    assert!(rows > 0);
}

#[test]
fn egg_use_matches_vanilla() {
    use glowberry_anvil::Difficulty;
    let Some(path) = std::env::var_os("GLOWBERRY_EGG_USE") else {
        return;
    };
    let trace = std::fs::read_to_string(path).unwrap();
    let (_dir, mut game) = fixture();
    game.set_game_mode(0, GameMode::Survival);
    let pos = BlockPos::new(8, 80, 8);
    let mut differences = Vec::new();
    let mut cases = 0;
    for line in trace
        .lines()
        .filter(|line| line.starts_with("NORMAL ") || line.starts_with("PEACEFUL "))
    {
        let mut fields = line.split_whitespace();
        let difficulty = if fields.next() == Some("NORMAL") {
            Difficulty::Normal
        } else {
            Difficulty::Peaceful
        };
        let egg = probe_item(fields.next().unwrap()).with_count(2);
        let kind = egg_data(&egg).unwrap().0;
        for mode in ["block", "water", "parent", "dispenser"] {
            game.entities.remove_where(|_, _| true);
            game.players[0].position = [8.5, 82., 8.5];
            game.players[0]
                .inventory
                .set_slot(crate::inventory::HOTBAR.start, egg.clone());
            game.world.set_difficulty(difficulty);
            game.world.set_block(
                pos,
                if mode == "water" {
                    blocks::WATER
                } else {
                    blocks::STONE
                },
            );
            let count = match mode {
                "dispenser" => {
                    2 - i32::from(game.dispenser_target(
                        pos,
                        crate::block::dispenser::Target::Spawn,
                        &egg,
                    ))
                }
                _ => {
                    if mode == "parent" {
                        game.world.set_difficulty(Difficulty::Normal);
                        let parent = game
                            .summon(kind.name(), [8.5, 81., 8.5], Compound::new())
                            .unwrap();
                        game.world.set_difficulty(difficulty);
                        let id = game.entities.mob(parent).id;
                        game.players[0].tracking.insert(id);
                        game.interact_mob(0, id, Hand::Main);
                        game.close_open_container(0, false);
                    } else {
                        game.use_egg(
                            0,
                            Hand::Main,
                            pos,
                            (mode == "block").then_some(Direction::Up),
                        );
                    }
                    game.players[0].inventory.main_hand().count()
                }
            };
            let expected = fields.next().unwrap().parse::<i32>().unwrap();
            if count != expected {
                differences.push(format!("{line}: {mode} got {count}"));
            }
            cases += 1;
        }
    }
    assert_eq!(cases, 89 * 8);
    assert!(differences.is_empty(), "{differences:#?}");
    game.world.set_difficulty(Difficulty::Normal);
    game.world.set_block(pos, blocks::STONE);
    game.players[0].position = [8.5, 81., 6.];
    let mut samples = 0;
    for row in trace.lines().filter_map(|line| line.strip_prefix("group ")) {
        let mut fields = row.split_whitespace();
        let egg = probe_item(fields.next().unwrap());
        let trials = fields.next().unwrap().parse::<usize>().unwrap();
        let expected = fields.next().unwrap().parse::<usize>().unwrap();
        let mut groups = 0;
        for _ in 0..trials {
            game.entities.remove_where(|_, _| true);
            game.players[0]
                .inventory
                .set_slot(crate::inventory::HOTBAR.start, egg.clone());
            game.use_egg(0, Hand::Main, pos, Some(Direction::Up));
            let count = game
                .entities
                .mob_slots()
                .filter(|&slot| game.entities.mob(slot).type_id.name() != "minecraft:chicken")
                .count();
            assert_ne!(count, 0, "{row}");
            groups += usize::from(count > 1);
        }
        let p = (groups + expected) as f64 / (2 * trials) as f64;
        let deviation = (2. * trials as f64 * p * (1. - p)).sqrt();
        eprintln!("{row}: {groups} groups");
        assert_eq!(groups == 0, expected == 0, "{row}");
        assert_eq!(groups == trials, expected == trials, "{row}");
        assert!(
            groups.abs_diff(expected) as f64 <= 5. * deviation,
            "{row}: {groups}"
        );
        samples += 1;
    }
    assert_eq!(samples, 10);
    let (_, feeding) = trace.split_once("feed ").unwrap();
    assert_eq!(wild_wolves(), format!("feed {feeding}"));
}

#[test]
fn peaceful_spares_eggs_whose_mobs_would_not_stay() {
    let (_dir, mut game) = fixture();
    game.set_game_mode(0, GameMode::Survival);
    game.world
        .set_difficulty(glowberry_anvil::Difficulty::Peaceful);
    let pos = BlockPos::new(8, 80, 8);
    game.world.set_block(pos, blocks::STONE);
    for (egg, left) in [("zombie_spawn_egg", 2), ("camel_husk_spawn_egg", 1)] {
        let egg = probe_item(egg).with_count(2);
        game.players[0]
            .inventory
            .set_slot(crate::inventory::HOTBAR.start, egg);
        game.use_egg(0, Hand::Main, pos, Some(Direction::Up));
        for _ in 0..5 {
            game.tick();
        }
        assert_eq!(game.players[0].inventory.main_hand().count(), left);
        let mobs = game.entities.all_slots().filter(|slot| slot.is_mob());
        assert_eq!(mobs.count() as i32, 2 - left);
    }
}

#[test]
fn wild_wolves_eat_and_show_hearts_without_breeding() {
    assert_eq!(
        wild_wolves(),
        "feed 1 true\nfeed 0 true\nwolf false false\nwolf false false\n"
    );
}

fn wild_wolves() -> String {
    let mut trace = String::new();
    let (_dir, mut game) = fixture();
    game.set_game_mode(0, GameMode::Survival);
    game.players[0].inventory.set_slot(
        crate::inventory::HOTBAR.start,
        probe_item("beef").with_count(2),
    );
    let wolves = [8., 9.].map(|x| {
        let slot = game
            .summon("minecraft:wolf", [x, 81., 8.], Compound::new())
            .unwrap();
        let id = game.entities.mob(slot).id;
        game.players[0].tracking.insert(id);
        game.interact_mob(0, id, Hand::Main);
        writeln!(
            trace,
            "feed {} {}",
            game.players[0].inventory.main_hand().count(),
            game.entities.mob(slot).goals.in_love() > 0
        )
        .unwrap();
        slot
    });
    assert!(game.players[0].inventory.main_hand().is_empty());
    for _ in 0..150 {
        for slot in wolves {
            game.animal_goal(slot, None);
        }
    }
    for slot in game.entities.all_slots().filter(|slot| slot.is_mob()) {
        let mob = game.entities.mob(slot);
        writeln!(
            trace,
            "wolf {} {}",
            mob.age < 0,
            vanilla::companions::owner(mob).is_some()
        )
        .unwrap();
    }
    trace
}

#[test]
fn configured_egg_keeps_mob_fields_but_not_identity_or_passengers() {
    let (_dir, mut game) = fixture();
    crate::game::commands::console(&mut game, "gamerule spawn_mobs false");
    let pos = BlockPos::new(8, 80, 8);
    game.world.set_block(pos, blocks::STONE);
    let egg = probe_item(
        "pig_spawn_egg[entity_data={id:'minecraft:pig',NoAI:1b,UUID:[I;1,2,3,4],Passengers:[{id:'minecraft:chicken'}]}]",
    );
    game.players[0].game_mode = GameMode::Survival;
    game.players[0].inventory.set_slot(36, egg);
    game.use_egg(0, Hand::Main, pos, Some(Direction::Up));
    assert_eq!(game.entities.len(), 1);
    let slot = game.entities.at(0);
    assert_ne!(
        game.entities.mob(slot).uuid.as_u128(),
        0x00000001_00000002_00000003_00000004
    );
    assert!(
        game.entities
            .snapshot(slot)
            .unwrap()
            .into_nbt()
            .unwrap()
            .bool("NoAI")
            .unwrap()
    );
}

#[test]
fn trial_egg_replaces_both_pools_and_spends_the_offhand() {
    let (_dir, mut game) = fixture();
    let pos = BlockPos::new(8, 80, 8);
    crate::game::commands::console(&mut game, "setblock 8 80 8 trial_spawner");
    game.players[0].game_mode = GameMode::Survival;
    let slot = hand_slot(&game.players[0], Hand::Off);
    game.players[0]
        .inventory
        .set_slot(slot, probe_item("cow_spawn_egg"));
    game.use_egg(0, Hand::Off, pos, Some(Direction::Up));
    assert!(game.players[0].inventory.off_hand().is_empty());
    let data = game
        .world
        .ticker_nbt(pos, crate::block_entity::TickerKind::TrialSpawner)
        .unwrap();
    for key in ["normal_config", "ominous_config"] {
        let entry = &data
            .compound(key)
            .unwrap()
            .list("spawn_potentials")
            .unwrap()[0];
        let entity = entry
            .as_compound()
            .unwrap()
            .compound("data")
            .unwrap()
            .compound("entity")
            .unwrap();
        assert_eq!(entity.str("id"), Some("minecraft:cow"));
    }
}

#[test]
fn egg_colour_survives_a_tick_and_respects_explicit_data() {
    let (_dir, mut game) = fixture();
    let pos = BlockPos::new(8, 80, 8);
    game.world.set_block(pos, blocks::STONE);
    for (item, colour, sheared) in [
        ("sheep_spawn_egg[sheep/color=red]", 14, false),
        (
            "pig_spawn_egg[sheep/color=red,entity_data={id:'minecraft:sheep',Sheared:1b}]",
            14,
            true,
        ),
        (
            "sheep_spawn_egg[sheep/color=red,entity_data={id:'minecraft:sheep',Color:3b}]",
            3,
            false,
        ),
    ] {
        game.entities.remove_where(|_, _| true);
        assert!(game.apply_egg(&probe_item(item), pos, Some(Direction::Up), blocks::STONE));
        let slot = game.entities.at(0);
        game.tick();
        let saved = game.entities.snapshot(slot).unwrap().into_nbt().unwrap();
        assert_eq!(saved.byte("Color"), Some(colour), "{item}");
        assert_eq!(saved.bool("Sheared"), Some(sheared), "{item}");
    }
}

#[test]
fn egg_components_match_vanilla() {
    let Some(path) = std::env::var_os("GLOWBERRY_EGG_COMPONENTS") else {
        return;
    };
    let trace = std::fs::read_to_string(path).unwrap();
    for name in glowberry_data::StaticRegistry::get("minecraft:data_component_type")
        .unwrap()
        .entries
    {
        if let Some(path) = name.strip_prefix("minecraft:").filter(|s| s.contains('/')) {
            assert!(
                trace.contains(&format!("creeper_spawn_egg[{path}=")),
                "missing {name}"
            );
        }
    }
    let (_dir, mut game) = fixture();
    game.set_game_mode(0, GameMode::Survival);
    let pos = BlockPos::new(8, 80, 8);
    for line in trace.lines() {
        let mut fields = line.split_whitespace();
        let mode = fields.next().unwrap();
        let item = fields.next().unwrap();
        let field = fields.next().unwrap();
        game.entities.remove_where(|_, _| true);
        game.players[0].position = [8.5, 81., 6.];
        game.world.set_block(pos, blocks::STONE);
        if mode == "summon" {
            commands::console(
                &mut game,
                "summon sheep 8 81 8 {components:{'minecraft:sheep/color':'red'}}",
            );
            let tag = game
                .entities
                .snapshot(game.entities.at(0))
                .unwrap()
                .into_nbt()
                .unwrap();
            let (_, expected) = fields.next().unwrap().split_once('=').unwrap();
            assert_eq!(
                tag.get(field),
                probe_tag(&format!("{{v:{expected}}}")).get("v"),
                "{line}"
            );
            continue;
        }
        game.players[0]
            .inventory
            .set_slot(crate::inventory::HOTBAR.start, ItemStack::EMPTY);
        let result = commands::probe_run(
            &mut game,
            &format!("item replace entity @a weapon.mainhand with {item}"),
        );
        if mode == "invalid" {
            assert_eq!(fields.next(), Some("rejected"), "{line}");
            assert!(result.is_empty(), "{line}");
            continue;
        }
        assert_eq!(result, [Some(1)], "{line}");
        let egg = game.players[0].inventory.main_hand().clone();
        let mut adult = None;
        match mode {
            "baby" | "baby-data" => {
                let kind = egg_data(&egg).unwrap().0;
                let slot = game
                    .summon(kind.name(), [8.5, 81., 8.5], Compound::new())
                    .unwrap();
                adult = Some(slot);
                let id = game.entities.mob(slot).id;
                game.players[0].tracking.insert(id);
                game.interact_mob(0, id, Hand::Main);
                game.close_open_container(0, false);
            }
            "dispense" | "dispense-data" => assert!(
                game.dispenser_target(pos, crate::block::dispenser::Target::Spawn, &egg),
                "{line}"
            ),
            "spawner" => {
                commands::console(&mut game, "setblock 8 80 8 spawner");
                game.use_egg(0, Hand::Main, pos, Some(Direction::Up));
                let tag = game
                    .world
                    .ticker_nbt(pos, crate::block_entity::TickerKind::Spawner)
                    .unwrap();
                assert_eq!(
                    tag.compound("SpawnData").unwrap().compound("entity"),
                    Some(&probe_tag(fields.next().unwrap())),
                    "{line}"
                );
            }
            "hand" | "wrong" | "data" => game.use_egg(0, Hand::Main, pos, Some(Direction::Up)),
            _ => panic!("{line}"),
        }
        for slot in game.entities.all_slots().filter(|s| Some(*s) != adult) {
            let (kind, expected) = fields
                .next()
                .unwrap_or_else(|| panic!("{line}"))
                .split_once('=')
                .unwrap();
            assert_eq!(
                game.entities.mob(slot).type_id.name(),
                format!("minecraft:{kind}"),
                "{line}"
            );
            let tag = game.entities.snapshot(slot).unwrap().into_nbt().unwrap();
            let actual = if field == "VillagerData" {
                tag.compound(field).and_then(|data| data.get("type"))
            } else {
                tag.get(field)
            };
            // The other markings and colours are independent random rolls.
            let mask = match kind {
                "horse" if !matches!(mode, "data" | "dispense-data") => 255,
                "tropical_fish" if item.contains("entity_data") => -1,
                "tropical_fish" if item.contains("/base_color") => 255 << 16,
                "tropical_fish" if item.contains("/pattern_color") => 255 << 24,
                "tropical_fish" => 65535,
                _ => -1,
            };
            if mask != -1 {
                assert_eq!(
                    actual.unwrap().as_int().unwrap() & mask,
                    expected.parse::<i32>().unwrap() & mask,
                    "{line}"
                );
            } else if expected == "null" {
                assert_eq!(actual, None, "{line}");
            } else {
                assert_eq!(
                    actual,
                    probe_tag(&format!("{{v:{expected}}}")).get("v"),
                    "{line}"
                );
            }
        }
        assert_eq!(fields.next(), None, "{line}");
    }
}
