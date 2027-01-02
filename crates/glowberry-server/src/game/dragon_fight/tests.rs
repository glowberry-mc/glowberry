use std::{collections::HashMap, sync::Arc};

use glowberry_data::BlockState;
use glowberry_protocol::{
    Reader,
    item::ItemStack,
    packets::{
        Clientbound,
        block::{Hand, LevelEvent},
        play::Explode,
    },
};
use uuid::Uuid;

use super::*;
use crate::{
    entity::{ITEMS, ORBS},
    game::{
        HitSource,
        entity_chunks::tests::{TestWorld, join_probe, open_game},
    },
    net::OutboundReceiver,
    world::{Dimension, wait::Wait},
};

pub(in crate::game) fn test_world() -> TestWorld {
    TestWorld(std::env::temp_dir().join(format!("glowberry-fight-{}", Uuid::new_v4())))
}

/// Opens a world on somebody who has just walked into the End.
pub(in crate::game) fn visit(dir: &TestWorld, view_distance: u8) -> (Game, OutboundReceiver) {
    let mut game = open_game(&dir.0);
    // An enderman wandering onto the exit would take a crystal's place.
    game.world.set_game_rule(
        glowberry_anvil::gamerules::find_rule("spawn_mobs").unwrap(),
        glowberry_anvil::RuleValue::Bool(false),
    );
    let config = &mut Arc::get_mut(&mut game.shared).unwrap().config;
    config.view_distance = view_distance.into();
    let pos = [100.5, 49., 0.5];
    let packets = join_probe(&mut game, pos);
    game.change_dimension(0, Dimension::End, pos, [90., 0.], false);
    game.acknowledge_spawn(0);
    (game, packets)
}

pub(in crate::game) fn stand(game: &mut Game, pos: [f64; 3]) {
    game.players[0].position = pos;
    game.update_view_centre(0);
}

pub(in crate::game) fn step(game: &mut Game) {
    for player in game.all_players_mut() {
        player.vitals.health = 20.;
        // Nobody answers these, and a long replay outlasts the time allowed.
        player.keep_alive_pending = None;
    }
    game.tick();
    game.enter(Dimension::End);
}

/// Waits for the fight to have a dragon.
pub(in crate::game) fn arrive(game: &mut Game) -> Slot {
    for _ in 0..400 {
        step(game);
        if let Some(slot) = game.fight_dragon() {
            return slot;
        }
    }
    panic!("no dragon: {:?}", game.battle().record);
}

/// What a client hears of the fight, as the probe writes it.
pub(in crate::game) fn heard(packets: &mut OutboundReceiver) -> Vec<String> {
    let mut lines = Vec::new();
    while let Ok(body) = packets.try_recv() {
        let mut reader = Reader::new(&body);
        let int =
            |reader: &mut Reader| i32::from_be_bytes(reader.bytes(4).unwrap().try_into().unwrap());
        match reader.varint().unwrap() {
            LevelEvent::ID => {
                let event = int(&mut reader);
                let packed = i64::from_be_bytes(reader.bytes(8).unwrap().try_into().unwrap());
                let BlockPos { x, y, z } = BlockPos::from_packed(packed);
                let data = int(&mut reader);
                let global = reader.bytes(1).unwrap()[0] != 0;
                lines.push(format!("event {event} {x} {y} {z} {data} {global}"));
            }
            BossEvent::ID => {
                reader.bytes(16).unwrap();
                lines.push(match reader.varint().unwrap() {
                    0 => "bar add".into(),
                    1 => "bar remove".into(),
                    2 => format!("bar progress {:?}", f32::from_bits(int(&mut reader) as u32)),
                    other => format!("bar {other}"),
                });
            }
            Explode::ID => {
                let [x, y, z] = [0; 3]
                    .map(|_| f64::from_be_bytes(reader.bytes(8).unwrap().try_into().unwrap()));
                let power = f32::from_bits(int(&mut reader) as u32);
                lines.push(format!("blast {x:?} {y:?} {z:?} {power:?}"));
            }
            _ => {}
        }
    }
    lines.into_iter().filter_map(settled).collect()
}

/// Leaves out what is up to chance: what the dragon breaks and spits on its
/// way, and how old a fire was.
fn settled(line: String) -> Option<String> {
    let row: Vec<&str> = line.split(' ').collect();
    match row[..] {
        ["event", "2008" | "1017" | "2006", ..] => None,
        ["event", "2001", x, y, z, state, _] if is_fire(state) => {
            Some(format!("event 2001 {x} {y} {z} fire"))
        }
        _ => Some(line),
    }
}

fn is_fire(state: &str) -> bool {
    BlockState(state.parse().unwrap()).block() == block::FIRE.block()
}

fn strike(game: &mut Game, dragon: Slot) {
    let player = &game.players[0];
    let source = HitSource {
        part: 1,
        ..HitSource::melee(Some((player.entity_id, player.position)))
    };
    game.damage_mob_from(dragon, 10_000., "minecraft:player_attack", source, 0, false);
}

fn put_crystal(game: &mut Game, pos: BlockPos) {
    let slot = 36 + game.players[0].inventory.selected();
    let crystal = glowberry_data::ItemId::from_name("minecraft:end_crystal").unwrap();
    game.players[0]
        .inventory
        .set_slot(slot, ItemStack::new(crystal, 2, None));
    assert!(game.place_crystal(0, pos, Hand::Main));
    let at = [pos.x, pos.y, pos.z].map(f64::from);
    let at = [at[0] + 0.5, at[1] + 1., at[2] + 0.5];
    let mut crystals = game.crystals();
    assert!(crystals.any(|slot| game.entities.crystal(slot).pos == at));
}

#[test]
fn a_first_visit_finds_a_dragon() {
    let dir = test_world();
    let (mut game, _packets) = visit(&dir, 2);
    let slot = arrive(&mut game);
    let record = &game.battle().record;
    assert_eq!(record.exit, Some(BlockPos::new(0, 61, 0)));
    assert!(!record.unseen && !record.killed && !record.killed_before);
    assert_eq!(game.entities.mob(slot).health, 200.);
    assert_eq!(game.world.block(BlockPos::new(1, 61, 0)), block::AIR);
    assert_eq!(game.world.block(BlockPos::new(3, 61, 0)), block::BEDROCK);
    game.shutdown();
}

/// Kills the dragon and brings it back, three times over, beside a recording
/// of the same.
#[test]
fn fight_matches_vanilla() {
    let Ok(folder) = std::env::var("GLOWBERRY_FIGHT_TRACE") else {
        return;
    };
    let text = std::fs::read_to_string(format!("{folder}/whole/whole.txt")).unwrap();
    let dir = test_world();
    let (mut game, mut packets) = visit(&dir, 4);
    let mut dragon = arrive(&mut game);
    for _ in 0..120 {
        step(&mut game);
    }
    let watch = [0.5, 68., 20.5];
    let mut checked = 0;
    let rounds: Vec<&str> = text.split("\nkill ").collect();
    for (round, text) in rounds.iter().enumerate() {
        for _ in 0..40 {
            hold(&mut game, dragon, [0.5, 90., 0.5]);
            stand(&mut game, watch);
            step(&mut game);
        }
        heard(&mut packets);
        let first = text.lines().next().unwrap();
        let state: Vec<&str> = first
            .trim_start_matches("kill ")
            .split(' ')
            .skip(1)
            .collect();
        let number = |at: usize| state[at].parse::<f64>().unwrap();
        hold(&mut game, dragon, [1, 2, 3].map(number));
        strike(&mut game, dragon);
        let mob = game.entities.mob_mut(dragon);
        mob.vel = [4, 5, 6].map(number);
        mob.yaw = number(7) as f32;
        game.dragon_mut(dragon).spin = number(9) as f32;

        let (death, rest) = text.split_once("\nstats").unwrap();
        let mut story = Story::default();
        story.follow(&mut game, &mut packets, death, 0..320);
        assert_eq!(story.experience, if round == 0 { 12_000 } else { 500 });
        // Its torches would be in the way of the crystals.
        let slots = game.entities.all_slots();
        for slot in slots
            .filter(|slot| slot.pool() == ITEMS)
            .collect::<Vec<_>>()
        {
            game.entities.discard(slot);
        }
        let calls: Vec<&str> = rest.split("\nuse end_crystal ").collect();
        assert_eq!(calls.len(), 5);
        for (i, [x, z]) in [[0, -3], [3, 0], [0, 3], [-3, 0]].into_iter().enumerate() {
            put_crystal(&mut game, BlockPos::new(x, 61, z));
            let begin = i as i32 * 3 - 12;
            story.follow(&mut game, &mut packets, calls[i + 1], begin..begin + 3);
        }
        if round < 2 {
            story.follow(&mut game, &mut packets, calls[4], 0..641);
            dragon = game.fight_dragon().unwrap();
        }
        checked += story.checked;
    }
    assert!(checked > 150, "{checked}");
    game.shutdown();
}

pub(in crate::game) fn hold(game: &mut Game, dragon: Slot, pos: [f64; 3]) {
    game.dragon_mut(dragon).enter(dragon::Phase::Circling);
    let mob = game.entities.mob_mut(dragon);
    let before = std::mem::replace(&mut mob.pos, pos);
    mob.vel = [0.; 3];
    mob.yaw = 0.;
    game.entities.refile(dragon, before);
}

#[derive(Default)]
struct Story {
    checked: u32,
    /// Where the crystals stand that the recording knows by number.
    crystals: HashMap<String, [f64; 3]>,
    record: String,
    experience: i32,
}

impl Story {
    /// Ticks along with a stretch of the recording.
    fn follow(
        &mut self,
        game: &mut Game,
        packets: &mut OutboundReceiver,
        text: &str,
        ticks: std::ops::Range<i32>,
    ) {
        let mut at: HashMap<i32, Vec<&str>> = HashMap::new();
        for line in text.lines() {
            if let Some((tick, line)) = line.split_once(' ')
                && let Ok(tick) = tick.parse()
            {
                at.entry(tick).or_default().push(line);
            }
        }
        for tick in ticks {
            stand(game, [0.5, 68., 20.5]);
            step(game);
            let ours = heard(packets);
            let lines = at.get(&tick).map_or(&[][..], |lines| lines);
            let (mut theirs, mut orbs) = (Vec::new(), false);
            for line in lines {
                if let Some(record) = line.strip_prefix("fight ") {
                    self.record = record.into();
                } else if let Some(rest) = line.strip_prefix("new end_crystal") {
                    let (id, pos) = rest.split_once(' ').unwrap();
                    self.crystals.insert(id.into(), numbers(pos));
                } else if line.starts_with("new experience_orb") {
                    orbs = true;
                } else if let Some(state) = line.strip_prefix("dragon 9 ")
                    && let Some(slot) = game.fight_dragon()
                {
                    let (ours, theirs) = (game.entities.mob(slot).pos, numbers(state));
                    let close = (0..3).all(|i| (ours[i] - theirs[i]).abs() < 1e-3);
                    assert!(
                        close,
                        "tick {tick}: {ours:?} {line} {}",
                        game.dragon(slot).blocked
                    );
                } else if let Some(line) = line.strip_prefix("see 0 ") {
                    if line.starts_with("event 1")
                        || line.starts_with("event 2")
                        || line.starts_with("event 3")
                    {
                        theirs.push(line.to_owned());
                    } else if line.starts_with("bar add") {
                        theirs.push("bar add".into());
                    } else if line.starts_with("bar ") {
                        theirs.push(line.to_owned());
                    } else if let Some(blast) = line.strip_prefix("blast ") {
                        let (blast, _) = blast.rsplit_once(' ').unwrap();
                        theirs.push(format!("blast {blast}"));
                    } else if let Some(rest) = line.strip_prefix("metadata end_crystal")
                        && let Some((id, beam)) = rest.split_once(" 8=Optional[BlockPos{")
                    {
                        let pos = self.crystals[id];
                        let mut beam = beam.split(['=', ',', '}']).filter_map(|v| v.parse().ok());
                        let beam: [i32; 3] = std::array::from_fn(|_| beam.next().unwrap());
                        let [x, y, z] = beam;
                        let slot = game
                            .crystals()
                            .find(|&it| game.entities.crystal(it).pos == pos);
                        let ours = slot.and_then(|slot| game.entities.crystal(slot).beam);
                        assert_eq!(ours, Some(BlockPos::new(x, y, z)), "{tick} {line}");
                    }
                }
            }
            let theirs: Vec<_> = theirs.into_iter().filter_map(settled).collect();
            assert_eq!(ours, theirs, "tick {tick}");
            self.checked += theirs.len() as u32;
            // Vanilla's run into each other now and then, so only what they
            // come to can be compared.
            let slots = game.entities.all_slots().filter(|slot| slot.pool() == ORBS);
            let mut worth = 0;
            for slot in slots.collect::<Vec<_>>() {
                let orb = game.entities.orb(slot);
                worth += orb.points * orb.count;
                game.entities.discard(slot);
            }
            assert_eq!(worth > 0, orbs, "tick {tick}");
            self.experience += worth;
            self.compare_record(game, tick);
            // The blocks go out at the start of the next tick.
            for line in at.get(&(tick + 1)).into_iter().flatten() {
                let Some(blocks) = line.strip_prefix("see 0 block") else {
                    continue;
                };
                let blocks = blocks.trim_start_matches('s');
                let changed: Vec<(BlockPos, u32)> = if blocks.contains('=') {
                    let changes = blocks.split_whitespace();
                    changes
                        .map(|change| {
                            let (pos, state) = change.split_once('=').unwrap();
                            let [x, y, z] = numbers(&pos.replace(',', " ")).map(|v| v as i32);
                            (BlockPos::new(x, y, z), state.parse().unwrap())
                        })
                        .collect()
                } else {
                    let row: Vec<i32> = blocks
                        .split_whitespace()
                        .map(|v| v.parse().unwrap())
                        .collect();
                    vec![(BlockPos::new(row[0], row[1], row[2]), row[3] as u32)]
                };
                for (pos, state) in changed {
                    let (ours, state) = (game.world.block(pos), BlockState(state as u16));
                    let burns = [ours, state].map(|it| it.block() == block::FIRE.block());
                    assert!(
                        ours == state || burns == [true; 2],
                        "tick {tick} {pos:?} {ours:?}"
                    );
                }
            }
        }
    }

    fn compare_record(&self, game: &Game, tick: i32) {
        if self.record.is_empty() {
            return;
        }
        let mut theirs = commands::probe_tag(&self.record);
        let mut ours = game.battle().record.write();
        for record in [&mut theirs, &mut ours] {
            record.remove("dragon_uuid");
            let crystals = record.remove("respawn_crystals");
            record.insert(
                "crystals",
                crystals.map_or(0, |list| list.as_list().unwrap().len() as i32),
            );
        }
        for key in [
            "dragon_killed",
            "previously_killed",
            "needs_state_scanning",
            "respawn_time",
            "respawn_stage",
            "gateways",
            "exit_portal_location",
            "crystals",
        ] {
            assert_eq!(ours.get(key), theirs.get(key), "{key} on tick {tick}");
        }
    }
}

fn numbers(text: &str) -> [f64; 3] {
    let mut numbers = text.split_whitespace().map(|v| v.parse().unwrap());
    std::array::from_fn(|_| numbers.next().unwrap())
}

/// Kills the dragon without any ceremony and puts four crystals on the rim.
fn summon_back(game: &mut Game) {
    let dragon = arrive(game);
    game.damage_mob(dragon, f32::MAX, "minecraft:generic_kill", None, 0, true);
    for _ in 0..40 {
        step(game);
        clear_drops(game);
    }
    ring_up(game);
}

/// The exit drops its torches as it opens, and one can lie where a crystal goes.
fn clear_drops(game: &mut Game) {
    let slots: Vec<Slot> = (game.entities.all_slots())
        .filter(|slot| [ITEMS, ORBS].contains(&slot.pool()))
        .collect();
    slots
        .into_iter()
        .for_each(|slot| game.entities.discard(slot));
}

fn ring_up(game: &mut Game) {
    for [x, z] in [[0, -3], [3, 0], [0, 3], [-3, 0]] {
        put_crystal(game, BlockPos::new(x, 61, z));
    }
    assert_eq!(game.battle().record.stage, Some(Stage::Start));
}

/// Ticks from the last crystal to the dragon, as vanilla takes.
const RETURN: i32 = 604;

/// Opens a world on somebody walking in, and checks that what a respawn still
/// had to do takes as long as it should.
fn goes_on(dir: &TestWorld, done: i32) {
    let (mut game, mut packets) = visit(dir, 2);
    let saved = game.battle().record.clone();
    let mut waited = 0;
    while game.battle().record == saved {
        step(&mut game);
        waited += 1;
        assert!(waited < 400, "{saved:?}");
    }
    let mut ticks = 1;
    while game.battle().record.stage.is_some() {
        assert!(game.fight_dragon().is_none());
        assert_eq!(game.rim().len(), 4, "{ticks}");
        step(&mut game);
        ticks += 1;
    }
    assert_eq!(done + ticks, RETURN);
    assert!(game.fight_dragon().is_some() && !game.battle().record.killed);
    let heard = heard(&mut packets);
    let bars = heard.iter().filter(|line| line.starts_with("bar add"));
    assert_eq!(bars.count(), 0, "the bar comes back a tick later");
    step(&mut game);
    assert!(game.battle().shown);
    game.shutdown();
}

#[test]
fn a_respawn_goes_on_after_a_restart() {
    std::thread::scope(|scope| {
        for done in [60, 250, 520] {
            scope.spawn(move || {
                let dir = test_world();
                let (mut game, _packets) = visit(&dir, 2);
                summon_back(&mut game);
                for _ in 0..done {
                    step(&mut game);
                }
                let record = game.battle().record.clone();
                game.shutdown();
                let (game, _packets) = visit(&dir, 2);
                assert_eq!(game.battle().record, record);
                game.shutdown();
                goes_on(&dir, done);
            });
        }
    });
}

pub(in crate::game) fn copy_world(from: &std::path::Path, to: &std::path::Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let (from, to) = (
            entry.as_ref().unwrap().path(),
            to.join(entry.unwrap().file_name()),
        );
        if from.is_dir() {
            copy_world(&from, &to);
        } else {
            std::fs::copy(from, to).unwrap();
        }
    }
}

/// Worlds that vanilla saved with a respawn under way.
#[test]
fn vanilla_respawns_go_on() {
    let Ok(folder) = std::env::var("GLOWBERRY_FIGHT_TRACE") else {
        return;
    };
    std::thread::scope(|scope| {
        for done in [60, 130, 250, 520] {
            let from = format!("{folder}/halt{done}/worlds/halt");
            scope.spawn(move || {
                let dir = test_world();
                copy_world(from.as_ref(), &dir.0);
                goes_on(&dir, done);
            });
        }
    });
}

/// Ends a respawn at many moments by breaking one of the four crystals.
#[test]
fn cancelling_matches_vanilla() {
    let Ok(folder) = std::env::var("GLOWBERRY_FIGHT_TRACE") else {
        return;
    };
    let dir = test_world();
    let (mut game, mut packets) = visit(&dir, 2);
    // Near enough to hear it.
    stand(&mut game, [0.5, 68., 20.5]);
    summon_back(&mut game);
    for file in 0..10 {
        let text = std::fs::read_to_string(format!("{folder}/cancel{file}/cancel.txt")).unwrap();
        let mut rows = text.lines().skip_while(|line| !line.starts_with("round "));
        let moment: i32 = rows
            .next()
            .unwrap()
            .split(' ')
            .nth(1)
            .unwrap()
            .parse()
            .unwrap();
        let mut theirs = Vec::new();
        let rows: Vec<&str> = rows.take_while(|line| !line.starts_with("use ")).collect();
        for line in &rows {
            let row: Vec<&str> = line.split(' ').collect();
            if row[1] == "event" {
                theirs.push(line.to_string());
            } else if row[1] == "stage" {
                theirs.push(format!("{} stage {} {}", row[0], row[2], row[3]));
            }
        }
        heard(&mut packets);
        let mut ours = Vec::new();
        for tick in 0..=moment {
            let before = game.battle().record.stage;
            if tick == moment {
                let slot = game.rim()[1];
                assert!(game.hit_crystal(slot, Some(game.players[0].entity_id), false));
            }
            step(&mut game);
            let record = &game.battle().record;
            if before != record.stage || tick == moment {
                let stage = match record.stage {
                    None => "none",
                    Some(Stage::Start) => "start",
                    Some(Stage::Preparing) => "preparing_to_summon_pillars",
                    Some(Stage::Pillars) => "summoning_pillars",
                    Some(Stage::Dragon) => "summoning_dragon",
                };
                ours.push(format!("{tick} stage {stage} {}", record.time));
            }
            let events = heard(&mut packets);
            let events = events
                .into_iter()
                .filter(|line| line.starts_with("event 3"));
            ours.extend(events.map(|line| format!("{tick} {line}")));
        }
        theirs.sort();
        ours.sort();
        assert_eq!(ours, theirs, "{file}");
        // The exit is open again and nothing guards the spikes.
        assert_eq!(game.world.block(BlockPos::new(1, 61, 0)), block::END_PORTAL);
        let mut left: Vec<String> = (rows.iter())
            .skip_while(|line| !line.starts_with("after"))
            .filter(|line| line.starts_with("  "))
            .map(|line| line.trim().replace("null", "None"))
            .collect();
        let crystals: Vec<Slot> = game.crystals().collect();
        let mut kept: Vec<String> = (crystals.iter())
            .map(|&slot| {
                let crystal = game.entities.crystal(slot);
                let [x, y, z] = crystal.pos;
                let guarded = crystal.saved.invulnerable();
                format!(
                    "{x:?} {y:?} {z:?} {:?} {guarded} {}",
                    crystal.beam, crystal.base
                )
            })
            .collect();
        left.sort();
        kept.sort();
        assert_eq!(kept, left, "{file}");
        for _ in 0..30 {
            step(&mut game);
            clear_drops(&mut game);
        }
        ring_up(&mut game);
    }
    game.shutdown();
}

/// Everybody within reach sees the bar, and only them.
#[test]
fn the_bar_follows_whoever_is_near() {
    let dir = test_world();
    let (mut game, mut first) = visit(&dir, 2);
    let pos = [0.5, 128., 191.9];
    game.enter(Dimension::Overworld);
    let mut second = join_probe(&mut game, pos);
    let index = game.players.len() - 1;
    game.change_dimension(index, Dimension::End, pos, [0.; 2], false);
    let dragon = arrive(&mut game);
    assert_eq!(game.players.len(), 2);
    let bars = |packets: &mut OutboundReceiver| -> Vec<String> {
        let lines = heard(packets).into_iter();
        lines.filter(|line| line.starts_with("bar")).collect()
    };
    let wait = |game: &mut Game, z: f64| {
        game.players[1].position = [0.5, 128., z];
        game.update_view_centre(1);
        for _ in 0..LOOK {
            step(game);
        }
    };
    wait(&mut game, 191.9);
    assert_eq!(bars(&mut first), ["bar add"]);
    assert_eq!(bars(&mut second), ["bar add"]);
    wait(&mut game, 192.1);
    assert_eq!(bars(&mut second), ["bar remove"]);
    game.entities.mob_mut(dragon).health = 100.;
    game.dragon_mut(dragon).crystal = 0;
    step(&mut game);
    assert!(bars(&mut first).contains(&"bar progress 0.5".into()));
    assert!(bars(&mut second).is_empty());
    // It comes back as things stand.
    wait(&mut game, 150.);
    assert_eq!(bars(&mut second)[0], "bar add");
    // Dying takes a player out of the fight until they come back.
    game.kill(0);
    bars(&mut first);
    for _ in 0..LOOK {
        game.tick();
        game.enter(Dimension::End);
    }
    assert_eq!(game.battle().viewers, [game.players[1].entity_id]);
    game.shutdown();
}

/// Ticks from the overworld until the empty End has closed.
fn wait_for_close(game: &mut Game) {
    for _ in 0..2000 {
        // Nobody answers these, and a busy machine outlasts the time allowed.
        for player in game.all_players_mut() {
            player.keep_alive_pending = None;
        }
        game.tick();
        game.enter(Dimension::Overworld);
        if !game.is_open(Dimension::End) {
            return;
        }
    }
    panic!("the End never closed");
}

/// An End nobody is in shuts, taking the fight with it, and opens on the same
/// dragon.
#[test]
fn an_empty_end_keeps_its_dragon() {
    let dir = test_world();
    let (mut game, _packets) = visit(&dir, 2);
    let dragon = arrive(&mut game);
    game.entities.mob_mut(dragon).health = 77.;
    let uuid = game.battle().record.dragon;
    game.change_dimension(0, Dimension::Overworld, [0.5, 90., 0.5], [0.; 2], false);
    wait_for_close(&mut game);
    assert!(game.world.fight.is_none());
    game.change_dimension(0, Dimension::End, [100.5, 49., 0.5], [0.; 2], false);
    let dragon = arrive(&mut game);
    assert_eq!(game.battle().record.dragon, uuid);
    let health = game.entities.mob(dragon).health;
    assert!((77. ..100.).contains(&health), "{health}");
    game.shutdown();
}

/// Kills the dragon from so far out that the island itself has unloaded.
fn fall_far_out(game: &mut Game) {
    let dragon = arrive(game);
    let mut wait = Wait::new("the island to unload");
    while game.world.loaded(MIDDLE).is_some() {
        wait.on_world(&game.world);
        stand(game, [210.5, 120., 0.5]);
        hold(game, dragon, [200.5, 120., 0.5]);
        step(game);
    }
    game.damage_mob(dragon, f32::MAX, "minecraft:generic_kill", None, 0, true);
    let record = &game.battle().record;
    assert!(record.killed && !record.killed_before);
    assert_eq!(record.aftermath, Some(Aftermath::Exit));
    assert_eq!(record.gateways.len(), 20);
}

/// Steps until nothing is left to put down, and then until its chunks have
/// been let go.
fn wait_for_aftermath(game: &mut Game) {
    let mut wait = Wait::new("what the dragon leaves");
    while game.battle().record.aftermath.is_some() || game.world.loaded(MIDDLE).is_some() {
        wait.on_world(&game.world);
        stand(game, [210.5, 120., 0.5]);
        step(game);
    }
}

/// Goes and looks: one open exit at this height, one egg and one gateway.
fn check_aftermath(game: &mut Game, y: i32) {
    let mut wait = Wait::new("the arena");
    while !game.battle().settled {
        wait.on_world(&game.world);
        stand(game, [100.5, 49., 0.5]);
        step(game);
    }
    let record = &game.battle().record;
    assert!(record.killed && record.killed_before);
    assert_eq!(record.aftermath, None);
    assert_eq!(record.exit, Some(BlockPos::new(0, y, 0)));
    assert_eq!(record.gateways.len(), 19);
    let there = |at: BlockPos| game.world.block(at);
    assert_eq!(there(BlockPos::new(1, y, 0)), block::END_PORTAL);
    let eggs = (0..256).filter(|&y| there(BlockPos::new(0, y, 0)) == block::DRAGON_EGG);
    assert_eq!(eggs.collect::<Vec<_>>(), [y + 4]);
    let gates = (0..20).filter(|&it| there(gateway_at(it)) == block::END_GATEWAY);
    let gates: Vec<u8> = gates.collect();
    assert_eq!(gates.len(), 1);
    assert!(!record.gateways.contains(&gates[0]));
}

#[test]
fn exit_heights_at_both_build_limits_survive_a_restart() {
    for floor in [false, true] {
        let dir = test_world();
        let (mut game, _packets) = visit(&dir, 4);
        let dragon = arrive(&mut game);
        game.battle_mut().record.exit = None;
        let y = if floor {
            game.world.min_y()
        } else {
            game.world.max_y()
        };
        if !floor && let Some(path) = std::env::var_os("GLOWBERRY_CEILING_TRACE") {
            let trace = std::fs::read_to_string(path).unwrap();
            for phase in ["first ", "won "] {
                let row = trace.lines().find(|row| row.starts_with(phase)).unwrap();
                assert!(row.contains(&format!("exit_portal_location:[I;0,{y},0]")));
            }
        }
        let at = BlockPos::new(0, y, 0);
        game.world.set_block(
            at,
            if floor {
                block::END_PORTAL
            } else {
                block::STONE
            },
        );
        game.damage_mob(dragon, f32::MAX, "minecraft:generic_kill", None, 0, true);
        step(&mut game);
        assert_eq!(game.battle().record.exit, Some(at));
        game.shutdown();
        let (game, _packets) = visit(&dir, 4);
        assert_eq!(game.battle().record.exit, Some(at));
        game.shutdown();
    }
}

#[test]
fn a_pause_releases_the_island_and_saves_the_unfinished_exit() {
    let dir = test_world();
    let (mut game, _packets) = visit(&dir, 4);
    fall_far_out(&mut game);
    game.shared.config.pause_when_empty_seconds.set(1);
    game.set_frozen(true);
    game.leave(1, None);
    let mut wait = Wait::new("the empty server to pause");
    loop {
        wait.on_world(&game.world);
        game.consider_pause();
        game.tick();
        if game.rest().is_some() {
            break;
        }
    }
    assert!(!game.is_open(Dimension::End));
    game.shutdown();
    let (mut game, _packets) = visit(&dir, 4);
    assert_eq!(game.battle().record.aftermath, Some(Aftermath::Exit));
    check_aftermath(&mut game, 61);
    game.shutdown();
}

#[test]
fn an_unreadable_arena_releases_the_fight_view() {
    let dir = test_world();
    let region = Dimension::End.folder(&dir.0).join("region");
    std::fs::create_dir_all(&region).unwrap();
    // The middle chunk points at a sector with an invalid compression byte.
    let mut bytes = vec![0u8; 3 * 4096];
    bytes[..4].copy_from_slice(&[0, 0, 2, 1]);
    bytes[8192..8197].copy_from_slice(&[0, 0, 0, 2, 99]);
    std::fs::write(region.join("r.0.0.mca"), bytes).unwrap();
    let (mut game, _packets) = visit(&dir, 2);
    let mut wait = Wait::new("the failed arena read");
    while !game.battle().barred {
        wait.on_world(&game.world);
        step(&mut game);
    }
    assert!(game.battle().holds().is_none());
    assert!(game.battle().record.unseen);
    assert!(game.fight_dragon().is_none());
    game.shutdown();
}

/// What a dragon leaves waits for the chunks it goes into, and comes once.
#[test]
fn a_death_far_out_leaves_its_exit_later() {
    let dir = test_world();
    let (mut game, _packets) = visit(&dir, 4);
    fall_far_out(&mut game);
    wait_for_aftermath(&mut game);
    check_aftermath(&mut game, 61);
    game.shutdown();
    // Nothing comes a second time.
    let (mut game, _packets) = visit(&dir, 4);
    check_aftermath(&mut game, 61);
    game.shutdown();
}

#[test]
fn an_aftermath_outlives_a_restart() {
    let dir = test_world();
    let (mut game, _packets) = visit(&dir, 4);
    fall_far_out(&mut game);
    game.shutdown();
    let (mut game, _packets) = visit(&dir, 4);
    assert_eq!(game.battle().record.aftermath, Some(Aftermath::Exit));
    wait_for_aftermath(&mut game);
    check_aftermath(&mut game, 61);
    game.shutdown();
}

/// The End stays open for as long as it takes and no longer, even when it has
/// to work out where the exit goes.
#[test]
fn an_aftermath_keeps_an_empty_end_open() {
    let dir = test_world();
    let (mut game, _packets) = visit(&dir, 4);
    fall_far_out(&mut game);
    // Nobody can tell where the exit stands from here.
    let fight = game.battle_mut();
    fight.record.exit = None;
    fight.record.aftermath = None;
    game.crystal_placed();
    assert_eq!(game.battle().record.exit, None);
    game.battle_mut().record.aftermath = Some(Aftermath::Exit);
    game.change_dimension(0, Dimension::Overworld, [0.5, 90., 0.5], [0.; 2], false);
    wait_for_close(&mut game);
    game.change_dimension(0, Dimension::End, [100.5, 49., 0.5], [0.; 2], false);
    // Its frame still stands at 61, and a lone pillar is all it goes by.
    check_aftermath(&mut game, 63);
    game.shutdown();
}

/// Lays out what the probe does around the egg for a seed and clicks it.
/// Returns where it went.
fn click_egg(game: &mut Game, seed: i64) -> Option<BlockPos> {
    use glowberry_terrain::random::{Legacy, Rng};
    let egg = BlockPos::new(100, 200, 0);
    let named = |name: &str| {
        let name = format!("minecraft:{name}");
        glowberry_data::BlockId::from_name(&name)
            .unwrap()
            .default_state()
    };
    // In the order the probe scatters its blocks.
    let cells = || {
        (-16..=16).flat_map(|z| {
            (191..=208).flat_map(move |y| (84..=116).map(move |x| BlockPos::new(x, y, z)))
        })
    };
    for at in cells() {
        game.world.set_block(at, block::AIR);
    }
    let kind = (seed % 5) as i32;
    if kind == 4 {
        let mut dice = Legacy::new(seed);
        let kinds = [
            "stone",
            "water",
            "torch",
            "smooth_stone_slab",
            "cave_air",
            "cobweb",
        ];
        for at in cells().filter(|at| at.y > 191) {
            if dice.next_int_below(3) == 0 {
                let state = named(kinds[dice.next_int_below(6) as usize]);
                game.world.set_block(at, state);
            }
        }
    } else if kind > 0 {
        let floor = named(if seed % 2 == 0 {
            "stone"
        } else {
            "short_grass"
        });
        for at in cells().filter(|at| at.y == 189 + 4 * kind) {
            game.world.set_block(at, floor);
        }
    }
    game.world.set_block(egg, block::DRAGON_EGG);
    game.world.block_random = Legacy::new(seed);
    game.edit_blocks(|level| {
        let state = block::DRAGON_EGG;
        // A punch does what a click does.
        (level.rules.behaviour(state).attack)(level, egg, state);
    });
    cells().find(|&at| game.world.block(at) == block::DRAGON_EGG)
}

fn egg_world(dir: &TestWorld) -> Game {
    let mut game = open_game(&dir.0);
    let _ = join_probe(&mut game, [100.5, 200., 3.5]);
    for x in 5..=7 {
        for z in -1..=1 {
            crate::game::entity_chunks::tests::load(&mut game, ChunkPos { x, z });
        }
    }
    game
}

/// A clicked egg goes to a gap over anything at all, short grass here. It
/// stays in bare air.
#[test]
fn a_clicked_egg_finds_a_gap() {
    let dir = test_world();
    let mut game = egg_world(&dir);
    let at = |x, y, z| Some(BlockPos::new(x, y, z));
    assert_eq!(click_egg(&mut game, 0), at(100, 200, 0));
    assert_eq!(click_egg(&mut game, 1), at(97, 194, 4));
    game.shutdown();
}

#[test]
fn eggs_match_vanilla() {
    let Ok(folder) = std::env::var("GLOWBERRY_FIGHT_TRACE") else {
        return;
    };
    let text = std::fs::read_to_string(format!("{folder}/egg/egg.txt")).unwrap();
    let dir = test_world();
    let mut game = egg_world(&dir);
    let mut lines = text.lines();
    let mut checked = 0;
    while let Some(line) = lines.next() {
        let Some(row) = line.strip_prefix("click ") else {
            continue;
        };
        let seed = row.split(' ').next().unwrap().parse().unwrap();
        let at = click_egg(&mut game, seed);
        let at = at.map_or("none".into(), |at| format!("{} {} {}", at.x, at.y, at.z));
        // Next in the row is a draw made after the grass had dropped seeds.
        let theirs = lines.next().unwrap();
        assert!(
            theirs.starts_with(&format!("  egg {at} ")),
            "seed {seed}: {at}, {theirs}"
        );
        checked += 1;
    }
    assert_eq!(checked, 60);
    game.shutdown();
}

/// A save halfway through its death takes it up from there.
#[test]
fn a_dying_dragon_survives_a_restart() {
    let dir = test_world();
    let (mut game, _packets) = visit(&dir, 2);
    let dragon = arrive(&mut game);
    strike(&mut game, dragon);
    while game.entities.mob(dragon).health > 0. {
        step(&mut game);
    }
    for _ in 0..100 {
        step(&mut game);
    }
    let before = game.entities.mob(dragon).pos;
    game.shutdown();

    let (mut game, _packets) = visit(&dir, 2);
    let dragon = arrive(&mut game);
    let [x, _, z] = game.entities.mob(dragon).pos;
    assert_eq!([x, z], [before[0], before[2]]);
    let mut left = 0;
    while !game.battle().record.killed {
        step(&mut game);
        left += 1;
        assert!(left < 150);
    }
    // One of the hundred ticks it had left went by as it loaded.
    assert_eq!(left, 99);
    game.shutdown();
}
