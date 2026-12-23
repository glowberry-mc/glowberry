//! `/attribute`, `/damage`, `/ride` and `/rotate` where they could go wrong:
//! numbers with no bottom, and things that die, leave or change dimension
//! before a command is through with them.

use super::{replay::Replay, *};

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

/// Most entities never meet a command, so asking about one costs nothing.
#[test]
fn an_attribute_only_takes_room_once_changed() {
    let mut replay = open(&[]);
    replay.run("summon minecraft:cow 3.5 -60 3.5 {NoAI:1b}");
    let extra = |replay: &Replay| {
        let slot = replay.game.entities.all_slots().next().unwrap();
        replay.game.entities.mob(slot).extra.is_some()
    };
    let before = extra(&replay);
    let cow = "attribute @e[type=cow,limit=1] max_health";
    assert_eq!(result(&mut replay, &format!("{cow} get")), 10);
    assert!(succeeds(&mut replay, &format!("{cow} base set 10")));
    assert_eq!(extra(&replay), before);
    assert!(succeeds(&mut replay, &format!("{cow} base set 11")));
    assert!(extra(&replay));
    assert!(succeeds(&mut replay, &format!("{cow} base reset")));
    assert_eq!(extra(&replay), before);
    assert!(replay.game.players[0].attributes.is_none());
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
