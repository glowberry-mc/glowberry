//! Replay the item in hand and the packets each player saw in the fluid probe.
use glowberry_data::{ItemId, block as blocks, packets::play::clientbound as ids};
use glowberry_protocol::{
    Reader,
    packets::block::{BlockHit, UseItem},
};
use glowberry_terrain::random::Legacy;

use super::*;
use crate::inventory::HOTBAR;

const AT: BlockPos = BlockPos::new(8, 170, 8);
const PLAYER: [f64; 3] = [8.5, 171., 8.5];
const OBSERVER: [f64; 3] = [6.5, 171., 8.5];

#[test]
fn matches_vanilla_fluid_interactions() {
    let Some(trace) = std::env::var_os("GLOWBERRY_FLUID_TRACE") else {
        return;
    };
    let path = std::path::Path::new(&trace).with_file_name("interactions.txt");
    let trace = std::fs::read_to_string(path).unwrap();
    let (_dir, mut game, mut actor) = joined_game();
    let mut observer = join_reader(&mut game, 2, "observer");
    game.players[0].position = PLAYER;
    game.players[1].position = OBSERVER;
    let mut rows = trace.lines();
    for dimension in Dimension::ALL {
        let previous = game.dimension();
        if dimension != previous {
            game.change_dimension(0, dimension, PLAYER, None, false);
            game.enter(previous);
            game.change_dimension(0, dimension, OBSERVER, None, false);
        }
        game.players[0].awaiting_teleport = None;
        game.world.add_test_chunk(ChunkPos::of_block(AT), 0);
        for sequence in 1..=20 {
            let row = rows.next().unwrap();
            let fields = row.split_whitespace().collect::<Vec<_>>();
            let [
                name,
                action,
                initial,
                item,
                result,
                left,
                count,
                damage,
                actor_effects,
                observer_effects,
            ] = fields[..]
            else {
                panic!("bad fluid interaction: {row}");
            };
            assert_eq!(dimension.id(), format!("minecraft:{name}"));
            let initial = BlockState(initial.parse().unwrap());
            let floor = block::relative(AT, Direction::Down);
            let support = match action {
                "floating" => blocks::WATER,
                "basalt" => blocks::SOUL_SOIL,
                "waterlogged" => blocks::LIGHT
                    .with(glowberry_data::property::WATERLOGGED, true)
                    .unwrap(),
                "kelp" => blocks::KELP,
                "seagrass" => blocks::SEAGRASS,
                "bubble" => blocks::BUBBLE_COLUMN,
                "over_lava" => blocks::LAVA,
                "unsupported" => blocks::AIR,
                _ => blocks::STONE,
            };
            game.world.set_block(AT, blocks::AIR);
            game.world.set_block(
                block::relative(floor, Direction::Down),
                if action == "bubble" {
                    blocks::SOUL_SAND
                } else {
                    blocks::STONE
                },
            );
            game.world.set_block(floor, support);
            if action == "basalt" {
                game.world
                    .set_block(block::relative(AT, Direction::East), blocks::BLUE_ICE);
            }
            game.world.set_block(AT, initial);
            game.set_game_mode(
                0,
                if action == "creative" {
                    GameMode::Creative
                } else {
                    GameMode::Survival
                },
            );
            let held = if action == "silk" {
                ItemStack::from_nbt(&commands::probe_tag(r#"{id:"minecraft:diamond_pickaxe",count:1,components:{"minecraft:enchantments":{"minecraft:silk_touch":1}}}"#)).unwrap()
            } else {
                ItemStack::new(ItemId::from_name(item).unwrap(), 1, None)
            };
            game.players[0].inventory.set_slot(HOTBAR.start, held);
            game.world.block_random = Legacy::new(42);
            while actor.try_recv().is_ok() {}
            while observer.try_recv().is_ok() {}
            match action {
                "pour" | "slab" | "lava" | "basalt" => game.use_raycast_item(
                    0,
                    UseItem {
                        hand: Hand::Main,
                        sequence,
                        yaw: 0.,
                        pitch: 90.,
                    },
                ),
                "fill" | "drain" | "sponge" => game.use_item_on(
                    0,
                    UseItemOn {
                        hand: Hand::Main,
                        sequence,
                        hit: BlockHit {
                            pos: if action == "sponge" { floor } else { AT },
                            face: Direction::Up,
                            cursor: [0.5; 3],
                            inside: false,
                            world_border: false,
                        },
                    },
                ),
                "break" | "unsupported" | "floating" | "waterlogged" | "kelp" | "seagrass"
                | "bubble" | "over_lava" | "silk" | "creative" | "break_frost" => {
                    assert!(game.destroy_block(0, AT), "{row}");
                }
                "melt" | "frost" => {
                    game.world
                        .set_block(block::relative(AT, Direction::East), blocks::GLOWSTONE);
                    game.world.tick();
                    assert!(game.world.block_light(AT) >= 12, "{row}");
                    if action == "frost" {
                        game.thaw_frost(AT, initial);
                    } else {
                        let mut level =
                            BlockWorld::new(&mut game.world, &game.rules, &mut game.changes);
                        (game.rules.behaviour(initial).random_tick)(
                            &mut level,
                            AT,
                            initial,
                            &mut game.rng,
                        );
                        let effects = level.effects;
                        game.apply_effects(effects);
                    }
                }
                _ => panic!("{row}"),
            }
            assert_eq!(
                game.world.block(AT),
                BlockState(result.parse().unwrap()),
                "{row}"
            );
            let hand = game.players[0].inventory.main_hand();
            assert_eq!(hand.item().name(), left, "{row}");
            assert_eq!(hand.count(), count.parse::<i32>().unwrap(), "{row}");
            assert_eq!(
                hand.integer_component("minecraft:damage", Some(0))
                    .unwrap_or_default(),
                damage.parse::<i32>().unwrap(),
                "{row}"
            );
            assert_eq!(effects(&mut actor), actor_effects, "actor: {row}");
            assert_eq!(effects(&mut observer), observer_effects, "observer: {row}");
        }
    }
    assert!(rows.next().is_none());
}

fn effects(rx: &mut OutboundReceiver) -> String {
    use std::fmt::Write;

    let mut events = String::new();
    while let Ok(body) = rx.try_recv() {
        let mut reader = Reader::new(&body);
        let (kind, skip) = match reader.varint().unwrap() {
            // Ignore just the independent sound playback seed.
            ids::SOUND => ("sound", 8),
            ids::LEVEL_EVENT => ("event", 0),
            ids::LEVEL_PARTICLES => ("particles", 0),
            _ => continue,
        };
        if !events.is_empty() {
            events.push('/');
        }
        write!(events, "{kind}:").unwrap();
        for byte in reader.bytes(reader.remaining() - skip).unwrap() {
            write!(events, "{byte:02x}").unwrap();
        }
    }
    if events.is_empty() {
        events.push('-');
    }
    events
}
