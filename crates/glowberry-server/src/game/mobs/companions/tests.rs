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

/// A wolf that comes down in water swims on and bites.
#[test]
fn water_ends_a_wolfs_leap() {
    let (_dir, mut game) = plot();
    for x in 4..12 {
        for z in 4..12 {
            for y in 80..82 {
                game.world.set_block(BlockPos::new(x, y, z), block::WATER);
            }
        }
    }
    let prey = game
        .summon(
            "minecraft:villager",
            [9.0, 81., 8.5],
            Compound::new().with("NoAI", true),
        )
        .unwrap();
    let wolf = game.summon(WOLF, [8.0, 81., 8.5], Compound::new()).unwrap();
    let uuid = game.entities.mob(prey).uuid.as_u128();
    let until = game.world.game_time() + 500;
    let mob = game.entities.mob_mut(wolf);
    crate::entity::mob::set_anger(mob, Some(uuid), until);
    mob.state[3] = LEAPING;
    let health = game.entities.mob(prey).health;
    let bitten = (0..60).any(|_| {
        game.world.tick();
        game.tick_entities();
        game.entities.mob(prey).health < health
    });
    assert!(bitten, "the wolf never came out of its leap");
    game.world.shutdown();
}

#[test]
fn feeding_injured_animals_by_hand() {
    let (_dir, mut game) = plot();
    let _packets = join_probe(&mut game, [8.5, 80., 8.5]);
    game.players[0].game_mode = GameMode::Survival;
    for (kind, food, age, health, after, temper, left) in [
        ("horse", "carrot", -12345, 4., -11145, 3, "air"),
        ("donkey", "carrot", 0, 4., 0, 3, "air"),
        ("mule", "carrot", -12345, 4., -11145, 3, "air"),
        ("llama", "wheat", -12345, 3., -12145, 3, "air"),
        ("llama", "hay_block", -12345, 11., -10545, 6, "air"),
        ("wolf", "rabbit_stew", 0, 8., 0, 0, "bowl"),
        ("nautilus", "cod_bucket", 0, 5., 0, 0, "water_bucket"),
        ("nautilus", "salmon_bucket", 0, 5., 0, 0, "water_bucket"),
        ("nautilus", "cooked_salmon", -12345, 1., -11125, 0, "air"),
    ] {
        let data = Compound::new()
            .with("Tame", true)
            .with("NoAI", true)
            .with(
                "Owner",
                crate::entity::saved::uuid_words(game.players[0].uuid.as_u128()),
            )
            .with("Age", age)
            .with("Health", 1_f32);
        let slot = game
            .summon(&format!("minecraft:{kind}"), [9.5, 80., 8.5], data)
            .unwrap();
        let id = game.entities.mob(slot).id;
        game.players[0].tracking.insert(id);
        game.players[0]
            .inventory
            .set_slot(HOTBAR.start, loot::farm_stack(food, 1));
        game.interact_mob(0, id, Hand::Main);
        let mob = game.entities.mob(slot);
        assert_eq!((mob.health, mob.age), (health, after), "{kind} {food}");
        if mob.ty.hooks.mount.is_some() {
            assert_eq!(mob.state[0], temper, "{kind} {food}");
        }
        let hand = game.players[0].inventory.main_hand();
        assert_eq!(
            hand.item().name(),
            format!("minecraft:{left}"),
            "{kind} {food}"
        );
        game.world.tick();
        game.tick_entities();
        game.entities.remove_where(|_, _| true);
    }

    // A bowl that fits nowhere lands on the ground.
    let stack = |name: &str, count| loot::farm_stack(name, count);
    let inventory = &mut game.players[0].inventory;
    for slot in crate::inventory::MAIN.start..HOTBAR.end {
        inventory.set_slot(slot, stack("stone", 64));
    }
    inventory.set_slot(HOTBAR.start, stack("rabbit_stew", 2));
    let stew = inventory.main_hand().item();
    game.spend_food(0, false, stew);
    assert_eq!(game.players[0].inventory.main_hand().count(), 1);
    let dropped: Vec<_> = game
        .entities
        .all_slots()
        .filter(|s| s.pool() == crate::entity::ITEMS)
        .map(|s| game.entities.item(s).stack.item().name())
        .collect();
    assert_eq!(dropped, ["minecraft:bowl"]);
    game.world.shutdown();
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
                    game.use_mob_item(0, s, Hand::Main);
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
                    Some(format!("minecraft:{sound}").as_str())
                );
                game.entities.mob_mut(s).health = 0.;
                assert!(game.imitation(game.players[0].position).is_none());
            }
            ["pack", first, second] => {
                let a = game.summon(WOLF, [6.5, 80., 8.5], Compound::new()).unwrap();
                let b = game.summon(WOLF, [4.5, 80., 8.5], Compound::new()).unwrap();
                let attacker = Some((game.players[0].entity_id, game.players[0].position));
                assert!(game.damage_mob(a, 1., "minecraft:player_attack", attacker, 0, false));
                for _ in 0..2 {
                    game.tick();
                }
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
                let uuid = bird.uuid;
                game.players[0].position = bird.pos;
                // The probe keeps the player on the ground.
                game.players[0].on_ground = true;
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
            ["teleports", _, expected] => {
                // Nobody owns an ocelot, so it only ever walks.
                let s = slot.unwrap();
                game.players[0].position = [26.5, 80., 8.5];
                let mut leapt = false;
                for _ in 0..200 {
                    let from = game.entities.mob(s).pos;
                    game.tick_mob(s, 0);
                    leapt |= distance_squared(from, game.entities.mob(s).pos) > 4.;
                }
                assert_eq!(leapt, expected == "true", "{row}");
                game.players[0].position = [8.5, 80., 8.5];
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
    let uuid = mob.uuid;
    game.shutdown_entities();
    game.world.shutdown();
    let mut game = open_game(&_dir.0);
    for x in 0..2 {
        load(&mut game, ChunkPos { x, z: 0 });
    }
    let s = game.entities.find_mob_by_uuid(uuid.as_u128()).unwrap();
    assert!(game.companion_goal(s, None).is_none());
    assert_eq!(game.entities.mob(s).pos, pos);
    use crate::world::Dimension;
    let destination = player.position;
    game.add_player(player);
    game.change_dimension(0, Dimension::Nether, destination, None, false);
    game.enter(Dimension::Overworld);
    assert!(game.companion_goal(s, None).is_none());
    assert_eq!(game.entities.mob(s).pos, pos);
    game.enter(Dimension::Nether);
    game.change_dimension(0, Dimension::Overworld, destination, None, false);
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

#[test]
fn a_wolfs_kill_earns_experience_even_with_its_owner_offline() {
    let (_dir, mut game) = plot();
    game.world.set_day_time(18000);
    game.world
        .set_difficulty(glowberry_anvil::Difficulty::Normal);
    let wolf = game.summon(WOLF, [8., 80., 8.], Compound::new()).unwrap();
    let id = game.entities.mob(wolf).id;
    for owned in [false, true] {
        if owned {
            tame(game.entities.mob_mut(wolf), uuid::Uuid::new_v4());
        }
        let skeleton = game
            .summon_command(
                "minecraft:skeleton",
                [9., 80., 8.],
                Some(Compound::new().with("NoAI", true)),
            )
            .unwrap();
        game.damage_mob(
            skeleton,
            1000.,
            "minecraft:mob_attack",
            Some((id, [8., 80., 8.])),
            0,
            false,
        );
        game.world.tick();
        game.tick_entities();
        let points: i32 = game
            .entities
            .orb_slots()
            .map(|slot| {
                let orb = game.entities.orb(slot);
                orb.points * orb.count
            })
            .sum();
        assert_eq!(points, if owned { 5 } else { 0 });
    }
    game.world.shutdown();
}

#[test]
fn a_tame_wolf_leaves_sheep_alone_and_hunts_a_skeleton_when_standing() {
    let (_dir, mut game) = plot();
    game.world.set_day_time(18000);
    game.world
        .set_difficulty(glowberry_anvil::Difficulty::Normal);
    let _packets = join_probe(&mut game, [8.5, 80., 13.5]);
    let wolf = game.summon(WOLF, [8.5, 80., 8.5], Compound::new()).unwrap();
    tame(game.entities.mob_mut(wolf), game.players[0].uuid);
    let still = || Compound::new().with("NoAI", true);
    let sheep = game
        .summon("minecraft:sheep", [10.5, 80., 8.5], still())
        .unwrap();
    let skeleton = game
        .summon("minecraft:skeleton", [4.5, 80., 8.5], still())
        .unwrap();
    let hp = game.entities.mob(skeleton).health;
    let sheep_health = game.entities.mob(sheep).health;
    game.entities.mob_mut(wolf).state[0] |= SIT;
    for _ in 0..40 {
        game.world.tick();
        game.tick_entities();
    }
    assert_eq!(game.entities.mob(skeleton).health, hp);
    game.entities.mob_mut(wolf).state[0] &= !SIT;
    assert!((0..80).any(|_| {
        game.world.tick();
        game.tick_entities();
        game.entities.mob(skeleton).health < hp
    }));
    assert_eq!(game.entities.mob(sheep).health, sheep_health);
    game.world.shutdown();
}

/// Hold the wolf still until it notices the skeleton, then change one
/// condition at a time. Search rolls use different random streams.
#[test]
fn wolf_hunts_match_vanilla() {
    use crate::entity::saved::uuid_words;
    let (_dir, mut game) = plot();
    game.world.set_day_time(18000);
    game.world
        .set_difficulty(glowberry_anvil::Difficulty::Normal);
    let _packets = join_probe(&mut game, [4.5, 80., 9.5]);
    let keeper = game.players[0].uuid;
    let trace =
        std::env::var_os("GLOWBERRY_WOLF_HUNTS").map(|path| std::fs::read_to_string(path).unwrap());
    let mut first = 0;
    let mut total = 0;
    let start = [4.5, 80., 4.5];
    let wall = |game: &mut Game, state| {
        for z in 0..16 {
            for y in 80..84 {
                game.world.set_block(BlockPos::new(7, y, z), state);
            }
        }
    };
    for mode in [
        "near",
        "missing",
        "leash",
        "leadclose",
        "spectator",
        "chase",
        "wall",
        "edge",
        "far",
        "hidden",
        "dead",
    ] {
        let runs = if mode == "near" { 128 } else { 1 };
        for seed in 0..runs {
            game.discard_entities_for_trace();
            game.players[0].game_mode = if mode == "spectator" {
                GameMode::Spectator
            } else {
                GameMode::Creative
            };
            if mode == "dead" {
                game.players[0].vitals.health = 0.;
            }
            let mut tag = Compound::new();
            if matches!(mode, "leash" | "leadclose") {
                tag.insert(
                    "leash",
                    Compound::new().with("UUID", uuid_words(keeper.as_u128())),
                );
            }
            let wolf = game.summon(WOLF, start, tag).unwrap();
            tame(game.entities.mob_mut(wolf), keeper);
            let absent = (mode == "missing").then(|| game.players.pop().unwrap());
            let prey = game
                .summon(
                    "minecraft:skeleton",
                    [9.5, 80., 4.5],
                    Compound::new().with("NoAI", true),
                )
                .unwrap();
            game.rng = crate::rng::Rng::seeded(seed);
            let id = game.entities.mob(prey).id;
            let hold_still = |game: &mut Game| {
                let mob = game.entities.mob_mut(wolf);
                mob.pos = start;
                mob.vel = [0.; 3];
            };
            if mode == "hidden" {
                wall(&mut game, block::STONE);
            }
            let found = (1..=240).find(|_| {
                hold_still(&mut game);
                if mode != "near" {
                    game.entities.mob_mut(wolf).on_ground = true;
                }
                let update = game.entities.mob(wolf).goal_update();
                game.world.tick();
                game.tick_entities();
                let found = hunted_prey(game.entities.mob(wolf)) == id;
                assert!(!found || update, "{mode} searched between goal updates");
                found
            });
            assert_eq!(found.is_some(), mode != "hidden", "{mode} {seed}");
            if mode == "near" {
                first += i32::from(found == Some(1));
                total += found.unwrap();
                continue;
            }
            if mode == "wall" {
                wall(&mut game, block::STONE);
            }
            if mode == "leadclose" {
                game.entities.mob_mut(prey).pos = [4.5, 80., 7.5];
            }
            let duration = match mode {
                "hidden" => 0,
                "wall" => 800,
                "chase" => 110,
                _ => 40,
            };
            let mut lost = None;
            let mut furthest = start[0];
            for tick in 1..=duration {
                let x = match mode {
                    "edge" => 20.5,
                    "far" => 20.6,
                    "chase" => game.entities.mob(wolf).pos[0] + 5.,
                    _ => game.entities.mob(prey).pos[0],
                };
                if matches!(mode, "edge" | "far") {
                    hold_still(&mut game);
                }
                let prev = game.entities.mob(prey).pos;
                game.entities.mob_mut(prey).pos[0] = x;
                game.entities.refile(prey, prev);
                game.world.tick();
                game.tick_entities();
                let mob = game.entities.mob(wolf);
                furthest = furthest.max(mob.pos[0]);
                if hunted_prey(mob) != id {
                    lost = Some(tick);
                    break;
                }
            }
            let hit = game.entities.mob(prey).health < 20.;
            assert_eq!(lost.is_some(), mode == "far", "{mode} {lost:?}");
            assert!(lost.is_none_or(|tick| tick <= 2));
            assert_eq!(
                hit,
                matches!(mode, "spectator" | "dead" | "leadclose"),
                "{mode} {furthest}"
            );
            assert_eq!(furthest > 14.5, mode == "chase", "{mode} {furthest}");
            if let Some(player) = absent {
                assert!(sitting(game.entities.mob(wolf)));
                assert_eq!(furthest, start[0]);
                game.add_player(player);
            }
            if mode == "leash" {
                let mob = game.entities.mob(wolf);
                assert!(mob.flags.leashed());
                assert!(mob.pos[2] > start[2]);
                game.release_leads(mob.id);
            }
            if matches!(mode, "missing" | "leash") {
                assert!(
                    (0..80).any(|_| {
                        game.world.tick();
                        game.tick_entities();
                        game.entities.mob(prey).health < 20.
                    }),
                    "{mode} did not resume hunting"
                );
            }
            if matches!(mode, "wall" | "hidden") {
                wall(&mut game, block::AIR);
            }
            if let Some(trace) = &trace {
                let prefix = format!("hunt {mode} ");
                let row = trace.lines().find(|row| row.starts_with(&prefix)).unwrap();
                let fields: Vec<_> = row.split_whitespace().collect();
                assert_eq!(found.is_some(), fields[4] != "-1", "{row}");
                assert_eq!(lost.is_some(), fields[5] != "-1", "{row}");
                if let Some(tick) = lost {
                    assert_eq!(tick, fields[5].parse::<i32>().unwrap(), "{row}");
                }
                assert_eq!(
                    furthest > 14.5,
                    fields[6].parse::<f64>().unwrap() > 14.5,
                    "{row}"
                );
                assert_eq!(hit, fields[7] != "-1", "{row}");
            }
        }
    }
    assert!((14..=38).contains(&first), "{first} on the first tick");
    assert!((6 * 128..=12 * 128).contains(&total), "total ticks {total}");
    if let Some(trace) = trace {
        let ticks: Vec<_> = trace
            .lines()
            .filter(|row| row.starts_with("hunt near "))
            .map(|row| {
                row.split_whitespace()
                    .nth(4)
                    .unwrap()
                    .parse::<i32>()
                    .unwrap()
            })
            .collect();
        assert_eq!(ticks.len(), 128);
        assert!((first - ticks.iter().filter(|&&t| t == 1).count() as i32).abs() <= 12);
        assert!((total - ticks.iter().sum::<i32>()).abs() <= 3 * 128);
    }
    game.world.shutdown();
}

fn flight(game: &mut Game, kind: &str, seed: u64) -> usize {
    game.entities.remove_where(|_, _| true);
    game.rng = crate::rng::Rng::seeded(seed);
    for player in &mut game.players {
        player.game_mode = GameMode::Creative;
    }
    game.players[0].position = [4.5, 80., 9.5];
    game.world.set_day_time(18_000);
    game.summon(
        "minecraft:wolf",
        [4.5, 80., 4.5],
        Compound::new().with("NoAI", true),
    )
    .unwrap();
    // Alternate goal phases despite summoning two mobs per trial.
    game.next_entity_id += (game.next_entity_id ^ seed as i32) & 1;
    let slot = game
        .summon_command(
            &format!("minecraft:{kind}"),
            [7.5, 80., 4.5],
            Some(Compound::new().with("PersistenceRequired", true)),
        )
        .unwrap();
    for tick in 1..=60 {
        game.world.tick();
        game.tick_entities();
        if game.entities.mob(slot).pos[0] > 7.51 {
            return tick;
        }
    }
    61
}

#[test]
fn skeletons_need_a_route_away_from_a_wolf() {
    let (_dir, mut game) = plot();
    let _packets = join_probe(&mut game, [4.5, 80., 9.5]);
    let ticks: Vec<_> = (1..=24)
        .map(|seed| flight(&mut game, "skeleton", seed))
        .collect();
    assert!(
        ticks.iter().all(|&t| t >= 3)
            && ticks.iter().any(|&t| t <= 4)
            && ticks.iter().any(|&t| t > 10),
        "{ticks:?}"
    );
    game.world.shutdown();
}

#[test]
fn companion_behaviour_matches_vanilla() {
    let Some(path) = std::env::var_os("GLOWBERRY_COMPANION_BEHAVIOUR") else {
        return;
    };
    let (_dir, mut game) = plot();
    let at = [8.5, 80., 8.5];
    let other = [13.5, 80., 8.5];
    let mut packets = join_probe(&mut game, [28.5, 80., 8.5]);
    let _stranger = join_probe(&mut game, other);
    game.world
        .set_difficulty(glowberry_anvil::Difficulty::Normal);
    game.rng = crate::rng::Rng::seeded(24);
    let keeper = game.players[0].uuid;
    let trace = std::fs::read_to_string(path).unwrap();
    let mut flights = std::collections::BTreeMap::<_, Vec<_>>::new();
    if trace.contains("family flee") {
        for x in -2..=2 {
            for z in -2..=1 {
                load(&mut game, ChunkPos { x, z });
            }
        }
        for x in -20..=40 {
            for z in -20..=30 {
                game.world.set_block(BlockPos::new(x, 79, z), block::STONE);
            }
        }
    }
    let mut checked = 0;
    for row in trace.lines() {
        let f: Vec<_> = row.split_whitespace().collect();
        game.entities = Entities::new(game.world.mob_registry());
        game.players[0].position = [28.5, 80., 8.5];
        game.players[1].position = [29.5, 80., 8.5];
        for p in &mut game.players {
            p.game_mode = GameMode::Survival;
        }
        let summon = |game: &mut Game, name: &str, pos| {
            game.summon(&format!("minecraft:{name}"), pos, Compound::new())
                .unwrap()
        };
        match f[..] {
            [
                "hunt",
                hunter,
                "owned",
                owned,
                "prey",
                prey,
                "target",
                expected,
            ] => {
                let s = summon(&mut game, hunter, at);
                if owned == "true" {
                    tame(game.entities.mob_mut(s), keeper);
                    game.players[0].position = [8.5, 80., 13.5];
                }
                let victim = summon(&mut game, prey, other);
                game.entities.mob_mut(victim).no_ai = true;
                game.world.set_day_time(18000);
                let health = game.entities.mob(victim).health;
                let hit = (0..100).any(|_| {
                    game.world.tick();
                    game.tick_entities();
                    game.entities.mob(victim).health < health
                });
                let actual = if hit {
                    game.entities.mob(victim).type_id.name()
                } else {
                    "none"
                };
                assert_eq!(actual, expected, "{row}");
            }
            ["family", "flee", kind, trial, first] => {
                let samples = flights.entry(kind).or_default();
                let trial = trial.parse::<usize>().unwrap();
                assert_eq!(samples.len(), trial);
                let first = first.parse::<usize>().unwrap();
                let tick = flight(&mut game, kind, checked as u64 + 1);
                samples.push((if first == 0 { 61 } else { first }, tick));
            }
            ["avoid", kind, "start", d, _, _, "max", max] => {
                let s = summon(&mut game, kind, at);
                let d = d.parse::<f64>().unwrap();
                game.players[0].position[0] = at[0] + d;
                assert_eq!(
                    game.companion_goal(s, None).unwrap().feet[0] < at[0],
                    max.parse::<f64>().unwrap() > d
                );
            }
            ["wolfheal", food, "max", max, "health", health] => {
                let s = summon(&mut game, "wolf", at);
                tame(game.entities.mob_mut(s), keeper);
                game.entities.mob_mut(s).health = 10.;
                game.players[0].inventory.set_slot(
                    HOTBAR.start,
                    loot::farm_stack(food.trim_start_matches("minecraft:"), 4),
                );
                assert!(game.use_mob_item(0, s, Hand::Main));
                assert_eq!(
                    game.entities.mob(s).max_health(),
                    max.parse::<f32>().unwrap()
                );
                assert_eq!(game.entities.mob(s).health, health.parse::<f32>().unwrap());
            }
            ["cat", "far", "tame", expected] => {
                game.players[0].position = other;
                let s = summon(&mut game, "cat", at);
                game.players[0]
                    .inventory
                    .set_slot(HOTBAR.start, loot::farm_stack("cod", 64));
                for _ in 0..64 {
                    game.use_mob_item(0, s, Hand::Main);
                    if owner(game.entities.mob(s)).is_some() {
                        break;
                    }
                }
                assert_eq!(
                    owner(game.entities.mob(s)) == Some(keeper),
                    expected == "true"
                );
            }
            [
                "cookie",
                "dead",
                dead,
                "source",
                source,
                "by",
                "Keeper",
                "poison",
                poison,
                ..,
            ] => {
                let s = summon(&mut game, "parrot", at);
                game.players[0]
                    .inventory
                    .set_slot(HOTBAR.start, loot::farm_stack("cookie", 4));
                assert!(game.use_mob_item(0, s, Hand::Main));
                let bird = game.entities.mob(s);
                assert_eq!(bird.health <= 0., dead == "true");
                assert_eq!(
                    bird.player_damage_ticks > 0,
                    source == "minecraft:player_attack"
                );
                assert_eq!(bird.effects.level("minecraft:poison") > 0, poison == "true");
            }
            ["sitbreed", "babies", expected] | ["ocelot", "child", expected] => {
                let wolf = f[0] == "sitbreed";
                let kind = if wolf { "wolf" } else { "ocelot" };
                let a = summon(&mut game, kind, at);
                let b = summon(&mut game, kind, [9.5, 80., 8.5]);
                for s in [a, b] {
                    let mob = game.entities.mob_mut(s);
                    if wolf {
                        tame(mob, keeper);
                    } else {
                        mob.state[0] |= TRUST;
                    }
                    mob.goals.set_in_love(600);
                }
                if wolf {
                    game.entities.mob_mut(b).state[0] |= SIT;
                }
                for _ in 0..60 {
                    game.animal_goal(a, None);
                    game.animal_goal(b, None);
                }
                let kids: Vec<_> = game
                    .entities
                    .mob_slots()
                    .map(|s| game.entities.mob(s))
                    .filter(|m| m.age < 0)
                    .collect();
                if wolf {
                    assert_eq!(kids.len().to_string(), expected);
                } else {
                    assert_eq!(kids[0].state[0] & TRUST != 0, expected == "true");
                }
            }
            [
                "tamepack",
                "sibling",
                tame_target,
                "wild",
                wild_target,
                "angerB",
                _,
            ]
            | ["wildpack", "tame", tame_target, "wild", wild_target] => {
                let victim = summon(&mut game, "wolf", [6.5, 80., 8.5]);
                let sibling = summon(&mut game, "wolf", [4.5, 80., 8.5]);
                let wild = summon(&mut game, "wolf", [2.5, 80., 8.5]);
                if f[0] == "tamepack" {
                    tame(game.entities.mob_mut(victim), keeper);
                }
                tame(game.entities.mob_mut(sibling), keeper);
                game.players[0].position = [8.5, 80., 14.5];
                game.players[1].position = [10.5, 80., 8.5];
                game.players[1].vitals = Default::default();
                for _ in 0..5 {
                    game.world.tick();
                    game.tick_entities();
                }
                let stranger = game.players[1].entity_id;
                let attacker = Some((stranger, game.players[1].position));
                assert!(game.damage_mob(victim, 1., "minecraft:player_attack", attacker, 0, false));
                let mut targets = [0; 2];
                for _ in 0..40 {
                    game.world.tick();
                    game.tick_entities();
                    for (target, wolf) in targets.iter_mut().zip([sibling, wild]) {
                        let id = game.entities.mob(wolf).goal_target;
                        if id != 0 {
                            *target = id;
                        }
                    }
                }
                let expected = [tame_target, wild_target].map(|name| match name {
                    "Stranger" => stranger,
                    "none" => 0,
                    _ => panic!("{row}"),
                });
                assert_eq!(targets, expected, "{row}");
            }
            ["hutcoat", "day", day, ..] => {
                use std::collections::BTreeMap;
                game.world
                    .set_day_time(day.parse::<i64>().unwrap() * 24000 + 18000);
                let mut expected: BTreeMap<_, u32> = row
                    .split_once('{')
                    .unwrap()
                    .1
                    .strip_suffix('}')
                    .unwrap()
                    .split(", ")
                    .map(|entry| {
                        let (coat, count) = entry.split_once("@hut=").unwrap();
                        (coat, count.parse().unwrap())
                    })
                    .collect();
                // Forty draws regularly miss a legal coat. At 256 the chance
                // of missing any of the eleven full moon coats is below 1 in a billion.
                const TRIALS: u32 = 256;
                assert_eq!(
                    expected.values().sum::<u32>(),
                    TRIALS,
                    "record catPlots again"
                );
                let mut coats = BTreeMap::new();
                for _ in 0..TRIALS {
                    game.entities = Entities::new(game.world.mob_registry());
                    game.spawn_local_cat(BlockPos::new(8, 80, 8), true);
                    let cat = game.entities.mob(game.entities.mob_slots().next().unwrap());
                    let coat = cat.ty.variant_name(cat.variant, false).unwrap();
                    *coats.entry(coat).or_insert(0u32) += 1;
                }
                for (coat, count) in coats {
                    let want = expected
                        .remove(coat)
                        .unwrap_or_else(|| panic!("unexpected {coat}: {row}"));
                    let share = f64::from(count + want) / (2. * f64::from(TRIALS));
                    let spread = (2. * f64::from(TRIALS) * share * (1. - share)).sqrt();
                    assert!(
                        f64::from(count.abs_diff(want)) <= 5. * spread,
                        "{coat}: {count} vs {want}, {row}"
                    );
                }
                assert!(expected.is_empty(), "missing {expected:?}: {row}");
            }
            ["pvp", "defence", "Stranger"] | ["tame", "retaliate", "Stranger", ..] => {
                let s = summon(&mut game, "wolf", at);
                tame(game.entities.mob_mut(s), keeper);
                game.players[1].position = other;
                let attacker = Some((game.players[1].entity_id, other));
                if f[0] == "pvp" {
                    game.players[0].spawn_protection = 0;
                    assert!(game.hurt_from(
                        0,
                        crate::vitals::DamageKind::named("minecraft:player_attack").unwrap(),
                        1.,
                        attacker
                    ));
                } else {
                    assert!(game.damage_mob(s, 1., "minecraft:player_attack", attacker, 0, false));
                    for _ in 0..2 {
                        game.tick();
                    }
                    assert_eq!(
                        crate::entity::mob::anger(game.entities.mob(s))
                            .unwrap()
                            .target,
                        Some(game.players[1].uuid.as_u128())
                    );
                }
                assert_eq!(game.wolf_target(s).unwrap().feet, other);
            }
            ["parrot", "follow", "min", d] => {
                let s = summon(&mut game, "parrot", at);
                tame(game.entities.mob_mut(s), keeper);
                game.players[0].position[0] = at[0] + d.parse::<f64>().unwrap();
                assert!(game.companion_goal(s, None).is_none());
            }
            ["breed", kind @ ("wolf" | "cat"), "child", nbt] => {
                check_inheritance(&mut game, kind, nbt)
            }
            ["village", _, "cats", count] | ["hut", "cats", count, ..] => {
                let hut = f[0] == "hut";
                if !hut {
                    for x in 0..f[1].parse::<i32>().unwrap() {
                        let s = summon(&mut game, "villager", other);
                        game.entities
                            .mob_mut(s)
                            .villager_mut()
                            .unwrap()
                            .memories
                            .home = Some(crate::entity::mob::villager::Place {
                            dimension: 0,
                            pos: BlockPos::new(x, 80, 4),
                        });
                    }
                }
                for x in 1..10 {
                    game.spawn_local_cat(BlockPos::new(x, 80, 8), hut);
                }
                assert_eq!(
                    game.entities
                        .mob_slots()
                        .filter(|&s| game.entities.mob(s).type_id.name() == CAT)
                        .count()
                        .to_string(),
                    count
                );
            }
            ["gifts", ref items @ ..] => {
                let s = summon(&mut game, "cat", at);
                let mut found = std::collections::BTreeSet::new();
                for _ in 0..512 {
                    let drops = loot::entity_roll(
                        &mut game.world,
                        "minecraft:gameplay/cat_morning_gift",
                        game.entities.mob(s),
                        None,
                    );
                    assert_eq!(drops.len(), 1);
                    found.insert(drops[0].item().name());
                }
                assert_eq!(found.into_iter().collect::<Vec<_>>(), items);
            }
            [
                "shoulder",
                "sounds",
                "set",
                "true",
                "imitate",
                _,
                "ambient",
                expected,
                ..,
            ]
            | ["sitting", "sounds", "imitate", expected, ..] => {
                use glowberry_data::packets::play::clientbound as ids;
                use glowberry_protocol::Reader;
                game.players[0].position = at;
                game.players[0].vitals.fall_distance = 0.;
                let s = summon(&mut game, "parrot", at);
                let bird = game.entities.mob_mut(s);
                tame(bird, keeper);
                bird.ticks = 120;
                // The probe keeps the player on the ground as well.
                game.players[0].on_ground = true;
                let perched = f[0] == "shoulder";
                if perched {
                    assert!(game.fly_parrot(s, None));
                    game.sweep_entities();
                } else {
                    bird.state[0] |= SIT;
                }
                summon(&mut game, "zombie", other);
                let ambient = SoundEventId::from_name("minecraft:entity.parrot.ambient").unwrap();
                let imitate =
                    SoundEventId::from_name("minecraft:entity.parrot.imitate.zombie").unwrap();
                while packets.try_recv().is_ok() {}
                let mut calls = 0_i32;
                let mut copies = 0_i32;
                // The short plots did not record how long the zombie survived.
                // Only compare rates for the full plot with a roof.
                let duration = f
                    .iter()
                    .position(|&word| word == "ticks")
                    .map(|i| f[i + 1].parse::<usize>().unwrap());
                for _ in 0..duration.unwrap_or(4000) {
                    if perched {
                        game.tick_shoulders();
                    } else {
                        game.fly_parrot(s, None);
                    }
                    while let Ok(body) = packets.try_recv() {
                        let mut r = Reader::new(&body);
                        if r.varint().unwrap() == ids::SOUND {
                            let id = r.varint().unwrap() - 1;
                            calls += i32::from(id == i32::from(ambient.0));
                            copies += i32::from(id == i32::from(imitate.0));
                        }
                    }
                }
                let expected = expected.parse::<i32>().unwrap();
                let heard = if perched { calls } else { copies };
                if expected > 0 {
                    assert!(heard > 0, "{row}");
                }
                if duration.is_some() {
                    assert!(
                        (heard - expected).abs() <= if perched { 45 } else { 25 },
                        "{row}: {heard}"
                    );
                    if perched {
                        assert!(
                            (copies - f[5].parse::<i32>().unwrap()).abs() < 45,
                            "{row}: {copies}"
                        );
                    }
                }
                game.release_parrots(0);
            }
            ["choice", kind, count] => {
                summon(&mut game, "zombie", other);
                summon(&mut game, "skeleton", [16.5, 80., 8.5]);
                let selected = (0..128).any(|_| game.imitation(at).unwrap().ends_with(kind));
                assert_eq!(selected, count != "0");
            }
            [
                "owner",
                "attack",
                "minecraft:pig",
                "anger",
                _,
                "angry_at",
                "true",
            ] => {
                let s = summon(&mut game, "wolf", at);
                tame(game.entities.mob_mut(s), keeper);
                let pig = summon(&mut game, "pig", other);
                game.alert_wolves(pig, 0);
                assert_eq!(game.wolf_target(s).unwrap().feet, other);
            }
            ["despawn", "ocelot", age, trust, removed] => {
                let s = summon(&mut game, "ocelot", at);
                game.entities.mob_mut(s).ticks = age.parse().unwrap();
                if trust == "true" {
                    game.entities.mob_mut(s).state[0] |= TRUST;
                }
                for p in &mut game.players {
                    p.position[0] = 160.5;
                }
                assert_eq!(game.check_despawn(s, 0), removed == "true");
            }
            [
                "shoulder",
                case @ ("fall03" | "fall06" | "still" | "feetwater"),
                "set",
                _,
                "kept",
                kept,
                ..,
            ] => {
                game.players[0].position = at;
                if case == "feetwater" {
                    game.world.set_block(BlockPos::new(8, 80, 8), block::WATER);
                }
                let s = summon(&mut game, "parrot", at);
                let bird = game.entities.mob_mut(s);
                tame(bird, keeper);
                bird.ticks = 120;
                // The probe keeps the player on the ground as well.
                game.players[0].on_ground = true;
                assert!(game.fly_parrot(s, None));
                game.sweep_entities();
                game.players[0].vitals.fall_distance = match case {
                    "fall03" => 0.3,
                    "fall06" => 0.6,
                    _ => 0.,
                };
                game.tick_shoulders();
                assert_eq!(
                    game.players[0]
                        .data
                        .as_ref()
                        .unwrap()
                        .data
                        .contains(SHOULDERS[0]),
                    kept == "true"
                );
                game.release_parrots(0);
                game.world.set_block(BlockPos::new(8, 80, 8), block::AIR);
            }
            _ => continue,
        }
        checked += 1;
    }
    if trace.contains("family flee") {
        assert_eq!(flights.len(), 5);
    }
    let mut differences = Vec::new();
    for (kind, samples) in flights {
        assert_eq!(samples.len(), 256);
        for limit in [4, 10, 60] {
            let expected = samples.iter().filter(|&&(t, _)| t <= limit).count();
            let actual = samples.iter().filter(|&&(_, t)| t <= limit).count();
            let result = format!("{kind} by {limit}: {actual} vs {expected}");
            eprintln!("{result}");
            if !super::super::chase::rate_matches(expected, samples.len(), actual, samples.len()) {
                differences.push(result);
            }
        }
    }
    assert!(differences.is_empty(), "{}", differences.join("\n"));
    assert!(checked >= 6);
}

fn check_inheritance(game: &mut Game, kind: &str, nbt: &str) {
    let (a, b) = if kind == "wolf" {
        ("ashen", "rusty")
    } else {
        ("tabby", "black")
    };
    let make = |variant: &str, colour: i8| {
        Compound::new()
            .with("variant", format!("minecraft:{variant}"))
            .with("CollarColor", colour)
    };
    let name = format!("minecraft:{kind}");
    let x = game.summon(&name, [8.5, 80., 8.5], make(a, 1)).unwrap();
    let y = game.summon(&name, [9.5, 80., 8.5], make(b, 2)).unwrap();
    for s in [x, y] {
        tame(game.entities.mob_mut(s), game.players[0].uuid);
    }
    let first = game.entities.mob(x);
    let second = game.entities.mob(y);
    let mut child = Mob::new(test_type(&name), 1, first.pos);
    let offspring = child.ty.breeding.as_ref().unwrap().offspring;
    // Every observed combination must be reachable, including mixed parents.
    for _ in 0..512 {
        offspring(&mut child, first, second, 0, &mut game.rng);
        let variant = child.ty.variant_name(child.variant, false).unwrap();
        let voice = child.ty.variant_name(child.voice, true).unwrap();
        if nbt.contains(&format!(",variant:\"{variant}\""))
            && nbt.contains(&format!("CollarColor:{}b", child.state[1]))
            && nbt.contains(&format!("sound_variant:\"{voice}\""))
        {
            assert_eq!(owner(&child), owner(first));
            assert_eq!(child.health, child.max_health());
            return;
        }
    }
    panic!("unreachable child {nbt}");
}

#[test]
fn a_creeper_looks_out_for_cats_only_when_it_makes_up_its_mind() {
    let (_dir, mut watch) = super::super::replay::staged(
        "case flee 12
        0 cmd summon cat 8.5 160 8.5 {NoAI:1b}
        0 cmd summon creeper 10.5 160 8.5 {}",
    );
    let [cat, slot] = ["E0", "E1"].map(|name| watch.find(name));
    let game = &mut watch.replay.game;
    assert!(game.entities.mob(slot).visiting().is_some());
    game.entities.mob_mut(cat).pos[0] = 60.;
    let mob = game.entities.mob_mut(slot);
    mob.ticks += u32::from(mob.goal_update());
    // It runs on in between, and then sees that the cat has gone.
    assert!(game.companion_goal(slot, None).is_some());
    game.entities.mob_mut(slot).ticks += 1;
    assert!(game.companion_goal(slot, None).is_none());
    watch.replay.game.world.shutdown();
}
