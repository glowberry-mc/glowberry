use super::*;
use crate::{block_entity::BlockEntityData, game::commands::probe_tag, world::Traced};
use glowberry_data::{ItemId, block as blocks, property::DUSTED};
use glowberry_nbt::Tag;
use glowberry_protocol::packets::block::BlockHit;

const POS: BlockPos = BlockPos::new(0, 140, 0);

fn fixture() -> (TestWorld, Game, OutboundReceiver) {
    let (dir, mut game, packets) = joined_game();
    for z in -1..=1 {
        for x in -1..=1 {
            entity_chunks::tests::load(&mut game, ChunkPos { x, z });
        }
    }
    game.world
        .set_block(BlockPos::new(0, 139, 0), blocks::STONE);
    let player = &mut game.players[0];
    player.position = [0.5, 140., 3.5];
    player.yaw = 180.;
    player.pitch = 20.;
    player.awaiting_teleport = None;
    player.game_mode = GameMode::Survival;
    (dir, game, packets)
}

fn click(game: &mut Game, stack: ItemStack) {
    game.players[0].inventory.set_slot(36, stack);
    game.use_item_on(
        0,
        UseItemOn {
            hand: Hand::Main,
            sequence: 1,
            hit: BlockHit {
                pos: POS,
                face: Direction::South,
                cursor: [0.5, 0.5, 1.],
                inside: false,
                world_border: false,
            },
        },
    );
}

fn item(name: &str, count: i32) -> ItemStack {
    ItemStack::new(ItemId::from_name(name).unwrap(), count, None)
}

#[test]
fn brushing_matches_vanilla() {
    let Some(path) = std::env::var_os("GLOWBERRY_BRUSH_TRACE") else {
        return;
    };
    let trace = std::fs::read_to_string(path).unwrap();
    let (_dir, mut game, _packets) = fixture();
    let mut sound = None;
    let mut completion = None;
    let mut rows = 0;
    let mut drops = 0;
    for row in trace.lines().take_while(|r| !r.starts_with("pending ")) {
        let fields: Vec<_> = row.split_whitespace().collect();
        let plot = fields[0];
        match plot {
            "position" => {
                let slot = game.entities.slots().nth(drops).unwrap();
                let [x, y, z] = [1, 2, 3].map(|i| fields[i].parse::<f64>().unwrap());
                assert_eq!(game.entities.item(slot).pos, [x, y, z]);
                continue;
            }
            "drop" => {
                let stack = crate::loot::recording::decode(&format!("drop:{}", fields[1]));
                let slot = game.entities.slots().nth(drops).unwrap();
                let entity = game.entities.item(slot);
                assert!(crate::inventory::same_stack(&entity.stack, &stack), "{row}");
                drops += 1;
                continue;
            }
            "heard" if fields[1].starts_with("minecraft:item.brush.") => {
                sound = Some(fields[1]);
                continue;
            }
            "witness" if fields[1] == "3008" => {
                completion = Some(fields[2].parse::<i32>().unwrap());
                continue;
            }
            "sand" | "gravel" | "turn" | "switch" | "reload" | "ruin" => {}
            _ => continue,
        }
        let tick: u64 = fields[1].parse().unwrap();
        if tick == 0 {
            game.cancel_bow(0);
            game.players[0].pitch = 20.;
            let state = if plot == "gravel" {
                game.players[0].position = [3.5, 140., 0.5];
                game.players[0].yaw = 90.;
                blocks::SUSPICIOUS_GRAVEL
            } else {
                game.players[0].position = [0.5, 140., 3.5];
                game.players[0].yaw = 180.;
                blocks::SUSPICIOUS_SAND
            };
            game.world.set_block(POS, state);
            let data = probe_tag(fields[5]).with("id", block::gravity::ID);
            game.world
                .set_block_entity(POS, BlockEntityData::from_nbt(Box::new(data)));
            click(&mut game, item("brush", 1));
            game.world.trace = Some(Vec::new());
        } else {
            if tick == 68 {
                match plot {
                    "turn" => game.players[0].pitch = -90.,
                    "switch" => game.players[0].inventory.set_slot(36, ItemStack::EMPTY),
                    "reload" | "ruin" => {
                        let saved = game
                            .world
                            .block_entity(POS)
                            .unwrap()
                            .data
                            .save_nbt(POS, game.world.game_time());
                        game.world
                            .set_block_entity(POS, BlockEntityData::from_nbt(Box::new(saved)));
                    }
                    _ => {}
                }
            }
            game.ticks += 1;
            game.world.tick();
            game.run_scheduled_ticks();
            game.tick_player_use(0);
        }
        let player = &game.players[0];
        assert_eq!(player.draw.is_some(), fields[2] == "true", "{row}");
        let damage = player
            .inventory
            .main_hand()
            .integer_component("minecraft:damage", Some(0))
            .unwrap_or_default();
        assert_eq!(damage.to_string(), fields[3], "{row}");
        let state = game.world.block(POS);
        let mut text = format!("Block{{{}}}", state.block().name());
        if let Some(stage) = state.get(DUSTED) {
            text.push_str(&format!("[dusted={stage}]"));
            let BlockEntityData::Brush(brush) = &game.world.block_entity(POS).unwrap().data else {
                panic!("{row}")
            };
            let mut saved = brush.data.clone();
            saved.remove("id");
            assert_eq!(saved, probe_tag(fields[5]), "{row}");
            assert_eq!(brush.update(), Tag::compound(probe_tag(fields[6])), "{row}");
        }
        assert_eq!(text, fields[4], "{row}");
        let events = game.world.trace.as_mut().unwrap();
        let heard = events.iter().find_map(|e| {
            if let Traced::Sound(s) = e {
                Some(s.sound.name())
            } else {
                None
            }
        });
        assert_eq!(heard, sound.take(), "{row}");
        let event = events.iter().find_map(|e| {
            if let Traced::Level(l) = e
                && l.event == 3008
            {
                Some(l.data)
            } else {
                None
            }
        });
        assert_eq!(event, completion.take(), "{row}");
        events.clear();
        rows += 1;
    }
    assert_eq!(rows, 6 * 176);
    assert_eq!(drops, 4);
    game.shutdown();
}

#[test]
fn pot_breaks_match_vanilla() {
    let Some(path) = std::env::var_os("GLOWBERRY_BRUSH_TRACE") else {
        return;
    };
    let trace = std::fs::read_to_string(path).unwrap();
    let (_dir, mut game, mut packets) = fixture();
    game.world.set_block(POS, blocks::DECORATED_POT);
    for row in trace
        .lines()
        .filter(|r| r.starts_with("pending ") || r.starts_with("opened "))
    {
        let fields: Vec<_> = row.split_whitespace().collect();
        let data = probe_tag(fields[1]);
        if fields[0] == "pending" {
            game.world.set_block_entity(
                POS,
                BlockEntityData::from_nbt(Box::new(
                    data.clone().with("id", "minecraft:decorated_pot"),
                )),
            );
        } else {
            click(&mut game, ItemStack::EMPTY);
        }
        let BlockEntityData::Display(d) = &game.world.block_entity(POS).unwrap().data else {
            panic!("{row}")
        };
        assert_eq!(d.save(glowberry_nbt::Compound::new(), 0), data, "{row}");
        assert_eq!(d.update(), Tag::compound(probe_tag(fields[2])), "{row}");
    }
    game.world.set_block(POS, blocks::AIR);
    let mut clicks = trace
        .lines()
        .filter(|r| r.starts_with("pot ") || r.starts_with("particles "))
        .peekable();
    let mut cases = 0;
    for case in trace.split("break ").skip(1) {
        let tool = case.lines().next().unwrap();
        let before = game.entities.slots().count();
        game.world.set_block(POS, blocks::DECORATED_POT);
        let pot = ItemStack::from_nbt(&probe_tag(r#"{id:"minecraft:decorated_pot",count:1,components:{"minecraft:pot_decorations":{front:{id:"minecraft:archer_pottery_sherd"}}}}"#)).unwrap();
        game.place_container(POS, Some(&pot));
        for _ in 0..4 {
            let particles = clicks
                .next_if(|r| r.starts_with("particles "))
                .map(|r| storage::bytes(&r[10..]));
            let row = clicks.next().unwrap();
            let fields: Vec<_> = row.split_whitespace().collect();
            click(&mut game, item(fields[1], 2));
            let mut actual = Vec::new();
            while let Ok(body) = packets.try_recv() {
                let mut reader = glowberry_protocol::Reader::new(&body);
                if reader.varint().unwrap()
                    == glowberry_data::packets::play::clientbound::LEVEL_PARTICLES
                {
                    actual.push(reader.bytes(reader.remaining()).unwrap().to_vec());
                }
            }
            assert_eq!(actual.as_slice(), particles.as_slice(), "{row}");
            assert_eq!(
                game.players[0].inventory.main_hand().count().to_string(),
                fields[3],
                "{row}"
            );
            let BlockEntityData::Display(d) = &game.world.block_entity(POS).unwrap().data else {
                panic!("{row}")
            };
            assert_eq!(
                d.save(glowberry_nbt::Compound::new(), 0),
                probe_tag(fields[4]),
                "{row}"
            );
            assert_eq!(d.update(), Tag::compound(probe_tag(fields[5])), "{row}");
        }
        let saved = game
            .world
            .block_entity(POS)
            .unwrap()
            .data
            .save_nbt(POS, game.world.game_time());
        assert_eq!(saved.compound("item").unwrap().int("count"), Some(2));
        game.world
            .set_block_entity(POS, BlockEntityData::from_nbt(Box::new(saved)));
        if tool == "arrow" {
            game.hit_target_block(POS, [0.5, 140.5, 1.], 20, false);
        } else {
            let stack = if tool == "silk" {
                bows::tests::enchanted("iron_pickaxe", "silk_touch", 1)
            } else {
                item(tool, 1)
            };
            game.players[0].inventory.set_slot(36, stack);
            assert!(game.destroy_block(0, POS));
        }
        let drops: Vec<_> = game
            .entities
            .slots()
            .skip(before)
            .map(|s| game.entities.item(s).stack.clone())
            .collect();
        let expected: Vec<_> = case
            .lines()
            .filter_map(|line| line.strip_prefix("drop\t"))
            .map(|line| {
                crate::loot::recording::decode(&format!(
                    "drop:{}",
                    line.split_once('\t').unwrap().0
                ))
            })
            .collect();
        assert_eq!(drops.len(), expected.len(), "{tool}");
        for (actual, wanted) in drops.iter().zip(expected) {
            assert!(
                crate::inventory::same_stack(actual, &wanted),
                "{tool}: {actual:?} != {wanted:?}"
            );
        }
        cases += 1;
    }
    assert_eq!(cases, 4);
    game.shutdown();
}
