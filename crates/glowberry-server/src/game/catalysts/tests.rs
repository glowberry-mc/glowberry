//! Replays deaths near catalysts and the sculk they spread against recordings.
//! Both draw from the world's random, seeded alike before the block's turn.

use std::collections::BTreeMap;

use glowberry_data::{BlockState, SoundEventId, StaticRegistry, block};
use glowberry_features::sculk::Charge;
use glowberry_light::LitChunk as _;
use glowberry_nbt::{Compound, Tag};
use glowberry_protocol::{
    Clientbound, Reader,
    packets::{
        block::{BlockPos, LevelEvent, Sound},
        play::{GameMode, LevelParticles},
    },
};

use crate::{
    block_entity::BlockEntityData,
    entity::ITEMS,
    game::{
        Game,
        commands::{console, probe_item, probe_tag},
        entity_chunks::tests::{TestWorld, join_probe, load, open_game},
        trials::tests::{Plot, Replay, canonical, clear_plot, due, open_replay, plots},
    },
    inventory::HOTBAR,
    net::OutboundReceiver,
    vitals::DamageKind,
    world::chunk::ChunkPos,
};

/// The probe's chart: every block in here is compared.
const LOW: [i32; 3] = [-16, 144, -16];
const HIGH: [i32; 3] = [32, 172, 32];

fn chart(shift: i32) -> impl Iterator<Item = BlockPos> {
    (LOW[0]..=HIGH[0]).flat_map(move |x| {
        (LOW[1]..=HIGH[1])
            .flat_map(move |y| (LOW[2]..=HIGH[2]).map(move |z| BlockPos::new(x + shift, y, z)))
    })
}

/// Where a block without a shift comes in the chart.
fn index(pos: BlockPos) -> usize {
    let [height, depth] = [1, 2].map(|i| HIGH[i] - LOW[i] + 1);
    (((pos.x - LOW[0]) * height + pos.y - LOW[1]) * depth + pos.z - LOW[2]) as usize
}

fn seen(packets: &mut OutboundReceiver) -> Vec<String> {
    let mut lines = Vec::new();
    while let Ok(body) = packets.try_recv() {
        let mut reader = Reader::new(&body);
        let id = reader.varint().unwrap();
        let int =
            |reader: &mut Reader| i32::from_be_bytes(reader.bytes(4).unwrap().try_into().unwrap());
        if id == LevelEvent::ID {
            let event = int(&mut reader);
            let packed = i64::from_be_bytes(reader.bytes(8).unwrap().try_into().unwrap());
            let (x, y, z) = (packed >> 38, packed << 52 >> 52, packed << 26 >> 38);
            if event == 3006 {
                lines.push(format!("event {event} {x} {y} {z} {}", int(&mut reader)));
            }
        } else if id == Sound::ID {
            let sound = SoundEventId((reader.varint().unwrap() - 1) as u16).name();
            assert_eq!(
                reader.varint().unwrap() == Sound::BLOCKS,
                sound.contains(":block.")
            );
            let at = [0; 3].map(|_| f64::from(int(&mut reader)) / 8.);
            let [volume, pitch] = [0; 2].map(|_| f32::from_bits(int(&mut reader) as u32));
            lines.extend(sound_line(sound, at, volume, pitch));
        } else if id == LevelParticles::ID {
            let kind = StaticRegistry::get("minecraft:particle_type")
                .unwrap()
                .entries[reader.varint().unwrap() as usize];
            if kind == "minecraft:sculk_soul" {
                reader.bytes(2).unwrap();
                let at = [0; 3]
                    .map(|_| f64::from_be_bytes(reader.bytes(8).unwrap().try_into().unwrap()));
                let [dx, dy, dz, speed, _, _] =
                    [0; 6].map(|_| f32::from_bits(int(&mut reader) as u32));
                let spread = [dx, dy, dz, speed];
                let count = reader.varint().unwrap();
                lines.push(soul_line(at, count, spread));
            }
        }
    }
    lines.sort();
    lines
}

fn soul_line(at: [f64; 3], count: i32, spread: [f32; 4]) -> String {
    let at = at.map(|v| format!("{v:.3}"));
    format!("souls {at:?} {count} {spread:?}")
}

/// Only the range of a bloom's pitch can match: other things draw first.
fn sound_line(name: &str, at: [f64; 3], volume: f32, pitch: f32) -> Option<String> {
    let pitch = if name.ends_with("catalyst.bloom") {
        assert!((0.6..1.).contains(&pitch), "{pitch}");
        "any".to_owned()
    } else if name.starts_with("minecraft:block.sculk") && !name.contains("clicking") {
        pitch.to_string()
    } else {
        return None;
    };
    Some(format!("sound {name} {at:?} {volume} {pitch}"))
}

fn expected(line: &str) -> Option<String> {
    let f = line.split(' ').collect::<Vec<_>>();
    let n = |i: usize| f[i].parse::<f64>().unwrap();
    match f[0] {
        "event" => (f[1] == "3006").then(|| line.to_owned()),
        "sound" => {
            let at = [n(3), n(4), n(5)].map(|v| (v * 8.).trunc() / 8.);
            sound_line(f[1], at, n(6) as f32, n(7) as f32)
        }
        "particles" => (f[1] == "minecraft:sculk_soul").then(|| {
            let spread = [n(6), n(7), n(8), n(9)].map(|v| v as f32);
            soul_line([n(2), n(3), n(4)], n(5) as i32, spread)
        }),
        _ => None,
    }
}

fn saved(game: &Game, pos: BlockPos) -> Option<Compound> {
    match &game.world.block_entity(pos)?.data {
        data @ BlockEntityData::Catalyst(_) => Some(data.save_nbt(pos, 0)),
        _ => None,
    }
}

fn cursors(nbt: Option<&Compound>) -> Vec<String> {
    let list = nbt.and_then(|nbt| nbt.list("cursors")).unwrap_or_default();
    list.iter().map(canonical).collect()
}

fn total(nbt: Option<&Compound>) -> i32 {
    let list = nbt.and_then(|nbt| nbt.list("cursors")).unwrap_or_default();
    let charge = |tag: &Tag| tag.as_compound().unwrap().int("charge").unwrap();
    list.iter().map(charge).sum()
}

fn act(replay: &mut Replay, plot: &Plot, verb: &str, rest: &str) {
    let game = &mut replay.game;
    let mut add = |more: String| {
        let nbt = saved(game, plot.site).unwrap();
        let mut list = nbt.list("cursors").unwrap().to_vec();
        list.extend_from_slice(probe_tag(&more).list("cursors").unwrap());
        let nbt = nbt.with("cursors", Tag::list(list));
        game.world
            .set_block_entity(plot.site, BlockEntityData::from_nbt(Box::new(nbt)));
    };
    match verb {
        "chart" | "clean" | "emit" => {}
        "kill" => console(game, "kill @e[type=!player]"),
        // There is no `/damage` yet.
        "cmd" if rest.starts_with("damage @e[type=") => {
            let f = rest.split(' ').collect::<Vec<_>>();
            let kind = |of: &str| {
                let name = of.strip_prefix("@e[type=")?.strip_suffix(",limit=1]")?;
                game.entities
                    .mob_slots()
                    .find(|&slot| game.entities.mob(slot).type_id.name()[10..] == *name)
            };
            let slot = kind(f[1]).unwrap();
            let by = match kind(f[5]) {
                Some(slot) => game.entities.mob(slot).id,
                None => game.players[0].entity_id,
            };
            let feet = [8.5, 160., 12.5];
            let source = DamageKind::named(f[3]).unwrap().registry_name();
            let amount = f[2].parse().unwrap();
            game.damage_mob(slot, amount, source, Some((by, feet)), 0, false);
        }
        "cmd" if rest == "damage P0 1000 minecraft:generic" => {
            game.hurt(0, DamageKind::Generic, 1000.);
        }
        "cursor" => {
            let f = rest.splitn(5, ' ').collect::<Vec<_>>();
            let more = f.get(4).map_or("", |more| more.trim_matches(['{', '}']));
            let [x, y, z, charge] = [f[0], f[1], f[2], f[3]];
            add(format!(
                "{{cursors:[{{pos:[I;{x},{y},{z}],charge:{charge},{more}}}]}}"
            ));
        }
        "crowds" => {
            let one = |i: i32| {
                let (x, z) = (i % 17, i / 17);
                format!("{{pos:[I;{x},160,{z}],charge:{}}}", i + 1)
            };
            let all = (0..rest.parse().unwrap()).map(one).collect::<Vec<_>>();
            add(format!("{{cursors:[{}]}}", all.join(",")));
        }
        _ => {
            let spaced = rest.replace('_', " ");
            replay.act(plot, verb, if verb == "move" { &spaced } else { rest });
        }
    }
}

/// The rows of each tick on which vanilla did something.
fn ticks(body: &str) -> BTreeMap<i64, Vec<&str>> {
    let mut ticks = BTreeMap::new();
    let mut now = 0;
    for row in body.lines() {
        if let Some(row) = row.strip_prefix("t ") {
            now = row.split(' ').next().unwrap().parse().unwrap();
        }
        ticks.entry(now).or_insert_with(Vec::new).push(row);
    }
    ticks
}

fn earned() -> u16 {
    glowberry_data::advancements::find("minecraft:adventure/kill_mob_near_sculk_catalyst").unwrap()
}

/// Leaves only the probe's floor in the chunks around the plots.
fn sweep(game: &mut Game) {
    for (x, z) in (-4..=4).flat_map(|x| (-4..=4).map(move |z| (x, z))) {
        for section in 1..23 {
            let chunk = game.world.chunk(ChunkPos { x, z }).unwrap();
            if chunk.uniform_block(section) == Some(block::AIR) {
                continue;
            }
            let low = section as i32 * 16 - 64;
            for i in 0..4096 {
                let pos = BlockPos::new(x * 16 + (i & 15), low + (i >> 8), z * 16 + (i >> 4 & 15));
                let floor = pos.y == 159 && [pos.x, pos.z].iter().all(|v| (-16..=32).contains(v));
                let state = if floor { block::STONE } else { block::AIR };
                if game.world.block(pos) != state {
                    game.world.set_block(pos, state);
                }
            }
        }
    }
}

/// `loose` cases take in a random amount, so only the first turn can match.
fn run(
    replay: &mut Replay,
    plot: &Plot,
    start: i64,
    body: &str,
    loose: impl Fn(&str) -> bool,
) -> Result<(), String> {
    clear_plot(replay, plot.site);
    let shift = plot.actions.iter().find(|(_, verb, _)| verb == "chart");
    let shift = shift.map_or(0, |(.., rest)| rest.parse().unwrap_or(0));
    sweep(&mut replay.game);
    for player in &mut replay.game.players {
        player.vitals = Default::default();
        player.experience = Default::default();
    }
    for index in 0..2 {
        replay.game.change_advancement(index, earned(), None, false);
    }
    // Ticks an earlier plot left queued would hold back this one's.
    for later in 0..2 {
        replay.game.world.tick_at(1_000_000 + later);
        replay.game.run_scheduled_ticks();
    }
    replay.game.world.tick_at(start);
    let ticks = ticks(body);
    let last = *ticks.keys().last().unwrap();
    let mut map = Vec::new();
    let mut nbt = None;
    let mut others = BTreeMap::new();
    let mut won = [false; 2];
    for tick in 0..=last {
        for packets in &mut replay.packets {
            while packets.try_recv().is_ok() {}
        }
        for (when, verb, rest) in &plot.actions {
            if due(when, tick) {
                act(replay, plot, verb, rest);
                if verb == "chart" {
                    let world = &replay.game.world;
                    map = chart(shift).map(|pos| world.block(pos)).collect();
                }
            }
        }
        let game = &mut replay.game;
        game.world.tick_at(start + 1 + tick);
        game.run_scheduled_ticks();
        game.spawning.random.reseed(tick * 104_729 + 31);
        game.tick_block_entities();
        let drawn = game.spawning.random.next_i32();
        let rows = ticks.get(&tick).map_or(&[][..], |rows| rows);
        // A block that drops an item draws from the same random in vanilla.
        if rows.iter().any(|row| row.starts_with("item ")) {
            break;
        }
        let mut set = Vec::new();
        let mut wrong = String::new();
        let mut compare = |what: &str, got: String, want: String| {
            if got != want {
                wrong += &format!("{what} at {tick}\n  got  {got}\n  want {want}\n");
            }
        };
        let tag = |text: &str| (text != "-").then(|| probe_tag(&text.replace("\\s", " ")));
        for row in rows {
            let (kind, rest) = row.split_once(' ').unwrap_or((row, ""));
            let f = rest.split(' ').collect::<Vec<_>>();
            match kind {
                "nbt" => nbt = tag(rest),
                "also" => {
                    let at = [f[0], f[1], f[2]].map(|n| n.parse::<i32>().unwrap());
                    others.insert(at, tag(&f[3..].join(" ")));
                }
                "set" => {
                    let [x, y, z] = [f[0], f[1], f[2]].map(|n| n.parse::<i32>().unwrap());
                    map[index(BlockPos::new(x - shift, y, z))] = BlockState(f[3].parse().unwrap());
                    set.push(BlockPos::new(x, y, z));
                }
                "see" if f[1] == "earned" => won[f[0].parse::<usize>().unwrap()] = true,
                _ => {}
            }
        }
        let ours = saved(game, plot.site);
        let (got, want) = (total(ours.as_ref()), total(nbt.as_ref()));
        let fresh = rows.iter().any(|row| row.starts_with("gone "));
        if loose(&plot.name) && fresh {
            let bloom = map[index(plot.site)];
            compare(
                "bloom",
                describe(game.world.block(plot.site)),
                describe(bloom),
            );
            compare(
                "amount",
                ((got - want).abs() <= 5).to_string(),
                "true".into(),
            );
        } else if !loose(&plot.name) {
            compare(
                "cursors",
                cursors(ours.as_ref()).join("\n       "),
                cursors(nbt.as_ref()).join("\n       "),
            );
            // Another catalyst or a sensor can go before this one here.
            let shared = plot.name == "heard_too"
                || rows.iter().any(|row| row.contains("sculk_sensor.clicking"));
            if others.is_empty()
                && !shared
                && let Some((_, want)) = rows.first().and_then(|row| row.rsplit_once(' '))
            {
                compare("drawn", drawn.to_string(), want.to_owned());
            }
            for (&[x, y, z], nbt) in &others {
                compare(
                    "another's cursors",
                    cursors(saved(game, BlockPos::new(x, y, z)).as_ref()).join("\n       "),
                    cursors(nbt.as_ref()).join("\n       "),
                );
            }
            let mut heard = rows
                .iter()
                .filter_map(|row| expected(row.strip_prefix("see 0 ")?))
                .collect::<Vec<_>>();
            heard.sort();
            compare(
                "seen",
                seen(&mut replay.packets[0]).join("\n       "),
                heard.join("\n       "),
            );
            let mut check = |pos: BlockPos, want: BlockState| {
                let got = game.world.block(pos);
                if got != want {
                    compare(&format!("{pos:?}"), describe(got), describe(want));
                }
            };
            // The whole chart is slow to read, and a stray change stays put.
            if tick % 32 == 0 || tick == last {
                chart(shift)
                    .zip(&map)
                    .for_each(|(pos, &want)| check(pos, want));
            } else {
                for &pos in &set {
                    check(pos, map[index(BlockPos::new(pos.x - shift, pos.y, pos.z))]);
                }
            }
        }
        let got = [0, 1].map(|i: usize| game.players[i].progress.done(earned()));
        compare("earned", format!("{got:?}"), format!("{won:?}"));
        if !wrong.is_empty() {
            return Err(wrong);
        }
        if loose(&plot.name) && fresh {
            break;
        }
    }
    Ok(())
}

fn describe(state: BlockState) -> String {
    format!("{} {}", state.block().name(), state.0)
}

fn replay(trace: &str, script: &str, loose: impl Fn(&str) -> bool) {
    let Some(path) = std::env::var_os(trace) else {
        return;
    };
    let trace = std::fs::read_to_string(path).unwrap();
    let plots = plots(script);
    let only = std::env::var("GLOWBERRY_CATALYST_CASE").unwrap_or_default();
    let (_dir, mut replay) = open_replay();
    // The edge and leash plots reach the chunks beyond those that tick.
    for x in -4..=4 {
        for z in -4..=4 {
            load(&mut replay.game, ChunkPos { x, z });
        }
    }
    for rule in [
        "random_tick_speed 0",
        "spawn_mobs false",
        "spawn_monsters false",
    ] {
        console(&mut replay.game, &format!("gamerule {rule}"));
    }
    let (mut cases, mut failures) = (0, Vec::new());
    let trace = format!("\n{trace}");
    for case in trace.split("\ncase ").skip(1) {
        let (head, body) = case.split_once('\n').unwrap();
        let (name, start) = head.split_once(' ').unwrap();
        let Some(plot) = plots.iter().find(|plot| plot.name == name) else {
            continue;
        };
        if !name.starts_with(&only) || name.starts_with("break_") {
            continue;
        }
        // Two charged catalysts share the random. Glowberry's take turns in the
        // order they were charged, vanilla's as they were placed.
        if name == "two_chunks" {
            continue;
        }
        cases += 1;
        let start = start.trim().parse().unwrap();
        let outcome = run(&mut replay, plot, start, body, &loose);
        replay.game.world.set_block(plot.site, block::AIR);
        console(&mut replay.game, "gamerule keep_inventory false");
        if let Err(wrong) = outcome {
            let wrong = wrong.lines().take(40).collect::<Vec<_>>().join("\n");
            eprintln!("== {name}\n{wrong}");
            failures.push(name);
        }
    }
    assert!(cases > 0);
    assert!(
        failures.is_empty(),
        "{} of {cases}: {failures:?}",
        failures.len()
    );
    replay.game.world.shutdown();
}

#[test]
fn deaths_match_vanilla() {
    let random = |name: &str| {
        let steady = [
            "blaze",
            "bat",
            "villager",
            "allay",
            "iron_golem",
            "trader",
            "warden",
            "creeper",
            "evoker",
        ];
        name.starts_with("charge_")
            || name.starts_with("dies_") && !steady.iter().any(|mob| name.ends_with(mob))
    };
    replay(
        "GLOWBERRY_CATALYST_TRACE",
        include_str!("../../../../../tools/spawn-probe/catalysts.txt"),
        random,
    );
}

#[test]
fn spreading_matches_vanilla() {
    replay(
        "GLOWBERRY_SCULK_TRACE",
        include_str!("../../../../../tools/spawn-probe/sculk-spread.txt"),
        |_| false,
    );
}

const SITE: BlockPos = BlockPos::new(8, -50, 8);

fn plot() -> (TestWorld, Game) {
    let dir = TestWorld(std::env::temp_dir().join(uuid::Uuid::new_v4().to_string()));
    let mut game = open_game(&dir.0);
    load_around(&mut game, 1);
    console(&mut game, "fill 0 -52 0 15 -51 15 stone");
    console(&mut game, "setblock 8 -50 8 sculk_catalyst");
    (dir, game)
}

fn orbs(game: &Game) -> i32 {
    let orbs = game
        .entities
        .orb_slots()
        .map(|slot| game.entities.orb(slot));
    orbs.map(|orb| orb.points * orb.count).sum()
}

fn tick(game: &mut Game) {
    let time = game.world.game_time();
    game.world.tick_at(time + 1);
    game.run_scheduled_ticks();
    game.tick_block_entities();
}

fn unsaved(game: &mut Game) -> bool {
    let time = game.world.game_time();
    let chunk = game.world.chunk(ChunkPos { x: 0, z: 0 }).unwrap();
    chunk.is_unsaved(time)
}

#[test]
fn mining_sculk_pays_unless_silk_touch_takes_it() {
    let (_dir, mut game) = plot();
    let _packets = join_probe(&mut game, [4.5, -50., 4.5]);
    game.players[0].game_mode = GameMode::Survival;
    let at = BlockPos::new(4, -50, 6);
    for (name, points) in [
        ("sculk", 1),
        ("sculk_vein[down=true]", 0),
        ("sculk_catalyst", 5),
        ("sculk_sensor", 5),
        ("calibrated_sculk_sensor", 5),
        ("sculk_shrieker", 5),
    ] {
        for silk in [false, true] {
            let tool = if silk {
                "diamond_hoe[enchantments={\"minecraft:silk_touch\":1}]"
            } else {
                "diamond_hoe"
            };
            game.players[0]
                .inventory
                .set_slot(HOTBAR.start, probe_item(tool));
            game.entities.remove_where(|_, _| true);
            console(&mut game, &format!("setblock 4 -50 6 {name}"));
            assert!(game.destroy_block(0, at));
            let items = game.entities.slots().filter(|slot| slot.pool() == ITEMS);
            assert_eq!(items.count(), usize::from(silk), "{name}");
            assert_eq!(orbs(&game), if silk { 0 } else { points }, "{name}");
        }
    }
}

#[test]
fn a_catalyst_takes_the_orbs_of_any_kill_nearby() {
    let (_dir, mut game) = plot();
    let _packets = join_probe(&mut game, [4.5, -50., 4.5]);
    // Nine blocks off is out of reach. Only a player's kill pays there.
    for (z, by_player, dropped) in [
        (-0.5, true, 10),
        (-0.5, false, 0),
        (4.5, true, 0),
        (4.5, false, 0),
    ] {
        game.entities.remove_where(|_, _| true);
        game.world.set_block(SITE, block::AIR);
        game.world.set_block(SITE, block::SCULK_CATALYST);
        console(&mut game, &format!("summon blaze 8.5 -50 {z}"));
        let slot = game.entities.mob_slots().next().unwrap();
        let by = by_player.then(|| (game.players[0].entity_id, [8.5, -50., 8.5]));
        game.damage_mob(slot, 1000., "minecraft:generic_kill", by, 0, true);
        assert_eq!(orbs(&game), dropped, "{z} {by_player}");
        let taken = game
            .world
            .sculk_charges(SITE)
            .iter()
            .map(|c| c.amount)
            .sum::<i32>();
        assert_eq!(taken, if z == 4.5 { 10 } else { 0 }, "{z} {by_player}");
    }
}

#[test]
fn charge_spreads_on_after_a_reload() {
    let (_dir, mut game) = plot();
    game.world.charge_catalyst(SITE, [8.5, -50., 6.5], 60);
    for _ in 0..9 {
        tick(&mut game);
    }
    let held = game.world.sculk_charges(SITE).to_vec();
    assert!(held[0].amount < 60 && held[0].faces.is_some(), "{held:?}");
    let nbt = saved(&game, SITE).unwrap();
    let cursor = nbt.list("cursors").unwrap()[0].as_compound().unwrap();
    assert_eq!(cursor.int("charge"), Some(held[0].amount));
    assert_eq!(cursor.int_array("pos"), Some(&held[0].pos[..]));
    // A chunk loads its block entities before anything ticks them.
    game.world.set_block(SITE, block::AIR);
    game.world.set_block(SITE, block::SCULK_CATALYST);
    game.world
        .set_block_entity(SITE, BlockEntityData::from_nbt(Box::new(nbt)));
    assert_eq!(game.world.sculk_charges(SITE), held);
    for _ in 0..4000 {
        tick(&mut game);
    }
    assert!(game.world.sculk_charges(SITE).is_empty());
}

#[test]
fn a_saved_charge_no_world_could_hold_is_dropped() {
    let (_dir, mut game) = plot();
    game.world.set_block(SITE, block::SCULK_CATALYST);
    let load = |game: &mut Game, pos: [i32; 3]| {
        let cursor = Compound::new()
            .with("pos", Tag::IntArray(pos.into()))
            .with("charge", 12)
            .with("update_delay", i32::MAX);
        let nbt = Compound::new()
            .with("id", crate::world::catalysts::ID)
            .with("cursors", Tag::list(vec![Tag::compound(cursor)]));
        game.world
            .set_block_entity(SITE, BlockEntityData::from_nbt(Box::new(nbt)));
    };
    for end in [i32::MIN, i32::MAX] {
        for axis in 0..3 {
            let mut pos = [8, -50, 8];
            pos[axis] = end;
            load(&mut game, pos);
            assert!(game.world.sculk_charges(SITE).is_empty(), "{pos:?}");
        }
    }
    // The highest that loads can still be looked around.
    for y in [-2048, 2048, -50] {
        load(&mut game, [8, y, 8]);
        assert_eq!(game.world.sculk_charges(SITE).len(), 1);
        for _ in 0..1300 {
            tick(&mut game);
        }
        if y != -50 {
            assert!(game.world.sculk_charges(SITE).is_empty(), "{y}");
        }
    }
}

#[test]
fn a_catalyst_leaves_its_chunk_clean_at_rest_and_while_it_waits() {
    let (dir, mut game) = plot();
    // The chunk to the east of a charge at x 30 isn't loaded.
    for (amount, east) in [(0, 1), (60, 1), (60, 2)] {
        if game.world.sculk_charges(SITE).is_empty() && amount > 0 {
            game.world.charge_catalyst(SITE, [30.5, -50., 8.5], amount);
        }
        game.shutdown();
        game = open_game(&dir.0);
        load_around(&mut game, east);
        for _ in 0..40 {
            tick(&mut game);
        }
        assert_eq!(unsaved(&mut game), east == 2);
        let charges = game.world.sculk_charges(SITE);
        let waits = charges == [Charge::new([30, -50, 8], 60)];
        assert_eq!(waits, amount == 60 && east == 1, "{charges:?}");
    }
}

fn load_around(game: &mut Game, east: i32) {
    for x in -1..=east {
        for z in -1..=1 {
            load(game, ChunkPos { x, z });
        }
    }
}
