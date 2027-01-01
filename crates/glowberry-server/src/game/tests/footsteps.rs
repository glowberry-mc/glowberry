//! Steps, strokes, splashes and falls against the recordings of
//! `tools/mob-probe/steps`.
use super::{stands::name_of, *};
use crate::{
    entity::{
        Slot,
        current::Immersion,
        mob::{Footstep, MobRegistry, MobTick},
    },
    game::{
        commands::console,
        entity_chunks::tests::{TestWorld, join_probe, load, open_game},
    },
    world::{Traced, chunk::ChunkPos},
};
use glowberry_data::{EntityTypeId, SoundEventId, game_event};
use glowberry_protocol::{Reader, packets::block::Sound};
use std::{collections::HashSet, iter::repeat_n};

/// Where the probe's plots stand.
const SITE: i32 = 100;
const EVENTS: [&str; 4] = ["step", "swim", "splash", "hit_ground"];

/// The sounds a body's own movement makes.
fn is_noise(name: &str) -> bool {
    let last = name.rsplit('.').next().unwrap();
    last.starts_with("step")
        || last.ends_with("fall")
        || last == "land"
        || name.contains(".splash")
        || matches!(last, "swim" | "gallop")
}

type Heard = (&'static str, &'static str, [f64; 3], [f32; 2]);

/// The name, source, place, volume and pitch in a sound packet.
fn read_sound(body: &[u8]) -> Option<Heard> {
    let mut reader = Reader::new(body);
    if reader.varint().unwrap() != Sound::ID {
        return None;
    }
    let name = SoundEventId((reader.varint().unwrap() - 1) as u16).name();
    let source = ["", "", "", "", "block", "hostile", "neutral", "player"]
        [reader.varint().unwrap() as usize];
    let mut word = || <[u8; 4]>::try_from(reader.bytes(4).unwrap()).unwrap();
    let at = [0; 3].map(|_| f64::from(i32::from_be_bytes(word())) / 8.);
    let tone = [0; 2].map(|_| f32::from_be_bytes(word()));
    Some((name, source, at, tone))
}

/// Strokes and splashes have a pitch of their own each time.
fn noise(who: &str, name: &str, source: &str, at: [f64; 3], [volume, pitch]: [f32; 2]) -> String {
    let wet = name.contains(".splash") || name.ends_with(".swim");
    let pitch = if wet {
        assert!((0.6..=1.4).contains(&pitch), "{name} {pitch}");
        "varies".to_owned()
    } else {
        pitch.to_string()
    };
    let volume = (volume * 1e5).round() / 1e5;
    format!("{who} {name} {source} {at:?} {volume} {pitch}")
}

/// These beat their wings as they fall, or sink, on a turn the replay leaves
/// out, so how hard they hit the water differs.
const SLOWED: [&str; 9] = [
    "plunge_bat",
    "plunge_blaze",
    "plunge_chicken",
    "plunge_parrot",
    "plunge_wither",
    "plunge_squid",
    "plunge_glow_squid",
    "plunge_phantom",
    "doll_plunge",
];
/// A vanilla server carries a player on after a push and stops one at a rung,
/// where Glowberry waits for the client to say so.
const CARRIED: [&str; 3] = ["dive_0.5", "dive_1.5", "climb_scaffolding"];
/// Fish out of water flop back up on the turn they land, and the rest fly and
/// never land. The replay carries them down like anything else.
const AFLOAT: [&str; 15] = [
    "allay",
    "bat",
    "bee",
    "ghast",
    "happy_ghast",
    "parrot",
    "phantom",
    "vex",
    "cod",
    "salmon",
    "tropical_fish",
    "pufferfish",
    "tadpole",
    "guardian",
    "elder_guardian",
];

fn forget_volume(line: &mut String) {
    if line.contains(".splash") {
        line.truncate(line.find(']').unwrap() + 1);
    }
}

fn numbers<const N: usize>(f: &[&str]) -> [f64; N] {
    std::array::from_fn(|i| f[i].parse().unwrap())
}

struct Replay {
    _dir: TestWorld,
    game: Game,
    /// The probe moves a mob after its turn, so what a landing brings shows
    /// up on the next one.
    landed: Option<(MobTick, [f64; 3])>,

    ears: Vec<(&'static str, crate::net::OutboundReceiver)>,
}

impl Replay {
    fn new(homes: &[(&'static str, [f64; 3])]) -> Self {
        let dir = TestWorld(std::env::temp_dir().join(Uuid::new_v4().to_string()));
        let mut game = open_game(&dir.0);
        for (x, z) in (-2..=2).flat_map(|x| (-2..=3).map(move |z| (x, z))) {
            load(&mut game, ChunkPos { x, z });
        }
        for rule in [
            "spawn_mobs",
            "random_tick_speed",
            "advance_time",
            "mob_griefing",
        ] {
            let value = if rule == "random_tick_speed" {
                "0"
            } else {
                "false"
            };
            console(&mut game, &format!("gamerule {rule} {value}"));
        }
        console(&mut game, "fill -14 99 -8 14 99 8 stone strict");
        let ears = homes
            .iter()
            .map(|&(name, at)| {
                let packets = join_probe(&mut game, at);
                let player = game.players.last_mut().unwrap();
                player.position = at;
                player.awaiting_teleport = None;
                player.game_mode = GameMode::Spectator;
                (name, packets)
            })
            .collect();
        Self {
            _dir: dir,
            game,
            landed: None,
            ears,
        }
    }

    /// What everybody has heard since the last look, and what was felt.
    fn listen(&mut self) -> Vec<String> {
        let mut said = Vec::new();
        for traced in self
            .game
            .world
            .trace
            .replace(Vec::new())
            .into_iter()
            .flatten()
        {
            if let Traced::Heard(event, pos) = traced {
                let name = name_of(event);
                if EVENTS.contains(&name) {
                    said.push(format!("event {name} {pos:?}"));
                }
            }
        }
        for (who, packets) in &mut self.ears {
            while let Ok(body) = packets.try_recv() {
                if let Some((name, source, at, tone)) = read_sound(&body)
                    && is_noise(name)
                {
                    said.push(noise(who, name, source, at, tone));
                }
            }
        }
        said.sort();
        said
    }

    /// What the same row of a recording says.
    fn expected(rows: &[&str]) -> Vec<String> {
        let mut said: Vec<_> = rows
            .iter()
            .filter_map(|row| {
                let f: Vec<_> = row.split(' ').collect();
                match f[0] {
                    "event" => {
                        let at: [f64; 3] = numbers(&f[2..]);
                        EVENTS
                            .contains(&f[1])
                            .then(|| format!("event {} {at:?}", f[1]))
                    }
                    "sound" if is_noise(f[2]) => {
                        let tone = [f[7], f[8]].map(|n| n.parse().unwrap());
                        let name = format!("minecraft:{}", f[2]);
                        Some(noise(f[1], &name, f[3], numbers(&f[4..]), tone))
                    }
                    _ => None,
                }
            })
            .collect();
        said.sort();
        said
    }

    fn fill(&mut self, f: &[&str], block: Option<&str>) {
        let [x, y, z, a, b, c] = numbers::<6>(f).map(|n| n as i32);
        let mut paint = |from: i32, to: i32, block: &str| {
            let [from, to] = [from, to].map(|y| y + SITE);
            if from <= to {
                let line = format!("fill {x} {from} {z} {a} {to} {c} {block} strict");
                console(&mut self.game, &line);
            }
        };
        match block {
            Some(block) => paint(y, b, block),
            None => {
                paint(y, b.min(-2), "air");
                paint(y.max(-1), b.min(-1), "stone");
                paint(y.max(0), b, "air");
            }
        }
    }

    fn summon(&mut self, f: &[&str]) -> Option<Slot> {
        let y = f[2].parse::<f64>().unwrap() + f64::from(SITE);
        let line = format!(
            "summon {} {} {y:?} {} {}",
            f[0],
            f[1],
            f[3],
            f[4..].join(" ")
        );
        console(&mut self.game, &line);
        let entities = &self.game.entities;
        let found = entities
            .mob_slots()
            .find(|&slot| entities.mob(slot).vehicle == 0)?;
        self.first_tick(found);
        Some(found)
    }

    fn first_tick(&mut self, slot: Slot) {
        let mob = self.game.entities.mob_mut(slot);
        let around = Immersion::of(&self.game.world, mob.bbox());
        mob.wade_in(around.water().is_some());
        mob.ticks = 2;
    }

    /// One tick of a mob that goes where the recording says. Returns whether
    /// it ends so close to a stride that rounding decides when the step falls.
    fn step(&mut self, slot: Slot, to: [f64; 3], ground: bool) -> bool {
        self.touch_down(slot);
        let game = &mut self.game;
        let mob = game.entities.mob_mut(slot);
        let before = mob.pos;
        let around = Immersion::of(&game.world, mob.bbox());
        let splash = mob.wade_in(around.water().is_some());
        mob.pos = to;
        mob.on_ground = ground;
        let delta = std::array::from_fn(|i| to[i] - before[i]);
        let due = mob.to_step;
        // A body with a turn of its own takes no strides.
        let strides = mob.ty.hooks.turn.is_none();
        let tread = strides.then(|| mob.tread(&game.world, delta, &around));
        let tread = tread.flatten();
        let [x, y, z]: [f64; 3] = delta;
        let level = [x.hypot(z), x.hypot(y).hypot(z)]
            .iter()
            .any(|&far| (f64::from(due) - far * 0.6).abs() < 1e-4);
        let fall = mob.reported_fall(&game.world, delta[1]);
        if let Some(speed) = splash {
            game.mob_splash(slot, before, speed);
        }
        if let Some(tread) = tread {
            game.mob_tread(slot, tread, before);
        }
        if ground {
            game.entities.mob_mut(slot).vel[1] = 0.;
        }
        game.entities.refile(slot, before);
        // A mannequin that the probe sets down takes no notice.
        let lifeless = game.entities.mob(slot).ty.hooks.lifeless;
        self.landed = (!lifeless).then_some((fall, before));
        level
    }

    fn touch_down(&mut self, slot: Slot) {
        let game = &mut self.game;
        let Some((mut fall, from)) = self.landed.take() else {
            return;
        };
        let thud = fall.landing.and_then(|landing| {
            game.mob_lands(
                slot,
                landing,
                from,
                game.entities.mob(slot).pos,
                &mut fall.damage,
            )
        });
        if let Some((_, amount)) = fall.damage {
            game.mob_crash(slot, amount);
        }
        game.mob_thuds(slot, thud, from);
    }

    /// Readies the walker as a `player` line asks.
    fn walker(&mut self, f: &[&str]) {
        let has = |word: &str| f[3..].contains(&word);
        let player = &mut self.game.players[0];
        player.position = numbers::<3>(f);
        player.position[1] += f64::from(SITE);
        player.last_tick_position = player.position;
        player.game_mode = match f[3] {
            "creative" => GameMode::Creative,
            "adventure" => GameMode::Adventure,
            "spectator" => GameMode::Spectator,
            _ => GameMode::Survival,
        };
        player.flying = has("fly") || f[3] == "spectator";
        player.sneaking = has("sneak");
        player.sprinting = has("sprint");
        player.on_ground = false;
        player.motion.reset_position();
    }
}

fn traces(name: &str) -> Option<String> {
    let dir = std::env::var_os("GLOWBERRY_STEP_TRACE")?;
    Some(crate::checks::read_recording(
        &std::path::Path::new(&dir).join(name),
    ))
}

fn replay(script: &str) {
    let Some(trace) = traces(script) else {
        return;
    };
    let only = std::env::var("GLOWBERRY_STEP_CASE").ok();
    let mut replay = Replay::new(&[
        ("walker", [0.5, 100., 40.5]),
        ("near", [0.5, 100., 3.5]),
        ("far", [0.5, 100., 16.6]),
    ]);
    let (mut rows, mut wrong) = (0, Vec::new());
    for case in trace.split("\n\n").filter(|case| !case.trim().is_empty()) {
        let lines: Vec<_> = case.trim().lines().collect();
        let name = lines[0].strip_prefix("case ").unwrap();
        if only.as_ref().is_some_and(|only| !name.contains(&**only))
            || CARRIED.contains(&name)
            || AFLOAT
                .iter()
                .any(|kind| name.strip_prefix("drop_") == Some(kind))
        {
            continue;
        }
        // The walker brings the rest of a stride along from the plot before,
        // or a whole one if that ended in the air.
        let walks = lines.iter().any(|line| line.starts_with("player "));
        let carries = if walks { 200 } else { 1 };
        let mut least: Option<Vec<String>> = None;
        for carry in 0..carries {
            let (seen, differ) = replay.case(name, &lines, carry as f32 * 0.01 + 0.003);
            if least
                .as_ref()
                .is_none_or(|least| differ.len() < least.len())
            {
                least = Some(differ);
            }
            if least.as_ref().is_some_and(Vec::is_empty) {
                rows += seen;
                break;
            }
        }
        wrong.extend(least.into_iter().flatten());
    }
    if rows == 0 {
        crate::checks::incomplete_recording(&format!("no rows in {script}"));
    }
    let shown = wrong
        .iter()
        .take(40)
        .cloned()
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        wrong.is_empty(),
        "{} wrong, {rows} rows right:\n{shown}",
        wrong.len()
    );
}

impl Replay {
    /// Plays one plot. Returns how many rows it had and which differ.
    fn case(&mut self, name: &str, lines: &[&str], carry: f32) -> (usize, Vec<String>) {
        let (mut rows, mut wrong) = (0, Vec::new());
        let (mut body, mut walks, mut heavy) = (None, false, false);
        let mut fills = Vec::new();
        let mut was_level = false;
        // The walker's moves can reach vanilla's game thread a tick late, so
        // only what they brought about counts, not the row.
        let (mut heard_all, mut expected_all) = (Vec::new(), Vec::new());
        let last = lines.iter().rposition(|line| line.starts_with("t "));
        let mut tail = 0;
        let mut at = 1;
        while at < lines.len() {
            let f: Vec<_> = lines[at].split(' ').collect();
            at += 1;
            match f[0] {
                "fill" => {
                    self.fill(&f[1..], Some(f[7]));
                    fills.push(f);
                }
                "cmd" => console(&mut self.game, &f[1..].join(" ")),
                "mob" => body = self.summon(&f[1..]),
                "player" => {
                    (walks, heavy) = (true, f.contains(&"heavy"));
                    self.walker(&f[1..]);
                    let player = &mut self.game.players[0];
                    player.step_distance = carry;
                    // Nobody answers these.
                    player.keep_alive_pending = None;
                }
                "vel" => {
                    let vel = numbers(&f[1..]);
                    match body {
                        Some(slot) => self.game.entities.mob_mut(slot).vel = vel,
                        None => self.game.players[0].set_motion(vel),
                    }
                }
                "t" => {
                    let from = at;
                    let brought = |line: &str| {
                        ["sound ", "event ", "voice ", "dust "]
                            .iter()
                            .any(|kind| line.starts_with(kind))
                    };
                    while at < lines.len() && brought(lines[at]) {
                        at += 1;
                    }
                    let to: [f64; 3] = numbers(&f[1..]);
                    let ground = f[4] == "true";
                    rows += 1;
                    if walks {
                        if heavy {
                            self.game.tick();
                        }
                        self.listen();
                        let player = &mut self.game.players[0];
                        let before = std::mem::replace(&mut player.position, to);
                        let was = std::mem::replace(&mut player.on_ground, ground);
                        self.game.moved(0, before, was);
                        let heard = self.listen();
                        if last == Some(from - 1) {
                            tail = heard.len();
                        }
                        heard_all.extend(heard);
                        expected_all.extend(Self::expected(&lines[from..at]));
                        continue;
                    }
                    let Some(slot) = body else {
                        continue;
                    };
                    // Water sends an enderman somewhere else.
                    let pos = self.game.entities.mob(slot).pos;
                    if (0..3).any(|axis| (to[axis] - pos[axis]).abs() > 4.) {
                        break;
                    }
                    let level = self.step(slot, to, ground);
                    let (mut heard, mut expected) =
                        (self.listen(), Self::expected(&lines[from..at]));
                    if SLOWED.contains(&name) {
                        for said in [&mut heard, &mut expected] {
                            said.iter_mut().for_each(forget_volume);
                        }
                    }
                    // The step falls on this row or the next.
                    let close = std::mem::replace(&mut was_level, level) || level;
                    if heard != expected && !close {
                        wrong.push(format!(
                            "{name} {}\n  got  {}\n  want {}",
                            lines[from - 1],
                            heard.join("\n       "),
                            expected.join("\n       ")
                        ));
                    }
                }
                "move" | "walk" | "wait" => {}
                other => panic!("{other}"),
            }
        }
        for f in fills {
            self.fill(&f[1..], None);
        }
        self.game.entities.remove_where(|_, _| true);
        self.landed = None;
        let player = &mut self.game.players[0];
        player.position = [0.5, 100., 40.5];
        player.game_mode = GameMode::Spectator;
        player.set_motion([0.; 3]);
        self.listen();
        // These sink into the floor as they go, and only what a step sounds
        // like is of interest.
        if name.starts_with("under_") {
            for all in [&mut heard_all, &mut expected_all] {
                // The fainter of two layers comes from where the server let
                // the landing go through.
                all.retain(|line| line.starts_with("near ") && !line.contains(" 0.05 "));
                for line in all.iter_mut() {
                    let place = line.find('[').unwrap()..line.find(']').unwrap();
                    line.replace_range(place, "");
                }
                all.sort();
                all.dedup();
            }
            tail = 0;
        }
        // How it slows down after that is up to its client.
        if name.starts_with("fall_") {
            for all in [&mut heard_all, &mut expected_all] {
                all.retain(|line| line.contains("splash"));
            }
            tail = 0;
        }
        // The last row can end before its sounds are in.
        if heard_all.len() == expected_all.len() + tail {
            heard_all.truncate(expected_all.len());
        }
        for i in 0..heard_all.len().max(expected_all.len()) {
            let [got, want] = [&heard_all, &expected_all].map(|all: &Vec<String>| all.get(i));
            if got != want {
                wrong.push(format!("{name}\n  got  {got:?}\n  want {want:?}"));
            }
        }
        (rows, wrong)
    }
}

#[test]
fn loud_mobs_reach_distant_listeners() {
    let Some(trace) = traces("loud.txt") else {
        return;
    };
    // No close listener to turn on sound for everybody else.
    let mut replay = Replay::new(&[("walker", [0.5, 100., 40.5]), ("far", [0.5, 100., 16.6])]);
    for case in trace.trim().split("\n\n") {
        let game = &mut replay.game;
        game.entities.remove_where(|_, _| true);
        for cmd in case.lines().filter_map(|line| line.strip_prefix("cmd ")) {
            console(game, cmd);
            game.tick_entities();
        }
        for (who, rx) in &mut replay.ears {
            let mut heard = Vec::new();
            while let Ok(body) = rx.try_recv() {
                if let Some((name, source, _, [volume, _])) = read_sound(&body)
                    && name.ends_with(".hurt")
                {
                    heard.push(format!("{name} {source} {volume:.1}"));
                }
            }
            let prefix = format!("sound {who} ");
            let expected: Vec<_> = case
                .lines()
                .filter_map(|line| {
                    let f: Vec<_> = line.strip_prefix(&prefix)?.split_whitespace().collect();
                    Some(format!("minecraft:{} {} {}", f[0], f[1], f[5]))
                })
                .collect();
            assert_eq!(heard, expected, "{who}: {case}");
        }
    }
    replay.game.world.shutdown();
}

#[test]
fn landing_dust_and_sounds_match_vanilla() {
    check_landings("impacts.txt");
}

#[test]
fn fence_dust_matches_vanilla() {
    check_landings("fence-dust.txt");
}

fn check_landings(script: &str) {
    use glowberry_protocol::{encode, packets::play::BlockParticles};
    let Some(trace) = traces(script) else {
        return;
    };
    let mut replay = Replay::new(&[
        ("walker", [0.5, 100., 40.5]),
        ("near", [0.5, 100., 3.5]),
        ("far", [0.5, 100., 16.6]),
    ]);
    for case in trace.trim().split("\n\n") {
        let rows: Vec<_> = case.lines().collect();
        let game = &mut replay.game;
        game.entities.remove_where(|_, _| true);
        let floor = rows
            .iter()
            .find_map(|row| row.strip_prefix("set 0 -1 0 "))
            .unwrap_or("stone");
        console(game, &format!("setblock 0 99 0 {floor} strict"));
        if let Some(above) = rows.iter().find_map(|row| row.strip_prefix("set 0 0 0 ")) {
            console(game, &format!("setblock 0 100 0 {above} strict"));
        }
        console(
            game,
            rows.iter()
                .find_map(|row| row.strip_prefix("cmd "))
                .unwrap(),
        );
        game.tick_entities();
        let mut heard = Vec::new();
        for (who, rx) in &mut replay.ears {
            let mut dust = rows.iter().filter_map(|row| {
                let f: Vec<_> = row.split_whitespace().collect();
                (f[0] == "dust" && f[1].eq_ignore_ascii_case(who)).then(|| {
                    encode(&BlockParticles {
                        state: f[2].parse().unwrap(),
                        position: numbers(&f[3..]),
                        delta: numbers::<3>(&f[6..]).map(|n| n as f32),
                        speed: f[9].parse().unwrap(),
                        count: f[10].parse().unwrap(),
                    })
                })
            });
            while let Ok(body) = rx.try_recv() {
                if Reader::new(&body).varint().unwrap() == BlockParticles::ID {
                    assert_eq!(Some(body), dust.next(), "{} {who}", rows[0]);
                } else if let Some((name, source, at, tone)) = read_sound(&body)
                    && is_noise(name)
                {
                    assert!(dust.next().is_none(), "late dust in {}", rows[0]);
                    heard.push(noise(who, name, source, at, tone));
                }
            }
            assert!(dust.next().is_none(), "missing dust in {} {who}", rows[0]);
        }
        heard.sort();
        let sounds: Vec<_> = rows
            .iter()
            .copied()
            .filter(|r| r.starts_with("sound "))
            .collect();
        assert_eq!(heard, Replay::expected(&sounds), "{}", rows[0]);
    }
    replay.game.world.shutdown();
}

#[test]
fn eggs_sound_once_before_the_first_turn() {
    use crate::block::dispenser::Target;
    use glowberry_data::property::Direction;
    use glowberry_protocol::packets::block::Hand;

    let mut replay = Replay::new(&[
        ("walker", [1.5, 100., 0.5]),
        ("near", [0.5, 100., 3.5]),
        ("far", [0.5, 100., 16.6]),
    ]);
    let trace = traces("eggs.txt");
    let game = &mut replay.game;
    game.players[0].game_mode = GameMode::Creative;
    for (kind, volume) in [("pig", 1.), ("cow", 0.4)] {
        let egg = crate::loot::farm_stack(&format!("{kind}_spawn_egg"), 1);
        let expected = [("walker", volume), ("near", volume)];
        if let Some(trace) = &trace {
            let case = trace
                .split_once(&format!("case hatch_{kind}\n"))
                .unwrap()
                .1
                .split("\n\n")
                .next()
                .unwrap();
            let sounds: Vec<_> = case
                .lines()
                .filter_map(|line| line.strip_prefix("sound "))
                .map(|line| {
                    let f: Vec<_> = line.split_whitespace().collect();
                    assert!(
                        f[1].starts_with(&format!("entity.{kind}")) && f[1].ends_with(".ambient")
                    );
                    assert_eq!(f[2], "neutral");
                    assert_eq!(numbers::<3>(&f[3..]), [0.5, 100., 0.5]);
                    (f[0], f[6].parse::<f32>().unwrap())
                })
                .collect();
            assert_eq!(sounds, expected);
        }
        for dispenser in [false, true] {
            game.entities.remove_where(|_, _| true);
            if dispenser {
                assert!(game.dispenser_target(BlockPos::new(0, SITE, 0), Target::Spawn, &egg));
            } else {
                game.players[0]
                    .inventory
                    .set_slot(crate::inventory::HOTBAR.start, egg.clone());
                game.use_egg(
                    0,
                    Hand::Main,
                    BlockPos::new(0, SITE - 1, 0),
                    Some(Direction::Up),
                );
            }
            let mut heard = Vec::new();
            for (who, rx) in &mut replay.ears {
                while let Ok(body) = rx.try_recv() {
                    if let Some((name, source, at, [volume, _])) = read_sound(&body) {
                        assert!(
                            name.starts_with(&format!("minecraft:entity.{kind}"))
                                && name.ends_with(".ambient"),
                            "{name}"
                        );
                        assert_eq!((source, at), ("neutral", [0.5, 100., 0.5]));
                        heard.push((*who, volume));
                    }
                }
            }
            assert_eq!(heard, expected);
            game.tick_entities();
        }
    }
}

macro_rules! scripts {
    ($($name:ident $file:literal),* $(,)?) => {$(
        #[test]
        fn $name() {
            replay($file);
        }
    )*};
}
scripts! {
    steps_match_vanilla "walk.txt",
    steps_of_the_young_match_vanilla "young.txt",
    steps_on_every_floor_match_vanilla "blocks.txt",
    steps_through_covers_match_vanilla "covers.txt",
    steps_in_awkward_places_match_vanilla "places.txt",
    hooves_match_vanilla "horses.txt",
    nothing_steps_in_the_air_as_in_vanilla "air.txt",
    strokes_match_vanilla "swim.txt",
    splashes_match_vanilla "plunge.txt",
    drops_match_vanilla "drop.txt",
    falls_match_vanilla "falls.txt",
    player_steps_match_vanilla "players.txt",
}

/// Mounts whose riders' clients move them, with a key down and without.
#[test]
fn driven_steps_match_vanilla() {
    use glowberry_protocol::packets::{block::PlayerInput, play::VehiclePosition};
    let Some(trace) = traces("driven.trial") else {
        return;
    };
    let mut replay = Replay::new(&[("near", [0.5, 100., 3.5])]);
    console(&mut replay.game, "fill -14 99 -8 14 99 8 oak_planks strict");
    let now = |tick: &str| tick.parse::<i64>().unwrap();
    let loud = |volume: &str| volume.parse::<f32>().unwrap();
    let mut cases = 0;
    for case in trace.split("\ncase ").skip(1) {
        let (name, body) = case.split_once(' ').unwrap();
        let (way, kind) = name.split_once('_').unwrap();
        let nbt = "{Tame:1b,equipment:{saddle:{id:saddle}}}";
        replay.summon(&[kind, "-8.5", "0", "0.5", nbt]).unwrap();
        let game = &mut replay.game;
        let player = &mut game.players[0];
        (player.game_mode, player.position) = (GameMode::Survival, [-8.5, 100., 0.5]);
        player.last_tick_position = player.position;
        for hand in ["mainhand with carrot", "offhand with warped_fungus"] {
            console(
                game,
                &format!("item replace entity @p weapon.{hand}_on_a_stick"),
            );
        }
        console(game, &format!("ride @p mount @e[type={kind},limit=1]"));
        assert_ne!(game.players[0].controls.vehicle, 0, "{name}");
        game.players[0].awaiting_teleport = None;
        game.players[0].controls.input = PlayerInput(u8::from(way == "spur"));
        let (mut tick, mut want, mut got) = ("", Vec::new(), Vec::new());
        for row in body.lines() {
            let f: Vec<_> = row.split(' ').collect();
            match f[..] {
                ["t", now, ..] => tick = now,
                // It is on the first tick that the client takes over.
                ["at", "E0", _, x, ..] if x != "-8.5" => {
                    let x = x.parse::<f64>().unwrap();
                    replay.listen();
                    let report = VehiclePosition {
                        position: [x, 100., 0.5],
                        rotation: [-90., 0.],
                    };
                    replay.game.move_vehicle(0, report, true);
                    replay.game.players[0].last_tick_position = replay.game.players[0].position;
                    let steps = replay.listen().into_iter();
                    let steps = steps.filter_map(|line| {
                        let f: Vec<_> = line.strip_prefix("near ")?.split(' ').collect();
                        Some((now(tick), format!("{} {} {}", f[0], f[1], loud(f[5]))))
                    });
                    got.extend(steps);
                }
                ["see", "1", "sound", sound, source, _, _, _, volume, _] if is_noise(sound) => {
                    want.push((now(tick), format!("{sound} {source} {}", loud(volume))));
                }
                _ => {}
            }
        }
        assert!(!want.is_empty());
        // Rounding can put a step on the next tick.
        let same = got.len() == want.len()
            && got
                .iter()
                .zip(&want)
                .all(|(a, b)| a.0.abs_diff(b.0) < 2 && a.1 == b.1);
        assert!(same, "{name}\n{got:?}\n{want:?}");
        replay.game.entities.remove_where(|_, _| true);
        cases += 1;
    }
    if cases == 0 {
        crate::checks::incomplete_recording("no cases in mounts.trial");
    }
}

const MOUNTS: &str = include_str!("../../../../../tools/mob-probe/steps/mounts.trial");

/// Falls and dives of mounts and their passengers, a whole tick at a time.
#[test]
fn mounts_fall_like_vanilla() {
    let Some(trace) = traces("mounts.trial") else {
        return;
    };
    let only = std::env::var("GLOWBERRY_STEP_CASE").unwrap_or_default();
    check_mounts(&trace, &only);
}

#[test]
fn a_piloted_pig_starts_steering_without_a_key() {
    // The pilot has the stick from tick 1. Forward is first pressed on tick 4.
    check_mounts(
        "\ncase spill_163_pig 16\nt 16\nheard minecraft:step\n\
         see 1 sound minecraft:entity.pig.step neutral 0 0 0 0.15 1",
        "",
    );
}

#[test]
fn boarding_a_submerged_pig_splashes_once_even_when_thrown_off() {
    check_mounts(
        "\ncase submerged_pig 8\nt 2\nheard minecraft:splash\n\
         see 1 sound minecraft:entity.player.splash player 0 0 0 0 1\nt 8",
        "",
    );
}

#[test]
fn flooding_a_stationary_boat_splashes_both_hull_and_rider() {
    check_mounts(
        "\ncase flood_oak_boat 10\nt 5\nheard minecraft:splash\nheard minecraft:splash\n\
         see 1 sound minecraft:entity.generic.splash neutral 0 0 0 0.07056 1\n\
         see 1 sound minecraft:entity.player.splash player 0 0 0 0 1\nt 10",
        "",
    );
}

/// Given many blows, a horse on its feet rears at one in three.
#[test]
fn one_blow_in_three_makes_a_horse_rear() {
    let dir = TestWorld(std::env::temp_dir().join(uuid::Uuid::new_v4().to_string()));
    let mut game = open_game(&dir.0);
    load(&mut game, ChunkPos { x: 0, z: 0 });
    let at = [8.5, 100., 8.5];
    let horse = game
        .summon("minecraft:horse", at, glowberry_nbt::Compound::new())
        .unwrap();
    let mut rng = crate::rng::Rng::seeded(42);
    let mob = game.entities.mob_mut(horse);
    let hurt = mob.ty.hooks.on_hurt.unwrap();
    let mut reared = 0;
    for _ in 0..9000 {
        mob.on_ground = true;
        mob.state[1] = 0;
        hurt(mob, &mut rng);
        reared += i32::from(mob.state[1] != 0);
    }
    // Five standard deviations either side.
    assert!((reared - 3000).abs() < 225, "{reared}");
    game.world.shutdown();
}

fn check_mounts(trace: &str, only: &str) {
    use crate::game::trials::tests::{clear_plot, due, open_replay, plots};
    use glowberry_protocol::packets::{block::PlayerInput, play::VehiclePosition};
    let plots = plots(MOUNTS);
    let (_dir, mut stage) = open_replay();
    let (mut cases, mut wrong) = (HashSet::new(), HashMap::new());
    // One hard landing in three makes a horse rear, and it stands still for
    // that. Ours plays until it rears or not as the recording did, and only
    // that go is compared.
    let goes = |case: &str| 1 + 23 * usize::from(case.starts_with("spill_172_horse "));
    for case in trace
        .split("\ncase ")
        .skip(1)
        .flat_map(|case| repeat_n(case, goes(case)))
    {
        let (head, body) = case.split_once('\n').unwrap();
        let name = head.split(' ').next().unwrap();
        if !name.contains(only) || cases.contains(name) {
            continue;
        }
        let plot = plots.iter().find(|plot| plot.name == name).unwrap();
        for index in 0..stage.game.players.len() {
            stage.game.dismount(index);
            let player = &mut stage.game.players[index];
            player.position = [8.5, 300., 8.5];
            player.vitals.health = 20.;
            player.controls = Default::default();
            player.inventory.take_all();
        }
        clear_plot(&mut stage, plot.site);
        let (mut got, mut want) = (Vec::new(), Vec::new());
        let (mut now, mut ticks) = (0, 0);
        for row in body.lines() {
            let f: Vec<_> = row.split(' ').collect();
            match f[..] {
                ["t", tick, ..] => (now, ticks) = (tick.parse().unwrap(), ticks.max(now)),
                ["heard", event, ..] if now > 0 => {
                    let event = event.trim_start_matches("minecraft:");
                    if EVENTS.contains(&event) {
                        want.push((now, format!("event {event}"), 1.));
                    }
                }
                ["see", "1", "sound", sound, source, _, _, _, volume, _]
                    if now > 0 && is_noise(sound) =>
                {
                    want.push((now, format!("{sound} {source}"), volume.parse().unwrap()));
                }
                _ => {}
            }
        }
        let (mut pilot, mut rears) = (None, false);
        for tick in 0..=ticks.max(now) {
            for (_, verb, rest) in plot.actions.iter().filter(|(when, ..)| due(when, tick)) {
                let f: Vec<_> = rest.split(' ').collect();
                match &**verb {
                    "fresh" | "hear" => {}
                    "pilot" => pilot = Some(rest.parse::<usize>().unwrap()),
                    "keys" => {
                        let held = PlayerInput(u8::from(f.get(1) == Some(&"f")));
                        stage.game.players[0].controls.input = held;
                    }
                    "drive" => {
                        let player = &mut stage.game.players[0];
                        player.awaiting_teleport = None;
                        player.last_tick_position = player.position;
                        player.controls.input = PlayerInput(u8::from(f.len() > 7));
                        let report = VehiclePosition {
                            position: numbers(&f[1..]),
                            rotation: [-90., 0.],
                        };
                        stage.game.move_vehicle(0, report, f.len() > 6);
                    }
                    _ => stage.act(plot, verb, rest),
                }
            }
            let game = &mut stage.game;
            for player in &mut game.players {
                player.keep_alive_pending = None;
                player.awaiting_teleport = None;
            }
            // A probe pilot simulates travel even before the first key press.
            if let Some(index) = pilot {
                game.players[index].controls.awaiting_drive = false;
            }
            game.ticks += 1;
            game.world.tick_at(1 + tick);
            game.tick_dimension();
            rears |= game.entities.mob_slots().any(|slot| {
                let mob = game.entities.mob(slot);
                mob.type_id.name() == "minecraft:horse" && mob.state[1] != 0
            });
            for traced in game.world.trace.replace(Vec::new()).into_iter().flatten() {
                if let Traced::Heard(event, _) = traced
                    && tick > 0
                    && EVENTS.contains(&name_of(event))
                {
                    got.push((tick, format!("event {}", name_of(event)), 1.));
                }
            }
            while let Ok(body) = stage.packets[1].try_recv() {
                if let Some((name, source, _, [volume, _])) = read_sound(&body)
                    && tick > 0
                    && is_noise(name)
                {
                    got.push((tick, format!("{name} {source}"), volume));
                }
            }
        }
        let order = |all: &mut Vec<(i64, String, f32)>| all.sort_by(|a, b| a.1.cmp(&b.1));
        order(&mut got);
        order(&mut want);
        if name == "spill_172_horse" {
            // It lands at tick 27. Unless it rears it steps again by tick 33.
            let walks_on = want
                .iter()
                .any(|(tick, what, _)| (28..45).contains(tick) && what == "event step");
            if rears == walks_on {
                let outcome = if walks_on { "walked on" } else { "reared" };
                wrong.insert(name, format!("{name} never {outcome} as recorded"));
                continue;
            }
        }
        // Rounding can put a step on the next tick.
        let same = got.len() == want.len()
            && got.iter().zip(&want).all(|(a, b)| {
                a.0.abs_diff(b.0) < 2 && a.1 == b.1 && (a.2 - b.2).abs() <= (b.2 * 0.02).max(0.002)
            });
        if same {
            wrong.remove(name);
        } else {
            wrong.insert(name, format!("{name}\n  got  {got:?}\n  want {want:?}"));
        }
        cases.insert(name);
    }
    if cases.is_empty() && wrong.is_empty() {
        crate::checks::incomplete_recording("no cases in mounts.trial");
    }
    assert!(
        wrong.is_empty(),
        "{} of {}:\n{}",
        wrong.len(),
        cases.len(),
        wrong.into_values().collect::<Vec<_>>().join("\n")
    );
}

/// Who hears a cow's step, and what they hear.
#[test]
fn a_step_carries_sixteen_blocks() {
    let mut replay = Replay::new(&[("near", [0.5, 100., 16.4]), ("far", [0.5, 100., 17.])]);
    let cow = replay.summon(&["cow", "-1.5", "0", "0.5"]).unwrap();
    replay.listen();
    let mut said = Vec::new();
    for i in 1..=4 {
        replay.step(cow, [f64::from(i) * 0.5 - 1.5, 100., 0.5], true);
        said.extend(replay.listen());
    }
    let heard = |who: &str| {
        said.iter()
            .filter(|line| line.starts_with(who) && line.contains("minecraft:entity.cow.step"))
            .count()
    };
    assert_eq!((heard("near "), heard("far ")), (1, 0), "{said:?}");
    assert!(said.iter().any(|line| line.starts_with("event step")));
}

#[test]
fn every_mob_names_real_sounds() {
    let mut replay = Replay::new(&[]);
    for kind in MobRegistry::vanilla().names() {
        let id = EntityTypeId::from_name(kind).unwrap();
        console(&mut replay.game, &format!("summon {kind} 0.5 100 0.5"));
        let entities = &replay.game.entities;
        let slot = entities
            .mob_slots()
            .find(|&slot| entities.mob(slot).type_id == id)
            .unwrap_or_else(|| panic!("{kind}"));
        let sounds = entities.mob(slot).ty.sounds;
        let noises = (sounds.noises)(entities.mob(slot));
        let mut names = vec![
            noises.swim,
            noises.splash,
            noises.small_fall,
            noises.big_fall,
        ];
        if matches!(sounds.footstep, Footstep::Own(_)) {
            names.push(sounds.step);
        }
        for name in names {
            assert!(
                name.is_empty() || SoundEventId::from_name(name).is_some(),
                "{kind}: {name}"
            );
        }
        replay.game.entities.remove_where(|_, _| true);
    }
}

#[test]
fn an_owed_stride_in_water_swims_before_stepping() {
    let mut replay = Replay::new(&[("walker", [0.5, 100., 0.5]), ("near", [3.5, 100., 0.5])]);
    console(&mut replay.game, "setblock 0 100 0 water");
    replay.walker(&["0.5", "0", "0.5", "survival"]);
    replay.listen();
    for (grounded, event) in [(false, "swim"), (true, "step")] {
        let p = &mut replay.game.players[0];
        p.step_distance = 0.99;
        p.on_ground = true;
        replay
            .game
            .player_tread(0, [0.3, 100., 0.5], grounded, true, None);
        let heard = replay.listen();
        assert_eq!(
            heard
                .iter()
                .filter(|s| s.contains(".swim "))
                .collect::<Vec<_>>(),
            ["near minecraft:entity.player.swim player [0.5, 100.0, 0.5] 0 varies"]
        );
        assert!(
            heard
                .iter()
                .any(|s| s.starts_with(&format!("event {event} "))),
            "{heard:?}"
        );
    }
}

impl Replay {
    /// The feet and the rider are at different heights, even when both have
    /// the same damage sound. Keep the event order and count the rider's thuds.
    fn impacts(&mut self, kind: &str, data: &str) -> (Vec<bool>, usize) {
        self.game.entities.remove_where(|_, _| true);
        let slot = self.summon(&[kind, "0.5", "0", "0.5", data]).unwrap();
        let game = &mut self.game;
        let id = game.entities.mob(slot).id;
        let rider = game.entities.links.riders(id).next().unwrap();
        let other = game.entities.by_id(rider).unwrap();
        game.entities
            .position_rider(crate::entity::riding::Vehicle::Mob(slot), other, false);
        self.listen();
        let game = &mut self.game;
        let mount = game.entities.mob_mut(slot);
        mount.on_ground = true;
        let mut fall = mount.reported_fall(&game.world, -9.);
        let from = [0.5, 109., 0.5];
        let thud = game.mob_lands(
            slot,
            fall.landing.unwrap(),
            from,
            game.entities.mob(slot).pos,
            &mut fall.damage,
        );
        if let Some((_, amount)) = fall.damage {
            game.mob_crash(slot, amount);
            game.damage_mob(slot, amount, "minecraft:fall", None, 0, false);
        }
        game.mob_thuds(slot, thud, from);
        let mut order = Vec::new();
        for event in self.game.world.trace.replace(Vec::new()).unwrap() {
            if let Traced::Heard(game_event::ENTITY_DAMAGE, at) = event {
                order.push(at[1] > f64::from(SITE));
            }
        }
        let mut thuds = 0;
        while let Ok(packet) = self.ears[0].1.try_recv() {
            if let Some((name, _, at, _)) = read_sound(&packet)
                && name.ends_with(".big_fall")
                && at[1] > f64::from(SITE)
            {
                thuds += 1;
            }
        }
        (order, thuds)
    }

    fn beat(&mut self, slot: Slot, to: [f64; 3]) -> (bool, Vec<String>) {
        self.game.entities.mob_mut(slot).ticks += 1;
        self.step(slot, to, false);
        let events = self.game.world.trace.replace(Vec::new()).unwrap();
        let flap = events
            .into_iter()
            .any(|event| matches!(event, Traced::Heard(game_event::FLAP, at) if at == to));
        let mut sounds = Vec::new();
        for (who, packets) in &mut self.ears {
            while let Ok(packet) = packets.try_recv() {
                if let Some((name, source, at, tone)) = read_sound(&packet) {
                    sounds.push(noise(who, name, source, at, tone));
                }
            }
        }
        (flap, sounds)
    }
}

#[test]
fn the_horse_takes_the_blow_first_and_a_dying_rider_still_sounds() {
    let mut replay = Replay::new(&[("near", [0.5, 100., 3.5])]);
    let rider = "{NoAI:1b,Passengers:[{id:villager,NoAI:1b}]}";
    for mount in ["horse", "llama", "camel_husk"] {
        assert_eq!(
            replay.impacts(mount, rider),
            (vec![false, true], 1),
            "{mount}"
        );
    }
    assert_eq!(replay.impacts("pig", rider), (vec![true, false], 1));
    let dying = "{NoAI:1b,Passengers:[{id:villager,NoAI:1b,Health:0f}]}";
    assert_eq!(replay.impacts("horse", dying), (vec![false], 1));
}

#[test]
fn wingbeats_reach_sensors_but_only_parrots_send_a_sound() {
    let mut replay = Replay::new(&[("near", [0.5, 100., 3.5]), ("far", [0.5, 100., 20.])]);
    for (kind, beats, sounds) in [
        ("bee", 13, 0),
        ("parrot", 7, 7),
        ("chicken", 7, 0),
        ("phantom", 1, 0),
    ] {
        replay.game.entities.remove_where(|_, _| true);
        let slot = replay
            .summon(&[kind, "-5.5", "6", "0.5", "{NoAI:1b}"])
            .unwrap();
        replay.game.entities.mob_mut(slot).ticks = 1;
        replay.listen();
        let mut count = (0, 0);
        for i in 1..=25 {
            let (flap, heard) = replay.beat(slot, [-5.5 + f64::from(i) * 0.4, 106., 0.5]);
            count.0 += i32::from(flap);
            count.1 += heard.len();
            assert!(
                heard
                    .iter()
                    .all(|s| s.starts_with("near minecraft:entity.parrot.fly neutral "))
            );
        }
        assert_eq!(count, (beats, sounds), "{kind}");
    }
}

#[test]
fn passenger_impacts_and_wingbeats_match_vanilla() {
    let Some(trace) = traces("company.txt") else {
        return;
    };
    let mut replay = Replay::new(&[("near", [0.5, 100., 3.5]), ("far", [0.5, 100., 16.6])]);
    let mut plots = 0;
    for case in trace.trim().split("\n\n") {
        let mut lines = case.lines();
        let name = lines.next().unwrap().strip_prefix("case ").unwrap();
        let mob: Vec<_> = lines
            .find(|line| line.starts_with("mob "))
            .unwrap()
            .split_whitespace()
            .skip(1)
            .collect();
        if name == "fuse" {
            let slot = replay
                .game
                .summon(
                    "minecraft:tnt",
                    [0.5, 105., 0.5],
                    commands::probe_tag(mob[4]),
                )
                .unwrap();
            replay.game.tick_entities();
            let id = replay.game.entities.identity(slot).0;
            let rider = replay.game.entities.links.riders(id).next().unwrap();
            let seat = replay.game.entities.by_id(rider).unwrap();
            let offset: f64 = case.split_once("offset ").unwrap().1.parse().unwrap();
            assert_eq!(replay.game.entities.mob(seat).pos[1], 105. + offset);
        } else if name.starts_with("seat_") || name.starts_with("dying_") {
            // A chicken cancels its own fall before the rider check.
            if name == "seat_chicken" {
                continue;
            }
            let mut order = Vec::new();
            let mut thuds = 0;
            for line in lines {
                let f: Vec<_> = line.split_whitespace().collect();
                if line.starts_with("event entity_damage ") {
                    order.push(f[3].parse::<f64>().unwrap() > f64::from(SITE));
                }
                if line.starts_with("sound near entity.generic.big_fall ")
                    && f[5].parse::<f64>().unwrap() > f64::from(SITE)
                {
                    thuds += 1;
                }
            }
            assert_eq!(replay.impacts(mob[0], mob[4]), (order, thuds), "{name}");
        } else {
            replay.game.entities.remove_where(|_, _| true);
            let slot = replay.summon(&mob).unwrap();
            replay.listen();
            let (id, age) = case
                .split_once("phase ")
                .unwrap()
                .1
                .lines()
                .next()
                .unwrap()
                .split_once(' ')
                .unwrap();
            let body = replay.game.entities.mob_mut(slot);
            // Align the phase without changing the live entity id.
            body.ticks = age.parse::<u32>().unwrap();
            if mob[0] == "phantom" {
                body.ticks += ((id.parse::<i32>().unwrap() - body.id) * 3).rem_euclid(25) as u32;
            }
            for row in case.split("\nt ").skip(1) {
                let fields: Vec<_> = row.split_whitespace().collect();
                let to = numbers(&fields);
                let flap = row.lines().any(|l| l.starts_with("event flap "));
                let sounds = row
                    .lines()
                    .filter(|l| l.starts_with("sound ") && l.contains(".fly "))
                    .map(|l| {
                        let f: Vec<_> = l.split_whitespace().collect();
                        noise(
                            f[1],
                            &format!("minecraft:{}", f[2]),
                            f[3],
                            numbers(&f[4..]),
                            numbers::<2>(&f[7..]).map(|v| v as f32),
                        )
                    })
                    .collect();
                assert_eq!(replay.beat(slot, to), (flap, sounds), "{name}: {row}");
            }
        }
        plots += 1;
    }
    assert!(plots > 0);
}

struct Blast {
    events: Vec<&'static str>,
    position: [f64; 3],
    motion: [f64; 3],
}

impl Replay {
    fn blast(&mut self, kind: &str, fuse: u8) -> Blast {
        self.game.entities.remove_where(|_, _| true);
        let game = &mut self.game;
        let rider = match kind {
            "player" => "",
            "pig" => ",Passengers:[{id:pig,Invulnerable:1b}]",
            "iron_golem" => ",Passengers:[{id:iron_golem}]",
            _ => panic!("{kind}"),
        };
        let nbt = commands::probe_tag(&format!("{{NoGravity:1b,fuse:{fuse}s{rider}}}"));
        let tnt = game.summon("minecraft:tnt", [0.5, 110., 0.5], nbt).unwrap();
        let id = game.entities.identity(tnt).0;
        if kind == "player" {
            game.players[0].game_mode = GameMode::Creative;
            game.players[0].flying = false;
            game.players[0].set_motion([0.; 3]);
            game.board_player(0, id);
        }
        let passenger = game.entities.links.riders(id).next().unwrap();
        for _ in 1..fuse {
            game.tick_entities();
            assert_eq!(game.entities.links.vehicle(passenger), Some(id));
        }
        self.listen();
        let game = &mut self.game;
        game.tick_entities();
        assert_eq!(game.entities.links.vehicle(passenger), None);
        let events = game
            .world
            .trace
            .take()
            .unwrap()
            .into_iter()
            .filter_map(|event| match event {
                Traced::Heard(
                    id @ (game_event::ENTITY_DISMOUNT
                    | game_event::EXPLODE
                    | game_event::ENTITY_DAMAGE),
                    _,
                ) => Some(name_of(id)),
                _ => None,
            })
            .collect();
        let (position, motion) = if kind == "player" {
            let player = &game.players[0];
            assert_eq!(player.controls.vehicle, 0);
            let mut packets = Vec::new();
            while let Ok(packet) = self.ears[0].1.try_recv() {
                let id = Reader::new(&packet).varint().unwrap();
                if matches!(id, play::PlayerPosition::ID | play::AddEntityMotion::ID) {
                    packets.push(id);
                }
            }
            assert_eq!(
                packets,
                [play::PlayerPosition::ID, play::AddEntityMotion::ID]
            );
            (player.position, player.motion.velocity())
        } else {
            let mob = game.entities.mob(game.entities.by_id(passenger).unwrap());
            assert_eq!(mob.vehicle, 0);
            assert!(mob.health > 0.);
            (mob.pos, mob.vel)
        };
        Blast {
            events,
            position,
            motion,
        }
    }
}

#[test]
fn tnt_riders_get_off_before_the_blast_and_keep_its_push() {
    let mut replay = Replay::new(&[("walker", [0.5, 110., 0.5])]);
    for fuse in [1, 2] {
        let blast = replay.blast("pig", fuse);
        assert_eq!(blast.events, ["entity_dismount", "explode"]);
        assert!(blast.position[1] > 110.99 && blast.motion[1] > 0.7);
    }
}

#[test]
fn tnt_riders_match_vanilla() {
    let Some(trace) = traces("blast.txt") else {
        return;
    };
    let mut replay = Replay::new(&[("walker", [0.5, 110., 0.5])]);
    for case in trace.trim().split("\n\n") {
        let mut lines = case.lines();
        let name = lines.next().unwrap();
        let mut action = lines.next().unwrap().split_whitespace();
        let kind = action.nth(1).unwrap();
        let got = replay.blast(kind, action.next().unwrap().parse().unwrap());
        let events: Vec<_> = case
            .lines()
            .filter_map(|l| l.strip_prefix("event ")?.split_whitespace().next())
            .collect();
        assert_eq!(got.events, events, "{name}");
        // Players move on their client. Compare the position and impulse sent to it.
        let (pos, motion) = if kind == "player" {
            let pos = case
                .lines()
                .find_map(|l| l.strip_prefix("position "))
                .unwrap();
            let push = case.lines().find_map(|l| l.strip_prefix("push ")).unwrap();
            (
                numbers::<3>(&pos.trim_matches(['(', ')']).split(", ").collect::<Vec<_>>()),
                numbers::<3>(&push.split_whitespace().collect::<Vec<_>>()),
            )
        } else {
            let fields: Vec<_> = case.lines().last().unwrap().split_whitespace().collect();
            assert_eq!(fields[1], "false");
            (numbers(&fields[2..]), numbers(&fields[5..]))
        };
        for (actual, expected) in [(got.position, pos), (got.motion, motion)] {
            assert!(
                actual
                    .into_iter()
                    .zip(expected)
                    .all(|(a, b)| (a - b).abs() < 1e-6),
                "{name}: {actual:?} vs {expected:?}"
            );
        }
    }
}

#[test]
fn simultaneous_impacts_match_vanilla() {
    let Ok(path) = std::env::var("GLOWBERRY_IMPACTS") else {
        return;
    };
    let mut replay = Replay::new(&[("near", [0.5, 100., 3.5])]);
    let trace = std::fs::read_to_string(path).unwrap();
    for case in trace.split("case ").skip(1) {
        let (label, rows) = case.split_once('\n').unwrap();
        let (block, height) = label.split_once(' ').unwrap();
        let game = &mut replay.game;
        game.entities.remove_where(|_, _| true);
        console(game, "fill 0 100 0 0 112 0 air strict");
        let height = height.parse::<i32>().unwrap();
        let slot = game
            .summon(
                "minecraft:cow",
                [0.5, f64::from(SITE + height), 0.5],
                glowberry_nbt::Compound::new().with("NoGravity", true),
            )
            .unwrap();
        let id = game.entities.mob(slot).id;
        game.players[0].tracking.insert(id);
        game.tick_mob(slot, 0);
        match block {
            "air" => game.entities.mob_mut(slot).fire = 40,
            "drown" => {
                console(game, &format!("setblock 0 {} 0 water strict", 101 + height));
                game.entities.mob_mut(slot).air = -19;
            }
            other => {
                console(game, &format!("setblock 0 100 0 {other} strict"));
            }
        }
        game.entities.mob_mut(slot).vel[1] = -f64::from(height + 1);
        replay.listen();
        let game = &mut replay.game;
        for (turn, frame) in rows.split("health ").skip(1).enumerate() {
            game.tick_mob(slot, 0);
            let mob = game.entities.mob(slot);
            let f: Vec<_> = frame.lines().next().unwrap().split_whitespace().collect();
            assert_eq!(mob.health, f[0].parse::<f32>().unwrap(), "{label} {turn}");
            assert_eq!(
                mob.hurt_ticks,
                f[1].parse::<u8>().unwrap(),
                "{label} {turn}"
            );
            assert_eq!(mob.air, f[2].parse::<i16>().unwrap(), "{label} {turn}");
            let mut damage = std::collections::VecDeque::new();
            let mut sounds = Vec::new();
            let mut events = Vec::new();
            for row in frame.lines() {
                let f: Vec<_> = row.split_whitespace().collect();
                match f[..] {
                    ["sound", "near", name, source, _, y, _, volume, _] => sounds.push((
                        name,
                        source,
                        y.parse::<f64>().unwrap(),
                        volume.parse::<f32>().unwrap(),
                    )),
                    ["damage", "Near", kind] => damage.push_back(kind),
                    ["event", name, _, y, ..] => events.push((name, y.parse::<f64>().unwrap())),
                    _ => {}
                }
            }
            let mut heard = Vec::new();
            while let Ok(body) = replay.ears[0].1.try_recv() {
                let mut reader = Reader::new(&body);
                if reader.varint().unwrap() == play::DamageEvent::ID {
                    assert_eq!(reader.varint().unwrap(), id);
                    let kind =
                        glowberry_data::DamageKind::from_id(reader.varint().unwrap()).unwrap();
                    assert_eq!(damage.pop_front(), Some(kind.death_message().0), "{label}");
                }
                if let Some((name, source, at, [volume, _])) = read_sound(&body) {
                    heard.push((name.trim_start_matches("minecraft:"), source, at[1], volume));
                }
            }
            assert!(damage.is_empty(), "{label}");
            assert_eq!(heard, sounds, "{label}");
            let felt: Vec<_> = game
                .world
                .trace
                .replace(Vec::new())
                .unwrap()
                .into_iter()
                .filter_map(|event| match event {
                    Traced::Heard(id, at) => Some((name_of(id), at[1])),
                    _ => None,
                })
                .collect();
            assert_eq!(felt, events, "{label}");
        }
    }
    replay.game.world.shutdown();
}

#[test]
fn drowning_teleport_files_the_destination_once() {
    let mut replay = Replay::new(&[("near", [0.5, 100., 3.5])]);
    let game = &mut replay.game;
    game.rng = crate::rng::Rng::seeded(42);
    game.world.set_day_time(18000);
    // Only its eyes are wet, so the hit comes from running out of air.
    console(game, "setblock 0 102 0 water strict");
    let pos = [0.5, 100., 0.5];
    for _ in 0..16 {
        game.entities.remove_where(|_, _| true);
        let slot = game
            .summon("minecraft:enderman", pos, glowberry_nbt::Compound::new())
            .unwrap();
        game.entities.mob_mut(slot).air = -19;
        game.tick_mob(slot, 0);
        let mob = game.entities.mob(slot);
        assert_eq!(mob.health, 38.);
        if mob.pos[1] < 0. {
            let mut entries = 0;
            game.entities
                .visit_sections(&mob.bbox(), |seen| entries += usize::from(seen == slot));
            assert_eq!(entries, 1);
            replay.game.world.shutdown();
            return;
        }
    }
    panic!("no teleport off the platform");
}

#[test]
fn shallow_lava_hits_before_the_fall() {
    let mut replay = Replay::new(&[("near", [0.5, 100., 3.5])]);
    let game = &mut replay.game;
    console(game, "setblock 0 100 0 lava[level=7] strict");
    for (height, health, hits) in [(5., 6., 1), (10., 3., 2)] {
        game.entities.remove_where(|_, _| true);
        let slot = game
            .summon(
                "minecraft:cow",
                [0.5, 100. + height, 0.5],
                glowberry_nbt::Compound::new(),
            )
            .unwrap();
        game.entities.mob_mut(slot).vel[1] = -height - 1.;
        game.world.trace = Some(Vec::new());
        game.tick_mob(slot, 0);
        assert_eq!(game.entities.mob(slot).health, health);
        let events: Vec<_> = game
            .world
            .trace
            .take()
            .unwrap()
            .into_iter()
            .filter_map(|e| match e {
                Traced::Heard(id, _) => Some(id),
                _ => None,
            })
            .collect();
        assert_eq!(events[..hits], vec![game_event::ENTITY_DAMAGE; hits]);
        assert_eq!(events[hits..], [game_event::HIT_GROUND]);
    }
    replay.game.world.shutdown();
}

#[test]
fn departures_match_vanilla() {
    let Ok(path) = std::env::var("GLOWBERRY_DEPARTURES") else {
        return;
    };
    let mut replay = Replay::new(&[("near", [0.5, 100., 3.5])]);
    let game = &mut replay.game;
    game.rng = crate::rng::Rng::seeded(42);
    game.world.set_day_time(18000);
    console(game, "gamerule mob_griefing true");
    console(game, "fill -31 98 -31 31 98 31 stone strict");
    console(game, "fill -14 99 -8 14 99 8 farmland strict");
    let mut expected = std::collections::BTreeSet::new();
    let mut actual = std::collections::BTreeSet::new();
    let trace = std::fs::read_to_string(path).unwrap();
    for case in trace.split("case ").skip(1) {
        let (label, rows) = case.split_once('\n').unwrap();
        let [kind, surface, trial, health, floor] = label
            .split_whitespace()
            .collect::<Vec<_>>()
            .try_into()
            .unwrap();
        let second = trial.parse::<usize>().unwrap() >= 64;
        // The second plot forces the shell down with an external move.
        // Ordinary travel never gives it a fall.
        if kind == "shulker" && second || kind == "pig" && surface == "cactus" {
            continue;
        }
        game.entities.remove_where(|_, _| true);
        console(game, "setblock 0 99 0 farmland strict");
        if trial == "0" {
            console(game, "setblock 0 100 0 air strict");
            if surface == "drown" {
                console(game, "fill -2 110 0 0 110 0 water strict");
            } else {
                console(game, &format!("setblock 0 100 0 {surface} strict"));
            }
        }
        let walks = kind == "pig" && second;
        let slot = game
            .summon(
                &format!("minecraft:{kind}"),
                [if walks { -1.5 } else { 0.5 }, 110., 0.5],
                glowberry_nbt::Compound::new(),
            )
            .unwrap();
        let mob = game.entities.mob_mut(slot);
        if kind == "pig" {
            mob.health = 1.;
        }
        if kind == "shulker" {
            mob.health = 14.;
        }
        if surface == "drown" {
            mob.air = -19;
        }
        mob.vel = [if walks { 2. } else { 0. }, -11., 0.];
        while replay.ears[0].1.try_recv().is_ok() {}
        game.world.trace = Some(Vec::new());
        game.tick_mob(slot, 0);
        let mob = game.entities.mob(slot);
        assert_eq!(mob.health, health.parse::<f32>().unwrap(), "{label}");
        assert_eq!(
            game.world.block(BlockPos::new(0, 99, 0)) == glowberry_data::block::DIRT,
            floor == "dirt",
            "{label}"
        );
        let events: Vec<_> = game
            .world
            .trace
            .take()
            .unwrap()
            .into_iter()
            .filter_map(|e| match e {
                Traced::Heard(id, at) => {
                    if id == game_event::HIT_GROUND {
                        assert_eq!(at, mob.pos, "{label}");
                    }
                    // StepProbe excludes block events, including trampling.
                    (!name_of(id).starts_with("block_")).then(|| name_of(id))
                }
                _ => None,
            })
            .collect();
        let vanilla: Vec<_> = rows
            .lines()
            .filter_map(|line| line.strip_prefix("event ")?.split_whitespace().next())
            .collect();
        if kind == "enderman" {
            expected.insert((surface, vanilla.get(1) == Some(&"teleport")));
            actual.insert((surface, events.get(1) == Some(&"teleport")));
            assert_eq!(events.last(), Some(&"hit_ground"), "{label}");
        } else if kind == "pig" {
            assert_eq!(events, vanilla, "{label}");
            let sounds: Vec<_> = rows
                .lines()
                .filter_map(|line| line.strip_prefix("sound near ")?.split_whitespace().next())
                .collect();
            let mut heard = Vec::new();
            while let Ok(body) = replay.ears[0].1.try_recv() {
                if let Some((name, ..)) = read_sound(&body) {
                    heard.push(name.trim_start_matches("minecraft:"));
                }
            }
            assert_eq!(heard, sounds, "{label}");
        } else {
            assert!(!events.contains(&"hit_ground"), "{label}");
        }
    }
    assert_eq!(actual, expected);
    replay.game.world.shutdown();
}

#[test]
fn dying_underwater_preserves_air_without_more_bubbles() {
    let mut replay = Replay::new(&[("near", [0.5, 100., 3.5])]);
    let game = &mut replay.game;
    console(game, "fill 0 100 0 0 102 0 water strict");
    let slot = game
        .summon(
            "minecraft:pig",
            [0.5, 100., 0.5],
            glowberry_nbt::Compound::new(),
        )
        .unwrap();
    let mob = game.entities.mob_mut(slot);
    mob.health = 0.;
    mob.air = -19;
    let id = mob.id;
    game.players[0].tracking.insert(id);
    game.tick_mob(slot, 0);
    assert_eq!(game.entities.mob(slot).air, -19);
    while let Ok(body) = replay.ears[0].1.try_recv() {
        let mut reader = Reader::new(&body);
        if reader.varint().unwrap() == play::EntityEvent::ID {
            assert_ne!(body.last(), Some(&67));
        }
    }
    replay.game.world.shutdown();
}

#[test]
fn water_reaching_a_stationary_player_splashes_then_carries_their_stride() {
    for (flying, boots) in [(true, false), (false, false), (false, true)] {
        let mut replay = Replay::new(&[("walker", [0.5, 100., 0.5]), ("ear", [4.5, 100., 0.5])]);
        replay.walker(&["0.5", "0", "0.5", "creative"]);
        if boots {
            console(
                &mut replay.game,
                "item replace entity @a[gamemode=creative] armor.feet with diamond_boots[enchantments={depth_strider:3}]",
            );
        }
        let player = &mut replay.game.players[0];
        player.age = 10;
        player.flying = flying;
        player.on_ground = !flying;
        replay.game.tick_movement(0);
        console(&mut replay.game, "setblock -1 100 0 water strict");
        console(&mut replay.game, "setblock 0 100 0 water[level=1] strict");
        console(&mut replay.game, "setblock 1 100 0 water[level=2] strict");
        replay.listen();
        let mut heard = Vec::new();
        for tick in 1..=56 {
            replay.game.tick_movement(0);
            for (who, packets) in &mut replay.ears {
                while let Ok(body) = packets.try_recv() {
                    if let Some((name, _, _, [volume, _])) = read_sound(&body) {
                        assert_eq!(*who, "ear");
                        heard.push((tick, name, (volume * 1e6).round() as i32));
                    }
                }
            }
        }
        let mut expected = vec![(
            1,
            "minecraft:entity.player.splash",
            if flying { 0 } else { 15680 },
        )];
        if boots {
            expected.extend([
                (56, "minecraft:entity.player.swim", 4827),
                (56, "minecraft:block.stone.step", 50000),
            ]);
        } else if !flying {
            expected.extend([
                (28, "minecraft:entity.player.swim", 10936),
                (28, "minecraft:block.stone.step", 50000),
                (52, "minecraft:entity.player.swim", 10957),
                (52, "minecraft:block.stone.step", 50000),
            ]);
        }
        assert_eq!(heard, expected, "flying={flying} boots={boots}");
    }
}

#[test]
fn diving_and_wading_each_send_one_splash_without_server_velocity() {
    for (from, ground) in [([0.5, 101.25, 0.5], false), ([-0.5, 100., 0.5], true)] {
        let mut replay = Replay::new(&[("walker", from), ("near", [3.5, 100., 0.5])]);
        console(&mut replay.game, "setblock 0 100 0 water strict");
        replay.listen();
        let player = &mut replay.game.players[0];
        player.game_mode = GameMode::Survival;
        player.age = 10;
        player.position = [0.5, 100., 0.5];
        player.on_ground = ground;
        replay.game.moved(0, from, ground);
        replay.game.tick_movement(0);
        let heard = replay.listen();
        assert_eq!(heard.len(), 2, "{heard:?}");
        assert_eq!(
            heard,
            Replay::expected(&[
                "event splash 0.5 100.0 0.5 -",
                "sound near entity.player.splash player 0.5 100.0 0.5 0.0 1.0",
            ])
        );
    }
}
