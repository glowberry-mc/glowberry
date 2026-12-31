//! Sulphur springs against the recordings of `tools/mob-probe/springs`.
use std::collections::BTreeMap;

use super::*;
use crate::{
    block::spring::phase,
    entity::{ITEMS, STANDS, Slot, physics},
    game::commands::console,
};
use glowberry_data::{
    BlockState, StaticRegistry,
    packets::play::clientbound,
    property::{POTENT_SULFUR_STATE, SulfurVentPhase},
};
use glowberry_nbt::Tag;
use glowberry_protocol::Reader;

/// What was seen at one tick, by what it is about: a spring's state and
/// countdown, and how fast an entity rises and how far it has fallen.
type Sight = BTreeMap<String, String>;

struct Replay {
    _dir: TestWorld,
    game: Game,
    clients: Vec<(&'static str, OutboundReceiver)>,
    /// The box that is followed.
    watched: [i32; 6],
    /// Vanilla's label for each entity by our id.
    ids: BTreeMap<i32, String>,
    tick: usize,
    sights: Vec<Sight>,
    theirs: Sight,
    said: Vec<String>,
    faults: Vec<String>,
}

fn is_spring(state: BlockState) -> bool {
    state.get(POTENT_SULFUR_STATE).is_some()
}

/// Rounded, as some of these are floats on the way.
fn motion(up: f64, fall: f64) -> String {
    format!("{:.4} {:.4}", up + 0.0, fall + 0.0)
}

impl Replay {
    fn new() -> Self {
        let dir =
            TestWorld(std::env::temp_dir().join(format!("glowberry-springs-{}", Uuid::new_v4())));
        let mut game = open_game(&dir.0);
        for rule in [
            "spawn_mobs false",
            "advance_time false",
            "advance_weather false",
            "random_tick_speed 0",
        ] {
            console(&mut game, &format!("gamerule {rule}"));
        }
        console(&mut game, "difficulty normal");
        let mut clients = Vec::new();
        for (at, name) in ["Alice", "Bob"].into_iter().enumerate() {
            clients.push((name, join_reader(&mut game, at as ConnId + 1, name)));
        }
        for x in -1..=1 {
            for z in -1..=1 {
                entity_chunks::tests::load(&mut game, ChunkPos { x, z });
            }
        }
        Self {
            _dir: dir,
            game,
            clients,
            watched: [0; 6],
            ids: BTreeMap::new(),
            tick: 0,
            sights: Vec::new(),
            theirs: Sight::new(),
            said: Vec::new(),
            faults: Vec::new(),
        }
    }

    fn slots(&self) -> Vec<Slot> {
        let entities = &self.game.entities;
        let mut slots: Vec<_> = entities
            .all_slots()
            .filter(|&slot| !entities.removed(slot))
            .collect();
        slots.sort_by_key(|&slot| entities.identity(slot).0);
        slots
    }

    fn countdown(&self, pos: BlockPos) -> Option<i32> {
        let world = &self.game.world;
        let entity = world.block_entity(pos)?;
        (entity.data.save_nbt(pos, world.game_time())).int("countdown")
    }

    fn look(&mut self) {
        let mut sight = Sight::new();
        let [x, y, z, to_x, to_y, to_z] = self.watched;
        for y in y..=to_y {
            for z in z..=to_z {
                for x in x..=to_x {
                    let pos = BlockPos::new(x, y, z);
                    let state = self.game.world.block(pos);
                    if is_spring(state) {
                        sight.insert(format!("B {x} {y} {z}"), shown(state));
                        let left = self.countdown(pos);
                        let left = left.map_or("none".into(), |left| left.to_string());
                        sight.insert(format!("N {x} {y} {z}"), left);
                    }
                }
            }
        }
        for slot in self.slots() {
            let id = self.game.entities.identity(slot).0;
            let Some(nbt) = self.game.entities.snapshot_data(slot) else {
                continue;
            };
            let up = match nbt.get("Motion") {
                Some(Tag::List(list)) => list.get(1).and_then(Tag::as_double),
                _ => None,
            };
            let fall = nbt.double("fall_distance").unwrap_or(0.);
            sight.insert(format!("K #{id}"), motion(up.unwrap_or(0.), fall));
        }
        self.sights.push(sight);
    }

    fn game_tick(&mut self) {
        self.tick += 1;
        for player in &mut self.game.players {
            player.keep_alive_pending = None;
            player.awaiting_teleport = None;
            for x in -1..=1 {
                for z in -1..=1 {
                    player.chunks.sent.insert(ChunkPos { x, z });
                }
            }
        }
        self.game.tick();
        self.listen();
    }

    fn listen(&mut self) {
        for (who, packets) in &mut self.clients {
            while let Ok(packet) = packets.try_recv() {
                let mut reader = Reader::new(&packet);
                let kind = reader.varint().unwrap();
                let body = reader.bytes(reader.remaining()).unwrap();
                if let Some(line) = told(kind, body) {
                    self.said.push(format!("{who} {} {line}", self.tick));
                }
            }
        }
    }

    fn step(&mut self, line: &str) {
        self.tick = 0;
        let words: Vec<_> = line.split(' ').collect();
        let number = |at: usize| words[at].parse::<f64>().unwrap();
        match words[0] {
            "plot" => {
                for index in 0..self.game.players.len() {
                    self.game.set_game_mode(index, GameMode::Survival);
                    let player = &mut self.game.players[index];
                    player.position = [8.5, 80.0, 5.5];
                    player.vitals = Default::default();
                    player.effects.clear(None);
                    for slot in 0..46 {
                        player.inventory.set_slot(slot, ItemStack::EMPTY);
                    }
                }
                self.clear();
                console(&mut self.game, "fill 0 77 0 15 120 15 air");
                console(&mut self.game, "fill 0 79 0 15 79 15 stone");
                self.clear();
                self.game_tick();
                self.game_tick();
                self.ids.clear();
                self.theirs.clear();
                self.watched = [0; 6];
            }
            "watch" => {
                self.watched = [1, 2, 3, 4, 5, 6].map(|at| number(at) as i32);
            }
            "cmd" => console(&mut self.game, &line[4..]),
            "tick" => (0..number(1) as usize).for_each(|_| self.game_tick()),
            "trace" => {
                for _ in 0..number(1) as usize {
                    self.game_tick();
                    self.look();
                }
            }
            "grid" | "dizzy" => self.grid(&words),
            who => {
                assert_eq!(words[1], "at");
                let player = &mut self.game.players[usize::from(who == "Bob")];
                player.position = [number(2), number(3), number(4)];
            }
        }
        self.game.send_block_changes();
        self.listen();
    }

    fn clear(&mut self) {
        let gone = self.game.entities.remove_where(|_, _| true);
        self.game.untrack_entities(&gone);
    }

    /// Fills a box with still entities and draws which of them a spring gets.
    fn grid(&mut self, words: &[&str]) {
        let range = |at: usize| {
            let [from, to, by] = [0, 1, 2].map(|i| words[at + i].parse::<f64>().unwrap());
            std::iter::successors(Some(from), move |n| Some(n + by)).take_while(move |&n| n <= to)
        };
        let before: Vec<_> = self.slots();
        for y in range(4) {
            for z in range(7) {
                for x in range(1) {
                    let nbt = words[11..].join(" ");
                    let line = format!("summon {} {x:?} {y:?} {z:?} {nbt}", words[10]);
                    console(&mut self.game, &line);
                }
            }
        }
        let all: Vec<_> = (self.slots().into_iter())
            .filter(|slot| !before.contains(slot))
            .map(|slot| self.game.entities.identity(slot).0)
            .collect();
        let dizzy = words[0] == "dizzy";
        // A block pushes out an item stuck in it at random, which can come to a
        // little less than the 0.1 that counts as a lift. Those are drawn as S or s,
        // so both servers have to agree on which they are.
        let stuck: Vec<_> = (all.iter())
            .map(|&id| {
                let entities = &self.game.entities;
                let slot = entities.by_id(id).unwrap();
                slot.pool() == ITEMS
                    && physics::is_stuck(&self.game.world, &entities.item(slot).bbox())
            })
            .collect();
        (0..if dizzy { 10 } else { 1 }).for_each(|_| self.game_tick());
        let got: Vec<_> = (all.iter().zip(stuck))
            .map(|(&id, stuck)| {
                let entities = &mut self.game.entities;
                let slot = entities
                    .by_id(id)
                    .unwrap_or_else(|| panic!("one of {} died in {}", all.len(), words.join(" ")));
                let moved = if !dizzy {
                    let nbt = entities.snapshot_data(slot).unwrap();
                    let Some(Tag::List(motion)) = nbt.get("Motion") else {
                        panic!("{nbt:?}")
                    };
                    motion.get(1).and_then(Tag::as_double).unwrap() > if stuck { 0.09 } else { 0.1 }
                } else if slot.pool() == STANDS {
                    entities.stand(slot).effects.iter().next().is_some()
                } else {
                    entities.mob(slot).effects.iter().next().is_some()
                };
                match (stuck, moved) {
                    (true, true) => 'S',
                    (true, false) => 's',
                    (false, true) => '#',
                    (false, false) => '.',
                }
            })
            .collect();
        let mut got = got.into_iter();
        for y in range(4) {
            for z in range(7) {
                let row = range(1).map(|_| got.next().unwrap());
                self.said
                    .push(format!("Q {y:.4} {z:.4} {}", row.collect::<String>()));
            }
        }
        self.clear();
    }

    /// Compares a step's outcome with what vanilla's was.
    fn check(&mut self, at: &str, lines: &[&str]) {
        let mut wanted: Vec<_> = lines.iter().filter_map(|line| wanted(line)).collect();
        for line in &self.said {
            match wanted.iter().position(|other| other == line) {
                Some(found) => drop(wanted.swap_remove(found)),
                None => self.faults.push(format!("{at}: extra {line}")),
            }
        }
        for line in wanted {
            self.faults.push(format!("{at}: missing {line}"));
        }
        // Entities are labelled in the order they appear, which is id order.
        let mut fresh: Vec<_> = (lines.iter())
            .filter_map(|line| line.strip_prefix("K 0 e")?.split(' ').next()?.parse().ok())
            .filter(|n: &u32| !self.ids.values().any(|known| *known == n.to_string()))
            .collect();
        fresh.sort_unstable();
        let ours: Vec<_> = (self.slots().into_iter())
            .map(|slot| self.game.entities.identity(slot).0)
            .filter(|id| !self.ids.contains_key(id))
            .collect();
        for (id, label) in ours.into_iter().zip(fresh) {
            self.ids.insert(id, label.to_string());
        }
        let mut rest = lines.iter().filter_map(|line| sight(line)).peekable();
        while let Some((.., key, value)) = rest.next_if(|line| line.0 == 0) {
            self.theirs.insert(key, value);
        }
        let mut wrong = Vec::new();
        for (tick, ours) in self.sights.iter().enumerate() {
            while let Some((.., key, value)) = rest.next_if(|line| line.0 <= tick + 1) {
                self.theirs.insert(key, value);
            }
            let ours: Sight = (ours.iter())
                .filter_map(|(key, value)| {
                    let key = match key.strip_prefix("K #") {
                        Some(id) => format!("K {}", self.ids.get(&id.parse().unwrap())?),
                        None => key.clone(),
                    };
                    Some((key, value.clone()))
                })
                .collect();
            let mut theirs = self.theirs.clone();
            theirs.retain(|_, value| value != "none");
            for key in ours.keys().chain(theirs.keys()) {
                let pair = (ours.get(key), theirs.get(key));
                let alike = pair.0 == pair.1
                    // A broken block pops out with a random hop.
                    || (at.contains("[broken]")
                        && key.starts_with("K ")
                        && pair.0.is_some() == pair.1.is_some())
                    // One egg in eight hatches.
                    || (at.contains("[air_egg]") && key.starts_with("K ") && key != "K 1");
                if !alike && !wrong.contains(key) {
                    self.faults.push(format!(
                        "{at} @{}: {key} {:?}, not {:?}",
                        tick + 1,
                        pair.0,
                        pair.1
                    ));
                    wrong.push(key.clone());
                }
            }
        }
        self.theirs.extend(rest.map(|(_, key, value)| (key, value)));
    }
}

fn shown(state: BlockState) -> String {
    match phase(state).unwrap() {
        SulfurVentPhase::Dry => "dry",
        SulfurVentPhase::Wet => "wet",
        SulfurVentPhase::Dormant => "dormant",
        SulfurVentPhase::Erupting => "erupting",
        SulfurVentPhase::Continuous => "continuous",
    }
    .into()
}

/// What a packet says about a spring or its gas.
fn told(kind: i32, body: &[u8]) -> Option<String> {
    let mut reader = Reader::new(body);
    match kind {
        clientbound::BLOCK_EVENT => {
            let _ = reader.i64().unwrap();
            let what = [reader.u8().unwrap(), reader.u8().unwrap()];
            Some(format!("action {} {}", what[0], what[1]))
        }
        clientbound::SOUND => {
            let id = reader.varint().unwrap();
            let sounds = StaticRegistry::get("minecraft:sound_event").unwrap();
            (id > 0 && sounds.entries[id as usize - 1].contains("potent_sulfur")).then(|| {
                // The seed is random.
                format!("sound {}", stands::hex(&body[..body.len() - 8]))
            })
        }
        clientbound::UPDATE_MOB_EFFECT => {
            let _ = reader.varint().unwrap();
            let effects = StaticRegistry::get("minecraft:mob_effect").unwrap();
            let effect = effects.entries[reader.varint().unwrap() as usize];
            let [amplifier, duration] = [(); 2].map(|()| reader.varint().unwrap());
            let flags = reader.u8().unwrap();
            matches!(effect, "minecraft:nausea" | "minecraft:water_breathing")
                .then(|| format!("effect {effect} {amplifier} {duration} {flags}"))
        }
        _ => None,
    }
}

/// The same from a line of the recording.
fn wanted(line: &str) -> Option<String> {
    let words: Vec<_> = line.split(' ').collect();
    let start = || words[..2].join(" ");
    match words.get(2).copied() {
        _ if words[0] == "Q" => {
            let [y, z] = [1, 2].map(|at| words[at].parse::<f64>().unwrap());
            Some(format!("Q {y:.4} {z:.4} {}", words[3]))
        }
        Some("action") => Some(format!("{} action {}", start(), words[6..].join(" "))),
        Some("sound") if line.contains("potent_sulfur") => {
            Some(format!("{} sound {}", start(), words[3]))
        }
        Some("effect") if matches!(words[4], "nausea" | "water_breathing") => {
            let flags = (words[7..11].iter().enumerate())
                .fold(0, |bits, (bit, &on)| bits | u8::from(on == "true") << bit);
            Some(format!(
                "{} effect minecraft:{} {} {} {flags}",
                start(),
                words[4],
                words[5],
                words[6]
            ))
        }
        _ => None,
    }
}

/// When a recorded line was seen, what about and what it was.
fn sight(line: &str) -> Option<(usize, String, String)> {
    let words: Vec<_> = line.splitn(6, ' ').collect();
    let tick = words.get(1)?.parse().ok()?;
    match words[..] {
        [kind @ ("B" | "N"), _, x, y, z, value] => {
            let value = match kind {
                "B" => value
                    .split_once("potent_sulfur_state=")
                    .map(|(_, state)| state.trim_end_matches(']')),
                _ => value
                    .split_once("countdown:")
                    .map(|(_, left)| left.trim_end_matches('}')),
            };
            Some((
                tick,
                format!("{kind} {x} {y} {z}"),
                value.unwrap_or("none").into(),
            ))
        }
        ["K", _, name, "none"] => Some((tick, format!("K {}", &name[1..]), "none".into())),
        ["K", _, name, _, by, fall] => {
            let up = by.split(',').nth(1)?.parse().ok()?;
            let value = motion(up, fall.parse().ok()?);
            Some((tick, format!("K {}", &name[1..]), value))
        }
        _ => None,
    }
}

fn replay(path: &std::path::Path) -> (usize, Vec<String>) {
    let text = std::fs::read_to_string(path).unwrap();
    let file = path.file_stem().unwrap().to_str().unwrap();
    let mut replay = Replay::new();
    let mut plot = "";
    let mut steps = 0;
    let lines: Vec<_> = text.lines().collect();
    for block in lines.chunk_by(|_, next| !next.starts_with("> ")) {
        let step = &block[0][2..];
        replay.step(step);
        // The time of day a plot is set up decides when its springs count.
        if let Some(time) = block.iter().find_map(|line| line.strip_prefix("G ")) {
            replay.game.world.tick_at(time.parse().unwrap());
        }
        if let Some(name) = step.strip_prefix("plot ") {
            plot = name;
        } else {
            replay.check(&format!("{file} [{plot}] {step:.60}"), &block[1..]);
        }
        replay.said.clear();
        replay.sights.clear();
        steps += 1;
    }
    (steps, replay.faults)
}

/// `GLOWBERRY_SPRING_TRACE` is a directory of recordings.
#[test]
fn springs_match_vanilla() {
    let Some(dir) = std::env::var_os("GLOWBERRY_SPRING_TRACE") else {
        return;
    };
    let mut files: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|end| end == "txt"))
        .collect();
    files.sort();
    let mut steps = 0;
    let mut faults = Vec::new();
    for path in files {
        let (count, wrong) = replay(&path);
        steps += count;
        faults.extend(wrong);
    }
    assert!(steps > 0);
    if let Some(out) = std::env::var_os("GLOWBERRY_SPRING_FAULTS") {
        std::fs::write(out, faults.join("\n")).unwrap();
    }
    assert!(faults.is_empty(), "{} in {steps} steps", faults.len());
}

const SPRING: BlockPos = BlockPos { x: 8, y: 79, z: 8 };

/// A spring under one block of water on a whole second of game time.
fn spring(base: &str) -> Replay {
    let mut replay = Replay::new();
    replay.step("plot test");
    replay.game.world.tick_at(1000);
    for line in [
        "fill 0 78 0 15 81 15 stone",
        "fill 1 81 1 15 81 15 air",
        "setblock 8 79 8 potent_sulfur",
        "fill 1 80 1 15 80 15 water",
        "setblock 8 78 8 dirt",
        &format!("setblock 8 78 8 {base}"),
    ] {
        console(&mut replay.game, line);
    }
    replay
}

impl Replay {
    fn phase(&self) -> SulfurVentPhase {
        phase(self.game.world.block(SPRING)).unwrap()
    }

    fn ticks(&mut self, count: usize) {
        (0..count).for_each(|_| self.game_tick());
    }
}

#[test]
fn a_spring_erupts_when_its_wait_is_up_and_dies_down() {
    let mut replay = spring("magma_block");
    // As long as vanilla's spring here takes.
    replay.ticks(20 * 22);
    assert_eq!(replay.phase(), SulfurVentPhase::Dormant);
    assert_eq!(replay.countdown(SPRING), Some(1));
    replay.said.clear();
    replay.ticks(20);
    assert_eq!(replay.phase(), SulfurVentPhase::Erupting);
    replay.ticks(1);
    for who in ["Alice", "Bob"] {
        let said: Vec<_> = replay.said.iter().filter(|l| l.starts_with(who)).collect();
        assert!(said.iter().any(|line| line.contains(" sound ")), "{said:?}");
        assert!(said.iter().any(|line| line.ends_with("action 0 0")));
    }
    replay.ticks(39);
    assert_eq!(replay.phase(), SulfurVentPhase::Dormant);
}

#[test]
fn a_lid_holds_the_time_still() {
    let mut replay = spring("magma_block");
    replay.ticks(80);
    let left = replay.countdown(SPRING).unwrap();
    console(&mut replay.game, "setblock 8 81 8 stone");
    replay.ticks(200);
    assert_eq!(replay.countdown(SPRING), Some(left));
    console(&mut replay.game, "setblock 8 81 8 air");
    replay.ticks(20);
    assert_eq!(replay.countdown(SPRING), Some(left - 1));
}

#[test]
fn an_eruption_lifts_what_is_over_it_and_breaks_a_fall() {
    let mut replay = spring("lava");
    let summon = "summon armor_stand 8.5 82 8.5 {Marker:1b,NoGravity:1b,fall_distance:9d}";
    console(&mut replay.game, summon);
    console(
        &mut replay.game,
        &summon.replace("armor_stand 8.5", "armor_stand 9.5"),
    );
    replay.ticks(1);
    replay.look();
    let mut seen: Vec<_> = replay.sights[0]
        .iter()
        .filter(|e| e.0.starts_with('K'))
        .collect();
    seen.sort_by_key(|entry| entry.1);
    let seen: Vec<_> = seen.into_iter().map(|entry| entry.1.as_str()).collect();
    assert_eq!(seen, ["0.0000 9.0000", "0.2000 1.0000"]);
}

#[test]
fn a_snowball_counts_its_fall_until_it_crosses_the_water_surface() {
    let mut replay = Replay::new();
    replay.step("plot falling");
    replay.step("cmd fill 7 80 7 9 81 9 water");
    replay.step("cmd summon snowball 8.5 82.5 8.5 {Motion:[0d,-0.3d,0d],fall_distance:5d}");
    let slot = replay.slots()[0];
    for expected in ["5.3267", "0.0000"] {
        replay.game_tick();
        let shot = replay.game.entities.fireball(slot);
        assert_eq!(format!("{:.4}", shot.fall), expected);
        assert!(
            shot.extra
                .as_ref()
                .is_none_or(|n| !n.contains("fall_distance"))
        );
        let fall = shot.fall;
        let saved = replay.game.entities.snapshot_data(slot).unwrap();
        assert_eq!(saved.double("fall_distance"), Some(fall));
    }
}

#[test]
fn a_submerged_snowball_feels_water_drag_from_its_second_tick() {
    let mut replay = Replay::new();
    replay.step("plot submerged");
    replay.step("cmd fill 7 80 7 9 84 9 water");
    replay.step("cmd summon snowball 8.5 82.5 8.5 {Motion:[0d,-0.3d,0d],fall_distance:5d}");
    let slot = replay.slots()[0];
    for speed in [-0.326700003147, -0.285360006770, -0.252288009175] {
        replay.game_tick();
        let shot = replay.game.entities.fireball(slot);
        assert!((shot.velocity[1] - speed).abs() < 1e-9);
        assert_eq!(shot.fall, 0.);
    }
}

#[test]
fn tnt_adds_to_a_saved_fall_until_it_lands() {
    let mut replay = Replay::new();
    replay.step("plot falling");
    replay.step("cmd summon tnt 8.5 82.5 8.5 {Motion:[0d,-0.3d,0d],fall_distance:5d}");
    let slot = replay.slots()[0];
    for (ticks, expected) in [(1, 5.34), (5, 0.)] {
        replay.ticks(ticks);
        let saved = replay.game.entities.snapshot_data(slot).unwrap();
        assert_eq!(saved.double("fall_distance"), Some(expected));
    }
}

#[test]
fn a_spring_lifts_an_eye_and_softens_its_saved_fall() {
    let mut replay = spring("lava");
    console(
        &mut replay.game,
        "summon eye_of_ender 8.5 82.5 8.5 {fall_distance:9d,Motion:[0d,-0.3d,0d]}",
    );
    replay.ticks(2);
    replay.look();
    assert!(
        replay.sights[0]
            .values()
            .any(|value| value == "0.1000 1.0000")
    );
}

#[test]
fn a_turtle_helmet_recharges_only_above_water() {
    let mut replay = Replay::new();
    replay.step("plot helmet");
    replay.step("Alice at 8.5 80 8.5");
    replay.step("cmd item replace entity Alice armor.head with turtle_helmet");
    replay.ticks(1);
    replay.game.tick();
    let wearer = replay.game.players[0].entity_id;
    let mut refreshed = false;
    for (name, packets) in &mut replay.clients {
        while let Ok(packet) = packets.try_recv() {
            let mut reader = Reader::new(&packet);
            let kind = reader.varint().unwrap();
            if *name == "Alice" && kind == clientbound::UPDATE_MOB_EFFECT {
                refreshed = true;
            }
            if *name == "Bob"
                && kind == clientbound::SET_ENTITY_DATA
                && reader.varint().unwrap() == wearer
            {
                let fields = stands::metadata(reader.bytes(reader.remaining()).unwrap());
                assert!(
                    !fields.iter().any(|(key, _)| *key
                        == glowberry_protocol::packets::play::LIVING_EFFECT_PARTICLES)
                );
            }
        }
    }
    assert!(refreshed);
    for (block, ticks, duration) in [("air", 5, 200), ("water", 5, 195), ("air", 1, 200)] {
        replay.step(&format!("cmd fill 7 80 7 9 83 9 {block}"));
        replay.ticks(ticks);
        let breath = replay.game.players[0]
            .effects
            .iter()
            .find(|e| e.id.name() == "minecraft:water_breathing")
            .unwrap();
        assert_eq!(breath.duration, duration);
        assert!(!breath.visible());
    }
}

#[test]
fn gas_reaches_those_with_their_eyes_over_the_water() {
    let mut replay = spring("stone");
    replay.step("Alice at 8.5 80 8.5");
    replay.step("Bob at 8.5 81 8.5");
    replay.ticks(10);
    let effects: Vec<_> = replay
        .said
        .iter()
        .filter(|l| l.contains("nausea"))
        .collect();
    assert_eq!(effects, ["Alice 10 effect minecraft:nausea 0 80 15"]);
}
