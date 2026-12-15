use super::*;
use crate::{
    entity::mob::test_type,
    game::entity_chunks::tests::{TestWorld, join_probe, load, open_game},
    inventory::HOTBAR,
    net::OutboundReceiver,
};
use glowberry_anvil::gamerules::{RuleValue, find_rule};
use glowberry_data::{ItemId, packets::play::clientbound as ids};
use glowberry_protocol::Reader;

const AT: [f64; 3] = [8.5, 80., 8.5];

fn reload(game: &mut Game, slot: Slot) -> Compound {
    let tag = game.entities.snapshot(slot).unwrap().into_nbt().unwrap();
    let StoredEntity::Mob(mut mob) = StoredEntity::read_counting(
        tag.clone(),
        game.world.mob_registry(),
        &mut Default::default(),
    )
    .unwrap() else {
        panic!()
    };
    mob.id = game.entities.mob(slot).id;
    *game.entities.mob_mut(slot) = mob;
    tag
}

fn events(rx: &mut OutboundReceiver) -> String {
    let mut events = Vec::new();
    while let Ok(body) = rx.try_recv() {
        let mut reader = Reader::new(&body);
        match reader.varint().unwrap() {
            kind @ (ids::SOUND_ENTITY | ids::SOUND) => {
                let id = SoundEventId((reader.varint().unwrap() - 1) as u16);
                let name = id.name().trim_start_matches("minecraft:");
                if kind == ids::SOUND_ENTITY {
                    let source = match reader.varint().unwrap() {
                        7 => "PLAYERS",
                        Sound::BLOCKS => "BLOCKS",
                        other => panic!("unexpected sound source {other}"),
                    };
                    events.push(format!("attached:{name}:{source}"));
                } else {
                    events.push(name.to_owned());
                }
            }
            ids::LEVEL_PARTICLES => {
                use std::fmt::Write;
                let mut event = String::from("particles:");
                for byte in reader.bytes(reader.remaining()).unwrap() {
                    write!(event, "{byte:02x}").unwrap();
                }
                events.push(event);
            }
            _ => {}
        }
    }
    if events.is_empty() {
        "-".into()
    } else {
        events.join("/")
    }
}

fn drops(game: &Game) -> Vec<&'static str> {
    (0..game.entities.len())
        .map(|i| game.entities.at(i))
        .filter(|s| s.pool() == ITEMS)
        .map(|s| game.entities.item(s).stack.item().name())
        .collect()
}

fn interact(game: &mut Game, slot: Slot, rx: &mut [OutboundReceiver; 2], row: &[&str]) {
    let id = game.entities.mob(slot).id;
    game.players[0].tracking.insert(id);
    game.players[0].inventory.set_slot(
        HOTBAR.start,
        ItemStack::new(ItemId::from_name(row[2]).unwrap(), 1, None),
    );
    for channel in &mut *rx {
        events(channel);
    }
    game.interact_mob(0, id, Hand::Main);
    let stack = game.players[0].inventory.main_hand();
    assert_eq!(
        if stack.is_empty() {
            "-"
        } else {
            stack.item().name()
        },
        row[3],
        "{row:?}"
    );
    assert_eq!(stack.count(), row[4].parse::<i32>().unwrap());
    assert_eq!(
        stack.integer_component("minecraft:damage", Some(0)),
        row[5].parse().ok()
    );
    let mob = game.entities.mob(slot);
    if row[1].starts_with("sheep") {
        assert_eq!(mob.state[0] & 15, row[6].parse::<u8>().unwrap());
        assert_eq!(vanilla::sheared(mob), row[7] == "true");
    }
    assert_eq!(mob.age, row[8].parse::<i32>().unwrap());
    if row[9] != "-" {
        assert!(mob.health <= 0.);
        assert!(
            game.entities
                .mob_slots()
                .any(|s| game.entities.mob(s).ty.translation == row[9])
        );
    }
    let items = drops(game);
    if let Some((name, count)) = row[10].rsplit_once(':') {
        if row[1].starts_with("bogged") {
            // Each mushroom rolls its own colour.
            assert!(items.iter().all(|item| matches!(
                *item,
                "minecraft:red_mushroom" | "minecraft:brown_mushroom"
            )));
        } else {
            assert!(items.iter().all(|item| *item == name));
        }
        if name.ends_with("_wool") {
            assert!((1..=3).contains(&items.len()));
        } else {
            assert_eq!(items.len(), count.parse::<usize>().unwrap());
        }
    } else {
        assert!(items.is_empty());
    }
    for (channel, expected) in rx.iter_mut().zip(&row[11..]) {
        assert_eq!(events(channel), *expected, "{row:?}");
    }
}

fn check_height(game: &mut Game, expected: &str) {
    assert!(!drops(game).is_empty());
    for slot in (0..game.entities.len())
        .map(|i| game.entities.at(i))
        .filter(|s| s.pool() == ITEMS)
    {
        assert_eq!(
            format!("{:.5}", game.entities.item(slot).pos[1] - AT[1]),
            expected
        );
    }
    game.entities.remove_where(|_, s| s.pool() == ITEMS);
}

fn grazing(game: &mut Game, row: &[&str]) {
    let feet = block_at(AT);
    let floor = BlockPos::new(8, 79, 8);
    game.world.set_game_rule(
        find_rule("mob_griefing").unwrap(),
        RuleValue::Bool(row[1] == "true"),
    );
    game.world.set_block(floor, block::GRASS_BLOCK);
    game.world.set_block(
        feet,
        glowberry_data::BlockId::from_name(&format!("minecraft:{}", row[2]))
            .unwrap()
            .default_state(),
    );
    let slot = game
        .summon(
            "minecraft:sheep",
            AT,
            Compound::new()
                .with("Age", -24000_i32)
                .with("Sheared", true),
        )
        .unwrap();
    let mut ticks = 0;
    while vanilla::sheared(game.entities.mob(slot)) && ticks < 3000 {
        game.graze(slot, false);
        let mob = game.entities.mob_mut(slot);
        mob.advance_life(&mut game.rng, &mut Default::default());
        mob.ticks += 1;
        ticks += 1;
    }
    assert!(!vanilla::sheared(game.entities.mob(slot)));
    assert_eq!(
        game.entities.mob(slot).age - ticks,
        row[4].parse::<i32>().unwrap() - row[3].parse::<i32>().unwrap()
    );
    for (pos, expected) in [(feet, row[5]), (floor, row[6])] {
        assert_eq!(
            format!("Block{{{}}}", game.world.block(pos).block().name()),
            expected
        );
    }
}

#[test]
fn farm_animals_match_vanilla() {
    let Some(path) = std::env::var_os("GLOWBERRY_FARM_ANIMALS") else {
        return;
    };
    let dir = TestWorld(std::env::temp_dir().join(uuid::Uuid::new_v4().to_string()));
    let mut game = open_game(&dir.0);
    load(&mut game, ChunkPos { x: 0, z: 0 });
    let mut rx = [
        join_probe(&mut game, [8.5, 80., 10.5]),
        join_probe(&mut game, [8.5, 80., 12.5]),
    ];
    game.set_game_mode(0, GameMode::Survival);
    game.rng = crate::rng::Rng::seeded(42);
    let mut previous = "";
    let mut current = None;
    let mut mixes = 0;
    let mut flowers = 0;
    let trace = std::fs::read_to_string(path).unwrap();
    let mut sheep = Mob::new(test_type("minecraft:sheep"), 1, AT);
    let mut mate = sheep.clone();
    let mut child = sheep.clone();
    let mut bolts = 0;
    for line in trace.lines() {
        let row: Vec<_> = line.split_whitespace().collect();
        match row[0] {
            "use" => {
                if previous != row[1] {
                    game.entities.remove_where(|_, _| true);
                    previous = row[1];
                    let (kind, fields) = previous.split_once('{').unwrap();
                    let mut nbt = Compound::new();
                    if fields.contains("brown") {
                        nbt.insert("Type", "brown");
                    }
                    if fields.contains("Age") {
                        nbt.insert("Age", -24000_i32);
                    }
                    current = game.summon(&format!("minecraft:{kind}"), AT, nbt).ok();
                }
                interact(&mut game, current.unwrap(), &mut rx, &row);
            }
            "used" => {
                let item = ItemId::from_name(row[1]).unwrap();
                assert_eq!(
                    game.players[0]
                        .statistics
                        .get(glowberry_data::stat_type::USED, item.0),
                    row[2].parse::<i32>().unwrap(),
                    "{line}"
                );
            }
            "filled" => assert_eq!(game.players[0].progress.filled_bucket, row[1] == "true"),
            "height" => check_height(&mut game, row[1]),
            "creative" => {
                if row[2] == "1" {
                    game.entities.remove_where(|_, _| true);
                    game.set_game_mode(0, GameMode::Creative);
                    let slot = game.summon(storm::MOOSHROOM, AT, Compound::new()).unwrap();
                    current = Some(slot);
                    let id = game.entities.mob(slot).id;
                    game.players[0].tracking.insert(id);
                    game.players[0].inventory.set_slot(
                        HOTBAR.start,
                        ItemStack::new(ItemId::from_name(row[1]).unwrap(), 1, None),
                    );
                }
                let id = game.entities.mob(current.unwrap()).id;
                game.interact_mob(0, id, Hand::Main);
                let inventory = &game.players[0].inventory;
                assert_eq!(inventory.main_hand().item().name(), row[1]);
                let count = HOTBAR
                    .chain(crate::inventory::MAIN)
                    .map(|i| inventory.slot(i))
                    .filter(|s| s.item().name() == row[3])
                    .map(ItemStack::count)
                    .sum::<i32>();
                assert_eq!(count, row[4].parse::<i32>().unwrap(), "{line}");
            }
            "dispenser" => {
                game.set_game_mode(0, GameMode::Survival);
                game.entities.remove_where(|_, _| true);
                game.summon(storm::MOOSHROOM, AT, Compound::new()).unwrap();
                game.players[1].position = [40.5, 80. + f64::from(1.4_f32) * 0.5, 8.5];
                events(&mut rx[0]);
                events(&mut rx[1]);
                assert!(game.dispenser_target(
                    block_at(AT),
                    crate::block::dispenser::Target::Shear,
                    &loot::farm_stack("shears", 1)
                ));
                assert_eq!(events(&mut rx[0]), row[3]);
                assert_eq!(drops(&game).len(), row[2].parse::<usize>().unwrap());
                check_height(&mut game, row[1]);
            }
            "range" => {
                assert_eq!(events(&mut rx[1]), row[1]);
                game.players[1].position = [8.5, 80., 12.5];
            }
            "stored" => {
                let data = reload(&mut game, current.unwrap());
                let effect = data
                    .list("stew_effects")
                    .and_then(|list| list.first())
                    .and_then(|entry| entry.as_compound());
                if let Some(effect) = effect {
                    assert!(line.contains(effect.str("id").unwrap()));
                    assert!(
                        line.contains(&format!("duration:{}", effect.int("duration").unwrap()))
                    );
                } else {
                    assert_eq!(row[1], "[]");
                }
            }
            "flower" => {
                let mut mob = Mob::new(test_type(storm::MOOSHROOM), 1, AT);
                mob.variant = 1;
                let Some(ItemUse::Farm(use_item)) = mob.ty.hooks.item_use else {
                    panic!()
                };
                let flower = ItemStack::new(ItemId::from_name(row[1]).unwrap(), 1, None);
                assert!(
                    matches!(use_item(&mut mob, &flower), Some(Action::Feed)),
                    "{line}"
                );
                let Some(Action::Stew(stack)) = use_item(&mut mob, &loot::farm_stack("bowl", 1))
                else {
                    panic!()
                };
                let tag = stack.to_nbt(|_| panic!()).unwrap();
                let effect = tag
                    .compound("components")
                    .unwrap()
                    .list("minecraft:suspicious_stew_effects")
                    .unwrap()[0]
                    .as_compound()
                    .unwrap();
                assert_eq!(effect.str("id"), Some(row[2]), "{line}");
                assert_eq!(
                    effect.int("duration").unwrap_or(160),
                    row[3].parse::<i32>().unwrap()
                );
                flowers += 1;
            }
            "bolt" => {
                if bolts == 0 {
                    game.entities.remove_where(|_, _| true);
                    current = Some(game.summon(storm::MOOSHROOM, AT, Compound::new()).unwrap());
                }
                events(&mut rx[0]);
                if bolts != 1 {
                    game.strike(AT, false, None);
                }
                game.tick_lightning();
                let variant = game.entities.mob(current.unwrap()).variant;
                assert_eq!(variant, u8::from(row[1] == "brown"));
                assert_eq!(
                    events(&mut rx[0]).contains("entity.mooshroom.convert"),
                    row[2] != "-"
                );
                bolts += 1;
            }
            "calves" => {
                let first = Mob::new(test_type(storm::MOOSHROOM), 1, AT);
                let mut second = first.clone();
                second.variant = u8::from(row[1] == "true");
                let mut calf = first.clone();
                let offspring = first.ty.breeding.as_ref().unwrap().offspring;
                let count = (0..row[3].parse::<usize>().unwrap())
                    .filter(|_| {
                        offspring(&mut calf, &first, &second, 0, &mut game.rng);
                        calf.variant == 1
                    })
                    .count();
                assert!(
                    count.abs_diff(row[2].parse().unwrap())
                        < if second.variant == 1 { 360 } else { 24 }
                );
            }
            "mix" => {
                sheep.state[0] = row[1].parse().unwrap();
                mate.state[0] = row[2].parse().unwrap();
                let mut mask = 0;
                for _ in 0..64 {
                    (sheep.ty.breeding.as_ref().unwrap().offspring)(
                        &mut child,
                        &sheep,
                        &mate,
                        0,
                        &mut game.rng,
                    );
                    mask |= 1_u32 << child.state[0];
                }
                assert_eq!(mask, row[3].parse::<u32>().unwrap(), "{line}");
                mixes += 1;
            }
            "egg" => {
                game.entities.remove_where(|_, _| true);
                let slot = game
                    .summon(
                        "minecraft:chicken",
                        AT,
                        Compound::new()
                            .with("variant", format!("minecraft:{}", row[1]))
                            .with("EggLayTime", 2_i32),
                    )
                    .unwrap();
                game.tick_mob(slot, 0);
                let saved = reload(&mut game, slot);
                assert_eq!(saved.int("EggLayTime"), row[2].parse().ok());
                events(&mut rx[0]);
                game.tick_mob(slot, 0);
                assert_eq!(drops(&game), [row[4]]);
                assert!(events(&mut rx[0]).contains(row[5]));
                let next = reload(&mut game, slot).int("EggLayTime").unwrap();
                assert!(
                    (6000..12000).contains(&next)
                        && (6000..12000).contains(&row[3].parse::<i32>().unwrap())
                );
            }
            "graze" => {
                game.entities.remove_where(|_, _| true);
                grazing(&mut game, &row);
            }
            _ => panic!("{line}"),
        }
    }
    assert_eq!((mixes, bolts), (256, 3));
    assert_eq!(flowers, tags::item::SMALL_FLOWERS.ids().len());
    game.world.shutdown();
}
