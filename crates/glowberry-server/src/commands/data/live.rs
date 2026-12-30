//! What `/data`, `/clear` and `/item` must not break in a world that goes on
//! ticking and saving around them.

use std::collections::HashMap;

use glowberry_nbt::{Compound, Tag};
use glowberry_protocol::packets::{block::BlockPos, inventory::ContainerInput};

use super::super::{
    replay::{Replay, plain},
    *,
};
use crate::{entity::Slot, game::tests::storage::click};
use path::Draft;

const FLAT: &str = r#"{"level-type": "minecraft:flat", "generate-structures": "false"}"#;

fn flat() -> Replay {
    let mut replay = Replay::open(tempfile::tempdir().unwrap(), FLAT);
    replay.join("Alice");
    replay.arrive();
    for line in [
        "tp Alice 0.5 -60 0.5",
        "gamemode creative",
        "difficulty normal",
        "gamerule spawn_mobs false",
        "time set noon",
        "weather clear",
    ] {
        replay.run(line);
    }
    replay.wait(0.0);
    replay
}

fn said(replay: &mut Replay, line: &str) -> String {
    let heard = replay.run(line);
    heard.iter().map(plain).collect::<Vec<_>>().join(" | ")
}

fn find(game: &Game, uuid: u128) -> Vec<Slot> {
    let slots = game.entities.all_slots();
    slots
        .filter(|&slot| game.entities.identity(slot).1 == uuid)
        .collect()
}

/// One of every pool, and the mobs that keep the most beside it.
const KINDS: [&str; 52] = [
    "armor_stand",
    "arrow",
    "axolotl",
    "bee",
    "block_display",
    "breeze",
    "cat",
    "oak_chest_boat",
    "chest_minecart",
    "chicken",
    "command_block_minecart",
    "copper_golem",
    "creeper",
    "donkey",
    "egg",
    "enderman",
    "end_crystal",
    "evoker_fangs",
    "experience_bottle",
    "experience_orb",
    "eye_of_ender",
    "falling_block",
    "fireball",
    "firework_rocket",
    "frog",
    "furnace_minecart",
    "hopper_minecart",
    "horse",
    "interaction",
    "item",
    "item_display",
    "item_frame",
    "llama",
    "marker",
    "nautilus",
    "oak_boat",
    "painting",
    "pig",
    "pillager",
    "sheep",
    "slime",
    "small_fireball",
    "spawner_minecart",
    "splash_potion",
    "text_display",
    "tnt",
    "tnt_minecart",
    "trident",
    "turtle",
    "villager",
    "wither_skull",
    "wolf",
];

fn wanted(kind: &str) -> &'static str {
    match kind {
        "item" => r#",Item:{id:"stone",count:3}"#,
        "item_frame" => r#",Item:{id:"diamond"},Facing:1b"#,
        "painting" => r#",variant:"kebab",facing:2b,block_pos:[I;0,-60,15]"#,
        "falling_block" => r#",BlockState:{Name:"minecraft:sand"},NoGravity:1b"#,
        "donkey" => r#",ChestedHorse:1b,Items:[{Slot:0b,id:"dirt",count:2}]"#,
        "villager" => r#",VillagerData:{type:"plains",profession:"farmer",level:2}"#,
        "tnt" => ",fuse:2000s",
        _ => "",
    }
}

#[test]
fn editing_a_mob_keeps_its_voice_until_given_another_known_one() {
    let mut replay = flat();
    replay.run(r#"summon pig 0 -60 0 {UUID:[I;0,0,0,17],sound_variant:"minecraft:mini"}"#);
    let slot = find(&replay.game, 17)[0];
    for (voice, expected) in [
        (None, "minecraft:mini"),
        (Some("test:missing"), "minecraft:mini"),
        (Some("minecraft:big"), "minecraft:big"),
    ] {
        let mut data = replay.game.entities.snapshot_data(slot).unwrap();
        data.remove("sound_variant");
        if let Some(voice) = voice {
            data.insert("sound_variant", voice);
        }
        assert!(replay.game.edit_entity(slot, data));
        let saved = replay.game.entities.snapshot_data(slot).unwrap();
        assert_eq!(saved.str("sound_variant"), Some(expected));
    }
}

#[test]
fn a_bad_position_stops_the_edit_before_health_and_tags() {
    let mut replay = flat();
    replay.run("summon pig 2.5 -60 3.5 {Tags:[a],NoAI:1b}");
    let pig = replay.tagged("a");
    replay.wait(0.25);
    replay.seen = Some(Vec::new());
    let mut edit = replay.game.entities.snapshot_data(pig).unwrap();
    edit.insert(
        "Pos",
        vec![Tag::Double(9.), Tag::Double(f64::NAN), Tag::Double(9.)],
    );
    edit.insert(
        "Motion",
        vec![Tag::Double(0.1), Tag::Double(0.2), Tag::Double(0.3)],
    );
    edit.insert("Air", 5_i16);
    edit.insert("Health", 3_f32);
    edit.remove("Tags");
    assert!(!replay.game.edit_entity(pig, edit));
    assert_eq!(replay.tagged("a"), pig);
    let mob = replay.game.entities.mob(pig);
    assert_eq!(mob.pos, [2.5, -60., 3.5]);
    assert_eq!(mob.vel, [0.1, 0.2, 0.3]);
    assert_eq!(mob.air, 5);
    assert_eq!(mob.health, 10.);
    use glowberry_protocol::packets::play;
    let motion = glowberry_protocol::encode(&play::SetEntityMotion {
        entity_id: mob.id,
        velocity: mob.vel,
    });
    replay.receive();
    let packets = replay.seen.unwrap();
    assert!(packets.iter().any(|(_, body)| body == &motion));
    assert!(packets.iter().any(|(_, body)| {
        body.windows(3)
            .any(|v| v == [play::ENTITY_AIR_SUPPLY, 1, 5])
    }));
}

#[test]
fn no_value_breaks_an_entity_or_what_is_beside_it() {
    let mut replay = flat();
    replay.frozen = true;
    let junk = [
        "-5",
        "1e300d",
        "\"x\"",
        "[I;1,2]",
        "[\"x\",\"y\",{}]",
        "{id:\"minecraft:nope\",count:-3}",
        "{head:5,saddle:{id:\"nope\"}}",
    ];
    let mut failures = Vec::new();
    for (n, kind) in KINDS.into_iter().enumerate() {
        let uuid = 0x0000_0009_0000_0009_0000_0009_0000_0000 + n as u128;
        let id = Uuid::from_u128(uuid);
        let [x, z] = [(n % 8) as i32 * 3 - 12, (n / 8) as i32 * 3 + 3];
        let named = format!(
            r#"UUID:[I;9,9,9,{n}],CustomName:"kept",Tags:["kept"]{}"#,
            wanted(kind)
        );
        if kind == "painting" {
            replay.run(&format!("fill {x} -60 {0} {x} -58 {0} stone", z + 1));
        }
        let reply = said(
            &mut replay,
            &format!("summon {kind} {x}.5 -60 {z}.5 {{{named}}}"),
        );
        assert!(reply.starts_with("Summoned new"), "{kind}: {reply}");
        let slot = find(&replay.game, uuid)[0];
        let network = replay.game.entities.identity(slot).0;
        let whole = replay.game.entities.snapshot_data(slot).unwrap();
        for (key, old) in whole.iter() {
            for value in junk {
                if (kind, key) == ("item", "Item") {
                    continue;
                }
                let line = format!("data modify entity {id} {key} set value {value}");
                dispatch(&mut replay.game, Sender::Console, &line, 4);
                let found = find(&replay.game, uuid);
                assert_eq!(found, [slot], "{kind}: {line}");
                assert_eq!(replay.game.entities.identity(slot).0, network, "{line}");
                let edited = replay.game.entities.snapshot_data(slot).unwrap();
                for (beside, old) in whole.iter() {
                    // A name and tags matter most, and a stack's worth is
                    // easily lost.
                    let watched = ["CustomName", "Tags", "Item", "Items", "item", "Health"];
                    if beside != key && watched.contains(&beside) && edited.get(beside) != Some(old)
                    {
                        failures.push(format!("{kind}: {line} changed {beside}"));
                    }
                }
                replay.game.edit_entity(slot, whole.clone());
                let back = replay.game.entities.snapshot_data(slot).unwrap();
                // Nothing puts a creeper out.
                if back.get(key) != Some(old) && key != "ignited" {
                    let now = back.get(key);
                    failures.push(format!("{kind}: {line} left {now:?}, not {old:?}"));
                }
            }
        }
        // Wherever it goes, it is found there.
        let line = format!("data modify entity {id} Pos set value [-20.5d,-50d,{z}.5d]");
        replay.run(&line);
        let there =
            format!("execute positioned -20.5 -50 {z}.5 if entity @e[tag=kept,distance=..2]");
        let reply = said(&mut replay, &there);
        if !reply.starts_with("Test passed") {
            failures.push(format!("{kind} isn't where it was put: {reply}"));
        }
        replay.run(&format!(
            "data modify entity {id} Pos set value [{x}.5d,-60d,{z}.5d]"
        ));
    }
    failures.dedup();
    assert!(
        failures.is_empty(),
        "{:#?}",
        &failures[..failures.len().min(60)]
    );

    // They go on living, and come back from the disk once each.
    replay.frozen = false;
    replay.wait(1.0);
    let count = |game: &Game| {
        let mut count: HashMap<u128, usize> = HashMap::new();
        for slot in game.entities.all_slots() {
            *count.entry(game.entities.identity(slot).1).or_default() += 1;
        }
        count.retain(|&uuid, _| uuid >> 96 == 9);
        count
    };
    let alive = count(&replay.game);
    assert!(alive.len() > 30 && alive.values().all(|&n| n == 1));
    replay.game.shutdown();
    let mut replay = Replay::open(replay.dir, FLAT);
    replay.join("Alice");
    replay.arrive();
    replay.wait(0.5);
    let loaded = count(&replay.game);
    assert!(loaded.values().all(|&n| n == 1), "{loaded:?}");
    // It opens on Peaceful, and fangs don't last.
    let brief = [
        "breeze",
        "creeper",
        "enderman",
        "evoker_fangs",
        "pillager",
        "slime",
    ];
    for (&uuid, _) in alive.iter().filter(|(uuid, _)| !loaded.contains_key(uuid)) {
        let kind = KINDS[uuid as u32 as usize];
        assert!(brief.contains(&kind), "{kind} is gone");
    }
}

#[test]
fn riders_keep_their_seats_and_follow_their_mount() {
    let mut replay = flat();
    replay.run(
        r#"summon minecart 4.5 -60 4.5 {Tags:["cart"],Passengers:[{id:"minecraft:pig",Tags:["pig"],NoAI:1b}]}"#,
    );
    let ids = |replay: &mut Replay| {
        ["cart", "pig"].map(|tag| replay.field(&format!("entity @e[tag={tag},limit=1]"), "UUID"))
    };
    let before = ids(&mut replay);
    replay.run("data modify entity @e[tag=pig,limit=1] Pos set value [40d,-60d,40d]");
    replay.run("data modify entity @e[tag=cart,limit=1] Passengers set value []");
    replay.run("data merge entity @e[tag=cart,limit=1] {id:\"minecraft:pig\",UUID:[I;1,2,3,4]}");
    replay.run("data modify entity @e[tag=cart,limit=1] Pos set value [9.5d,-60d,4.5d]");
    replay.wait(0.2);
    assert_eq!(ids(&mut replay), before);
    let beside = "execute positioned 9.5 -60 4.5 if entity @e[tag=pig,distance=..1.5]";
    assert_eq!(said(&mut replay, beside), "Test passed. Count: 1");
    let riding = "execute on vehicle";
    let line = format!(
        "execute as @e[tag=pig] {} if entity @s[tag=cart]",
        &riding[8..]
    );
    assert_eq!(said(&mut replay, &line), "Test passed. Count: 1");
}

#[test]
fn a_chest_reads_nested_command_stacks_and_drops_unknown_fields() {
    let mut replay = flat();
    replay.run("setblock 4 -60 4 chest");
    let pos = BlockPos::new(4, -60, 4);
    let empty = replay.game.world.block_data(pos).unwrap();
    assert_eq!(empty.list("Items").unwrap().len(), 0);
    assert!(empty.compound("components").unwrap().is_empty());
    replay.run("data merge block 4 -60 4 {Lock:'x',unknown:1,Items:[{Slot:1b,id:bundle,count:1,components:{bundle_contents:[{id:stone,count:1}]}}]}");
    let data = replay.game.world.block_data(pos).unwrap();
    assert!(!data.contains("Lock") && !data.contains("unknown"));
    let bundle = data.list("Items").unwrap()[0].as_compound().unwrap();
    assert_eq!(bundle.str("id"), Some("minecraft:bundle"));
    assert_eq!(bundle.int("count"), Some(1));
    let contents = bundle
        .compound("components")
        .unwrap()
        .list("minecraft:bundle_contents")
        .unwrap();
    let stone = contents[0].as_compound().unwrap();
    assert_eq!(stone.str("id"), Some("minecraft:stone"));
    assert!(!stone.contains("count"));
}

#[test]
fn a_block_is_only_unsaved_once_something_changed() {
    let mut replay = flat();
    replay.run("setblock 4 -60 4 chest{Items:[{Slot:0b,id:\"stone\",count:5}]}");
    replay.run("save-all flush");
    for (line, changes) in [
        ("data get block 4 -60 4 Items", false),
        (
            "data merge block 4 -60 4 {Items:[{Slot:0b,id:\"minecraft:stone\",count:5}]}",
            false,
        ),
        ("data remove block 4 -60 4 nope", false),
        ("item replace block 4 -60 4 container.80 with stone", false),
        ("execute if items block 4 -60 4 container.* stone", false),
        ("data modify block 4 -60 4 Items[0].count set value 6", true),
        ("item replace block 4 -60 4 container.1 with stone", true),
    ] {
        replay.run("save-all flush");
        dispatch(&mut replay.game, Sender::Console, line, 4);
        let world = &replay.game.world;
        let chunk = world.loaded(crate::world::chunk::ChunkPos { x: 0, z: 0 });
        assert_eq!(
            chunk.unwrap().is_unsaved(world.game_time()),
            changes,
            "{line}"
        );
    }
}

/// How much of an item there is in a holder's slots.
fn count(replay: &mut Replay, holder: &str, item: &str) -> i32 {
    let slots = match holder.starts_with("block") {
        true => "container.*",
        false => "inventory.*",
    };
    let reply = said(replay, &format!("execute if items {holder} {slots} {item}"));
    match reply.strip_prefix("Test passed. Count: ") {
        Some(count) => count.parse().unwrap(),
        None => 0,
    }
}

#[test]
fn blocks_run_on_through_edits() {
    let mut replay = flat();
    for line in [
        "setblock 4 -58 4 chest{Items:[{Slot:0b,id:\"stone\",count:64}]}",
        "setblock 4 -59 4 hopper[facing=down]",
        "setblock 4 -60 4 chest",
        "setblock 6 -60 4 furnace{Items:[{Slot:0b,id:\"raw_iron\",count:4},{Slot:1b,id:\"coal\",count:1}]}",
        "setblock 8 -60 4 bee_nest",
    ] {
        replay.run(line);
    }
    assert_eq!(
        said(&mut replay, "execute if items block 8 -60 4 container.* *"),
        "Source position 8, -60, 4 is not a container"
    );
    // An empty chest that nothing has touched has slots all the same.
    assert_eq!(
        said(&mut replay, "execute if items block 4 -60 4 container.* *"),
        "Test failed"
    );
    assert_eq!(
        said(&mut replay, "execute if slots block 4 -60 4 container.*"),
        "Test passed. Count: 27"
    );
    let bee = r#"{entity_data:{id:"minecraft:bee"},min_ticks_in_hive:600,ticks_in_hive:0}"#;
    replay.run(&format!(
        "data modify block 8 -60 4 bees set value [5,{{}},{bee},{{entity_data:3}}]"
    ));
    assert_eq!(
        said(&mut replay, "execute if data block 8 -60 4 bees[]"),
        "Test passed. Count: 1"
    );
    // However often it is written to, a hopper still moves one item at a time.
    for n in 0..40 {
        replay.run(&format!(
            "data modify block 4 -59 4 CustomName set value \"{n}\""
        ));
        replay.run(&format!(
            "data modify block 6 -60 4 CustomName set value \"{n}\""
        ));
    }
    replay.run("data merge block 4 -59 4 {Items:[],TransferCooldown:0}");
    replay.run("data remove block 4 -60 4 Items");
    replay.frozen = true;
    let before = count(&mut replay, "block 4 -58 4", "stone")
        + count(&mut replay, "block 4 -59 4", "stone")
        + count(&mut replay, "block 4 -60 4", "stone");
    let from = count(&mut replay, "block 4 -58 4", "stone");
    for _ in 0..80 {
        replay.tick();
    }
    let left = count(&mut replay, "block 4 -58 4", "stone");
    let moved = from - left;
    assert!((9..=12).contains(&moved), "{moved}");
    let rest =
        count(&mut replay, "block 4 -59 4", "stone") + count(&mut replay, "block 4 -60 4", "stone");
    assert_eq!(left + rest, before);
    replay.frozen = false;
    // The furnace kept its fire and its progress.
    let lit: i32 = replay
        .field("block 6 -60 4", "lit_time_remaining")
        .trim_end_matches('s')
        .parse()
        .unwrap();
    assert!((1200..1600).contains(&lit), "{lit}");
    replay.run("data modify block 6 -60 4 cooking_time_spent set value 198s");
    replay.wait(0.3);
    let made = count(&mut replay, "block 6 -60 4", "iron_ingot");
    assert!(made > 0);
    assert_eq!(made + count(&mut replay, "block 6 -60 4", "raw_iron"), 4);
}

#[test]
fn an_open_menu_neither_makes_nor_loses_items() {
    let mut replay = flat();
    replay.run("gamemode survival");
    replay.run("clear");
    replay.run("setblock 1 -60 2 chest{Items:[{Slot:0b,id:\"stone\",count:5}]}");
    let pos = BlockPos::new(1, -60, 2);
    replay.game.open_menu(0, pos);
    assert!(replay.game.players[0].open_container.is_some());
    // The stack goes from under the click.
    replay.run("data modify block 1 -60 2 Items set value []");
    click(&mut replay.game, 0, 0, ContainerInput::Pickup);
    assert!(replay.game.players[0].cursor().is_empty());
    // It is there again, and picked up once.
    replay.run("item replace block 1 -60 2 container.0 with diamond 7");
    click(&mut replay.game, 0, 0, ContainerInput::Pickup);
    assert_eq!(replay.game.players[0].cursor().count(), 7);
    assert_eq!(count(&mut replay, "block 1 -60 2", "diamond"), 0);
    // Clearing reaches the cursor of someone with a menu open.
    assert_eq!(
        said(&mut replay, "clear Alice diamond 5"),
        "Removed 5 item(s) from player Alice"
    );
    assert_eq!(
        said(&mut replay, "clear Alice diamond"),
        "Removed 2 item(s) from player Alice"
    );
    assert!(replay.game.players[0].cursor().is_empty());
    // A block that is swapped shuts its menu.
    replay.run("setblock 1 -60 2 barrel");
    replay.wait(0.1);
    assert!(replay.game.players[0].open_container.is_none());
}

#[test]
fn a_donkey_loses_its_chest_while_someone_looks_in() {
    let mut replay = flat();
    replay.run("gamemode survival");
    replay.run(
        "summon donkey 1.5 -60 2.5 {UUID:[I;0,0,0,7],Tags:[\"d\"],Tame:1b,NoAI:1b,ChestedHorse:1b,Items:[{Slot:0b,id:\"diamond\",count:3}]}",
    );
    let slot = find(&replay.game, 7)[0];
    replay.game.open_mount(0, slot);
    replay.wait(0.1);
    assert!(replay.game.players[0].open_container.is_some());
    replay.run("data merge entity @e[tag=d,limit=1] {ChestedHorse:0b}");
    replay.wait(0.1);
    for slot in 0..8 {
        click(&mut replay.game, 0, slot, ContainerInput::QuickMove);
    }
    replay.run("data merge entity @e[tag=d,limit=1] {ChestedHorse:1b}");
    replay.wait(0.1);
    let held = |replay: &mut Replay| {
        let on = |reply: String| {
            reply
                .strip_prefix("Test passed. Count: ")
                .map_or(0, |n| n.parse::<i32>().unwrap())
        };
        on(said(
            replay,
            "execute if items entity Alice hotbar.* diamond",
        )) + on(said(
            replay,
            "execute if items entity Alice inventory.* diamond",
        )) + on(said(
            replay,
            "execute if items entity @e[tag=d] horse.* diamond",
        ))
    };
    assert!(held(&mut replay) <= 3);
}

#[test]
fn storage_comes_back_and_costs_nothing_unused() {
    let mut replay = flat();
    assert!(!replay.game.world.command_storage_ids().next().is_some());
    replay.run("data get storage a:b");
    replay.run("execute if data storage a:b c");
    replay.run("data remove storage a:b c");
    assert!(!replay.game.world.command_storage_ids().next().is_some());
    replay.run("data merge storage a:b/c {n:1,list:[1b,2s,\"x\"],deep:{x:[L;1,2]}}");
    // One that is emptied goes, from a file that already has it too.
    replay.run("data merge storage other:x {n:1}");
    replay.run("save-all flush");
    replay.run("data remove storage other:x n");
    let ids = |replay: &Replay| replay.game.world.command_storage_ids().collect::<Vec<_>>();
    assert_eq!(ids(&replay), ["a:b/c"]);
    let kept = said(&mut replay, "data get storage a:b/c");
    replay.game.shutdown();
    let mut replay = Replay::open(replay.dir, FLAT);
    replay.join("Alice");
    replay.arrive();
    assert_eq!(said(&mut replay, "data get storage a:b/c"), kept);
    assert_eq!(ids(&replay), ["a:b/c"]);
}

/// Numbers that come in no order anyone would pick, the same every time.
struct Dice(u64);

impl Dice {
    fn roll(&mut self, sides: usize) -> usize {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 33) as usize % sides
    }

    fn text(&mut self) -> String {
        let parts = [
            "a", "b c", "\"", "'", "\\", "1b", "true", ".", "[0]", "{", "é", "😀", "\n", "-",
        ];
        (0..1 + self.roll(3))
            .map(|_| parts[self.roll(parts.len())])
            .collect()
    }

    fn tag(&mut self, depth: usize) -> Tag {
        match self.roll(if depth == 0 { 9 } else { 12 }) {
            0 => Tag::Byte(self.0 as i8),
            1 => Tag::Short(self.0 as i16),
            2 => Tag::Int(self.0 as i32),
            3 => Tag::Long(self.0 as i64),
            4 => Tag::Float(self.0 as i32 as f32 / 1024.0),
            5 => Tag::Double(self.0 as i64 as f64 / 1e7),
            6 => Tag::string(self.text()),
            7 => vec![self.0 as i8, 3].into(),
            8 => vec![self.0 as i32, -7].into(),
            9 => Tag::list(
                (0..self.roll(4))
                    .map(|_| self.tag(depth - 1))
                    .collect::<Vec<_>>(),
            ),
            _ => Tag::compound(
                (0..self.roll(4))
                    .map(|_| (self.text(), self.tag(depth - 1)))
                    .collect::<Compound>(),
            ),
        }
    }
}

#[test]
fn written_values_read_back() {
    let mut dice = Dice(88);
    for _ in 0..4000 {
        let tag = dice.tag(4);
        let text = snbt::write(&tag, usize::MAX).unwrap();
        let mut reader = arguments::Cursor::new(&text, 0);
        let read = snbt::parse(&mut reader).ok();
        assert_eq!(read.as_ref(), Some(&tag), "{text}");
        assert!(reader.rest().is_empty(), "{text}");
    }
}

/// Whatever a path can set it finds again, alone, and can take away.
#[test]
fn paths_find_what_they_set() {
    let mut dice = Dice(26);
    let mut set = 0;
    for _ in 0..4000 {
        let mut text = String::new();
        for step in 0..1 + dice.roll(4) {
            // Quoted keys only escape quotes and backslashes.
            let key = Tag::string(dice.text().replace('\n', "") + "k");
            let key = match dice.roll(2) {
                0 => snbt::write(&key, usize::MAX).unwrap(),
                _ => format!("k{}", dice.roll(3)),
            };
            if step > 0 {
                text.push('.');
            }
            text += &key;
            match dice.roll(6) {
                0 => text += "[0]",
                1 => text += "[-1]",
                2 => text += "[{a:1b}]",
                3 => text += "{b:2}",
                _ => {}
            }
        }
        let path = path::Path::parse(&mut arguments::Cursor::new(&text, 0));
        let path = path.ok().unwrap_or_else(|| panic!("{text}"));
        let mut data = Tag::compound(
            Compound::new()
                .with("k0", dice.tag(3))
                .with("k1", dice.tag(3)),
        );
        let value = Tag::compound(
            Compound::new()
                .with("a", 1_i8)
                .with("b", 2)
                .with("n", dice.0 as i64),
        );
        let draft = &mut Draft {
            tag: &mut data,
            changed: &mut false,
        };
        let Ok(changed) = path.set(draft, &value) else {
            continue;
        };
        if changed == 0 {
            continue;
        }
        set += 1;
        let found = path.find(&data).ok().unwrap_or_else(|| panic!("{text}"));
        assert!(found.iter().all(|tag| **tag == value), "{text}: {data:?}");
        drop(found);
        let draft = &mut Draft {
            tag: &mut data,
            changed: &mut false,
        };
        assert!(path.remove(draft) > 0, "{text}");
        assert!(*draft.changed, "{text}");
    }
    assert!(set > 500, "{set}");
}

/// Everything a write would make counts, however small each part is.
#[test]
fn a_write_that_is_too_large_is_refused_before_it_starts() {
    const PLACES: usize = 1 << 15;
    let list = |tag: Tag| Tag::list(vec![tag; PLACES]);
    let mut data = Tag::compound(
        Compound::new()
            .with("bare", list(Compound::new().into()))
            .with("full", list(1.into())),
    );
    let before = data.clone();
    let text = |len: usize| Tag::string("x".repeat(len));
    let long = "k".repeat(4096);
    let deep = ".a".repeat(100);
    let many = vec![Tag::from(1); 200];
    let empty = Tag::list(Vec::<Tag>::new());
    let mut attempt = |path: &str, append: bool, values: &[Tag]| {
        let path = path::Path::parse(&mut arguments::Cursor::new(path, 0));
        let path = path.ok().unwrap();
        let mut changed = false;
        let draft = &mut Draft {
            tag: &mut data,
            changed: &mut changed,
        };
        let result = match append {
            false => path.set(draft, &values[0]),
            true => path.edit(draft, &empty, values, |tag| {
                Ok(path::splice(tag, 0..0, values) > 0)
            }),
        };
        let untouched = !changed && data == before;
        data = before.clone();
        (result.ok(), untouched)
    };
    for (path, append, values) in [
        // A key that isn't there yet.
        ("bare[].x", false, &[text(5000)][..]),
        ("bare[].x", false, &[text(4096)]),
        // What is there already.
        ("full[]", false, &[text(4096)]),
        // Names, filters and the objects on the way.
        (&format!("bare[].{long}"), false, &[1.into()]),
        (&format!("bare[].x{{a:{long}}}.b"), false, &[1.into()]),
        (&format!("bare[].x[{{a:{long}}}].b"), false, &[1.into()]),
        (&format!("bare[]{deep}"), false, &[1.into()]),
        // Lists, one small number at a time.
        ("bare[].x", true, &many),
    ] {
        let name = &path[..path.len().min(20)];
        assert_eq!(attempt(path, append, values), (None, true), "{name}");
    }
    let few = [Tag::from(2)];
    for (path, append) in [("bare[].x", false), ("full[]", false), ("bare[].x", true)] {
        assert_eq!(attempt(path, append, &few), (Some(PLACES), false), "{path}");
    }
}

/// Every save writes a namespace whole, so nothing asks for one in vain.
#[test]
fn a_storage_is_only_unsaved_once_something_changed() {
    let mut replay = flat();
    replay.run("data merge storage a:b {n:1,l:[1,2],ia:[I;1,2],c:{x:1}}");
    for (line, changes) in [
        ("data merge storage a:b {n:1,c:{x:1}}", false),
        ("data modify storage a:b n set value 1", false),
        ("data modify storage a:b n append value 1", false),
        ("data modify storage a:b n.x set value 1", false),
        ("data modify storage a:b c merge value {x:1}", false),
        ("data remove storage a:b nope", false),
        ("data get storage a:b n", false),
        (
            "execute store success storage a:b n int 1 run time query day",
            false,
        ),
        ("data modify storage a:b n set value 2", true),
        ("data modify storage a:b c merge value {x:2}", true),
        ("data modify storage a:b l append value 3", true),
        ("data remove storage a:b l[0]", true),
        // These fail, but not without a trace.
        ("data modify storage a:b new.x[0] set value 1", true),
        ("data modify storage a:b new.x[0] set value 1", false),
        ("data modify storage a:b ia[] set value \"x\"", true),
        ("data remove storage a:b {}", false),
    ] {
        replay.run("save-all flush");
        assert!(!replay.game.world.command_storage_unsaved("a"));
        replay.run(line);
        let unsaved = replay.game.world.command_storage_unsaved("a");
        assert_eq!(unsaved, changes, "{line}");
    }
}

/// The deepest value a command can write, on a stack the size of the game's.
#[test]
fn the_deepest_values_fit_on_the_stack() {
    let mut replay = flat();
    let deep = |n: usize| format!("{}1{}", "{a:".repeat(n), "}".repeat(n));
    for (n, fits) in [(400, true), (505, true), (600, false), (5000, false)] {
        replay.run(&format!(
            "data modify storage t:deep x{n} set value {}",
            deep(n)
        ));
        let reply = said(&mut replay, &format!("execute if data storage t:deep x{n}"));
        assert_eq!(reply.starts_with("Test passed"), fits, "{n}");
        replay.run(&format!(
            "tellraw Alice {{\"nbt\":\"x{n}\",\"storage\":\"t:deep\"}}"
        ));
        replay.run(&format!("summon pig 3 -60 3 {{CustomData:{}}}", deep(n)));
    }
}

#[test]
fn spawner_cart_data_before_the_first_tick() {
    let mut replay = flat();
    replay.frozen = true;
    replay.run("summon spawner_minecart 1 -60 1 {Tags:[probe]}");
    let target = "entity @e[tag=probe,limit=1]";
    for (cmd, result) in [
        ("get ! Delay", Some(20)),
        ("merge ! {Delay:20s}", None),
        ("remove ! Delay", Some(1)),
        ("get ! Delay", Some(20)),
        ("get ! SpawnPotentials[0].weight", Some(1)),
        (
            "get entity @e[tag=probe,nbt={Delay:20s,SpawnCount:4s},limit=1] SpawnRange",
            Some(4),
        ),
        ("modify ! SpawnData set value {entity:{id:cow}}", Some(1)),
        ("get ! SpawnPotentials[0].data.entity.id", None),
        ("remove ! SpawnPotentials", Some(1)),
        ("get ! SpawnPotentials[0].data.entity.id", Some(13)),
        ("remove ! SpawnData", Some(1)),
        ("get ! SpawnData.entity.id", Some(13)),
        ("modify ! SpawnPotentials set value []", Some(1)),
        ("get ! SpawnPotentials", Some(0)),
        (
            "modify ! SpawnPotentials set value [{},{weight:3s,data:{entity:{id:pig}}}]",
            Some(1),
        ),
        ("get ! SpawnPotentials", Some(1)),
        ("get ! SpawnPotentials[{weight:3}].data.entity.id", Some(13)),
    ] {
        let line = format!("data {}", cmd.replace('!', target));
        assert_eq!(
            replay::player_results(&mut replay.game, &line, 4),
            [result],
            "{line}"
        );
    }
}

#[test]
fn spawner_passengers_and_blocks_read_command_spawn_data() {
    let mut replay = flat();
    replay.frozen = true;
    replay
        .run(r#"summon pig 1 -60 1 {Tags:[mount],Passengers:[{id:"minecraft:spawner_minecart"}]}"#);
    assert_eq!(
        replay::player_results(
            &mut replay.game,
            "data get entity @e[nbt={Passengers:[{Delay:20s}]},limit=1] Passengers[0].Delay",
            4
        ),
        [Some(20)]
    );
    replay.run("setblock 2 -60 2 spawner");
    for (line, result) in [
        ("data get block 2 -60 2 SpawnPotentials", Some(0)),
        (
            "data modify block 2 -60 2 SpawnPotentials set value []",
            None,
        ),
        (
            "data modify block 2 -60 2 SpawnData set value {entity:{id:pig}}",
            Some(1),
        ),
        ("data get block 2 -60 2 SpawnPotentials", Some(0)),
        ("setblock 2 -60 2 spawner{}", Some(1)),
        ("data get block 2 -60 2 SpawnPotentials", Some(1)),
    ] {
        assert_eq!(
            replay::player_results(&mut replay.game, line, 4),
            [result],
            "{line}"
        );
    }
    for target in ["block 2 -60 2", "entity @e[type=spawner_minecart,limit=1]"] {
        replay.run(&format!("data merge {target} {{SpawnPotentials:[{{weight:3000000000L,data:{{entity:{{}}}}}},{{weight:4294967297L,data:{{entity:{{id:3}},unknown:1}}}}]}}"));
        replay.run(&format!(r#"data modify {target} SpawnData set value {{entity:{{id:"NOT VALID!!"}},custom_spawn_rules:{{block_light_limit:[8,2],sky_light_limit:3}},equipment:{{loot_table:test,slot_drop_chances:{{head:2,feet:-1,bad:3}}}}}}"#));
        for (key, result) in [
            ("SpawnPotentials", 1),
            ("SpawnPotentials[0].weight", 1),
            ("SpawnPotentials[0].data", 1),
            ("SpawnPotentials[0].data.entity", 0),
            ("SpawnData.entity", 0),
            ("SpawnData.custom_spawn_rules", 1),
            ("SpawnData.custom_spawn_rules.sky_light_limit", 3),
            ("SpawnData.equipment.loot_table", 14),
            ("SpawnData.equipment.slot_drop_chances", 2),
            ("SpawnData.equipment.slot_drop_chances.head", 2),
            ("SpawnData.equipment.slot_drop_chances.feet", -1),
        ] {
            let line = format!("data get {target} {key}");
            assert_eq!(
                replay::player_results(&mut replay.game, &line, 4),
                [Some(result)],
                "{line}"
            );
        }
    }
}
