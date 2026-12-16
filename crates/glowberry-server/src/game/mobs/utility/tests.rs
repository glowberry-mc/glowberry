use super::*;
use crate::{
    block_entity::BlockEntityData,
    game::commands::{probe_item, probe_tag},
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
        player.game_mode = match mode {
            "SURVIVAL" => GameMode::Survival,
            "CREATIVE" => GameMode::Creative,
            "ADVENTURE" => GameMode::Adventure,
            _ => panic!("{line}"),
        };
        let item = match case {
            "blank" => "name_tag",
            "tag" => "name_tag[custom_name='Pip']",
            "missing" => "cow_spawn_egg[!entity_data]",
            "zombie" => "zombie_spawn_egg",
            "configured" | "custom-child" => {
                "pig_spawn_egg[entity_data={id:'minecraft:cow',NoAI:1b,Health:4f},custom_name='Pip']"
            }
            _ => "cow_spawn_egg[custom_name='Pip']",
        };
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
            "water" => blocks::WATER,
            "slab" => "stone_slab[type=bottom]".parse().unwrap(),
            "spawner" => blocks::SPAWNER,
            _ => blocks::STONE,
        };
        game.world.set_block(pos, state);
        game.world.set_block(
            BlockPos::new(8, 81, 8),
            if case == "blocked" {
                blocks::STONE
            } else {
                blocks::AIR
            },
        );
        if case == "spawner" {
            let tag = probe_tag(
                "{id:'minecraft:mob_spawner',Delay:45s,SpawnPotentials:[{weight:2,data:{entity:{id:'minecraft:sheep'}}},{weight:1,data:{entity:{id:'minecraft:pig'}}}],SpawnData:{entity:{id:'minecraft:pig',NoAI:1b}}}",
            );
            game.world
                .set_block_entity(pos, BlockEntityData::Unmodelled(Box::new(tag)));
        }
        let target = match case {
            "tag" | "blank" => Some("minecraft:creeper"),
            "offspring" | "custom-child" | "baby" => Some("minecraft:cow"),
            "zombie" => Some("minecraft:zombie"),
            "mismatch" => Some("minecraft:pig"),
            _ => None,
        };
        let mut skip = None;
        if let Some(kind) = target {
            let parent = game.summon(kind, [8.5, 81., 8.5], Compound::new()).unwrap();
            if case == "baby" {
                game.entities.mob_mut(parent).set_age(-100);
            }
            let id = game.entities.mob(parent).id;
            game.players[0].tracking.insert(id);
            game.interact_mob(0, id, hand);
            if kind == "minecraft:creeper" {
                game.players[0].position = [200., 82., 8.];
                if (0..650).any(|_| game.check_despawn(parent, 0)) {
                    skip = Some(parent);
                }
            } else {
                skip = Some(parent);
            }
        } else if matches!(case, "water" | "miss") {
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
            game.use_item_on(
                0,
                UseItemOn {
                    hand,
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
        }
        assert_eq!(game.world.block(pos), state);
        let after = game.players[0].inventory.slot(slot);
        assert!(crate::inventory::same_kind(after, &held), "{line}");
        let mut got = format!(
            "{mode} {arm} {case} {} {}",
            after.count(),
            used(&game) - before
        );
        if case == "spawner" {
            let nbt = game.world.spawner_nbt(pos).unwrap();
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
                " {} {:.1} {} {} {} {} {:.1}",
                mob.type_id.name(),
                mob.pos[1],
                tag.str("CustomName").unwrap_or("-"),
                mob.age < 0,
                tag.bool("PersistenceRequired").unwrap_or(false),
                mob.no_ai,
                mob.health
            )
            .unwrap();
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
fn registered_egg_respects_reach_and_spectator_mode() {
    let (_dir, mut game) = fixture();
    let stack = probe_item("stick[entity_data={id:'minecraft:cow'}]");
    let mut rules = block::Rules::vanilla();
    rules.register_item(stack.item(), ItemPlacement::SpawnEgg);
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
    click(&mut game, GameMode::Survival, 82.);
    assert!(game.players[0].inventory.off_hand().is_empty());
    assert_eq!(game.entities.len(), 1);
    assert_eq!(
        game.entities.mob(game.entities.at(0)).type_id.name(),
        "minecraft:cow"
    );
}
