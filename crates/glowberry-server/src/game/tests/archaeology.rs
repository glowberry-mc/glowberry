use super::*;
use crate::{block_entity::BlockEntityData, game::commands::probe_tag, world::Traced};
use glowberry_data::{ItemId, block as blocks, property::DUSTED};
use glowberry_nbt::Tag;
use glowberry_protocol::packets::block::BlockHit;

const POS: BlockPos = BlockPos::new(0, 140, 0);

fn fixture() -> (TestWorld, Game, OutboundReceiver) {
    let (dir, mut game, packets) = joined_game();
    crate::game::commands::console(&mut game, "gamerule spawn_mobs false");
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
    let (_dir, mut game, mut packets) = fixture();
    game.players[0].chunks.sent.insert(ChunkPos::of_block(POS));
    let mut preview = None;
    let mut previews = 0;
    let mut sound = None;
    let mut completion = None;
    let mut rows = 0;
    let mut drops = 0;
    for row in trace.lines().take_while(|r| !r.starts_with("pending ")) {
        let fields: Vec<_> = row.split_whitespace().collect();
        let plot = fields[0];
        match plot {
            "preview" => {
                // The initial setblock may flush before or after use starts.
                if fields[1] != "{}" {
                    assert!(preview.replace(probe_tag(fields[1])).is_none());
                }
                continue;
            }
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
            let data = probe_tag(fields[5]).with("id", block::brushable::ID);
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
            game.send_block_changes();
            let mut updates = std::iter::from_fn(|| packets.try_recv().ok()).filter(|body| {
                glowberry_protocol::Reader::new(body).varint().unwrap()
                    == glowberry_data::packets::play::clientbound::BLOCK_ENTITY_DATA
            });
            let expected = preview.take().map(|tag| {
                previews += 1;
                let BlockEntityData::Brush(brush) = &game.world.block_entity(POS).unwrap().data
                else {
                    panic!("{row}")
                };
                assert_eq!(brush.update(), Tag::compound(tag), "{row}");
                game.block_entity_packet(POS).unwrap()
            });
            assert_eq!(updates.next(), expected, "{row}");
            assert!(updates.next().is_none(), "{row}");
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
    assert_eq!(previews, 30);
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
            game.hit_target_block(
                (POS, glowberry_data::property::Direction::North),
                [0.5, 140.5, 1.],
                20,
                false,
                (
                    crate::block::ProjectileKind::Arrow,
                    crate::entity::arrow::NAME,
                    0,
                ),
            );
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

#[test]
fn archaeology_seeds_match_vanilla() {
    let Some(path) = std::env::var_os("GLOWBERRY_BRUSH_EXTRA") else {
        return;
    };
    let trace = std::fs::read_to_string(path).unwrap();
    let (_dir, mut game, _packets) = fixture();
    let mut checked = 0;
    for plot in trace.split("seed ").skip(1) {
        let (table, seed) = plot.lines().next().unwrap().split_once(' ').unwrap();
        let drop = plot.lines().find_map(|s| s.strip_prefix("drop\t")).unwrap();
        let wanted =
            crate::loot::recording::decode(&format!("drop:{}", drop.split_once('\t').unwrap().0));
        let got = crate::loot::single_stack(
            &mut game.world,
            &format!("minecraft:archaeology/{table}"),
            seed.parse().unwrap(),
            0.,
            None,
        )
        .unwrap();
        assert!(
            crate::inventory::same_stack(&got, &wanted),
            "{table} {seed}: {got:?} != {wanted:?}"
        );
        checked += 1;
    }
    assert_eq!(checked, 48);
    game.shutdown();
}

#[test]
fn brush_interruptions_match_vanilla() {
    let Some(path) = std::env::var_os("GLOWBERRY_BRUSH_EXTRA") else {
        return;
    };
    let trace = std::fs::read_to_string(path).unwrap();
    let mut lines = trace
        .lines()
        .filter(|s| {
            matches!(
                s.split_whitespace().next(),
                Some("blockpre" | "blocked" | "fallpre" | "fall" | "two" | "distance" | "dist")
            )
        })
        .peekable();
    for plot in ["blockpre", "fallpre", "fallpre", "two", "distance"] {
        let (_dir, mut game, _packets) = fixture();
        let (state, loot) = if plot == "distance" {
            (
                blocks::SUSPICIOUS_GRAVEL,
                "{LootTable:'minecraft:archaeology/trail_ruins_common',LootTableSeed:5L}",
            )
        } else {
            (
                blocks::SUSPICIOUS_SAND,
                "{LootTable:'minecraft:archaeology/ocean_ruin_warm',LootTableSeed:42L}",
            )
        };
        game.world.set_block(POS, state);
        game.world.set_block_entity(
            POS,
            BlockEntityData::from_nbt(Box::new(probe_tag(loot).with("id", block::brushable::ID))),
        );
        let _second = (plot == "two").then(|| {
            let packets = join_reader(&mut game, 2, "Bob");
            let p = &mut game.players[1];
            p.position = [3.5, 140., 0.5];
            p.yaw = 90.;
            p.pitch = 20.;
            p.awaiting_teleport = None;
            p.game_mode = GameMode::Survival;
            p.inventory.set_slot(36, item("brush", 1));
            packets
        });
        click(&mut game, item("brush", 1));
        let mut ticks = 0;
        while let Some(&row) = lines.peek() {
            let f: Vec<_> = row.split_whitespace().collect();
            if ticks > 0 && f[0] == "fallpre" && f[1] == "1" {
                break;
            }
            if f[0] != plot
                && !matches!(
                    (plot, f[0]),
                    ("blockpre", "blocked") | ("fallpre", "fall") | ("distance", "dist")
                )
            {
                break;
            }
            lines.next();
            match (f[0], f[1]) {
                ("distance", _) => {
                    game.players[0].position[2] = f[1][2..].parse().unwrap();
                    game.players[0].pitch = f[2][6..].parse().unwrap();
                    continue;
                }
                ("blocked", "1") => {
                    game.summon(
                        "minecraft:cow",
                        [0.5, 140., 2.],
                        probe_tag("{NoAI:1b,NoGravity:1b}"),
                    )
                    .unwrap();
                }
                ("fall", "1") => {
                    let mut level = blocks!(game);
                    level.set_block(
                        BlockPos::new(0, 139, 0),
                        blocks::AIR,
                        crate::block::flags::DEFAULT,
                    );
                    let effects = level.effects;
                    game.apply_effects(effects);
                }
                ("two", _) if ticks == 3 => game.start_brush(1, Hand::Main, 36),
                _ => {}
            }
            ticks += 1;
            game.ticks += 1;
            game.world.tick();
            game.run_scheduled_ticks();
            for i in 0..game.players.len() {
                game.tick_player_use(i);
                assert_eq!(game.players[i].draw.is_some(), f[2 + i] == "true", "{row}");
            }
            let block = game.world.block(POS);
            if f[4] == "Block{minecraft:air}" {
                assert_eq!(block, blocks::AIR);
            } else {
                assert_eq!(
                    format!(
                        "Block{{{}}}[dusted={}]",
                        block.block().name(),
                        block.get(DUSTED).unwrap()
                    ),
                    f[4],
                    "{row}"
                );
                let BlockEntityData::Brush(b) = &game.world.block_entity(POS).unwrap().data else {
                    panic!("{row}")
                };
                assert_eq!(b.update(), Tag::compound(probe_tag(f[7])), "{row}");
            }
            let mut falling = game
                .entities
                .all_slots()
                .filter(|s| s.pool() == crate::entity::FALLING_BLOCKS);
            assert_eq!(
                falling
                    .next()
                    .map(|s| game.entities.falling_block(s).block_entity.is_none()),
                (f[6] == "falling=1").then_some(true),
                "{row}"
            );
            assert!(falling.next().is_none());
        }
        assert!(ticks > 0, "{plot}");
        game.shutdown();
    }
    assert!(lines.next().is_none());
}

#[test]
fn a_saved_empty_sherd_list_is_omitted_on_load() {
    let pot = BlockEntityData::from_nbt(Box::new(probe_tag(
        "{id:'minecraft:decorated_pot',sherds:{}}",
    )));
    assert!(!pot.save_nbt(POS, 0).contains("sherds"));
}

#[test]
fn intact_pots_keep_their_sides_and_spill_their_contents() {
    use crate::game::commands::console;
    let (_dir, mut game, _packets) = fixture();
    for sides in ["{}", "{front:{id:'minecraft:archer_pottery_sherd'}}"] {
        let expected = ItemStack::from_nbt(&probe_tag(&format!(
            "{{id:decorated_pot,components:{{'minecraft:pot_decorations':{sides}}}}}"
        )))
        .unwrap();
        for cause in ["hand", "silk", "tnt", "piston"] {
            console(
                &mut game,
                &format!(
                    "setblock 0 140 0 decorated_pot{{sherds:{sides},item:{{id:diamond,count:3}}}}"
                ),
            );
            game.players[0].position = [0.5, 140., 3.5];
            match cause {
                "piston" => {
                    console(&mut game, "setblock -1 140 0 piston[facing=east]");
                    console(&mut game, "setblock -2 140 0 redstone_block");
                    game.run_block_events();
                }
                "tnt" => {
                    game.players[0].position = [0.5, 140., 15.];
                    game.explode(explosion::Explosion {
                        centre: [0.5, 140., 1.5],
                        power: 4.,
                        fire: false,
                        interaction: explosion::Interaction::Tnt,
                        source: None,
                    });
                }
                _ => {
                    let tool = if cause == "silk" {
                        bows::tests::enchanted("iron_pickaxe", "silk_touch", 1)
                    } else {
                        ItemStack::EMPTY
                    };
                    game.players[0].inventory.set_slot(36, tool);
                    assert!(game.destroy_block(0, POS));
                }
            }
            let drops: Vec<_> = game
                .entities
                .slots()
                .filter(|slot| slot.pool() == crate::entity::ITEMS)
                .map(|slot| &game.entities.item(slot).stack)
                .collect();
            for wanted in [&expected, &item("diamond", 3)] {
                let found = drops
                    .iter()
                    .filter(|s| crate::inventory::same_stack(s, wanted));
                assert_eq!(found.count(), 1, "{cause} {sides}: {drops:?}");
            }
            game.discard_entities_for_trace();
            console(&mut game, "fill -2 140 0 0 140 0 air strict");
        }
    }
    game.shutdown();
}

#[test]
fn only_the_skull_blast_breaks_a_pot_with_projectile_breaking_off() {
    let (_dir, mut game, _packets) = fixture();
    game.players[0].position = [8., 140., 8.];
    crate::game::commands::console(&mut game, "gamerule projectiles_can_break_blocks false");
    for (shot, expected) in [
        ("minecraft:wither_skull", blocks::AIR),
        ("minecraft:dragon_fireball", blocks::DECORATED_POT),
        ("minecraft:breeze_wind_charge", blocks::DECORATED_POT),
    ] {
        game.world.set_block(POS, blocks::DECORATED_POT);
        game.summon(shot, [0.5, 140.5, 2.5], probe_tag("{Motion:[0d,0d,-1.5d]}"))
            .unwrap();
        advance_shot(&mut game);
        assert_eq!(game.world.block(POS), expected, "{shot}");
        game.discard_entities_for_trace();
    }
    game.shutdown();
}

fn advance_shot(game: &mut Game) {
    for _ in 0..6 {
        game.ticks += 1;
        game.world.tick();
        game.run_scheduled_ticks();
        game.tick_entities();
        game.sweep_entities();
    }
}

#[test]
fn pot_projectiles_match_vanilla() {
    use glowberry_anvil::{RuleValue, gamerules::find_rule};
    let Some(path) = std::env::var_os("GLOWBERRY_POT_TRACE") else {
        return;
    };
    let trace = std::fs::read_to_string(path).unwrap();
    let (_dir, mut game, _packets) = fixture();
    game.players[0].position = [8., 140., 8.];
    let mut shots = std::collections::BTreeSet::new();
    for row in trace
        .lines()
        .filter(|r| r.starts_with("proj ") || r.starts_with("mob ") || r.starts_with("owner "))
    {
        let fields: Vec<_> = row.split_whitespace().collect();
        let kind = match fields[0] {
            "mob" => "small_fireball",
            "owner" => "snowball",
            _ => fields[2],
        };
        let enabled = fields[1] != "rule=false";
        assert!(shots.insert((fields[0], fields[1], kind)), "{row}");
        game.world.set_game_rule(
            find_rule("projectiles_can_break_blocks").unwrap(),
            RuleValue::Bool(enabled),
        );
        game.world.set_game_rule(
            find_rule("mob_griefing").unwrap(),
            RuleValue::Bool(fields[0] == "proj" || fields[1] == "true"),
        );
        game.world.set_block(POS, blocks::AIR);
        game.world.set_block(POS, blocks::DECORATED_POT);
        // Suppress the ghast blast so only the direct impact can break the pot.
        let nbt = probe_tag("{Motion:[0d,0d,-1.5d],ExplosionPower:0b}");
        let slot = game
            .summon(&format!("minecraft:{kind}"), [0.5, 140.5, 2.5], nbt)
            .unwrap_or_else(|_| panic!("{row}"));
        if fields[0] == "owner" {
            game.players[0].game_mode = if fields[1] == "adventure" {
                GameMode::Adventure
            } else {
                GameMode::Survival
            };
            game.entities.fireball_mut(slot).owner = game.players[0].uuid.as_u128();
        } else if fields[0] == "mob" {
            let owner = game
                .summon("minecraft:blaze", [0.5, 140., 5.], probe_tag("{NoAI:1b}"))
                .unwrap();
            game.entities.fireball_mut(slot).owner = game.entities.mob(owner).uuid.as_u128();
        }
        advance_shot(&mut game);
        assert_eq!(
            game.world.block(POS).block(),
            if row.ends_with("Block{minecraft:air}") {
                blocks::AIR
            } else {
                blocks::DECORATED_POT
            }
            .block(),
            "{row}"
        );
        game.discard_entities_for_trace();
    }
    for ty in crate::entity::projectile::TYPES {
        for rule in ["rule=true", "rule=false"] {
            assert!(
                shots.remove(&("proj", rule, ty.name.trim_start_matches("minecraft:"))),
                "{} {rule}",
                ty.name
            );
        }
    }
    assert_eq!(shots.len(), 4);
    game.shutdown();
}

#[test]
fn pot_components_and_blast_match_vanilla() {
    let Some(path) = std::env::var_os("GLOWBERRY_POT_TRACE") else {
        return;
    };
    let trace = std::fs::read_to_string(path).unwrap();
    let line = |prefix: &str| trace.lines().find_map(|r| r.strip_prefix(prefix)).unwrap();
    let (_dir, mut game, _packets) = fixture();
    let pot = crate::loot::recording::decode(&format!(
        "drop:{}",
        line("placeitem\t").split_once('\t').unwrap().0
    ));
    game.world.set_block(POS, blocks::DECORATED_POT);
    game.place_container(POS, Some(&pot));
    let saved = |game: &Game| {
        let BlockEntityData::Display(d) = &game.world.block_entity(POS).unwrap().data else {
            panic!()
        };
        d.save(glowberry_nbt::Compound::new(), 0)
    };
    assert_eq!(
        saved(&game),
        probe_tag(line("placed ").split_whitespace().last().unwrap())
    );
    game.players[0].position = [0.5, 140., 15.];
    game.explode(explosion::Explosion {
        centre: [0.5, 140., 1.5],
        power: 4.,
        fire: false,
        interaction: explosion::Interaction::Tnt,
        source: None,
    });
    assert_eq!(line("exploded "), "Block{minecraft:air}");
    assert_eq!(game.world.block(POS), blocks::AIR);
    let mut drops: Vec<_> = game
        .entities
        .slots()
        .map(|s| &game.entities.item(s).stack)
        .collect();
    for drop in trace.lines().filter_map(|r| r.strip_prefix("blastdrop\t")) {
        let expected =
            crate::loot::recording::decode(&format!("drop:{}", drop.split_once('\t').unwrap().0));
        let index = drops
            .iter()
            .position(|s| crate::inventory::same_stack(s, &expected))
            .unwrap_or_else(|| panic!("missing {drop} in {drops:?}"));
        drops.swap_remove(index);
    }
    assert!(drops.is_empty());
    let (comparator, tag) = line("lootpot comparator ").split_once(' ').unwrap();
    let data = probe_tag(tag);
    game.world.set_block(POS, blocks::DECORATED_POT);
    game.world.set_block_entity(
        POS,
        BlockEntityData::from_nbt(Box::new(data.clone().with("id", "minecraft:decorated_pot"))),
    );
    let at = BlockPos::new(1, 140, 0);
    game.world
        .set_block(BlockPos::new(1, 139, 0), blocks::STONE);
    let mut level = blocks!(game);
    level.set_block(
        at,
        blocks::COMPARATOR.with_str("facing", "west").unwrap(),
        crate::block::flags::DEFAULT,
    );
    let effects = level.effects;
    game.apply_effects(effects);
    for _ in 0..4 {
        game.world.tick();
        game.run_scheduled_ticks();
    }
    assert_eq!(
        game.world.block(at).get(glowberry_data::property::POWERED),
        Some(comparator.contains("powered=true"))
    );
    assert_eq!(saved(&game), data);
    game.shutdown();
}

#[test]
fn pot_projectile_drops_match_vanilla() {
    use glowberry_anvil::{RuleValue, gamerules::find_rule};

    let Some(path) = std::env::var_os("GLOWBERRY_POT_DROPS_TRACE") else {
        return;
    };
    let trace = std::fs::read_to_string(path).unwrap();
    let (_dir, mut game, mut packets) = fixture();
    game.players[0].position = [6.5, 140., 0.5];
    game.players[0].chunks.sent.insert(ChunkPos::of_block(POS));

    let filled_nbt = probe_tag(
        "{id:\"minecraft:decorated_pot\",sherds:{front:{id:\"minecraft:archer_pottery_sherd\"},back:{id:\"minecraft:angler_pottery_sherd\"}},item:{id:\"minecraft:diamond\",count:3}}",
    );
    let bricks_nbt = probe_tag(
        "{id:\"minecraft:decorated_pot\",sherds:{back:{id:\"minecraft:brick\"},left:{id:\"minecraft:brick\"},right:{id:\"minecraft:brick\"},front:{id:\"minecraft:brick\"}},item:{id:\"minecraft:diamond\",count:3}}",
    );
    let mixed_nbt = probe_tag(
        "{id:\"minecraft:decorated_pot\",sherds:{back:{id:\"minecraft:angler_pottery_sherd\"},left:{id:\"minecraft:brick\"},right:{id:\"minecraft:brick\"},front:{id:\"minecraft:archer_pottery_sherd\"}},item:{id:\"minecraft:diamond\",count:3}}",
    );

    let place_plain_pot = |game: &mut Game| {
        let saved_pos = game.players[0].position;
        let saved_mode = game.players[0].game_mode;
        game.players[0].position = [0.5, 140., 3.5];
        game.players[0].game_mode = GameMode::Survival;
        game.players[0]
            .inventory
            .set_slot(36, item("decorated_pot", 1));
        game.use_item_on(
            0,
            UseItemOn {
                hand: Hand::Main,
                sequence: 1,
                hit: BlockHit {
                    pos: BlockPos::new(0, 139, 0),
                    face: Direction::Up,
                    cursor: [0.5, 1., 0.5],
                    inside: false,
                    world_border: false,
                },
            },
        );
        game.players[0].position = saved_pos;
        game.players[0].game_mode = saved_mode;
        assert_eq!(game.world.block(POS).block(), blocks::DECORATED_POT.block());
    };

    let collect_drops = |game: &Game| {
        let mut actual: Vec<(i32, ItemStack)> = Vec::new();
        for s in game.entities.slots() {
            if s.pool() == crate::entity::ITEMS {
                let stack = &game.entities.item(s).stack;
                if let Some((total, _)) = actual
                    .iter_mut()
                    .find(|(_, kind)| crate::inventory::same_kind(kind, stack))
                {
                    *total += stack.count();
                } else {
                    actual.push((stack.count(), stack.clone()));
                }
            }
        }
        actual
    };

    let assert_drops = |label: &str, game: &Game, expected: &[(i32, ItemStack)]| {
        let actual = collect_drops(game);
        assert_eq!(
            actual.len(),
            expected.len(),
            "drop kinds mismatch for {label}: actual={actual:?} expected={expected:?}"
        );
        for (wanted_count, wanted_stack) in expected {
            let found = actual
                .iter()
                .find(|(_, kind)| crate::inventory::same_kind(kind, wanted_stack));
            assert!(
                found.is_some_and(|(count, _)| *count == *wanted_count),
                "drop mismatch for {label}: wanted {wanted_count}x {wanted_stack:?}, actual={actual:?}"
            );
        }
    };

    let mut lines = trace.lines().peekable();
    let mut checked = 0;
    let mut saw_setblock_nbt = false;
    let mut saw_setblock_pickaxe = false;
    let mut saw_setblock_hand = false;
    let mut saw_placed_nbt = false;
    while let Some(header) = lines.next() {
        let Some(label) = header.strip_prefix("shot ") else {
            if let Some(expected_nbt) = header.strip_prefix("setblock_plain_nbt ") {
                game.world.set_block(POS, blocks::AIR);
                game.discard_entities_for_trace();
                game.world.set_block(POS, blocks::DECORATED_POT);
                let BlockEntityData::Display(d) = &game.world.block_entity(POS).unwrap().data
                else {
                    panic!("missing decorated pot block entity");
                };
                assert_eq!(
                    d.save(glowberry_nbt::Compound::new(), 0),
                    probe_tag(expected_nbt),
                    "setblock_plain_nbt"
                );
                saw_setblock_nbt = true;
            } else if header == "setblock_plain_pickaxe" || header == "setblock_plain_hand" {
                let mut expected_drops: Vec<(i32, ItemStack)> = Vec::new();
                while let Some(&next) = lines.peek() {
                    let Some(rest) = next.strip_prefix("drop\t") else {
                        break;
                    };
                    lines.next();
                    let mut parts = rest.split('\t');
                    let count: i32 = parts.next().unwrap().parse().unwrap();
                    let hex = parts.next().unwrap();
                    let stack = crate::loot::recording::decode(&format!("drop:{hex}"));
                    expected_drops.push((count, stack));
                }
                game.world.set_block(POS, blocks::AIR);
                game.discard_entities_for_trace();
                game.world.set_block(POS, blocks::DECORATED_POT);
                let saved_pos = game.players[0].position;
                let saved_mode = game.players[0].game_mode;
                game.players[0].position = [0.5, 140., 3.5];
                game.players[0].game_mode = GameMode::Survival;
                let held = if header == "setblock_plain_pickaxe" {
                    item("iron_pickaxe", 1)
                } else {
                    ItemStack::EMPTY
                };
                game.players[0].inventory.set_slot(36, held);
                assert!(game.destroy_block(0, POS), "{header}");
                game.players[0].position = saved_pos;
                game.players[0].game_mode = saved_mode;
                assert_eq!(game.world.block(POS), blocks::AIR, "{header}");
                assert_drops(header, &game, &expected_drops);
                if header == "setblock_plain_pickaxe" {
                    saw_setblock_pickaxe = true;
                } else {
                    saw_setblock_hand = true;
                }
                game.discard_entities_for_trace();
            } else if let Some(expected_nbt) = header.strip_prefix("placed_plain_nbt ") {
                game.world.set_block(POS, blocks::AIR);
                game.discard_entities_for_trace();
                place_plain_pot(&mut game);
                let BlockEntityData::Display(d) = &game.world.block_entity(POS).unwrap().data
                else {
                    panic!("missing decorated pot block entity");
                };
                assert_eq!(
                    d.save(glowberry_nbt::Compound::new(), 0),
                    probe_tag(expected_nbt),
                    "placed_plain_nbt"
                );
                saw_placed_nbt = true;
            }
            continue;
        };

        let mut expected_events: Vec<(i32, i32)> = Vec::new();
        let mut expected_state = None;
        let mut expected_drops: Vec<(i32, ItemStack)> = Vec::new();
        while let Some(&next) = lines.peek() {
            if next.starts_with("shot ")
                || next.starts_with("setblock_plain_")
                || next.starts_with("placed_plain_")
            {
                break;
            }
            let row = lines.next().unwrap();
            if let Some(rest) = row.strip_prefix("witness ") {
                let mut parts = rest.split_whitespace();
                let kind: i32 = parts.next().unwrap().parse().unwrap();
                let data: i32 = parts.next().unwrap().parse().unwrap();
                if kind == glowberry_protocol::packets::block::LevelEvent::DESTROY_BLOCK {
                    expected_events.push((kind, data));
                }
            } else if let Some(rest) = row.strip_prefix("state ") {
                expected_state = Some(rest);
            } else if let Some(rest) = row.strip_prefix("drop\t") {
                let mut parts = rest.split('\t');
                let count: i32 = parts.next().unwrap().parse().unwrap();
                let hex = parts.next().unwrap();
                let stack = crate::loot::recording::decode(&format!("drop:{hex}"));
                expected_drops.push((count, stack));
            }
        }
        let expected_state = expected_state.unwrap_or_else(|| panic!("missing state for {label}"));

        let fields: Vec<_> = label.split_whitespace().collect();
        let kind = *fields.last().unwrap();

        let (proj_rule, mob_rule) = match fields[0] {
            "filled" | "plain" | "bricks" | "mixed" => (fields[1] != "rule=false", true),
            "mob" => (true, fields[1] == "grief=true"),
            "owner" => (true, false),
            "placed_plain" => (true, true),
            other => panic!("unexpected shot kind {other} in {label}"),
        };
        game.world.set_game_rule(
            find_rule("projectiles_can_break_blocks").unwrap(),
            RuleValue::Bool(proj_rule),
        );
        game.world.set_game_rule(
            find_rule("mob_griefing").unwrap(),
            RuleValue::Bool(mob_rule),
        );

        game.world.set_block(POS, blocks::AIR);
        game.discard_entities_for_trace();
        match fields[0] {
            "filled" | "mob" | "owner" => {
                game.world.set_block(POS, blocks::DECORATED_POT);
                game.world
                    .set_block_entity(POS, BlockEntityData::from_nbt(Box::new(filled_nbt.clone())));
            }
            "plain" => {
                game.world.set_block(POS, blocks::DECORATED_POT);
            }
            "bricks" => {
                game.world.set_block(POS, blocks::DECORATED_POT);
                game.world
                    .set_block_entity(POS, BlockEntityData::from_nbt(Box::new(bricks_nbt.clone())));
            }
            "mixed" => {
                game.world.set_block(POS, blocks::DECORATED_POT);
                game.world
                    .set_block_entity(POS, BlockEntityData::from_nbt(Box::new(mixed_nbt.clone())));
            }
            "placed_plain" => {
                place_plain_pot(&mut game);
            }
            _ => unreachable!(),
        }
        while packets.try_recv().is_ok() {}

        let nbt = probe_tag("{Motion:[0d,0d,-1.5d],ExplosionPower:0b}");
        let slot = game
            .summon(&format!("minecraft:{kind}"), [0.5, 140.5, 2.5], nbt)
            .unwrap_or_else(|_| panic!("summon failed for {label}"));
        let owner_uuid = if fields[0] == "owner" {
            game.players[0].game_mode = if fields[1] == "adventure" {
                GameMode::Adventure
            } else {
                GameMode::Survival
            };
            Some(game.players[0].uuid.as_u128())
        } else if fields[0] == "mob" {
            let mob = game
                .summon(
                    &format!("minecraft:{}", fields[2]),
                    [0.5, 140., 8.5],
                    probe_tag("{NoAI:1b}"),
                )
                .unwrap();
            Some(game.entities.mob(mob).uuid.as_u128())
        } else {
            None
        };
        if let Some(uuid) = owner_uuid {
            if matches!(kind, "arrow" | "spectral_arrow" | "trident") {
                game.entities.arrow_mut(slot).owner = uuid;
            } else {
                game.entities.fireball_mut(slot).owner = uuid;
            }
        }

        advance_shot(&mut game);

        let actual_state = game.world.block(POS).block();
        let wanted_state = if expected_state == "Block{minecraft:air}" {
            blocks::AIR
        } else {
            blocks::DECORATED_POT
        }
        .block();
        assert_eq!(
            actual_state, wanted_state,
            "block state mismatch for {label}"
        );

        let mut actual_events = Vec::new();
        while let Ok(body) = packets.try_recv() {
            let mut reader = glowberry_protocol::Reader::new(&body);
            if reader.varint().unwrap() == glowberry_data::packets::play::clientbound::LEVEL_EVENT {
                let kind = i32::from_be_bytes(reader.bytes(4).unwrap().try_into().unwrap());
                let _pos = reader.i64().unwrap();
                let data = i32::from_be_bytes(reader.bytes(4).unwrap().try_into().unwrap());
                if kind == glowberry_protocol::packets::block::LevelEvent::DESTROY_BLOCK {
                    actual_events.push((kind, data));
                }
            }
        }
        assert_eq!(
            actual_events, expected_events,
            "level events mismatch for {label}"
        );

        assert_drops(label, &game, &expected_drops);

        game.discard_entities_for_trace();
        checked += 1;
    }
    assert!(saw_setblock_nbt, "missing setblock_plain_nbt");
    assert!(saw_setblock_pickaxe, "missing setblock_plain_pickaxe");
    assert!(saw_setblock_hand, "missing setblock_plain_hand");
    assert!(saw_placed_nbt, "missing placed_plain_nbt");
    assert!(checked >= 40, "expected >=40 shots, checked {checked}");
    game.shutdown();
}
