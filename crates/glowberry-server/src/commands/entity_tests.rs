//! `/attribute`, `/damage`, `/ride` and `/rotate` where they could go wrong:
//! numbers with no bottom, and things that die, leave or change dimension
//! before a command is through with them.

use super::{replay::Replay, *};
use crate::entity::{fireball::Fireball, projectile::Thrown, saved::TALLEST};

const FLAT: &str = r#"{"level-type": "minecraft:flat", "generate-structures": "false"}"#;

fn open(files: &[(&str, &str)]) -> Replay {
    let dir = tempfile::tempdir().unwrap();
    let pack = dir.path().join("datapacks/pack");
    for (name, text) in files {
        let file = pack.join("data/p/function").join(name);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text).unwrap();
    }
    if !files.is_empty() {
        let meta = r#"{"pack":{"description":"","min_format":[120,0],"max_format":1000}}"#;
        std::fs::write(pack.join("pack.mcmeta"), meta).unwrap();
    }
    let mut replay = Replay::open(dir, FLAT);
    replay.join("Alice");
    replay.join("Bob");
    replay.arrive();
    replay.run("gamerule spawn_mobs false");
    replay.run("gamerule natural_health_regeneration false");
    // Nothing hurts whoever has just joined.
    replay.wait(3.5);
    replay
}

/// What a command counts to, or -1 if it can't be read.
fn result(replay: &mut Replay, command: &str) -> i32 {
    replay.value(command).1[1].parse().unwrap()
}

fn succeeds(replay: &mut Replay, command: &str) -> bool {
    replay.value(command).1[0] == "1"
}

#[test]
fn numbers_without_bounds_stay_in_bounds() {
    let mut replay = open(&[]);
    for bad in ["NaN", "Infinity", "-Infinity"] {
        let command = format!("attribute Alice scale base set {bad}");
        assert!(!succeeds(&mut replay, &command), "{command}");
        assert!(
            !succeeds(&mut replay, &format!("rotate Alice {bad} 0")),
            "{bad}"
        );
    }
    // Commands take no exponents, so this is written out.
    let huge = format!("{:.0}", 1e200);
    // An attribute keeps what it was given and is read within its range.
    assert!(succeeds(
        &mut replay,
        &format!("attribute Alice max_health base set {huge}")
    ));
    assert_eq!(result(&mut replay, "attribute Alice max_health get"), 1024);
    replay.run("effect give Alice instant_health 1 20 true");
    assert_eq!(replay.game.players[0].vitals.health, 1024.);
    assert!(succeeds(
        &mut replay,
        &format!("attribute Alice max_health base set -{huge}")
    ));
    assert_eq!(result(&mut replay, "attribute Alice max_health get"), 1);
    replay.wait(0.1);
    assert_eq!(replay.game.players[0].vitals.health, 1.);

    replay.run("summon pig 3.5 -60 3.5 {Tags:[p],NoAI:1b}");
    let lowest = format!("-{huge}");
    for (yaw, pitch) in [(&*huge, "0"), ("0", &*lowest), ("99999", "99999")] {
        replay.run(&format!("rotate @e[tag=p] {yaw} {pitch}"));
        replay.run(&format!("rotate Alice {yaw} {pitch}"));
        let slot = replay.game.entities.all_slots().next().unwrap();
        let [yaw, pitch] = replay.game.entities.rotation(slot);
        assert!(yaw.is_finite() && pitch.abs() <= 90., "{yaw} {pitch}");
        let player = &replay.game.players[0];
        assert!(player.yaw.is_finite() && player.pitch.abs() <= 90.);
    }
    // More than a float can hold is refused, and as much as one can only kills.
    let hit = |amount| format!("damage @e[tag=p,limit=1] {amount} generic");
    assert_eq!(result(&mut replay, &hit(huge)), -1);
    assert!(succeeds(&mut replay, &hit(format!("{:.0}", 3e38))));
    replay.wait(1.5);
    assert_eq!(result(&mut replay, "execute if entity @e[tag=p]"), 0);
}

#[test]
fn body_lifetime_matches_vanilla() {
    let Some(path) = std::env::var_os("GLOWBERRY_BODY_TRACE") else {
        return;
    };
    let mut replay = open(&[]);
    let victim = replay.game.players[1].entity_id;
    dispatch(&mut replay.game, Sender::Player(0), "kill Bob", 4);
    let mut tick = 0;
    for row in std::fs::read_to_string(path).unwrap().lines() {
        let Some(body) = row.strip_prefix("body\t") else {
            continue;
        };
        let mut fields = body.split('\t');
        assert_eq!(fields.next().unwrap().parse::<usize>().unwrap(), tick);
        if tick != 0 {
            replay.tick();
        }
        let players = &replay.game.players;
        assert_eq!(
            players[1].vitals.is_dead(),
            fields.next() == Some("true"),
            "{row}"
        );
        let removed = fields.next() == Some("true");
        assert_eq!(!players[0].peers.contains(&victim), removed, "{row}");
        assert_eq!(players[1].peers.is_empty(), removed, "{row}");
        tick += 1;
    }
    assert!(tick > 20);
}

#[test]
fn a_converted_mob_leaves_its_size_behind() {
    let mut replay = open(&[]);
    replay.run("execute at Alice run summon pig ~ ~ ~ {NoAI:1b,Tags:[\"z\"]}");
    replay.run("attribute @e[tag=z,limit=1] scale base set 2");
    replay.run("effect give @e[tag=z] speed 100 0");
    replay.run("attribute @e[tag=z,limit=1] movement_speed modifier remove effect.speed");
    let game = &mut replay.game;
    let slot = game.entities.mob_slots().next().unwrap();
    assert_eq!(game.entities.mob(slot).effects.body_scale(), 2.);
    let (.., piglin) = game.convert_mob(slot, "minecraft:zombified_piglin", false);
    let piglin = game.entities.mob(piglin);
    assert_eq!(piglin.effects.body_scale(), 1.);
    let speed = glowberry_data::StaticRegistry::get("minecraft:attribute")
        .unwrap()
        .id_of("minecraft:movement_speed")
        .unwrap();
    assert_eq!(piglin.effects.modifiers(speed as u16).count(), 1);
}

#[test]
fn a_players_pearl_keeps_its_owner() {
    let mut replay = open(&[]);
    let owner = replay.game.players[0].uuid.as_u128();
    let mut pearl = Fireball::new(9, [4.5, -50., 4.5], [0.; 3]);
    pearl.throw(Thrown::Pearl);
    pearl.id = 9999;
    pearl.owner = owner;
    pearl.player_pearl = true;
    pearl.no_gravity = true;
    replay.game.entities.add_fireball(pearl);
    replay.run("data merge entity @e[type=ender_pearl,limit=1] {Owner:[I;1,2,3,4],Tags:[\"p\"]}");
    replay.run("data remove entity @e[tag=p,limit=1] Owner");
    assert_eq!(result(&mut replay, "execute if entity @e[tag=p]"), 1);
    assert!(
        replay
            .game
            .entities
            .player_pearls()
            .all(|p| p.owner == owner)
    );
}

const PEARL_RIDER: &str = "if data entity Bob ender_pearls[0].Passengers[0]";

fn ridden_pearl() -> Replay {
    let mut replay = Replay::open_on_threads(tempfile::tempdir().unwrap(), FLAT);
    replay.join("Alice");
    replay.join("Bob");
    replay.arrive();
    replay.run("gamerule spawn_mobs false");
    replay.run("summon ender_pearl 4 -50 4 {Owner:[I;0,0,0,2],NoGravity:1b,Tags:[v],Passengers:[{id:pig,NoAI:1b,Tags:[r]}]}");
    replay.tick();
    assert!(replay.test(PEARL_RIDER));
    assert!(replay.test("if data entity @e[tag=v,limit=1] Passengers[0]"));
    assert!(replay.game.entities.snapshot(replay.tagged("v")).is_none());
    replay.game.save_and_flush();
    replay
}

fn after_kill(replay: &Replay) -> Replay {
    let dir = tempfile::tempdir().unwrap();
    super::functions::tests::copy(replay.dir.path(), dir.path());
    let mut restored = Replay::open_on_threads(dir, FLAT);
    restored.rejoin("Alice");
    restored.arrive();
    restored.rejoin("Bob");
    restored.arrive();
    assert_eq!(result(&mut restored, "execute if entity @e[tag=r]"), 1);
    restored
}

#[test]
fn a_pearl_survives_same_tick_rejoin_before_sweeping() {
    let mut replay = ridden_pearl();
    let uuid = replay.game.entities.identity(replay.tagged("v")).1;
    replay.leave("Bob");
    replay.game.flush_dimensions();
    let data = glowberry_anvil::PlayerData::read(replay.dir.path(), 2)
        .unwrap()
        .unwrap();
    let (joining, _packets) = replay.joining("Bob");
    replay.game.join(joining, Ok(Some(data)));
    replay.tick();
    let mut live = replay.game.entities.player_pearls();
    assert_eq!(live.next().map(|p| p.uuid), Some(uuid));
    assert!(live.next().is_none());
}

#[test]
fn a_pearl_shutdown_leaves_the_watchdog_at_rest() {
    let mut replay = ridden_pearl();
    let (mut watched, resting) = crate::watchdog::Watched::probe();
    watched.rest();
    replay.game.watched = Some(watched);
    replay.game.shutdown();
    assert!(resting());
}

#[test]
fn a_pearl_riders_logout_keeps_the_tree_with_its_owner() {
    let mut replay = ridden_pearl();
    replay.ride(Some("r"));
    replay.leave("Alice");
    replay.game.flush_dimensions();
    assert_eq!(replay.game.world.homes().outstanding()[0], 0);
    assert!(replay.test(PEARL_RIDER));
    replay.game.save_and_flush();
    let mut restored = after_kill(&replay);
    assert!(restored.test(PEARL_RIDER));
    assert_eq!(restored.game.players[0].controls.vehicle, 0);
}

#[test]
fn a_pearl_saves_its_rider_through_an_autosave_and_kill() {
    let replay = ridden_pearl();
    let mut restored = after_kill(&replay);
    assert!(restored.test(PEARL_RIDER));
    restored.run("data merge entity @e[tag=v,limit=1] {Motion:[0d,1.8d,0d]}");
    restored.wait(0.2);
    assert!(!restored.test("if entity @e[tag=v]"));
    assert_eq!(restored.game.entities.mob(restored.tagged("r")).vehicle, 0);
}

#[test]
fn a_pearl_saves_one_dismounted_rider_on_logout_then_kill() {
    let mut replay = ridden_pearl();
    replay.leave("Bob");
    replay.game.flush_dimensions();
    let mut restored = after_kill(&replay);
    assert!(!restored.test(PEARL_RIDER));
    assert!(mount(&mut restored, "r", "v"));
    assert!(restored.test(PEARL_RIDER));
}

#[test]
fn a_pearl_releases_its_rider_even_if_the_chunk_needs_a_retry() {
    use crate::world::entity_homes::Failures;

    let mut replay = ridden_pearl();
    replay.game.world.homes().fail(Failures {
        reads: false,
        writes: true,
    });
    replay.leave("Bob");
    replay.game.flush_dimensions();
    let file = glowberry_anvil::PlayerData::read(replay.dir.path(), 2)
        .unwrap()
        .unwrap();
    let pearl = file.data.list("ender_pearls").unwrap()[0]
        .as_compound()
        .unwrap();
    assert!(!pearl.contains("Passengers"));
    assert_eq!(replay.game.world.homes().outstanding()[2], 1);
    replay.game.world.homes().fail(Failures::default());
    let writes = watch_mount(&replay);
    check_mount(&mut replay, writes);
    assert_eq!(replay.game.world.homes().outstanding(), [0; 3]);
}

#[test]
fn a_pearl_transfers_the_released_mount_to_its_player_before_logout() {
    let mut replay = ridden_pearl();
    replay.ride(Some("r"));
    replay.leave("Bob");
    replay.game.flush_dimensions();
    let mut restored = after_kill(&replay);
    assert!(!restored.test(PEARL_RIDER));

    assert_eq!(
        restored.game.players[0].controls.vehicle,
        restored.game.entities.identity(restored.tagged("r")).0
    );
}

#[test]
fn a_pearl_owner_write_failure_leaves_the_mount_with_its_rider() {
    let mut replay = ridden_pearl();
    replay.ride(Some("r"));
    let file = replay.dir.path().join(format!(
        "players/data/{}.dat.tmp",
        replay.game.players[1].uuid
    ));
    std::fs::create_dir_all(file).unwrap();
    replay.leave("Bob");
    replay.game.flush_dimensions();
    assert_eq!(replay.game.world.homes().outstanding()[0], 0);
    let mut restored = after_kill(&replay);
    assert!(!restored.test(PEARL_RIDER));
    assert_eq!(
        restored.game.players[0].controls.vehicle,
        restored.game.entities.identity(restored.tagged("r")).0
    );
}

#[test]
fn a_pearl_riders_spare_survives_a_kill_if_the_new_player_file_fails() {
    let mut replay = ridden_pearl();
    replay.ride(Some("r"));
    let file = replay.dir.path().join(format!(
        "players/data/{}.dat.tmp",
        replay.game.players[0].uuid
    ));
    std::fs::create_dir_all(file).unwrap();
    replay.leave("Bob");
    replay.game.flush_dimensions();
    let mut restored = after_kill(&replay);
    assert!(!restored.test(PEARL_RIDER));
    assert!(mount(&mut restored, "r", "v"));
}

#[test]
fn a_pearl_ignores_a_failed_write_in_another_region_on_logout() {
    let mut replay = ridden_pearl();
    let region = Dimension::Overworld
        .folder(replay.dir.path())
        .join("entities/r.2.0.mca");
    std::fs::create_dir_all(&region).unwrap();
    replay.run("summon pig 1030 -50 4 {NoAI:1b}");
    replay.game.save_and_flush();
    assert_ne!(replay.game.world.homes().outstanding()[2], 0);
    replay.leave("Bob");
    replay.game.flush_dimensions();
    assert_ne!(replay.game.world.homes().outstanding()[2], 0);
    let mut restored = after_kill(&replay);
    assert!(!restored.test(PEARL_RIDER));
}

#[test]
fn a_pearl_releases_a_player_and_a_mob_on_owner_death() {
    let mut replay = ridden_pearl();
    replay.game.acknowledge_spawn(1);
    replay.run("summon ender_pearl 6 -50 4 {Owner:[I;0,0,0,2],NoGravity:1b,Tags:[second]}");
    replay.ride(Some("second"));
    assert_ne!(replay.game.players[0].controls.vehicle, 0);
    replay.run("kill Bob");
    assert_eq!(replay.game.players[0].controls.vehicle, 0);
    assert_eq!(replay.game.entities.mob(replay.tagged("r")).vehicle, 0);
    replay.game.save_and_flush();
    let mut restored = after_kill(&replay);
    assert!(!restored.test("if entity @e[type=ender_pearl]"));
    assert_eq!(restored.game.players[0].controls.vehicle, 0);
}

#[test]
fn a_pearl_loaded_from_a_chunk_stays_there_when_its_owner_leaves() {
    let mut replay = ridden_pearl();
    let mut chunk_pearl = Fireball::new(99, [7., -50., 4.], [0.; 3]);
    chunk_pearl.throw(Thrown::Pearl);
    chunk_pearl.owner = 2;
    chunk_pearl.no_gravity = true;
    replay.game.restore_entity(
        crate::entity::saved::StoredEntity::Fireball(chunk_pearl),
        9999,
    );
    assert_eq!(replay.game.entities.player_pearls().count(), 1);
    replay.game.save_and_flush();
    replay.leave("Bob");
    replay.game.flush_dimensions();
    let mut restored = after_kill(&replay);
    assert_eq!(
        result(&mut restored, "execute if entity @e[type=ender_pearl]"),
        2
    );
    assert_eq!(restored.game.entities.player_pearls().count(), 1);
}

#[test]
fn a_pearl_in_both_files_restores_only_once() {
    let mut replay = ridden_pearl();
    let owner = glowberry_anvil::PlayerData::read(replay.dir.path(), 2)
        .unwrap()
        .unwrap();
    let slot = replay.tagged("v");
    replay.game.entities.fireball_mut(slot).player_pearl = false;
    replay.game.save_and_flush();
    owner.write(replay.dir.path(), 2).unwrap();
    let mut restored = after_kill(&replay);
    assert_eq!(result(&mut restored, "execute if entity @e[tag=v]"), 1);
}

#[test]
fn a_pearl_refuses_a_rider_already_loaded_from_the_world() {
    let mut replay = ridden_pearl();
    let owner = glowberry_anvil::PlayerData::read(replay.dir.path(), 2)
        .unwrap()
        .unwrap();
    replay.leave("Bob");
    replay.game.flush_dimensions();
    // Vanilla saves the pearl with Passengers even when it leaves the pig
    // in the loaded chunk. Recreate that input using the in-flight snapshot.
    let dir = tempfile::tempdir().unwrap();
    super::functions::tests::copy(replay.dir.path(), dir.path());
    owner.write(dir.path(), 2).unwrap();
    let mut restored = Replay::open_on_threads(dir, FLAT);
    restored.rejoin("Alice");
    restored.arrive();
    assert!(restored.test("if entity @e[tag=r]"));
    restored.rejoin("Bob");
    restored.arrive();
    assert!(!restored.test(PEARL_RIDER));
    assert!(restored.test("if entity @e[tag=v]"));
    assert_eq!(result(&mut restored, "execute if entity @e[tag=r]"), 1);
}

#[test]
fn removing_the_pumpkins_modifier_shows_its_wearer() {
    let mut replay = open(&[]);
    replay.run("item replace entity Alice armor.head with carved_pumpkin");
    replay.tick();
    assert_eq!(replay.game.players[0].waypoint_range(true), 0.);
    let id = "waypoint_transmit_range modifier remove waypoint_transmit_range_hide";
    assert!(succeeds(&mut replay, &format!("attribute Alice {id}")));
    assert_eq!(replay.game.players[0].waypoint_range(true), 60_000_000.);
    replay.run("item replace entity Alice armor.head with air");
    replay.tick();
    replay.run("item replace entity Alice armor.head with carved_pumpkin");
    replay.tick();
    assert_eq!(replay.game.players[0].waypoint_range(true), 0.);
}

#[test]
fn nobody_sends_orbs_to_a_body_that_has_gone() {
    let mut replay = open(&[]);
    dispatch(&mut replay.game, Sender::Player(0), "kill Bob", 4);
    for _ in 0..21 {
        replay.tick();
    }
    let at = replay.game.players[1].position;
    replay.game.spawn_experience(at, 5);
    assert!(replay.game.entities.orb_slots().next().is_some());
    assert!(replay.game.players[1].tracking.is_empty());
}

#[test]
fn a_command_outlives_what_it_kills() {
    let mut replay = open(&[
        (
            "kill_mount.mcfunction",
            "ride @e[tag=a,limit=1] mount @e[tag=b,limit=1]\nkill @e[tag=b]\nride @e[tag=a,limit=1] dismount\nride Bob mount @e[tag=b,limit=1]\nattribute @e[tag=b,limit=1] scale base set 2\nsummon armor_stand 1 -60 1 {Tags:[done]}",
        ),
        (
            "die.mcfunction",
            "damage @s 1000 generic\nattribute @s max_health base set 26\nrotate @s 10 10\nride @s mount @e[tag=c,limit=1]\nswing @s\nenchant @s sharpness\nsummon armor_stand 1 -60 1 {Tags:[done]}",
        ),
    ]);
    for x in 0..6 {
        replay.run(&format!("summon pig {x}.5 -60 3.5 {{Tags:[herd]}}"));
    }
    // Each hits its nearest, itself, so nobody is left to run the last.
    replay.run("execute as @e[tag=herd] at @s run damage @e[tag=herd,sort=nearest,limit=1] 1000");
    assert_eq!(result(&mut replay, "execute if entity @e[tag=herd]"), 0);

    for (tag, x) in [("a", 3), ("b", 5), ("c", 7)] {
        replay.run(&format!("summon pig {x}.5 -60 3.5 {{Tags:[{tag}]}}"));
    }
    replay.run("function p:kill_mount");
    assert_eq!(result(&mut replay, "execute if entity @e[tag=done]"), 1);
    assert_eq!(result(&mut replay, "execute if entity @e[tag=a]"), 1);

    // On the death screen a player still has attributes, and goes nowhere.
    replay.run("execute as Bob run function p:die");
    assert_eq!(result(&mut replay, "execute if entity @e[tag=done]"), 2);
    assert!(replay.game.players[1].vitals.is_dead());
    assert_eq!(result(&mut replay, "attribute Bob max_health base get"), 26);
    assert!(!succeeds(&mut replay, "damage Bob 5"));
    replay.wait(1.5);
}

#[test]
fn riders_and_attributes_cross_dimensions() {
    let mut replay = open(&[]);
    replay.run("summon pig 3.5 -60 3.5 {Tags:[p],NoAI:1b}");
    replay.run("execute in minecraft:the_nether run forceload add 0 0");
    replay.wait(0.);
    replay.run("attribute Bob max_health base set 30");
    replay.run("ride Bob mount @e[tag=p,limit=1]");
    // Leaving takes Bob off, and there is no way back on from afar.
    replay.run("execute in minecraft:the_nether run tp Bob 0.5 200 0.5");
    assert!(!succeeds(&mut replay, "ride Bob mount @e[tag=p,limit=1]"));
    assert!(!succeeds(&mut replay, "ride @e[tag=p,limit=1] mount Bob"));
    assert_eq!(result(&mut replay, "attribute Bob max_health get"), 30);
    let bob = replay.game.locate(2).unwrap();
    replay.game.acknowledge_spawn(bob);
    replay.game.enter(Dimension::Overworld);
    assert!(succeeds(&mut replay, "damage Bob 3 generic"));
    assert!(succeeds(&mut replay, "rotate Bob 40 5"));
    replay.game.enter(Dimension::Nether);
    let bob = &replay.game.players[0];
    assert_eq!((bob.name.as_str(), bob.vitals.health), ("Bob", 17.));
    assert_eq!([bob.yaw, bob.pitch], [40., 5.]);
    replay.game.enter(Dimension::Overworld);
}

#[test]
fn a_tree_built_by_command_survives_a_log_out() {
    let mut replay = open(&[]);
    for tag in ["low", "mid"] {
        replay.run(&format!("summon pig 3.5 -60 3.5 {{Tags:[{tag}],NoAI:1b}}"));
    }
    replay.run("ride @e[tag=mid,limit=1] mount @e[tag=low,limit=1]");
    replay.run("ride Bob mount @e[tag=mid,limit=1]");
    replay.run("attribute Bob scale modifier add p:tall 0.5 add_value");
    replay.run("attribute @e[tag=mid,limit=1] max_health base set 14");
    // Neither the top nor the bottom can carry the rest again.
    assert!(!succeeds(
        &mut replay,
        "ride @e[tag=low,limit=1] mount @e[tag=mid,limit=1]"
    ));
    replay.leave("Bob");
    assert_eq!(result(&mut replay, "execute if entity @e[type=pig]"), 0);
    replay.rejoin("Bob");
    replay.arrive();
    let stack = "execute as @e[tag=low] on passengers if entity @s[tag=mid] on passengers if entity @s[name=Bob]";
    assert_eq!(result(&mut replay, stack), 1);
    assert_eq!(result(&mut replay, "attribute Bob scale get 10"), 15);
    let mid = "attribute @e[tag=mid,limit=1] max_health base get";
    assert_eq!(result(&mut replay, mid), 14);
}

fn mount(replay: &mut Replay, rider: &str, vehicle: &str) -> bool {
    let command = format!("ride @e[tag={rider},limit=1] mount @e[tag={vehicle},limit=1]");
    succeeds(replay, &command)
}

/// Summons entities tagged with a name and their floor, each on the last.
fn build(replay: &mut Replay, name: &str, ground: &str, x: i32, floors: usize) {
    replay.frozen = true;
    for floor in 1..=floors {
        let kind = if floor == 1 { ground } else { "armor_stand" };
        replay.run(&format!(
            "summon {kind} {x}.5 -60 3.5 {{Tags:[{name}{floor}],NoAI:1b,NoGravity:1b}}"
        ));
        if floor > 1 {
            let below = format!("{name}{}", floor - 1);
            assert!(mount(replay, &format!("{name}{floor}"), &below), "{below}");
        }
    }
    replay.frozen = false;
}

/// How many sit on one another from this one up, players included.
fn height(replay: &Replay, tag: &str) -> usize {
    let entities = &replay.game.entities;
    let id = entities.identity(replay.tagged(tag)).0;
    std::iter::successors(Some(id), |&id| entities.links.riders(id).next()).count()
}

#[test]
fn the_tallest_stack_survives_a_restart() {
    const HALF: usize = TALLEST / 2;
    let mut replay = open(&[]);
    build(&mut replay, "a", "armor_stand", 3, TALLEST);
    build(&mut replay, "b", "armor_stand", 5, HALF);
    build(&mut replay, "c", "armor_stand", 7, HALF);
    build(&mut replay, "d", "armor_stand", 9, HALF + 1);
    build(&mut replay, "e", "armor_stand", 11, 1);
    let top = |name, floors: usize| format!("{name}{floors}");
    let before = replay.field("entity @e[tag=d1,limit=1]", "Pos");
    for (rider, vehicle) in [
        ("e1", top("a", TALLEST)),
        ("a1", top("e", 1)),
        ("d1", top("b", HALF)),
    ] {
        assert!(!mount(&mut replay, rider, &vehicle), "{rider} on {vehicle}");
    }
    assert_eq!(replay.field("entity @e[tag=d1,limit=1]", "Pos"), before);
    assert!(mount(&mut replay, "c1", &top("b", HALF)));
    // A player adds nothing to what is saved.
    let climb = format!("ride Alice mount @e[tag={},limit=1]", top("a", TALLEST));
    assert!(succeeds(&mut replay, &climb));
    replay.wait(0.5);

    let stands = "execute if entity @e[type=armor_stand]";
    let all = (TALLEST + HALF * 3 + 2) as i32;
    assert_eq!(result(&mut replay, stands), all);
    let mut replay = replay.reopen(FLAT);
    replay.rejoin("Alice");
    replay.arrive();
    assert_eq!(result(&mut replay, stands), all);
    let heights = ["a1", "b1", "d1", "e1"].map(|tag| height(&replay, tag));
    assert_eq!(heights, [TALLEST + 1, TALLEST, HALF + 1, 1]);
}

/// Boats and carts take a mob aboard by themselves, with all that it carries.
#[test]
fn nothing_picks_up_a_stack_that_is_too_tall() {
    let mut replay = open(&[]);
    let mut x = 0;
    for vehicle in ["oak_boat", "minecart"] {
        for (floors, boards) in [(TALLEST - 1, true), (TALLEST, false)] {
            x += 4;
            let name = format!("{vehicle}{floors}_");
            build(&mut replay, &name, "pig", x, floors);
            replay.run(&format!(
                "summon {vehicle} {x}.5 -60 3.5 {{Motion:[0.3d,0d,0d]}}"
            ));
            replay.wait(0.2);
            let pig = replay.tagged(&format!("{name}1"));
            assert_eq!(replay.game.entities.parent(pig).is_some(), boards, "{name}");
            replay.run("kill @e[type=!player]");
            replay.wait(0.1);
        }
    }
}

/// A maximum that comes down waits for the next turn, unless a hit gets
/// through first.
#[test]
fn a_hit_leaves_no_more_than_a_lowered_maximum() {
    let mut replay = open(&[]);
    for (kind, who, harm) in [
        ("pig", "@e[tag=pig,limit=1]", "magic"),
        ("armor_stand", "@e[tag=armor_stand,limit=1]", "on_fire"),
        ("player", "Bob", "magic"),
    ] {
        if kind != "player" {
            replay.run(&format!(
                "summon {kind} 3.5 -60 3.5 {{Tags:[{kind}],NoAI:1b}}"
            ));
        }
        replay.run(&format!("attribute {who} max_health base set 40"));
        replay.run(&format!("effect give {who} instant_health 1 5 true"));
        replay.wait(0.1);
        // No turns between these commands.
        replay.frozen = true;
        let health = |replay: &mut Replay| replay.field(&format!("entity {who}"), "Health");
        assert_eq!(health(&mut replay), "40.0f", "{kind}");
        replay.run(&format!("attribute {who} max_health base set 10"));
        assert_eq!(health(&mut replay), "40.0f", "{kind}");
        // Any fire at all takes a set amount off a stand.
        if kind != "armor_stand" {
            replay.run(&format!("damage {who} 0 {harm}"));
            assert_eq!(health(&mut replay), "40.0f", "{kind}");
        }
        replay.run(&format!("damage {who} 2.75 {harm}"));
        assert_eq!(health(&mut replay), "10.0f", "{kind}");
        replay.frozen = false;
    }
}

/// Most entities never meet a command, so asking about one costs nothing.
#[test]
fn an_attribute_is_listed_from_its_first_write() {
    let mut replay = open(&[]);
    replay.run("summon minecraft:cow 3.5 -60 3.5 {NoAI:1b}");
    let extra = |replay: &Replay| {
        let slot = replay.game.entities.all_slots().next().unwrap();
        replay.game.entities.mob(slot).extra.is_some()
    };
    let before = extra(&replay);
    let cow = "attribute @e[type=cow,limit=1] max_health";
    assert_eq!(result(&mut replay, &format!("{cow} get")), 10);
    assert_eq!(extra(&replay), before);
    assert!(succeeds(&mut replay, &format!("{cow} base set 10")));
    let listed =
        "if data entity @e[type=cow,limit=1] attributes[{id:'minecraft:max_health',base:10d}]";
    assert!(replay.test(listed));
    assert!(succeeds(&mut replay, &format!("{cow} base set 11")));
    assert!(extra(&replay));
    assert!(succeeds(&mut replay, &format!("{cow} base reset")));
    assert!(replay.test(listed));
    assert!(replay.game.players[0].attributes.is_none());
}

#[test]
fn summoned_mobs_roll_the_recorded_spawn_traits() {
    let mut replay = open(&[]);
    replay.frozen = true;
    let names: Vec<_> = replay.game.world.mob_registry().names().collect();
    for name in names {
        let slot = replay
            .game
            .summon_command(name, [2., -40., 2.], None)
            .unwrap();
        let data = replay.game.entities.snapshot_data(slot).unwrap();
        let bonus = data
            .list("attributes")
            .unwrap_or_default()
            .iter()
            .filter_map(|entry| entry.as_compound()?.list("modifiers"))
            .flatten()
            .any(|m| {
                m.as_compound().and_then(|m| m.str("id")) == Some("minecraft:random_spawn_bonus")
            });
        assert_eq!(
            bonus,
            !matches!(name, "minecraft:mannequin" | "minecraft:cave_spider"),
            "{name}"
        );
        assert_eq!(
            data.contains("LeftHanded"),
            name != "minecraft:mannequin",
            "{name}"
        );
    }
}

#[test]
fn a_changed_follow_range_still_has_a_removable_spawn_bonus() {
    let mut replay = open(&[]);
    replay.run("summon cow 3.5 -60 3.5");
    let range = "attribute @e[type=cow,limit=1] follow_range";
    assert!(succeeds(&mut replay, &format!("{range} base set 17")));
    let remove = format!("{range} modifier remove minecraft:random_spawn_bonus");
    assert!(succeeds(&mut replay, &remove));
    assert!(!succeeds(&mut replay, &remove));
    assert_eq!(result(&mut replay, &format!("{range} get")), 17);
}

#[test]
fn taking_off_armour_removes_a_replacement_with_the_same_id() {
    let mut replay = open(&[]);
    for kind in ["pig", "armor_stand"] {
        replay.run(&format!("summon {kind} 3.5 -60 3.5 {{NoAI:1b}}"));
        let who = format!("@e[type={kind},limit=1]");
        let equip = format!("item replace entity {who} armor.chest with");
        let armour = format!("attribute {who} armor");
        replay.run(&format!("{equip} diamond_chestplate"));
        replay.tick();
        for edit in [
            "remove minecraft:armor.chestplate",
            "add minecraft:armor.chestplate 3 add_value",
        ] {
            assert!(
                succeeds(&mut replay, &format!("{armour} modifier {edit}")),
                "{kind} {edit}"
            );
        }
        assert_eq!(result(&mut replay, &format!("{armour} get")), 3);
        replay.frozen = true;
        let gear = "equipment:{chest:{id:'minecraft:air'}}";
        let attributes =
            "attributes:[{id:'minecraft:scale',base:1.5d},{id:'minecraft:gravity',base:0.2d}]";
        assert!(succeeds(
            &mut replay,
            &format!("data merge entity {who} {{{gear},{attributes}}}")
        ));
        assert_eq!(result(&mut replay, &format!("{armour} get")), 3, "{kind}");
        assert_eq!(
            result(&mut replay, &format!("attribute {who} scale get 10")),
            15
        );
        replay.frozen = false;
        replay.tick();
        assert_eq!(result(&mut replay, &format!("{armour} get")), 0, "{kind}");
    }
}

#[test]
fn taking_a_stands_item_updates_the_other_viewer() {
    use glowberry_protocol::{
        encode,
        packets::{block::Hand, play::UpdateAttributes},
    };

    let mut replay = open(&[]);
    for line in [
        "tp Alice 0.5 -60 0.5",
        "tp Bob 0.5 -60 2.5",
        "summon armor_stand 1.5 -60 1.5 {Tags:[it],ShowArms:1b}",
        r#"item replace entity @e[tag=it,limit=1] weapon.mainhand with stick[attribute_modifiers=[{id:"p:a",type:"max_health",amount:5,operation:"add_value",slot:"mainhand"}]]"#,
    ] {
        replay.run(line);
    }
    replay.wait(0.25);
    for edit in ["remove p:a", "add p:a 3 add_value"] {
        assert!(succeeds(
            &mut replay,
            &format!("attribute @e[tag=it,limit=1] max_health modifier {edit}")
        ));
    }
    let stand = replay.tagged("it");
    let entity_id = replay.game.entities.stand(stand).id;
    replay.seen = Some(Vec::new());
    assert!(replay.game.use_stand(0, entity_id, Hand::Main, [0.; 3]));
    replay.receive();
    let reset = encode(&UpdateAttributes {
        entity_id,
        attributes: &[(glowberry_data::attribute::MAX_HEALTH.into(), 20., &[])],
    });
    assert!(
        replay
            .seen
            .unwrap()
            .iter()
            .any(|(name, packet)| name == "Bob" && *packet == reset)
    );
}

#[test]
fn picking_up_better_armour_resets_the_other_viewers_attribute_on_the_next_turn() {
    use glowberry_protocol::{encode, packets::play::UpdateAttributes};

    let mut replay = open(&[]);
    for line in [
        "difficulty normal",
        "time set 18000",
        "tp Alice 0.5 -60 0.5",
        "tp Bob 0.5 -60 2.5",
        "summon zombie 4.5 -60 1.5 {Tags:[it],CanPickUpLoot:1b,attributes:[{id:movement_speed,base:0}]}",
        r#"item replace entity @e[tag=it,limit=1] armor.head with leather_helmet[attribute_modifiers=[{id:"p:a",type:"max_health",amount:5,operation:"add_value",slot:"head"}]]"#,
    ] {
        replay.run(line);
    }
    replay.wait(0.25);
    let target = "attribute @e[tag=it,limit=1] max_health";
    for edit in ["remove p:a", "add p:a 3 add_value"] {
        assert!(succeeds(&mut replay, &format!("{target} modifier {edit}")));
    }
    let slot = replay.tagged("it");
    let reset = encode(&UpdateAttributes {
        entity_id: replay.game.entities.mob(slot).id,
        attributes: &[(glowberry_data::attribute::MAX_HEALTH.into(), 20., &[])],
    });
    let saw_reset = |replay: &Replay| {
        replay
            .seen
            .as_ref()
            .unwrap()
            .iter()
            .any(|(name, packet)| name == "Bob" && *packet == reset)
    };
    replay.seen = Some(Vec::new());
    replay.run("summon item 4.5 -60 1.5 {Item:{id:diamond_helmet},PickupDelay:0}");
    assert_eq!(
        replay
            .game
            .entities
            .mob(slot)
            .equipment("head")
            .item()
            .name(),
        "minecraft:diamond_helmet"
    );
    assert!(!saw_reset(&replay));
    replay.tick();
    assert!(saw_reset(&replay));
    assert_eq!(result(&mut replay, &format!("{target} get")), 20);
}

#[test]
fn a_falling_chicken_flaps_after_the_changed_gravity() {
    let mut replay = open(&[]);
    replay.frozen = true;
    replay.run("summon chicken 3.5 90 3.5 {Tags:[bird]}");
    replay.run("attribute @e[tag=bird,limit=1] gravity base set 0.2");
    let bird = replay.tagged("bird");
    for speed in [
        -0.11760000228881837,
        -0.18674880498046878,
        -0.2274083017545045,
    ] {
        replay.tick();
        assert!((replay.game.entities.mob(bird).vel[1] - speed).abs() < 1e-12);
    }
}

#[test]
fn an_empty_item_summon_leaves_only_its_passenger() {
    let mut replay = open(&[]);
    replay.frozen = true;
    for extra in ["", ",Passengers:[{id:'minecraft:pig'}]"] {
        assert!(succeeds(
            &mut replay,
            &format!("summon item 2 -40 2 {{Item:{{id:'minecraft:air'}}{extra}}}")
        ));
        assert!(!replay.test("if entity @e[type=item]"));
        assert_eq!(replay.test("if entity @e[type=pig]"), !extra.is_empty());
    }
    replay.tick();
    assert!(replay.test("if entity @e[type=pig]"));
    assert!(!replay.game.entities.links.any_riders());
}

#[test]
fn only_the_rider_gets_a_second_seat_packet() {
    use glowberry_data::packets::play::clientbound::{PLAYER_POSITION, SET_PASSENGERS};
    let mut replay = open(&[]);
    replay.frozen = true;
    replay.run("summon cow 4.5 -60 9.5 {NoAI:1b,Tags:[mount]}");
    replay.tick();
    for (command, expected) in [
        (
            "ride Bob mount @e[tag=mount,limit=1]",
            [PLAYER_POSITION, SET_PASSENGERS, SET_PASSENGERS],
        ),
        (
            "gamemode spectator Bob",
            [SET_PASSENGERS, PLAYER_POSITION, SET_PASSENGERS],
        ),
    ] {
        replay.seen = Some(Vec::new());
        replay.run(command);
        let seen = replay.seen.take().unwrap();
        let packets = |name: &str| {
            seen.iter()
                .filter(|(who, _)| who == name)
                .map(|(_, bytes)| glowberry_protocol::Reader::new(bytes).varint().unwrap())
                .filter(|&kind| matches!(kind, SET_PASSENGERS | PLAYER_POSITION))
                .collect::<Vec<_>>()
        };
        assert_eq!(packets("Alice"), [SET_PASSENGERS]);
        assert_eq!(packets("Bob"), expected);
    }
}

#[test]
fn a_removed_mount_releases_the_player_before_it_disappears() {
    use glowberry_data::packets::play::clientbound as id;
    let mut replay = open(&[]);
    replay.frozen = true;
    replay.run("summon item 4.5 -48 9.5 {NoGravity:1b,PickupDelay:200,Item:{id:'minecraft:stone'},Tags:[v]}");
    replay.run("summon pig 3.5 -55 3.5 {NoAI:1b,NoGravity:1b,Tags:[a]}");
    assert!(mount(&mut replay, "a", "v"));
    replay.run("ride Bob mount @e[tag=v,limit=1]");
    replay.tick();
    replay.seen = Some(Vec::new());
    replay.run("kill @e[tag=v]");
    let seen = replay.seen.take().unwrap();
    let packets = |name: &str| {
        seen.iter()
            .filter(|(who, _)| who == name)
            .map(|(_, bytes)| glowberry_protocol::Reader::new(bytes).varint().unwrap())
            .filter(|&kind| {
                matches!(
                    kind,
                    id::SET_PASSENGERS | id::PLAYER_POSITION | id::REMOVE_ENTITIES
                )
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(
        packets("Bob"),
        [id::SET_PASSENGERS, id::PLAYER_POSITION, id::REMOVE_ENTITIES]
    );
    assert_eq!(packets("Alice"), [id::REMOVE_ENTITIES]);
    assert_eq!(replay.game.players[1].position, [4.5, -48., 9.5]);
    assert_eq!(
        replay.game.entities.mob(replay.tagged("a")).pos,
        [4.5, -47.75, 9.5]
    );
    assert!(!replay.game.entities.links.has_root_riders());
}

#[test]
fn an_exploding_crystal_leaves_its_rider_with_the_blast_impulse() {
    let mut replay = open(&[]);
    replay.frozen = true;
    replay.run("summon end_crystal 4.5 -48 9.5 {Tags:[v]}");
    replay.run("summon pig 3.5 -55 3.5 {NoAI:1b,NoGravity:1b,Tags:[a],Health:200f,attributes:[{id:'minecraft:max_health',base:200d}]}");
    assert!(mount(&mut replay, "a", "v"));
    replay.tick();
    let pig = replay.tagged("a");
    let crystal = replay.tagged("v");
    assert!(replay.game.hit_crystal(crystal, None, true));
    replay.tick();
    let pig = replay.game.entities.mob(pig);
    assert_eq!(pig.vehicle, 0);
    assert_eq!(pig.pos[1], -46.);
    assert!((pig.vel[1] - 5. / 6.).abs() < 1e-6, "{:?}", pig.vel);
}

#[test]
fn an_upward_projectile_can_hit_its_own_rider() {
    for kind in ["arrow", "fireball", "wither_skull"] {
        let mut replay = open(&[]);
        replay.frozen = true;
        replay.run(&format!(
            "summon {kind} 4.5 -48 9.5 {{NoGravity:1b,Tags:[v]}}"
        ));
        replay.run("summon pig 3.5 -55 3.5 {NoAI:1b,NoGravity:1b,Tags:[a],Health:200f,attributes:[{id:'minecraft:max_health',base:200d}]}");
        assert!(mount(&mut replay, "a", "v"));
        replay.tick();
        let pig = replay.tagged("a");
        replay.run("data merge entity @e[tag=v,limit=1] {Motion:[0d,1.8d,0d]}");
        replay.tick();
        let pig = replay.game.entities.mob(pig);
        assert_eq!(pig.vehicle, 0, "{kind}");
        assert!(pig.health < 200., "{kind}");
    }
}

#[test]
fn a_fireball_can_hit_a_nested_player_but_passes_below_a_dragons_parts() {
    for (kind, survives) in [("item_display", false), ("ender_dragon", true)] {
        let mut replay = open(&[]);
        replay.frozen = true;
        replay.run("effect give Bob resistance 100 4 true");
        replay.run("summon fireball 4.5 -48 9.5 {NoGravity:1b,Tags:[v]}");
        replay.run(&format!(
            "summon {kind} 3.5 -55 3.5 {{NoAI:1b,NoGravity:1b,Tags:[a]}}"
        ));
        assert!(mount(&mut replay, "a", "v"));
        replay.tick();
        if kind == "item_display" {
            assert!(succeeds(&mut replay, "ride Bob mount @e[tag=a,limit=1]"));
            replay.tick();
        }
        replay.run("data merge entity @e[tag=v,limit=1] {Motion:[0d,1.8d,0d]}");
        replay.tick();
        assert_eq!(replay.test("if entity @e[tag=v]"), survives, "{kind}");
    }
}

#[test]
fn command_riders_move_with_an_object_and_save_with_it() {
    let mut replay = open(&[]);
    for (i, (kind, extra, height)) in [
        ("arrow", "", 0.5),
        ("snowball", "", 0.25),
        ("fireball", "", 1.),
        (
            "item",
            ",Item:{id:'minecraft:stone'},PickupDelay:32767s",
            0.25,
        ),
        ("experience_orb", ",Value:1", 0.5),
        ("end_crystal", "", 2.),
        ("item_frame", ",Facing:1b,block_pos:[I;2,-60,9]", 0.5),
        ("tnt", ",fuse:100", f64::from(0.98_f32)),
    ]
    .into_iter()
    .enumerate()
    {
        replay.frozen = true;
        let tag = format!("v{i}");
        let rider = format!("a{i}");
        replay.run(&format!(
            "summon {kind} 2.5 -60 9.5 {{NoGravity:1b,Tags:[{tag}]{extra}}}"
        ));
        replay.run(&format!(
            "summon pig 3.5 -60 3.5 {{NoAI:1b,Tags:[{rider}]}}"
        ));
        assert!(mount(&mut replay, &rider, &tag), "{kind}");
        replay.tick();
        let entities = &replay.game.entities;
        let vehicle = replay.tagged(&tag);
        let mut expected = entities.identity(vehicle).2;
        expected[1] += height;
        let actual = entities.mob(replay.tagged(&rider)).pos;
        assert!(
            actual
                .iter()
                .zip(expected)
                .all(|(a, b)| (a - b).abs() < 1e-6),
            "{kind} {actual:?} {expected:?}"
        );
        let saved = entities.snapshot(vehicle).unwrap().into_nbt().unwrap();
        let tree =
            crate::entity::saved::EntityTree::read(&saved, replay.game.world.mob_registry(), 0)
                .unwrap();
        assert_eq!(tree.passengers.len(), 1, "{kind}");
        assert_eq!(
            tree.passengers[0].entity.uuid(),
            Some(entities.identity(replay.tagged(&rider)).1)
        );
        replay.frozen = false;
        replay.run("kill @e[type=!player]");
        replay.wait(1.1);
    }
}

/// Setting the block that is already there changes only its data, which a
/// comparator beside it has to hear about.
#[test]
fn a_block_set_again_tells_its_comparator() {
    let mut replay = open(&[]);
    replay.run("setblock 3 -60 3 barrel");
    replay.run("setblock 4 -60 3 comparator[facing=west]");
    replay.wait(0.5);
    replay.run("setblock 3 -60 3 barrel{Items:[{Slot:0b,id:\"stone\",count:64}]}");
    replay.wait(0.5);
    assert!(replay.test("if block 4 -60 3 comparator[powered=true]"));
}

/// Record the copies a kill would leave after each write, including the
/// interval between replacing a player file and writing the next chunk.
fn watch_mount(replay: &Replay) -> std::sync::Arc<std::sync::Mutex<Vec<usize>>> {
    use glowberry_anvil::{
        Compression, EntityChunk, PlayerData, RegionStorage, entities::overworld_folder,
    };
    use glowberry_nbt::Compound;
    fn contains(tree: &Compound, uuid: u128) -> bool {
        crate::entity::saved::read_uuid(tree, "UUID") == Some(uuid)
            || tree
                .list("Passengers")
                .into_iter()
                .flatten()
                .any(|tag| contains(tag.as_compound().unwrap(), uuid))
    }
    let (_, uuid, _) = replay.game.entities.identity(replay.tagged("r"));
    let path = replay.dir.path().to_owned();
    let writes = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let record = writes.clone();
    replay.game.world.homes().observe_writes(move || {
        let mut copies = 0;
        for owner in [1, 2] {
            if let Some(file) = PlayerData::read(&path, owner).unwrap() {
                if let Some(tree) = file
                    .data
                    .compound("RootVehicle")
                    .and_then(|v| v.compound("Entity"))
                {
                    copies += usize::from(contains(tree, uuid));
                }
                for pearl in file.data.list("ender_pearls").into_iter().flatten() {
                    copies += usize::from(contains(pearl.as_compound().unwrap(), uuid));
                }
            }
        }
        let mut region = RegionStorage::new(overworld_folder(&path), Compression::default(), 1);
        if let Some(bytes) = region.read(0, 0).unwrap() {
            let chunk = EntityChunk::from_bytes(&bytes).unwrap();
            copies += chunk.entities.iter().filter(|e| contains(e, uuid)).count();
        }
        record.lock().unwrap().push(copies);
    });
    writes
}

fn saved_horse() -> Replay {
    let mut replay = Replay::open_on_threads(tempfile::tempdir().unwrap(), FLAT);
    replay.join("Alice");
    replay.join("Bob");
    replay.arrive();
    replay.run("gamerule spawn_mobs false");
    replay.run("summon horse 4 -50 4 {NoAI:1b,Tame:1b,Tags:[r]}");
    replay.ride(Some("r"));
    replay.game.save_and_flush();
    assert!(replay.test("if data entity Alice RootVehicle.Entity"));
    replay
}

fn check_mount(replay: &mut Replay, writes: std::sync::Arc<std::sync::Mutex<Vec<usize>>>) {
    replay.game.flush_dimensions();
    let copies = writes.lock().unwrap().clone();
    assert!(copies.iter().all(|n| (1..=2).contains(n)), "{copies:?}");
    assert_eq!(copies.last(), Some(&1));
    after_kill(replay);
}

#[test]
fn mount_crash_after_dismount_and_logout() {
    let mut replay = saved_horse();
    let writes = watch_mount(&replay);
    replay.ride(None);
    replay.leave("Alice");
    check_mount(&mut replay, writes);
}

#[test]
fn mount_crash_after_dismount_and_autosave() {
    let mut replay = saved_horse();
    let writes = watch_mount(&replay);
    replay.ride(None);
    replay.game.save();
    check_mount(&mut replay, writes);
}

#[test]
fn mount_crash_after_pearl_lands() {
    let mut replay = ridden_pearl();
    replay.run("data merge entity @e[tag=v,limit=1] {Motion:[0d,1.8d,0d]}");
    replay.wait(0.2);
    assert!(!replay.test("if entity @e[tag=v]"));
    let writes = watch_mount(&replay);
    replay.leave("Bob");
    check_mount(&mut replay, writes);
}

#[test]
fn mount_crash_after_changing_riders() {
    let mut replay = saved_horse();
    let writes = watch_mount(&replay);
    replay.ride(None);
    replay.run("ride Bob mount @e[tag=r,limit=1]");
    assert!(replay.test("if data entity Bob RootVehicle.Entity"));
    replay.leave("Alice");
    replay.game.flush_dimensions();
    after_kill(&replay);
    let saved = glowberry_anvil::PlayerData::read(replay.dir.path(), 2)
        .unwrap()
        .unwrap();
    assert!(saved.data.contains("RootVehicle"));
    replay.game.save_and_flush();
    check_mount(&mut replay, writes);
}

#[test]
fn swapping_mounts_does_not_leave_both_player_files_waiting() {
    let mut replay = saved_horse();
    replay.run("summon horse 6 -50 4 {NoAI:1b,Tame:1b,Tags:[second]}");
    replay.run("ride Bob mount @e[tag=second,limit=1]");
    replay.game.save_and_flush();
    let writes = watch_mount(&replay);
    replay.ride(None);
    replay.run("ride Bob dismount");
    replay.ride(Some("second"));
    replay.run("ride Bob mount @e[tag=r,limit=1]");
    replay.game.save_and_flush();
    check_mount(&mut replay, writes);
    let saved = glowberry_anvil::PlayerData::read(replay.dir.path(), 2)
        .unwrap()
        .unwrap();
    let horse = saved
        .data
        .compound("RootVehicle")
        .unwrap()
        .compound("Entity")
        .unwrap();
    assert_eq!(
        crate::entity::saved::read_uuid(horse, "UUID"),
        Some(replay.game.entities.identity(replay.tagged("r")).1)
    );
}

#[test]
fn mount_crash_a_dead_horse_cannot_hold_up_the_previous_riders_inventory() {
    let mut replay = saved_horse();
    replay.run("summon horse 6 -50 4 {NoAI:1b,Tame:1b,Tags:[second]}");
    replay.run("ride Bob mount @e[tag=second,limit=1]");
    replay.game.save_and_flush();
    replay.ride(None);
    replay.run("ride Bob dismount");
    replay.run("ride Bob mount @e[tag=r,limit=1]");
    replay.run("give Alice diamond 3");
    replay.leave("Alice");
    replay.run("kill @e[tag=r]");
    replay.game.shutdown();
    let saved = glowberry_anvil::PlayerData::read(replay.dir.path(), 1)
        .unwrap()
        .unwrap();
    assert!(!saved.data.contains("RootVehicle"));
    assert!(saved.inventory().any(
        |(_, item)| item.str("id") == Some("minecraft:diamond") && item.int("count") == Some(3)
    ));
}

#[test]
fn mount_crash_swap_then_logout_while_io_is_paused() {
    let mut replay = saved_horse();
    replay.run("summon horse 6 -50 4 {NoAI:1b,Tame:1b,Tags:[second]}");
    replay.run("ride Bob mount @e[tag=second,limit=1]");
    replay.game.save_and_flush();
    replay.ride(None);
    replay.run("ride Bob dismount");
    replay.ride(Some("second"));
    replay.run("ride Bob mount @e[tag=r,limit=1]");
    let writes = watch_mount(&replay);
    let resume = replay.game.world.pause_io();
    replay.leave("Bob");
    replay.game.save();
    drop(resume);
    replay.game.save_and_flush();
    check_mount(&mut replay, writes);
    assert_eq!(replay.game.world.homes().outstanding(), [0; 3]);
}

#[test]
fn a_dead_mount_clears_the_riders_seat_before_correcting_position() {
    use glowberry_data::packets::play::clientbound::{
        PLAYER_POSITION, REMOVE_ENTITIES, SET_PASSENGERS,
    };
    let mut replay = open(&[]);
    replay.run("summon cow 4.5 -60 9.5 {NoAI:1b,Tags:[mount]}");
    replay.run("ride Bob mount @e[tag=mount,limit=1]");
    replay.seen = Some(Vec::new());
    replay.run("kill @e[tag=mount]");
    for _ in 0..20 {
        replay.tick();
    }
    let seen = replay.seen.unwrap();
    let packets = |name: &str| {
        seen.iter()
            .filter(|(who, _)| who == name)
            .map(|(_, bytes)| glowberry_protocol::Reader::new(bytes).varint().unwrap())
            .filter(|&kind| matches!(kind, SET_PASSENGERS | PLAYER_POSITION | REMOVE_ENTITIES))
            .collect::<Vec<_>>()
    };
    assert_eq!(packets("Alice"), [REMOVE_ENTITIES]);
    assert_eq!(
        packets("Bob"),
        [SET_PASSENGERS, PLAYER_POSITION, REMOVE_ENTITIES]
    );
}

#[test]
fn damage_bypasses_invulnerability_without_creative_destruction() {
    let mut replay = open(&[]);
    replay.frozen = true;
    replay.run("gamemode creative Alice");
    let target = "@e[tag=guarded,limit=1]";
    for kind in [
        "item",
        "experience_orb",
        "oak_boat",
        "minecart",
        "end_crystal",
    ] {
        let contents = if kind == "item" {
            r#"Item:{id:"minecraft:stone",count:1},"#
        } else {
            ""
        };
        let summon = format!("summon {kind} ~ ~20 ~ {{{contents}Invulnerable:1b,Tags:[guarded]}}");
        for source in ["out_of_world", "generic_kill", "generic by Alice"] {
            assert!(succeeds(&mut replay, &summon));
            let hit = |amount, damage| format!("damage {target} {amount} {damage}");
            assert_eq!(result(&mut replay, &hit(1, "generic")), 0);
            assert_eq!(result(&mut replay, &hit(1, source)), 1, "{kind} {source}");
            let gone = kind == "end_crystal"
                || (source == "generic by Alice" && matches!(kind, "oak_boat" | "minecart"));
            let exists = format!("execute if entity {target}");
            if !gone {
                assert!(succeeds(&mut replay, &exists));
                assert_eq!(result(&mut replay, &hit(1, "generic")), 0);
                if matches!(kind, "item" | "experience_orb") {
                    assert_eq!(
                        result(&mut replay, &format!("data get entity {target} Health")),
                        4
                    );
                }
                assert_eq!(result(&mut replay, &hit(4, source)), 1);
            }
            assert!(!succeeds(&mut replay, &exists), "{kind} {source}");
        }
    }
}

#[test]
fn damage_credits_a_creative_player_in_another_dimension() {
    let mut replay = open(&[]);
    replay.run("gamemode creative Bob");
    replay.run("execute in minecraft:the_nether run tp Bob 0.5 200 0.5");
    assert_eq!(
        replay.game.locate(2).map(|_| replay.game.dimension()),
        Some(Dimension::Nether)
    );
    replay.game.enter(Dimension::Overworld);
    replay.frozen = true;
    for kind in [
        "experience_orb",
        "oak_boat",
        "pig",
        "armor_stand",
        "item_frame",
        "end_crystal",
    ] {
        assert!(succeeds(
            &mut replay,
            &format!("summon {kind} ~ ~20 ~ {{Invulnerable:1b,Tags:[guarded]}}")
        ));
        assert!(
            succeeds(
                &mut replay,
                "damage @e[tag=guarded,limit=1] 5 player_attack by Bob"
            ),
            "{kind}"
        );
        replay.run("kill @e[tag=guarded]");
    }
}

#[test]
fn a_bypass_drops_the_chest_cart_but_creative_only_drops_its_contents() {
    let mut replay = open(&[]);
    replay.frozen = true;
    replay.run("gamemode creative Alice");
    for (source, cart) in [("out_of_world", 1), ("generic by Alice", 0)] {
        replay.run(r#"summon chest_minecart ~ ~2 ~ {Invulnerable:1b,Items:[{Slot:0b,id:"minecraft:diamond",count:3}]}"#);
        assert!(succeeds(
            &mut replay,
            &format!("damage @e[type=chest_minecart,limit=1] 5 {source}")
        ));
        let drops = |name: &str| {
            replay
                .game
                .entities
                .slots()
                .filter(|slot| slot.pool() == crate::entity::ITEMS)
                .map(|slot| &replay.game.entities.item(slot).stack)
                .filter(|stack| stack.item().name() == name)
                .map(|stack| stack.count())
                .sum::<i32>()
        };
        assert_eq!(drops("minecraft:diamond"), 3);
        assert_eq!(drops("minecraft:chest_minecart"), cart);
        replay.run("kill @e[type=item]");
    }
}

#[test]
fn creative_fire_and_blast_hits_prime_tnt_carts() {
    let mut replay = open(&[]);
    replay.frozen = true;
    replay.run("gamemode creative Alice");
    let target = "@e[type=tnt_minecart,limit=1]";
    for (rule, source) in [
        (true, "in_fire"),
        (true, "explosion"),
        (false, "in_fire"),
        (false, "generic"),
    ] {
        replay.run(&format!("gamerule tnt_explodes {rule}"));
        replay.run("summon tnt_minecart ~ ~2 ~ {Invulnerable:1b,Motion:[1d,0d,0d]}");
        assert!(succeeds(
            &mut replay,
            &format!("damage {target} 1 {source} by Alice")
        ));
        if source == "generic" {
            assert!(!replay.test("if entity @e[type=tnt_minecart]"));
        } else {
            assert!(replay.test("if entity @e[type=tnt_minecart]"));
            let fuse = result(&mut replay, &format!("data get entity {target} fuse"));
            assert!((0..=38).contains(&fuse), "{source}: {fuse}");
        }
        replay.run("kill @e[type=tnt_minecart]");
    }
}

#[test]
fn damage_looting_uses_the_player_behind_a_cross_dimension_hit() {
    use crate::packs::tests::{Server, alone};
    if !alone() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    Server::write(
        &dir.path().join("datapacks/test"),
        &[(
            "data/minecraft/loot_table/entities/cow.json",
            r#"{"type":"minecraft:entity","pools":[{"rolls":1,"entries":[{
            "type":"minecraft:item","name":"minecraft:diamond",
            "modifier":[{"type":"minecraft:enchanted_count_increase","count":1,"enchantment":"minecraft:looting"}]
        }]}]}"#,
        )],
    );
    let mut replay = Replay::open(dir, FLAT);
    replay.join("Alice");
    replay.join("Bob");
    replay.arrive();
    replay.run(r#"item replace entity Bob weapon.mainhand with diamond_sword[enchantments={"minecraft:looting":3}]"#);
    replay.run("execute in minecraft:the_nether run tp Bob 0.5 200 0.5");
    replay.frozen = true;
    replay.run("summon cow ~ ~2 ~ {Tags:[victim]}");
    assert!(succeeds(
        &mut replay,
        "damage @e[tag=victim,limit=1] 99 generic by Alice from Bob"
    ));
    assert_eq!(
        result(
            &mut replay,
            "data get entity @e[type=item,limit=1] Item.count"
        ),
        4
    );
}
