use super::*;
use crate::{
    entity::mob::{test_type, vanilla::rabbit::NAME},
    game::entity_chunks::tests::{TestWorld, join_probe, load, open_game},
    inventory::HOTBAR,
    rng::Rng,
};
use glowberry_anvil::gamerules::{RuleValue, find_rule};
use glowberry_data::{ItemId, packets::play::clientbound as ids};
use glowberry_protocol::Reader;
use std::collections::{BTreeMap, BTreeSet};

const CROP: BlockPos = BlockPos::new(8, 80, 8);
const CHUNK: ChunkPos = ChunkPos { x: 0, z: 0 };

fn garden() -> (TestWorld, Game) {
    let dir = TestWorld(std::env::temp_dir().join(uuid::Uuid::new_v4().to_string()));
    let mut game = open_game(&dir.0);
    load(&mut game, CHUNK);
    for x in 0..16 {
        for z in 0..16 {
            game.world
                .set_block(BlockPos::new(x, 79, z), block::GRASS_BLOCK);
        }
    }
    game.world
        .set_block(BlockPos::new(8, 79, 8), block::FARMLAND);
    game.world
        .set_block(CROP, block::CARROTS.with(AGE, 7).unwrap());
    game.rng = Rng::seeded(42);
    (dir, game)
}

#[test]
fn rabbit_keeps_its_coat_and_waits_between_raids_across_reload() {
    let (dir, mut game) = garden();
    let slot = game
        .summon(
            NAME,
            [8.5, 80., 5.5],
            Compound::new().with("RabbitType", 3_i32),
        )
        .unwrap();
    for _ in 0..160 {
        game.tick_mob(slot, 0);
        if game.world.block(CROP).get(AGE) == Some(6) {
            break;
        }
    }
    assert_eq!(game.world.block(CROP).get(AGE), Some(6));
    let mob = game.entities.mob(slot);
    let (uuid, delay) = (mob.uuid, mob.state[0]);
    assert!((38..=40).contains(&delay));
    game.shutdown_entities();
    game.world.shutdown();

    let mut game = open_game(&dir.0);
    load(&mut game, CHUNK);
    let slot = game
        .entities
        .mob_slots()
        .find(|&s| game.entities.mob(s).uuid == uuid)
        .unwrap();
    let mob = game.entities.mob(slot);
    assert_eq!((mob.variant, mob.state[0]), (3, delay));
    game.world
        .set_block(CROP, block::CARROTS.with(AGE, 7).unwrap());
    game.tick_mob(slot, 0);
    assert_eq!(game.world.block(CROP).get(AGE), Some(7));
    game.world.shutdown();
}

fn sounds_and_events(rx: &mut crate::net::OutboundReceiver) -> Vec<String> {
    let mut events = Vec::new();
    while let Ok(body) = rx.try_recv() {
        let mut reader = Reader::new(&body);
        match reader.varint().unwrap() {
            ids::SOUND => {
                let sound = SoundEventId((reader.varint().unwrap() - 1) as u16);
                events.push(sound.name().trim_start_matches("minecraft:").to_owned());
            }
            ids::LEVEL_EVENT => {
                let id = i32::from_be_bytes(reader.bytes(4).unwrap().try_into().unwrap());
                assert_eq!(BlockPos::from_packed(reader.i64().unwrap()), CROP);
                let data = i32::from_be_bytes(reader.bytes(4).unwrap().try_into().unwrap());
                events.push(format!("level:{id}:{data}"));
            }
            _ => {}
        }
    }
    events
}

#[test]
fn rabbit_plots_match_vanilla() {
    let Some(path) = std::env::var_os("GLOWBERRY_RABBIT_TRACE") else {
        return;
    };
    let (_dir, mut game) = garden();
    let mut rx = join_probe(&mut game, [8.5, 80., 16.5]);
    let mut slot = None;
    let mut loot_sets: [BTreeSet<String>; 2] = Default::default();
    let mut frames = 0;
    let mut feeds = 0;
    let mut coats = 0;
    let mut offspring = false;
    let mut last = 40_u8;
    for line in std::fs::read_to_string(path).unwrap().lines() {
        let f = line.split_whitespace().collect::<Vec<_>>();
        match f[0] {
            "hop" => {
                let approach = f[1] == "approach";
                if f[2] == "0" {
                    game.entities.remove_where(|_, s| s.is_mob());
                    game.world.set_game_rule(
                        find_rule("mob_griefing").unwrap(),
                        RuleValue::Bool(f[1] != "protected"),
                    );
                    game.world.set_block(
                        CROP,
                        block::CARROTS
                            .with(AGE, if f[1] == "young" { 6 } else { 7 })
                            .unwrap(),
                    );
                    let at = [8.5, 80., if approach { 3.5 } else { 7.75 }];
                    let new = game.spawn_from_id(test_type(NAME), at, 0.);
                    game.entities.mob_mut(new).on_ground = true;
                    slot = Some(new);
                    sounds_and_events(&mut rx);
                }
                let slot = slot.unwrap();
                game.tick_mob(slot, 0);
                let mob = game.entities.mob(slot);
                if approach {
                    for (value, expected) in mob.pos.into_iter().chain(mob.vel).zip(&f[3..9]) {
                        assert!(
                            (value - expected.parse::<f64>().unwrap()).abs() < 1e-5,
                            "{line}: {:?} {:?}",
                            mob.pos,
                            mob.vel
                        );
                    }
                    assert!(
                        crate::game::commands::wrap_degrees(mob.yaw - f[9].parse::<f32>().unwrap())
                            .abs()
                            < 0.001,
                        "{line}"
                    );
                }
                assert_eq!(
                    game.world.block(CROP).get(AGE),
                    Some(f[10].parse().unwrap()),
                    "{line}"
                );
                let delay = f[11].parse::<u8>().unwrap();
                if delay == 0 {
                    assert_eq!(mob.state[0], 0, "{line}");
                } else {
                    // The shared stream picks a different decrement each tick.
                    assert!(
                        (last.saturating_sub(2)..=last).contains(&mob.state[0]),
                        "{line}"
                    );
                    last = mob.state[0];
                }
                let events = sounds_and_events(&mut rx);
                let relevant = |s: &&str| s.starts_with("level:") || *s == "entity.rabbit.jump";
                assert_eq!(
                    events
                        .iter()
                        .map(String::as_str)
                        .filter(relevant)
                        .collect::<Vec<_>>(),
                    f[12].split('/').filter(relevant).collect::<Vec<_>>(),
                    "{line}"
                );
                frames += 1;
            }
            "loot" => {
                loot_sets[usize::from(f[1] == "true")].insert(f[2].to_owned());
            }
            "feed" => {
                game.entities.remove_where(|_, s| s.is_mob());
                game.players[0].position = [8.5, 80., 5.5];
                let slot = game.summon(NAME, [8.5, 80., 3.5], Compound::new()).unwrap();
                let mob = game.entities.mob_mut(slot);
                if f[2] == "true" {
                    mob.set_age(-24000);
                }
                let id = mob.id;
                game.players[0].tracking.insert(id);
                game.players[0].inventory.set_slot(
                    HOTBAR.start,
                    ItemStack::new(ItemId::from_name(f[1]).unwrap(), 1, None),
                );
                sounds_and_events(&mut rx);
                game.interact_mob(0, id, Hand::Main);
                let mob = game.entities.mob(slot);
                let stats = mob.dimensions().into_iter().chain([
                    f64::from(mob.health),
                    mob.speed(),
                    mob.follow_range(),
                    mob.attribute("minecraft:jump_strength", 0.42_f32 as f64),
                ]);
                for (value, expected) in stats.zip(&f[3..10]) {
                    assert!(
                        (value - expected.parse::<f64>().unwrap()).abs() < 1e-6,
                        "{line}: {value}"
                    );
                }
                assert_eq!(mob.age, f[10].parse::<i32>().unwrap(), "{line}");
                assert_eq!(mob.goals.in_love(), f[11].parse::<i32>().unwrap(), "{line}");
                assert_eq!(
                    game.players[0].inventory.main_hand().is_empty(),
                    f[12] == "true",
                    "{line}"
                );
                assert_eq!(
                    sounds_and_events(&mut rx).is_empty(),
                    f[13] == "-",
                    "{line}"
                );
                feeds += 1;
            }
            "coat" => {
                let slot = game
                    .summon(
                        NAME,
                        [8.5, 80., 3.5],
                        Compound::new()
                            .with("RabbitType", f[1].parse::<i32>().unwrap())
                            .with("MoreCarrotTicks", 33_i32),
                    )
                    .unwrap();
                let saved = game.entities.snapshot(slot).unwrap().into_nbt().unwrap();
                let mob = game.entities.mob(slot);
                assert_eq!(saved.int("RabbitType"), f[2].parse().ok(), "{line}");
                assert_eq!(saved.int("MoreCarrotTicks"), f[3].parse().ok(), "{line}");
                let mut values = Metadata::new();
                mob.ty.hooks.metadata.unwrap()(mob, &mut values);
                let [(index, EntityData::VarInt(kind))] = values.as_slice() else {
                    panic!("{line}")
                };
                let data = if *kind == 0 {
                    "[]".to_owned()
                } else {
                    format!("[{index}={kind}]")
                };
                assert_eq!(data, f[4]);
                assert_eq!(
                    mob.attribute("minecraft:attack_damage", 0.),
                    f[5].parse::<f64>().unwrap()
                );
                assert_eq!(
                    mob.attribute("minecraft:armor", 0.),
                    f[6].parse::<f64>().unwrap()
                );
                assert_eq!(mob.ty.hooks.cluster_limit, f[7].parse::<u8>().unwrap());
                assert_eq!(mob.ty.tracking_range, 16. * f[8].parse::<f64>().unwrap());
                coats += 1;
            }
            "offspring" => {
                let mut a = Mob::new(test_type(NAME), 1, [0.; 3]);
                let mut b = Mob::new(test_type(NAME), 2, [0.; 3]);
                a.variant = 1;
                b.variant = 4;
                let mut counts = [0_i32; 6];
                let mut rng = Rng::seeded(42);
                let biome = game.world.biome([8, 80, 8]);
                for _ in 0..4096 {
                    counts[usize::from(vanilla::rabbit::offspring(&a, &b, biome, &mut rng))] += 1;
                }
                for (actual, expected) in counts.into_iter().zip(&f[1..]) {
                    let expected = expected.parse::<i32>().unwrap();
                    assert_eq!(actual == 0, expected == 0);
                    assert!(
                        actual.abs_diff(expected) <= if expected > 1000 { 160 } else { 45 },
                        "{line}: {counts:?}"
                    );
                }
                offspring = true;
            }
            _ => panic!("{line}"),
        }
    }
    assert_eq!((frames, feeds, coats), (120, 8, 8));
    assert!(offspring);
    for (age, expected) in [0, -24000].into_iter().zip(loot_sets) {
        let mut mob = Mob::new(test_type(NAME), 1, [0.; 3]);
        mob.set_age(age);
        let mut actual = BTreeSet::new();
        for _ in 0..128 {
            let mut items = BTreeMap::new();
            for stack in loot::mob_drops(&mob, 0, &mut game.rng) {
                *items.entry(stack.item().name()).or_insert(0) += stack.count();
            }
            let drops = items
                .iter()
                .map(|(k, v)| format!("{k}={v}"))
                .collect::<Vec<_>>()
                .join(",");
            actual.insert(format!("{{{drops}}}"));
        }
        assert_eq!(actual, expected);
    }
    game.world.shutdown();
}
