use super::*;
use crate::{
    entity::mob::test_type,
    game::entity_chunks::tests::{TestWorld, join_probe, load, open_game},
    inventory::HOTBAR,
    world::chunk::ChunkPos,
};
use glowberry_data::{
    ItemId, block,
    spawns::{self, Category},
};

fn plot() -> (TestWorld, Game) {
    let dir = TestWorld(std::env::temp_dir().join(uuid::Uuid::new_v4().to_string()));
    let mut game = open_game(&dir.0);
    for x in 0..2 {
        load(&mut game, ChunkPos { x, z: 0 });
    }
    for x in 0..32 {
        for z in 0..16 {
            game.world.set_block(BlockPos::new(x, 79, z), block::STONE);
        }
    }
    (dir, game)
}

#[test]
fn companion_spawns_match_vanilla() {
    let Some(path) = std::env::var_os("GLOWBERRY_COMPANION_SPAWNS") else {
        return;
    };
    let biomes = SyncedRegistry::get("minecraft:worldgen/biome").unwrap();
    let mut rows = Vec::new();
    for (i, name) in biomes.entries.iter().enumerate() {
        for (category, label) in [
            (Category::Creature, "CREATURE"),
            (Category::Monster, "MONSTER"),
        ] {
            for e in spawns::natural(i as u16, category).entries {
                let kind = e.entity.name();
                if matches!(kind, CAT | WOLF | PARROT | OCELOT) {
                    assert!(test_type(kind).natural_spawn().is_some());
                    rows.push(format!(
                        "pack {name} {label} {kind} {} {} {}",
                        e.weight, e.min, e.max
                    ));
                }
            }
        }
    }
    for hut in spawns::structure_overrides(Category::Creature)
        .iter()
        .filter(|s| s.id == "minecraft:swamp_hut")
    {
        for e in hut.list.entries {
            rows.push(format!("hut {}", e.entity.name()));
        }
    }
    rows.sort();
    let trace = std::fs::read_to_string(path).unwrap();
    let mut expected: Vec<_> = trace.lines().collect();
    expected.sort();
    assert_eq!(rows, expected);
}

#[test]
fn companion_encounters_match_vanilla() {
    let Some(path) = std::env::var_os("GLOWBERRY_COMPANION_TRACE") else {
        return;
    };
    let (_dir, mut game) = plot();
    let _packets = join_probe(&mut game, [8.5, 80., 8.5]);
    game.set_game_mode(0, GameMode::Survival);
    game.world
        .set_difficulty(glowberry_anvil::Difficulty::Normal);
    game.rng = crate::rng::Rng::seeded(24);
    let mut slot = None;
    let mut encounters = 0;
    let mut approached = false;
    for row in std::fs::read_to_string(path).unwrap().lines() {
        let fields: Vec<_> = row.split_whitespace().collect();
        match fields[..] {
            ["stats", kind, ref stats @ ..] => {
                let s = game.summon(kind, [8.5, 80., 7.5], Compound::new()).unwrap();
                let mob = game.entities.mob(s);
                let [w, h, e] = mob.dimensions();
                for (actual, expected) in
                    [mob.health as f64, mob.speed(), mob.follow_range(), w, h, e]
                        .into_iter()
                        .zip(stats)
                {
                    assert!(
                        (actual - expected.parse::<f64>().unwrap()).abs() < 1e-5,
                        "{row}"
                    );
                }
                slot = Some(s);
                encounters += 1;
            }
            ["approached", value] => approached = value == "true",
            ["use", kind, name, tamed, trust, sit, colour, health, armour] => {
                let s = slot.unwrap();
                let item = ItemId::from_name(name).unwrap();
                game.players[0]
                    .inventory
                    .set_slot(HOTBAR.start, ItemStack::new(item, 64, None));
                if kind == OCELOT && approached {
                    let target = find_target(game.entities.mob(s), &game.players);
                    game.companion_goal(s, target);
                }
                for _ in 0..128 {
                    game.use_companion(0, s, Hand::Main);
                    let m = game.entities.mob(s);
                    if owner(m).is_some()
                        || m.state[0] & TRUST != 0
                        || kind == OCELOT && !approached
                    {
                        break;
                    }
                }
                let m = game.entities.mob(s);
                let n = StoredEntity::Mob(m.clone()).into_nbt().unwrap();
                assert_eq!(owner(m).is_some(), tamed == "true", "{row}");
                assert_eq!(m.state[0] & TRUST != 0, trust == "true", "{row}");
                assert_eq!(m.state[0] & SIT != 0, sit == "true", "{row}");
                assert_eq!(
                    n.byte("CollarColor").unwrap_or(-1).to_string(),
                    colour,
                    "{row}"
                );
                assert_eq!(m.max_health(), health.parse::<f32>().unwrap(), "{row}");
                assert_eq!(!m.equipment("body").is_empty(), armour == "true", "{row}");
            }
            ["love", kind, ticks] => {
                game.feed_mob(
                    0,
                    slot.unwrap(),
                    false,
                    ItemId::from_name(if kind == CAT { "cod" } else { "beef" }).unwrap(),
                );
                assert_eq!(
                    game.entities.mob(slot.unwrap()).goals.in_love().to_string(),
                    ticks
                );
            }
            ["armour", health, wear] => {
                let s = slot.unwrap();
                assert!(game.damage_mob(s, 3.5, "minecraft:generic", None, 0, false));
                let wolf = game.entities.mob(s);
                assert_eq!(wolf.health, health.parse::<f32>().unwrap());
                assert_eq!(
                    wolf.equipment("body")
                        .integer_component("minecraft:damage", Some(0)),
                    Some(wear.parse().unwrap())
                );
            }
            ["defence", expected] => {
                let attacker = game
                    .summon("minecraft:zombie", [10.5, 80., 8.5], Compound::new())
                    .unwrap();
                game.players[0].spawn_protection = 0;
                assert!(game.strike_living(attacker, Living::Player(0), 2.));
                let s = slot.unwrap();
                assert_eq!(game.wolf_target(s).is_some(), expected == "true");
                game.entities.mob_mut(attacker).health = 0.;
            }
            ["imitate", sound] => {
                let s = game
                    .summon("minecraft:zombie", [9.5, 80., 8.5], Compound::new())
                    .unwrap();
                assert_eq!(
                    game.imitation(game.players[0].position),
                    Some(format!("minecraft:{sound}"))
                );
                game.entities.mob_mut(s).health = 0.;
                assert!(game.imitation(game.players[0].position).is_none());
            }
            ["pack", first, second] => {
                let a = game.summon(WOLF, [6.5, 80., 8.5], Compound::new()).unwrap();
                let b = game.summon(WOLF, [4.5, 80., 8.5], Compound::new()).unwrap();
                game.alert_wolves(a, 0);
                for (s, expected) in [(a, first), (b, second)] {
                    assert_eq!(game.wolf_target(s).is_some(), expected == "true");
                }
            }
            ["avoid", expected] => {
                game.summon(CAT, [8.5, 80., 8.5], Compound::new()).unwrap();
                let s = game
                    .summon("minecraft:creeper", [9.5, 80., 8.5], Compound::new())
                    .unwrap();
                assert_eq!(
                    game.companion_goal(s, None)
                        .is_some_and(|goal| goal.feet[0] > 9.5),
                    expected == "true"
                );
            }
            ["shoulder", left, right] => {
                let s = slot.unwrap();
                let bird = game.entities.mob_mut(s);
                bird.ticks = 120;
                game.players[0].position = bird.pos;
                let uuid = bird.uuid;
                game.fly_parrot(s, None);
                game.sweep_entities();
                for (key, expected) in SHOULDERS.into_iter().zip([left, right]) {
                    assert_eq!(
                        game.players[0].data.as_ref().unwrap().data.contains(key),
                        expected == "true"
                    );
                }
                game.release_parrots(0);
                assert!(game.entities.find_mob_by_uuid(uuid.as_u128()).is_some());
                game.players[0].position = [8.5, 80., 8.5];
            }
            ["reload", kept, equipped, followed] => {
                assert_eq!(
                    reload_wolf(),
                    [kept == "true", equipped == "true", followed == "true"]
                );
            }
            ["near", _, near] => {
                let s = slot.unwrap();
                game.players[0].position = [26.5, 80., 8.5];
                game.companion_goal(s, None);
                assert_eq!(
                    distance_squared(game.entities.mob(s).pos, game.players[0].position) < 36.,
                    near == "true",
                    "{row}"
                );
                game.players[0].position = [8.5, 80., 8.5];
            }
            _ => panic!("{row}"),
        }
    }
    assert_eq!(encounters, 4);
}

#[test]
fn offline_owner_returns_after_reload() {
    assert_eq!(reload_wolf(), [true; 3]);
}

fn reload_wolf() -> [bool; 3] {
    let (_dir, mut game) = plot();
    let pos = [8.5, 80., 8.5];
    let _packets = join_probe(&mut game, [26.5, 80., 8.5]);
    let player = game.players.pop().unwrap();
    let s = game.summon(WOLF, pos, Compound::new()).unwrap();
    let mob = game.entities.mob_mut(s);
    tame(mob, player.uuid);
    mob.equip_loot("body", &loot::farm_stack("wolf_armor", 1));
    let nbt = StoredEntity::Mob(mob.clone()).into_nbt().unwrap();
    let StoredEntity::Mob(mut restored) =
        StoredEntity::read_counting(nbt, game.world.mob_registry(), &mut Default::default())
            .unwrap()
    else {
        panic!()
    };
    restored.id = game.entities.mob(s).id;
    *game.entities.mob_mut(s) = restored;
    assert!(game.companion_goal(s, None).is_none());
    assert_eq!(game.entities.mob(s).pos, pos);
    game.players.push(player);
    game.companion_goal(s, None);
    let m = game.entities.mob(s);
    assert_eq!(m.health, 40.);
    [
        owner(m) == Some(game.players[0].uuid),
        m.equipment("body").item().name() == "minecraft:wolf_armor",
        distance_squared(m.pos, game.players[0].position) < 36.,
    ]
}

#[test]
fn structure_cat_and_trusting_ocelot_stay_live_without_an_owner() {
    let (_dir, mut game) = plot();
    for (kind, fields) in [
        (CAT, Compound::new().with("variant", "minecraft:all_black")),
        (CAT, Compound::new().with("variant", "minecraft:tabby")),
        (OCELOT, Compound::new().with("Trusting", true)),
    ] {
        let s = game.summon(kind, [8.5, 80., 8.5], fields.clone()).unwrap();
        let mob = game.entities.mob(s);
        assert!(mob.data.is_none() && mob.extra.is_none());
        let nbt = StoredEntity::Mob(mob.clone()).into_nbt().unwrap();
        let StoredEntity::Mob(restored) =
            StoredEntity::read_counting(nbt, game.world.mob_registry(), &mut Default::default())
                .unwrap()
        else {
            panic!("dormant {kind}")
        };
        assert_eq!(owner(&restored), None);
        if kind == OCELOT {
            assert_ne!(restored.state[0] & TRUST, 0);
        } else {
            assert_eq!(
                restored.ty.variant_name(restored.variant, false),
                fields.str("variant")
            );
        }
    }
}
