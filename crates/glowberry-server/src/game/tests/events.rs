//! Game events against the recordings of `tools/mob-probe/events`: which one
//! comes of what, where, in what order, whose doing it is and what block it
//! is about.
use std::collections::{BTreeSet, HashMap};

use super::{stands::name_of, *};
use crate::{
    block::relative,
    entity::ITEMS,
    game::commands::{console, probe_block, probe_stack},
    inventory::HOTBAR,
    world::{
        Traced,
        scheduled::TickStorage,
        vibrations::{Hearing, Listens},
    },
};
use glowberry_data::{BlockId, BlockState, property::Direction, tags};
use glowberry_protocol::{
    item::HashedStack,
    packets::{
        block::{BlockHit, DIRECTIONS_3D, PlayerAction, PlayerActionKind, UseItem},
        inventory::{ContainerClick, ContainerInput},
        play::MovePlayer,
    },
};

const AT: BlockPos = BlockPos { x: 8, y: 80, z: 8 };
const HOME: [f64; 3] = [8.5, 80., 5.5];

struct Replay {
    _dir: TestWorld,
    game: Game,
    packets: Vec<OutboundReceiver>,
    names: HashMap<u128, String>,
    /// Blocks to put back before the next try.
    changed: BTreeSet<(i32, i32, i32)>,
    tick: usize,
    /// What was sent since the step began, and when.
    said: Vec<(usize, String)>,
}

/// An event as the probe writes it.
fn row(at: [f64; 3], event: u16, source: &str, affected: Option<BlockState>) -> String {
    let [x, y, z] = at;
    let affected = affected.map_or("-", |state| {
        state.block().name().trim_start_matches("minecraft:")
    });
    let name = name_of(event);
    dampened(&format!("{name} {x:.4},{y:.4},{z:.4} {source} {affected}"))
}

/// The block an event is about only matters if it keeps the event quiet.
fn dampened(row: &str) -> String {
    let (event, about) = row.rsplit_once(' ').unwrap();
    let block = BlockId::from_name(&format!("minecraft:{about}"));
    if block.is_some_and(|block| tags::block::DAMPENS_VIBRATIONS.contains(block.0)) {
        return row.to_owned();
    }
    format!("{event} -")
}

/// What a shot turned the block into.
fn left_behind(state: BlockState) -> String {
    format!("left {} {} - -", state.block().name(), state.0)
}

fn expected(outcome: &str) -> String {
    if outcome.is_empty() {
        return String::new();
    }
    let rows = outcome.split(" + ");
    let rows = rows.filter(|row| !is_puppet(row) && in_earshot(row));
    let rows = rows.map(|row| {
        let left = row
            .strip_prefix("left ")
            .map(|row| row.split(' ').next().unwrap());
        left.map_or_else(|| dampened(row), |state| left_behind(probe_block(state)))
    });
    let rows: Vec<_> = rows.collect();
    rows.join(" + ")
}

/// Events that still come out differently, and where. Everything else has to match.
const UNCHECKED: [(&str, &str); 2] = [
    (
        "entity_damage",
        "hunger and sunlight take health on different ticks",
    ),
    (
        "entity_die",
        "a bee can drown and an egg can hatch in lava on different runs",
    ),
];

/// Events somebody has to ask for. Even where a mob does as it pleases, one of
/// these has to have been heard in the same plot.
const DELIBERATE: [&str; 11] = [
    "teleport",
    "shear",
    "equip",
    "unequip",
    "entity_interact",
    "entity_action",
    "jukebox_play",
    "jukebox_stop_play",
    "instrument_play",
    "item_interact_start",
    "item_interact_finish",
];

const FIREBALL: &str = "side:small_fireball top:small_fireball";
const FISH: &str = "pufferfish_bucket salmon_bucket cod_bucket tropical_fish_bucket cod salmon \
                    tropical_fish pufferfish cooked_cod cooked_salmon";
/// Tries that come out differently for a reason of their own, so what is heard
/// does too: what was tried, what with (or anything) and why.
const GAPS: [(&str, &str, &str); 41] = [
    (
        "put dolphin 8.5 83 8.5",
        "",
        "a dolphin hardly ever touches the bottom, where vanilla's steps now and then",
    ),
    (
        "slot_1_occupied=true",
        "",
        "its state promises a book it doesn't hold",
    ),
    (
        "cmd item replace entity Alice hotbar.0 with air",
        "",
        "an item taken out of use this way isn't heard",
    ),
    (
        "with bundle ; tick 2 ; Alice hold 0 ; Alice air ; tick 3 ; Alice click",
        "",
        "an item in use whose contents change is let go of",
    ),
    (
        "with crossbow 1 ; cmd item replace entity Alice hotbar.1 with arrow 4",
        "",
        "an item in use whose contents change is let go of",
    ),
    (
        "U minecraft:moving_piston",
        "",
        "gives way to an entity set down in it",
    ),
    ("S minecraft:end_portal", "", "is closed unless asked for"),
    ("S minecraft:end_gateway", "", "takes nobody anywhere yet"),
    (
        "vertical_direction=up",
        "side:wind_charge side:wind_charge!",
        "a burst starts a touch nearer to the spike",
    ),
    (
        "S minecraft:water_cauldron",
        "side:arrow{Fire:200s,HasVisualFire:1b} side:arrow{Fire:200s,HasVisualFire:1b}! \
         top:arrow{Fire:200s,HasVisualFire:1b} top:arrow{Fire:200s,HasVisualFire:1b}!",
        "puts a burning arrow out once it has landed",
    ),
    (
        "T mule",
        "golden_apple enchanted_golden_apple golden_carrot",
        "refused at full health",
    ),
    ("T skeleton_horse", "saddle", "only takes one when tame"),
    ("T sulfur_cube", "fire_charge", "doesn't light a fuse"),
    (
        "copper_golem_statue",
        "",
        "only takes a pose from an empty hand or an axe",
    ),
    (
        "U minecraft:jukebox[has_record=true",
        "",
        "its state promises a disc it doesn't hold",
    ),
    (
        "put snow_golem{NoAI:1b}",
        "",
        "keeps its pumpkin when a dispenser has shears",
    ),
    (
        "put minecart{Motion:[0.4,0.0,0.0]} 6.5 80.2 8.5",
        "",
        "slows down for water a tick early",
    ),
    (
        "rail[shape=east_west,waterlogged=true]",
        "",
        "slows down for water a tick early",
    ),
    (
        "rail[shape=ascending_west]",
        "",
        "an empty cart loses a little speed down a slope",
    ),
    (
        "fill 5 80 8 11 80 8 powder_snow",
        "",
        "sinks through powder snow faster",
    ),
    (
        "put ravager 8.5 85 8.5",
        "",
        "keeps to the speed it was given",
    ),
    ("put ender_dragon", "", "stays in storage"),
    ("summon pillager", "", "picks up no banners"),
    ("summon zombie_nautilus", "", "eats nothing at full health"),
    (
        "summon wolf 8.5 80 8.5 {NoAI:0b",
        "",
        "never shakes itself dry",
    ),
    (
        "S minecraft:daylight_detector",
        "",
        "reads the sky meanwhile",
    ),
    ("S minecraft:trial_spawner", "", "wakes up meanwhile"),
    ("S minecraft:potent_sulfur", "", "erupts by its own clock"),
    (
        "S minecraft:brewing_stand",
        "",
        "its state promises bottles it doesn't hold",
    ),
    ("S minecraft:tnt", "", "isn't lit by a burning shot"),
    (
        "S minecraft:powder_snow",
        "",
        "doesn't melt for a burning shot",
    ),
    ("candle", FIREBALL, "isn't lit by a small fireball"),
    ("cauldron", FIREBALL, "doesn't put out a small fireball"),
    (
        "S minecraft:cactus",
        "top:small_fireball",
        "outlives the fire above it",
    ),
    (
        "S minecraft:chorus_plant",
        "top:small_fireball",
        "outlives the fire above it",
    ),
    (
        "S minecraft:lily_pad",
        "top:small_fireball",
        "outlives the fire above it",
    ),
    (
        "S minecraft:pitcher_crop",
        "top:small_fireball",
        "outlives the fire above it",
    ),
    (
        "S ",
        "side:egg top:egg",
        "may hatch, and the chick has feet",
    ),
    ("T bee", "wither_rose", "takes no harm from one"),
    ("T zombie_nautilus", FISH, "eats nothing at full health"),
    (
        "summon dolphin 8.5 80 8.5 {CanPickUpLoot:1b",
        "",
        "picks nothing up",
    ),
];

/// Whether a difference in `tried`, made with `item`, is one of the gaps.
fn is_gap(tried: &str, item: &str) -> bool {
    GAPS.iter().any(|(what, items, _)| {
        tried.contains(what) && (items.is_empty() || items.split(' ').any(|name| name == item))
    })
}

/// The probe pushes Alice and Bob about itself, so their own footsteps mean nothing.
fn is_puppet(row: &str) -> bool {
    let words: Vec<_> = row.split(' ').collect();
    ["Alice", "Bob"].contains(&words[words.len() - 2])
        && ["step", "swim", "splash", "hit_ground"].contains(&words[0])
}

fn listed(outcome: &str) -> Vec<&str> {
    outcome
        .split(" + ")
        .filter(|row| {
            let event = row.split(' ').next().unwrap();
            !event.is_empty() && !UNCHECKED.iter().any(|(skipped, _)| *skipped == event)
        })
        .collect()
}

impl Replay {
    fn new() -> Self {
        let dir =
            TestWorld(std::env::temp_dir().join(format!("glowberry-events-{}", Uuid::new_v4())));
        let mut game = open_game(&dir.0);
        for rule in [
            "spawn_mobs false",
            "advance_time false",
            "advance_weather false",
            "random_tick_speed 0",
        ] {
            console(&mut game, &format!("gamerule {rule}"));
        }
        let mut names = HashMap::new();
        let mut packets = Vec::new();
        for (id, name) in [(1, "Alice"), (2, "Bob")] {
            packets.push(join_reader(&mut game, id, name));
            let player = game.players.last_mut().unwrap();
            player.position = HOME;
            player.awaiting_teleport = None;
            player.game_mode = GameMode::Survival;
            names.insert(player.uuid.as_u128(), name.to_owned());
        }
        for x in -1..=1 {
            for z in -1..=1 {
                entity_chunks::tests::load(&mut game, ChunkPos { x, z });
            }
        }
        let mut replay = Self {
            _dir: dir,
            game,
            packets,
            names,
            changed: BTreeSet::new(),
            tick: 0,
            said: Vec::new(),
        };
        replay.step("plot");
        replay
    }

    /// Somebody has to listen, or most events are never thought of.
    fn attend(&mut self) {
        let world = &mut self.game.world;
        world.file_ears(
            (-1, u128::MAX),
            [8., 120., 8.],
            0,
            (Listens::Tunes, Hearing::Shut),
        );
    }

    fn label(&mut self) {
        let entities = &self.game.entities;
        for slot in entities.all_slots() {
            let uuid = entities.identity(slot).1;
            self.names.entry(uuid).or_insert_with(|| {
                let name = entities.description(slot).0;
                let name = name.trim_start_matches("entity.");
                name.trim_start_matches("minecraft")[1..].to_owned()
            });
        }
    }

    fn listen(&mut self) -> Vec<String> {
        self.label();
        let trace = self.game.world.trace.replace(Vec::new());
        let mut said = Vec::new();
        for traced in trace.into_iter().flatten() {
            match traced {
                Traced::Sent(event, at, cause, affected) => {
                    let source = match cause.entity {
                        0 => "-",
                        entity => self.names.get(&entity).map_or("?", |name| name),
                    };
                    said.push(row(at, event, source, affected));
                }
                Traced::Set(pos, _) => {
                    self.changed.insert((pos.x, pos.y, pos.z));
                }
                _ => {}
            }
        }
        said
    }

    fn clear(&mut self) {
        let gone = self.game.entities.remove_where(|_, _| true);
        self.game.untrack_entities(&gone);
    }

    fn drain(&mut self) {
        for packets in &mut self.packets {
            while packets.try_recv().is_ok() {}
        }
    }

    /// Back to a bare floor without a word.
    fn wipe(&mut self) {
        self.drain();
        self.listen();
        for (x, y, z) in std::mem::take(&mut self.changed) {
            let floor = if y == 79 { "stone" } else { "air" };
            let pos = BlockPos::new(x, y, z);
            self.game.world.set_block(pos, probe_block(floor));
        }
        for chunk in std::mem::take(self.game.world.ticking_mut()) {
            *self.game.world.edit_ticks(chunk) = None;
        }
        self.listen();
        self.changed.clear();
    }

    fn put(&mut self, pos: BlockPos, state: BlockState) {
        self.changed.insert((pos.x, pos.y, pos.z));
        self.game.world.set_block(pos, state);
    }

    /// Alice as each try finds her.
    fn ready(&mut self, item: &str) {
        self.game.dismount(0);
        self.game.wake_player(0);
        if let Some(open) = &self.game.players[0].open_container {
            let packet = play::Serverbound::ContainerClose(open.id());
            self.game.handle_packet(0, packet);
        }
        self.clear();
        let player = &mut self.game.players[0];
        player.draw = None;
        player.position = HOME;
        player.motion = Default::default();
        player.vitals = Default::default();
        player.vitals.food = 10;
        player.effects.clear(None);
        player.cooldowns = Default::default();
        player.awaiting_teleport = None;
        for slot in 0..46 {
            player.inventory.set_slot(slot, ItemStack::EMPTY);
        }
        if item != "air" {
            player.inventory.set_slot(HOTBAR.start, probe_stack(item));
        }
    }

    fn newest(&self) -> Option<i32> {
        let entities = &self.game.entities;
        entities
            .all_slots()
            .filter(|slot| slot.pool() != ITEMS && !entities.removed(*slot))
            .map(|slot| entities.identity(slot).0)
            .max()
    }

    /// One go at what a recording's row is about.
    fn attempt(&mut self, kind: &str, what: &str, with: &str) -> String {
        self.wipe();
        let before = self.game.world.blame(Default::default());
        assert_eq!(before, Default::default());
        match kind {
            "U" => {
                self.ready(with);
                self.put(AT, probe_block(what));
                self.listen();
                self.use_on(0, AT, "north", [0.5, 0.9, 0.]);
            }
            "T" => {
                self.ready(with);
                let (name, data) = what.split_once(' ').unwrap();
                console(&mut self.game, &format!("summon {name} 8.5 80 8.5 {data}"));
                let Some(entity_id) = self.newest() else {
                    return String::new();
                };
                // What it wears makes no noise before its first turn, and
                // nobody can click what they haven't been shown.
                (0..2).for_each(|_| self.game_tick());
                self.listen();
                self.send(
                    0,
                    play::Serverbound::Interact {
                        entity_id,
                        hand: Hand::Main,
                        location: [0., 0.5, 0.],
                        secondary: false,
                    },
                );
            }
            "S" => {
                self.clear();
                self.game.players[0].position = [0.5, 80., 0.5];
                let state = probe_block(what);
                self.put(AT, state);
                self.listen();
                let (way, shot) = with.split_once(':').unwrap();
                let rule = !shot.ends_with('!');
                let rule = format!("gamerule projectiles_can_break_blocks {rule}");
                console(&mut self.game, &rule);
                let (name, data) = shot
                    .trim_end_matches('!')
                    .split_once('{')
                    .unwrap_or((shot, ""));
                let name = name.trim_end_matches('!');
                let data = data
                    .strip_suffix('}')
                    .map_or(String::new(), |data| format!("{data},"));
                let (at, motion) = match way {
                    "side" => ("8.5 80.5 6.8", "0d,0d,1d"),
                    _ => ("8.5 82.2 8.5", "0d,-1d,0d"),
                };
                let line = format!("summon {name} {at} {{{data}NoGravity:1b,Motion:[{motion}]}}");
                console(&mut self.game, &line);
                let mut said = self.listen();
                for _ in 0..4 {
                    self.game_tick();
                    said.extend(self.listen());
                }
                let left = self.game.world.block(AT);
                if left != state {
                    said.push(left_behind(left));
                }
                self.clear();
                self.listen();
                return said.join(" + ");
            }
            _ => {
                self.clear();
                let state = probe_block(what);
                self.put(relative(AT, Direction::Down), probe_block(with));
                self.put(AT, state);
                self.listen();
                let mut level = blocks!(self.game);
                let behaviour = self.game.rules.behaviour(state);
                if kind == "G" {
                    (behaviour.random_tick)(&mut level, AT, state, &mut self.game.rng);
                } else {
                    (behaviour.scheduled_tick)(&mut level, AT, state);
                }
                let effects = level.effects;
                self.game.apply_effects(effects);
                // The game melts this one itself.
                if kind == "B" && state.block() == glowberry_data::block::FROSTED_ICE.block() {
                    self.game.thaw_frost(AT, state);
                }
            }
        }
        self.listen().join(" + ")
    }

    fn use_on(&mut self, index: usize, pos: BlockPos, face: &str, cursor: [f32; 3]) {
        let face = DIRECTIONS_3D
            .into_iter()
            .find(|named| format!("{named:?}").eq_ignore_ascii_case(face))
            .unwrap();
        let hit = BlockHit {
            pos,
            face,
            cursor,
            inside: false,
            world_border: false,
        };
        let packet = play::Serverbound::UseItemOn(UseItemOn {
            hand: Hand::Main,
            sequence: 1,
            hit,
        });
        self.send(index, packet);
    }

    fn send(&mut self, index: usize, packet: play::Serverbound) {
        let cause = self.game.players[index].cause();
        self.game.world.blame(cause);
        self.game.handle_packet(index, packet);
        self.game.world.blame(Default::default());
    }
}

/// What came out differently, and what did only in events nobody asked about.
#[derive(Default)]
struct Faults {
    wrong: Vec<String>,
    asides: Vec<String>,
}

/// The probe records scheduled ticks as a sorted set, including both halves
/// when an unsupported crop breaks. Silence is still an outcome to compare.
fn scheduled_events<'a>(rows: impl Iterator<Item = &'a str>) -> String {
    let mut events: Vec<_> = rows
        .filter(|row| !row.is_empty() && in_earshot(row))
        .collect();
    events.sort_unstable();
    events.dedup();
    events.join(" + ")
}

/// Everything a matrix tried, against the lists of what came of it.
fn matrix(text: &str, faults: &mut Faults) -> usize {
    let mut replay = Replay::new();
    replay.attend();
    let mut lists = [Vec::new(), Vec::new()];
    let mut block = "";
    let mut tries = 0;
    let lines: Vec<_> = text.lines().collect();
    for rows in lines.chunk_by(|_, next| next.contains(" @ ")) {
        let (kind, what) = rows[0].split_once(' ').unwrap();
        match kind {
            "I" | "F" => {
                lists[usize::from(kind == "F")] = what.split(' ').collect();
                continue;
            }
            "U" | "T" | "G" | "B" | "S" => {}
            _ => continue,
        }
        let name = what.split('[').next().unwrap();
        // Only a block's default state is tried with every item.
        let full = !matches!(kind, "U" | "S") || std::mem::replace(&mut block, name) != name;
        let mut wanted: HashMap<&str, Vec<String>> = HashMap::new();
        for row in &rows[1..] {
            let mut parts = row.split(" @ ").skip(1);
            let withs = parts.next().unwrap().split(' ');
            let outcomes = parts.next().unwrap().split(" | ");
            let outcomes: Vec<_> = outcomes.map(expected).collect();
            let outcomes = if kind == "B" {
                vec![scheduled_events(outcomes.iter().map(String::as_str))]
            } else {
                outcomes
            };
            wanted.extend(withs.map(|with| (with, outcomes.clone())));
        }
        let mut wrong: std::collections::BTreeMap<(bool, String), Vec<&str>> = Default::default();
        let nothing = [String::new()];
        for with in &lists[usize::from(!full)] {
            // The short list has a few the probe left out of the long one.
            if !lists[0].contains(with) || is_gap(rows[0], with) {
                continue;
            }
            let wanted = wanted.get(with).map_or(&nothing[..], |list| list);
            let mut seen = BTreeSet::new();
            let chance = wanted.len() > 1 || matches!(kind, "G");
            for _ in 0..if chance { 40 } else { 1 } {
                let said = replay.attempt(kind, what, with);
                let rows = said.split(" + ");
                if kind == "B" {
                    seen.insert(scheduled_events(rows));
                } else if kind == "G" {
                    seen.extend(rows.filter(|row| in_earshot(row)).map(str::to_owned));
                } else {
                    seen.insert(
                        rows.filter(|row| in_earshot(row))
                            .collect::<Vec<_>>()
                            .join(" + "),
                    );
                }
                tries += 1;
            }
            // A vanilla tick can bring one of several events, or none.
            seen.retain(|said| {
                !(chance && said.is_empty()) && !wanted.iter().any(|row| alike(row, said))
            });
            if !seen.is_empty() {
                let ours: Vec<_> = seen.into_iter().collect();
                let known = |said: &String| wanted.iter().any(|row| listed(row) == listed(said));
                let aside = ours.iter().all(known);
                let fault = format!("{}, not {}", ours.join(" | "), wanted.join(" | "));
                wrong.entry((aside, fault)).or_default().push(with);
            }
        }
        for ((aside, fault), withs) in wrong {
            let fault = format!("{kind} {what} @ {} @ {fault}", withs.join(" "));
            if aside {
                &mut faults.asides
            } else {
                &mut faults.wrong
            }
            .push(fault);
        }
    }
    tries
}

impl Replay {
    fn game_tick(&mut self) {
        self.tick += 1;
        self.attend();
        self.drain();
        for player in &mut self.game.players {
            player.awaiting_teleport = None;
            player.keep_alive_pending = None;
            for x in -1..=1 {
                for z in -1..=1 {
                    player.chunks.sent.insert(ChunkPos { x, z });
                }
            }
        }
        self.game.tick();
    }

    fn plot(&mut self) {
        self.game.world.trace = None;
        self.ready("air");
        for index in 0..2 {
            self.game.set_game_mode(index, GameMode::Survival);
            let player = &mut self.game.players[index];
            player.vitals = Default::default();
            player.vitals.food = 10;
            (player.sneaking, player.sprinting) = (false, false);
            [player.yaw, player.pitch] = [0.; 2];
            player.position = HOME;
        }
        for line in [
            "effect clear @a",
            "fill 0 78 0 15 90 15 air",
            "fill 0 79 0 15 79 15 stone",
        ] {
            console(&mut self.game, line);
        }
        self.clear();
        (0..2).for_each(|_| self.game_tick());
        self.clear();
        self.game.world.trace = Some(Vec::new());
    }

    fn step(&mut self, line: &str) {
        let words: Vec<_> = line.split(' ').collect();
        let number = |at: usize| words[at].parse::<f64>().unwrap();
        self.tick = 0;
        match words[0] {
            "plot" => self.plot(),
            "affected" | "chance" => {}
            "cmd" => console(&mut self.game, &line[4..]),
            "put" => {
                let (kind, data) = words[1].split_at(words[1].find('{').unwrap_or(words[1].len()));
                let at = words[2..].join(" ");
                console(&mut self.game, &format!("summon {kind} {at} {data}"));
            }
            "tick" => {
                for _ in 0..words[1].parse().unwrap() {
                    self.game_tick();
                    self.collect();
                }
            }
            who => {
                let index = usize::from(who == "Bob");
                match words[1] {
                    "at" => {
                        let player = &mut self.game.players[index];
                        player.position = [2, 3, 4].map(number);
                        if words.len() > 5 {
                            [player.yaw, player.pitch] = [5, 6].map(|at| number(at) as f32);
                        }
                    }
                    "sneak" => self.game.players[index].sneaking = words[2] == "true",
                    "sprint" => self.game.players[index].sprinting = words[2] == "true",
                    "move" => {
                        let to = MovePlayer {
                            position: Some([2, 3, 4].map(number)),
                            rotation: None,
                            on_ground: true,
                        };
                        self.send(index, play::Serverbound::MovePlayer(to));
                    }
                    "release" => {
                        let released = PlayerAction {
                            action: PlayerActionKind::ReleaseUseItem,
                            pos: BlockPos::new(0, 0, 0),
                            direction: Direction::Down,
                            sequence: 1,
                        };
                        self.send(index, play::Serverbound::PlayerAction(released));
                    }
                    "hold" => {
                        let slot = number(2) as i16;
                        self.send(index, play::Serverbound::SetCarriedItem(slot));
                    }
                    "air" => {
                        let player = &self.game.players[index];
                        let used = UseItem {
                            hand: Hand::Main,
                            sequence: 1,
                            yaw: player.yaw,
                            pitch: player.pitch,
                        };
                        self.send(index, play::Serverbound::UseItem(used));
                    }
                    "use" => {
                        let [x, y, z] = [2, 3, 4].map(|at| number(at) as i32);
                        let cursor = [6, 7, 8].map(|at| number(at) as f32);
                        self.use_on(index, BlockPos::new(x, y, z), words[5], cursor);
                    }
                    "tap" | "hit" => {
                        let Some(entity_id) = self.newest() else {
                            return;
                        };
                        self.game.sync_entities();
                        let packet = if words[1] == "hit" {
                            play::Serverbound::Attack(entity_id)
                        } else {
                            play::Serverbound::Interact {
                                entity_id,
                                hand: Hand::Main,
                                location: [3, 4, 5].map(number),
                                secondary: self.game.players[index].sneaking,
                            }
                        };
                        self.send(index, packet);
                    }
                    "click" => {
                        let input = match words[4] {
                            "PICKUP" => ContainerInput::Pickup,
                            "QUICK_MOVE" => ContainerInput::QuickMove,
                            "SWAP" => ContainerInput::Swap,
                            "THROW" => ContainerInput::Throw,
                            other => panic!("{other}"),
                        };
                        let open = &self.game.players[index].open_container;
                        let packet = ContainerClick {
                            container_id: open.as_ref().map_or(0, OpenContainer::id),
                            state_id: 0,
                            slot: number(2) as i16,
                            button: number(3) as i8,
                            input,
                            changed_slots: Default::default(),
                            carried_item: HashedStack::Empty,
                        };
                        self.send(index, play::Serverbound::ContainerClick(packet));
                    }
                    "leap" => {
                        let jump = play::PlayerCommand::Jump(number(2) as u8);
                        self.send(index, play::Serverbound::PlayerCommand(jump));
                    }
                    "menu" => {
                        let mount = self.newest().and_then(|id| self.game.entities.by_id(id));
                        self.game.open_mount(index, mount.unwrap());
                    }
                    other => panic!("{other}"),
                }
            }
        }
        if words[0] != "tick" {
            self.collect();
        }
    }

    fn collect(&mut self) {
        let tick = self.tick;
        let said = self.listen();
        self.said.extend(said.into_iter().map(|row| (tick, row)));
    }
}

/// One step of a plot and the events vanilla sent in it, with their ticks.
struct Step<'a> {
    line: &'a str,
    rows: Vec<(usize, String)>,
}

/// The probe's ears reach eight blocks, so what is said further off is anybody's guess.
fn in_earshot(row: &str) -> bool {
    if row.is_empty() || row.starts_with("left ") {
        return true;
    }
    let at = place(row);
    let [x, y, z] = [at[0] - 8.5, at[1] - 80.5, at[2] - 8.5];
    (80. ..96.).contains(&at[1]) && x * x + y * y + z * z < 7.5 * 7.5
}

fn place(row: &str) -> [f64; 3] {
    let mut parts = row.split(' ').nth(1).unwrap().split(',');
    std::array::from_fn(|_| parts.next().unwrap().parse().unwrap())
}

/// Everything about an event but where it was.
fn gist(row: &str) -> String {
    let words: Vec<_> = row.split(' ').collect();
    format!("{} {} {}", words[0], words[2], words[3])
}

/// Whether two outcomes have the same rows in the same places, give or take
/// what a float loses on the way.
fn alike(a: &str, b: &str) -> bool {
    let near = |a: &str, b: &str| {
        let (a, b) = (place(a), place(b));
        a.iter().zip(b).all(|(a, b)| (a - b).abs() < 2e-3)
    };
    let same = |(a, b): (&str, &str)| {
        a == b
            || !a.starts_with("left ")
                && !a.is_empty()
                && !b.is_empty()
                && !b.starts_with("left ")
                && gist(a) == gist(b)
                && near(a, b)
    };
    a.split(" + ").count() == b.split(" + ").count() && a.split(" + ").zip(b.split(" + ")).all(same)
}

/// A shot that was made and gone within a tick never got a name here, so it
/// goes by the one vanilla has for the same event.
fn named(row: &str, known: &[String]) -> String {
    let about = |row: &str| {
        let words: Vec<_> = row.split(' ').collect();
        (words[0].to_owned(), words[words.len() - 1].to_owned())
    };
    let of = known.iter().find(|known| about(known) == about(row));
    let name = of.and_then(|known| known.rsplit(' ').nth(1));
    name.map_or(row.to_owned(), |name| {
        row.replace(" ? ", &format!(" {name} "))
    })
}

/// Whether somebody had to do something for this row or gist to be sent.
fn is_deliberate(row: &str) -> bool {
    DELIBERATE.contains(&row.split(' ').next().unwrap())
}

/// The plots of a recording, with what was heard at each step.
fn recorded(text: &str) -> Vec<Vec<Step<'_>>> {
    let mut steps: Vec<Vec<Step>> = Vec::new();
    let mut now = 0;
    for line in text.lines() {
        if let Some(line) = line.strip_prefix("> ") {
            if line == "plot" || steps.is_empty() {
                steps.push(Vec::new());
            }
            steps.last_mut().unwrap().push(Step {
                line,
                rows: Vec::new(),
            });
        } else if let Some(tick) = line.strip_prefix("T ") {
            now = tick.parse().unwrap();
        } else if let Some(said) = line.strip_prefix("V ") {
            let (tick, row) = said.split_once(' ').unwrap();
            // Starting a plot starts the clock again.
            let tick = tick.parse::<usize>().unwrap().saturating_sub(now);
            let step = steps.last_mut().unwrap().last_mut().unwrap();
            step.rows.push((tick, dampened(row)));
        }
    }
    steps
}

fn script(plot: &[Step]) -> String {
    let lines: Vec<_> = plot.iter().map(|step| step.line).collect();
    lines.join(" ; ")
}

/// `known` is everything vanilla was ever heard to do and `own` what it did in
/// each plot, over all the recordings of it.
fn plots(
    text: &str,
    known: &BTreeSet<String>,
    own: &HashMap<String, BTreeSet<String>>,
    faults: &mut Faults,
) -> usize {
    use std::hash::{DefaultHasher, Hasher};

    let steps = recorded(text);
    let mut replay = Replay::new();
    // Give each recording its own repeatable stream of gameplay draws.
    let mut seed = DefaultHasher::new();
    seed.write(text.as_bytes());
    replay.game.rng = crate::rng::Rng::seeded(seed.finish());
    let heard = |rows: &[(usize, String)]| -> Vec<(usize, String)> {
        let heard = |row: &&(usize, String)| in_earshot(&row.1) && !listed(&row.1).is_empty();
        rows.iter().filter(heard).cloned().collect()
    };
    let mut count = 0;
    for plot in &steps {
        let said = script(plot);
        if is_gap(&said, "") {
            continue;
        }
        let chance = plot.iter().any(|step| step.line == "chance");
        let mut wanted = BTreeSet::new();
        let mut seen = BTreeSet::new();
        let mut wrong = Vec::new();
        // Whatever is left to chance gets a few goes at everything vanilla did.
        for attempt in 0..40 {
            if attempt > 0 && (!chance || attempt >= 4 && wanted.is_subset(&seen)) {
                break;
            }
            for step in plot {
                replay.said.clear();
                replay.step(step.line);
                count += 1;
                if step.line == "plot" {
                    continue;
                }
                let (theirs, mut ours) = (heard(&step.rows), heard(&replay.said));
                let names: Vec<_> = if chance {
                    own[&said].iter().chain(known).cloned().collect()
                } else {
                    theirs.iter().map(|(_, row)| row.clone()).collect()
                };
                for (_, row) in &mut ours {
                    *row = named(row, &names);
                }
                if chance {
                    let gists = |rows: Vec<(usize, String)>| {
                        let rows = rows.into_iter().filter(|(_, row)| !is_puppet(row));
                        rows.map(|(_, row)| gist(&row)).collect::<Vec<_>>()
                    };
                    wanted.extend(gists(theirs));
                    seen.extend(gists(ours));
                    continue;
                }
                let same =
                    |(a, b): (&(usize, String), &(usize, String))| a.0 == b.0 && alike(&a.1, &b.1);
                if theirs.len() != ours.len() || !theirs.iter().zip(&ours).all(same) {
                    let show = |rows: &[(usize, String)]| {
                        let rows = rows.iter().map(|(tick, row)| format!("{tick}: {row}"));
                        rows.collect::<Vec<_>>().join(" + ")
                    };
                    wrong.push(format!(
                        "  {}\n    ours   {}\n    theirs {}",
                        step.line,
                        show(&ours),
                        show(&theirs)
                    ));
                }
            }
        }
        let list =
            |a: &BTreeSet<String>, b| a.difference(b).cloned().collect::<Vec<_>>().join(", ");
        let known = known
            .iter()
            .filter(|gist| !is_deliberate(gist) || own[&said].contains(*gist));
        let (extra, missing) = (list(&seen, &known.cloned().collect()), list(&wanted, &seen));
        if !extra.is_empty() || !missing.is_empty() {
            wrong.push(format!("  extra [{extra}] missing [{missing}]"));
        }
        if !wrong.is_empty() {
            faults.wrong.push(format!("{said}\n{}", wrong.join("\n")));
        }
    }
    count
}

#[test]
fn scheduled_ticks_require_every_recorded_event() {
    let mut faults = Faults::default();
    matrix(
        "I stone
B minecraft:stone
B minecraft:stone @ stone @ block_destroy 8.5000,80.5000,8.5000 - stone
B minecraft:dispenser[facing=north,triggered=false]
B minecraft:dispenser[facing=north,triggered=false] @ stone @ block_activate 8.5000,80.5000,8.5000 - dispenser | block_destroy 8.5000,80.5000,8.5000 - stone",
        &mut faults,
    );
    assert_eq!(faults.wrong.len(), 2, "{:?}", faults.wrong);
}

#[test]
fn only_an_open_shell_closes_after_teleporting() {
    let mut replay = Replay::new();
    replay.game.rng = crate::rng::Rng::seeded(42);
    for peek in [0, 100] {
        let mut moved = false;
        for _ in 0..128 {
            replay.step("plot");
            replay.step(&format!(
                "cmd summon shulker 8.5 80 8.5 {{Health:10f,Peek:{peek}b}}"
            ));
            replay.said.clear();
            replay.step("cmd damage @e[type=shulker,limit=1] 1 generic");
            if !replay
                .said
                .iter()
                .any(|(_, row)| row.starts_with("teleport "))
            {
                continue;
            }
            moved = true;
            let slot = replay
                .game
                .entities
                .by_id(replay.newest().unwrap())
                .unwrap();
            let destination = replay.game.entities.mob(slot).pos;
            replay.step("tick 2");
            let closes: Vec<_> = replay
                .said
                .iter()
                .filter(|(_, row)| row.starts_with("container_close "))
                .map(|(tick, row)| (*tick, place(row)))
                .collect();
            assert_eq!(
                closes,
                if peek == 0 {
                    vec![]
                } else {
                    vec![(2, destination)]
                }
            );
            break;
        }
        assert!(moved);
    }
}

#[test]
fn a_dispenser_places_eggs_and_fluids_at_different_positions() {
    let mut replay = Replay::new();
    for (item, target, event, z) in [
        ("bucket", "water", "fluid_pickup", 8.5),
        ("powder_snow_bucket", "air", "fluid_place", 8.5),
        ("flint_and_steel", "air", "block_place", 8.5),
        ("zombie_spawn_egg", "air", "entity_place", 9.5),
    ] {
        replay.step("plot");
        replay.step(&format!("cmd setblock 8 80 8 {target}"));
        replay.step(&format!(
            "cmd setblock 8 80 9 dispenser[facing=north]{{Items:[{{Slot:0b,id:{item}}}]}}"
        ));
        replay.step("tick 2");
        replay.step("cmd setblock 8 81 9 redstone_block");
        replay.said.clear();
        replay.step("tick 4");
        assert_eq!(
            replay.said,
            [(4, format!("{event} 8.5000,80.5000,{z:.4} - -"))],
            "{item}"
        );
    }
}

/// The rules most easily broken, for wherever there is no recording.
#[test]
fn events_keep_their_order_and_their_cause() {
    let mut replay = Replay::new();
    for (tried, expected) in [
        (
            "Bob at 0.5 80 0.5 ; Alice at 0.5 80 0.5 ; put iron_golem{NoAI:1b} 8.5 80 9.5 ; \
             tick 2 ; put arrow{NoGravity:1b,Motion:[0.0d,0.0d,0.9d]} 8.5 81 6.5 ; tick 4",
            "projectile_shoot -, entity_damage iron_golem, projectile_land arrow",
        ),
        (
            "Bob at 0.5 80 0.5 ; Alice at 0.5 80 0.5 ; put iron_golem{NoAI:1b} 8.5 80 9.5 ; \
             tick 2 ; put shulker_bullet{NoGravity:1b,Motion:[0.0d,0.0d,0.9d]} 8.5 81 6.5 ; tick 4",
            "projectile_shoot -, entity_damage iron_golem, projectile_land shulker_bullet, \
             entity_damage shulker_bullet",
        ),
        (
            "Alice at 0.5 80 0.5 ; Bob at 0.5 80 0.5 ; \
             cmd summon item 8.5 80 8.5 {Item:{id:stone,count:1},PickupDelay:100} ; \
             cmd summon experience_orb 9.5 80 8.5 {Value:1} ; \
             cmd summon tnt 8.5 80 9.5 {fuse:2} ; tick 4",
            "explode tnt, entity_damage -",
        ),
        (
            "cmd summon item 8.5 80 8.5 {Item:{id:stone,count:1},PickupDelay:100} ; \
             cmd damage @e[type=item,limit=1] 0 generic",
            "entity_damage -",
        ),
        (
            "Alice at 8.5 80 5.5 0 29 ; cmd setblock 8 80 8 water ; \
             cmd item replace entity Alice hotbar.0 with glass_bottle ; Alice air",
            "fluid_pickup Alice",
        ),
        (
            "Alice at 8.5 80 6.5 ; cmd summon oak_chest_boat 8.5 80 8.5 ; tick 2 ; \
             Alice sneak true ; Alice tap last 0 0.5 0 ; tick 2 ; Alice at 0.5 80 0.5 ; tick 4",
            "container_open Alice, container_close Alice",
        ),
        (
            "cmd setblock 8 80 8 dropper ; cmd setblock 8 81 8 redstone_block ; tick 4",
            "block_activate -",
        ),
        (
            "cmd setblock 8 80 8 cauldron ; \
             cmd item replace entity Alice hotbar.0 with potion[potion_contents=water] ; \
             Alice use 8 80 8 north 0.5 0.4 0",
            "fluid_place -",
        ),
        (
            "cmd setblock 8 80 8 water_cauldron[level=3] ; \
             cmd item replace entity Alice hotbar.0 with potion[potion_contents=water] ; \
             Alice use 8 80 8 north 0.5 0.4 0",
            "",
        ),
        (
            "cmd setblock 8 80 8 water_cauldron[level=1] ; \
             cmd item replace entity Alice hotbar.0 with glass_bottle ; \
             Alice use 8 80 8 north 0.5 0.4 0",
            "block_change -, fluid_pickup -",
        ),
        (
            "cmd setblock 8 80 8 dirt ; cmd setblock 8 81 8 short_grass ; \
             cmd setblock 8 80 8 air destroy",
            "block_destroy -, block_destroy -",
        ),
        (
            "Bob at 0.5 80 0.5 ; Alice at 0.5 80 0.5 ; put snow_golem{NoAI:0b} 8.5 81.2 8.5 ; tick 12",
            "block_place snow_golem, hit_ground snow_golem",
        ),
        (
            // The button feels the arrow before the arrow hits anything.
            "cmd setblock 8 80 8 oak_button[face=floor] ; \
             cmd summon arrow 6.0 80.3 8.5 {Motion:[0.7,0.0,0.0]} ; tick 10",
            "projectile_shoot -, block_activate arrow",
        ),
        (
            "cmd setblock 8 80 8 oak_pressure_plate ; \
             cmd summon wind_charge 8.5 82.2 8.5 {Motion:[0.0,-1.0,0.0]} ; tick 6",
            "projectile_shoot -, block_activate wind_charge, explode wind_charge",
        ),
        (
            "cmd summon pig 8.5 86 8.5 {NoAI:0b} ; tick 15",
            "entity_damage pig, hit_ground pig",
        ),
        (
            "cmd setblock 8 80 8 jukebox ; \
             cmd item replace entity Alice hotbar.0 with music_disc_13 ; \
             Alice use 8 80 8 north 0.5 0.4 0 ; tick 3 ; cmd setblock 8 80 8 stone",
            "block_change -, block_change Alice, jukebox_play -, jukebox_stop_play -",
        ),
        (
            // A shelf says so itself, even with nothing to swap.
            "cmd setblock 8 80 8 oak_shelf ; Alice use 8 80 8 north 0.5 0.4 0 ; \
             cmd setblock 8 80 8 oak_shelf[powered=true] ; Alice use 8 80 8 north 0.5 0.4 0",
            "item_interact_finish -, entity_interact -",
        ),
        (
            "cmd item replace entity Alice hotbar.0 with goat_horn[instrument=ponder_goat_horn] ; \
             tick 2 ; Alice air",
            "item_interact_start Alice, instrument_play Alice",
        ),
        (
            // It has had no turn yet when the first saddle goes on.
            "cmd summon horse 8.5 80 8.5 {NoAI:1b,Tame:1b} ; \
             cmd item replace entity @e[type=horse] saddle with saddle ; tick 1 ; \
             cmd item replace entity @e[type=horse] saddle with air ; \
             cmd item replace entity @e[type=horse] saddle with saddle",
            "unequip horse, equip horse",
        ),
        (
            // More of the same is no change of gear.
            "cmd summon zombie 8.5 80 8.5 {NoAI:1b} ; tick 1 ; \
             cmd item replace entity @e[type=zombie] weapon.mainhand with bread 3 ; \
             cmd item replace entity @e[type=zombie] weapon.mainhand with bread 5 ; \
             cmd item replace entity @e[type=zombie] weapon.mainhand with stick",
            "unequip zombie, unequip zombie",
        ),
        (
            "cmd summon pig 8.5 80 8.5 {NoAI:1b} ; tick 1 ; cmd tp @e[type=pig] 6.5 80 6.5 ; \
             cmd tp Alice 9.5 80 9.5 ; tick 1",
            "",
        ),
        (
            "cmd setblock 8 80 11 oak_fence ; \
             cmd summon pig 8.5 80 7.5 {NoAI:1b,leash:[I;8,80,11]} ; \
             cmd setblock 8 80 8 dispenser[facing=north]{Items:[{Slot:0b,id:shears}]} ; tick 3 ; \
             cmd setblock 8 81 8 redstone_block ; tick 6",
            "shear -",
        ),
        (
            // Only a cart set down by hand ignores the water it starts in.
            "cmd fill 7 80 7 9 80 9 water ; cmd summon minecart 8.5 80.1 8.5 ; tick 1",
            "splash minecart",
        ),
        (
            // The burst is whoever fired it.
            "Bob at 0.5 80 0.5 ; Alice at 8.5 80 3.5 0 0 ; cmd setblock 8 81 8 stone ; \
             cmd item replace entity Alice hotbar.0 with crossbow[charged_projectiles=[\
             {id:'minecraft:firework_rocket',components:{'minecraft:fireworks':{\
             flight_duration:1b,explosions:[{shape:'small_ball',colors:[255]}]}}}]] ; \
             tick 2 ; Alice air ; tick 6",
            "projectile_shoot Alice, explode Alice, entity_damage Alice, \
             projectile_land firework_rocket",
        ),
    ] {
        replay.step("plot");
        let mut heard = Vec::new();
        for step in tried.split(" ; ") {
            replay.said.clear();
            replay.step(step);
            // The probe hears nothing from the floor.
            let rows = replay.said.iter().filter(|(_, row)| in_earshot(row));
            heard.extend(rows.map(|(_, row)| {
                let words: Vec<_> = row.split(' ').collect();
                format!("{} {}", words[0], words[2])
            }));
        }
        assert_eq!(heard.join(", "), expected, "{tried}");
    }
}

/// An enderman the fall sends away is gone before the thud. Now and then it
/// stays for it.
#[test]
fn a_fall_is_not_felt_where_it_was_left() {
    let mut replay = Replay::new();
    let mut left = false;
    for _ in 0..16 {
        replay.step("plot");
        replay.step("cmd summon enderman 8.5 85 8.5 {NoAI:0b}");
        replay.said.clear();
        replay.step("tick 13");
        let heard = |event| replay.said.iter().any(|(_, row)| row.starts_with(event));
        assert!(heard("entity_damage "));
        assert_ne!(heard("teleport "), heard("hit_ground "));
        left |= heard("teleport ");
    }
    assert!(left);
}

/// A bow comes up and is let go of before its arrow is heard. A trident stays
/// up from one throw to the next, and a crossbow shoots as it is lowered.
#[test]
fn mobs_are_heard_to_raise_their_weapons() {
    for (kind, item, expected) in [
        ("skeleton", "bow", ["start", "finish", "shoot", "start"]),
        ("drowned", "trident", ["start", "shoot", "shoot", "shoot"]),
        (
            "pillager",
            "crossbow",
            ["start", "finish", "start", "shoot"],
        ),
    ] {
        let mut replay = Replay::new();
        for step in [
            "plot",
            "cmd time set 18000",
            "Bob at 0.5 80 0.5",
            "Alice at 8.5 80 3.5",
            "cmd effect give Alice resistance 1000 4",
            &format!(
                "put {kind}{{attributes:[{{id:movement_speed,base:0}}],\
                 equipment:{{mainhand:{{id:{item}}}}}}} 8.5 80 8.5"
            ),
            "tick 200",
        ] {
            replay.said.clear();
            replay.step(step);
        }
        let heard = replay.said.iter().filter_map(|(_, row)| {
            let event = row.split(' ').next().unwrap();
            row.contains(kind).then_some(())?;
            event
                .strip_prefix("item_interact_")
                .or(event.strip_prefix("projectile_"))
        });
        let heard: Vec<_> = heard.take(4).collect();
        assert_eq!(heard, expected, "{kind}");
    }
}

/// One whose weapon is taken away as it aims stops aiming, and so does a dead one.
#[test]
fn mobs_let_go_of_a_weapon_they_cannot_use() {
    let tries = [
        (
            "skeleton",
            "bow",
            "item replace entity @e[type=skeleton] weapon.mainhand with stick",
        ),
        ("skeleton", "bow", "kill @e[type=skeleton]"),
        (
            "pillager",
            "crossbow",
            "item replace entity @e[type=pillager] weapon.mainhand with stick",
        ),
        ("pillager", "crossbow", "kill @e[type=pillager]"),
    ];
    for (kind, item, end) in tries {
        let mut replay = Replay::new();
        for step in [
            "plot",
            "cmd time set 18000",
            "Bob at 0.5 80 0.5",
            "Alice at 8.5 80 3.5",
            "cmd effect give Alice resistance 1000 4",
            &format!(
                "put {kind}{{attributes:[{{id:movement_speed,base:0}}],\
                 equipment:{{mainhand:{{id:{item}}}}}}} 8.5 80 8.5"
            ),
        ] {
            replay.step(step);
        }
        let heard = |replay: &Replay, event: &str| {
            let rows = replay.said.iter();
            rows.filter(|(_, row)| row.starts_with(event)).count()
        };
        for _ in 0..100 {
            replay.said.clear();
            replay.step("tick 1");
            if heard(&replay, "item_interact_start") == 1 {
                break;
            }
        }
        assert_eq!(heard(&replay, "item_interact_start"), 1, "{kind}");
        replay.said.clear();
        replay.step(&format!("cmd {end}"));
        replay.step("tick 30");
        assert_eq!(heard(&replay, "item_interact_finish"), 1, "{end}");
        assert_eq!(heard(&replay, "item_interact_start"), 0, "{end}");
    }
}

/// Only what is left at the end counts, not what there was at the first bite.
#[test]
fn a_meal_is_let_go_of_if_some_is_left() {
    for (first, then, finishes) in [(2, 1, false), (2, 2, true), (1, 2, true)] {
        let mut replay = Replay::new();
        replay.step("plot");
        let hold =
            |count| format!("cmd item replace entity Alice hotbar.0 with golden_apple {count}");
        for step in [&hold(first), "tick 2", "Alice air", "tick 10", &hold(then)] {
            replay.step(step);
        }
        replay.said.clear();
        replay.step("tick 30");
        let heard = |event| replay.said.iter().any(|(_, row)| row.starts_with(event));
        assert!(heard("eat"));
        assert_eq!(
            heard("item_interact_finish"),
            finishes,
            "{first} then {then}"
        );
    }
}

/// The fruit moves whoever ate it, then the meal is over at the other end.
#[test]
fn a_meal_ends_where_the_fruit_leaves_the_eater() {
    let mut replay = Replay::new();
    let mut moved = false;
    for _ in 0..16 {
        replay.step("plot");
        for step in [
            "cmd item replace entity Alice hotbar.0 with chorus_fruit",
            "Alice air",
            "tick 40",
        ] {
            replay.said.clear();
            replay.step(step);
        }
        let of_alice = replay.said.iter().map(|(_, row)| row);
        let rows: Vec<_> = of_alice.filter(|row| row.contains(" Alice ")).collect();
        let eaten = rows
            .iter()
            .rposition(|row| row.starts_with("eat "))
            .unwrap();
        let Some(gone) = rows.iter().position(|row| row.starts_with("teleport ")) else {
            continue;
        };
        moved = true;
        assert!(gone < eaten, "{rows:?}");
        assert_eq!(place(rows[gone]), HOME);
        let end = place(rows[eaten]).into_iter();
        let now = replay.game.players[0].position;
        assert!(end.zip(now).all(|(a, b)| (a - b).abs() < 1e-3), "{rows:?}");
    }
    assert!(moved);
}

/// A plate clicks before the breeze over it is heard to turn a shot back.
#[test]
fn a_shot_presses_a_plate_before_it_is_turned_back() {
    use glowberry_protocol::{
        Clientbound, Reader,
        packets::block::{EntitySound, Sound},
    };
    for shot in ["snowball", "arrow", "egg"] {
        let mut replay = Replay::new();
        for step in [
            "cmd setblock 8 80 8 oak_pressure_plate",
            "cmd summon breeze 8.5 80 9.4 {NoAI:1b}",
            "tick 2",
        ] {
            replay.step(step);
        }
        replay.drain();
        let line = format!("cmd summon {shot} 8.5 80.05 6.2 {{NoGravity:1b,Motion:[0d,0d,1.4d]}}");
        replay.step(&line);
        let mut heard = Vec::new();
        for _ in 0..3 {
            replay.game_tick();
            while let Ok(bytes) = replay.packets[0].try_recv() {
                let mut reader = Reader::new(&bytes);
                let id = reader.varint().unwrap();
                if id == Sound::ID || id == EntitySound::ID {
                    let sound = reader.varint().unwrap() - 1;
                    let sound = glowberry_data::SoundEventId(sound as u16);
                    heard.push(sound.name());
                }
            }
        }
        heard.retain(|name| name.contains("plate") || name.contains("deflect"));
        let wanted = [
            "minecraft:block.wooden_pressure_plate.click_on",
            "minecraft:entity.breeze.deflect",
        ];
        assert_eq!(heard, wanted, "{shot}");
    }
}

fn is_matrix(text: &str) -> bool {
    text.starts_with("> matrix")
}

/// `GLOWBERRY_EVENT_TRACE` is a directory of recordings.
#[test]
fn game_events_match_vanilla() {
    let Some(dir) = std::env::var_os("GLOWBERRY_EVENT_TRACE") else {
        return;
    };
    let mut files: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|end| end == "txt"))
        .collect();
    files.sort();
    let texts: Vec<_> = files
        .iter()
        .map(|path| std::fs::read_to_string(path).unwrap())
        .collect();
    let mut known = BTreeSet::new();
    let mut own: HashMap<String, BTreeSet<String>> = HashMap::new();
    for text in texts.iter().filter(|text| !is_matrix(text)) {
        for plot in recorded(text) {
            let rows = plot.iter().flat_map(|step| &step.rows);
            let gists: Vec<_> = rows.map(|(_, row)| gist(row)).collect();
            known.extend(gists.iter().cloned());
            own.entry(script(&plot)).or_default().extend(gists);
        }
    }
    // Each recording has a world of its own.
    let next = std::sync::atomic::AtomicUsize::new(0);
    let work = || {
        let mut faults = Faults::default();
        let mut steps = 0;
        while let Some(text) = texts.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed)) {
            steps += if is_matrix(text) {
                matrix(text, &mut faults)
            } else {
                plots(text, &known, &own, &mut faults)
            };
        }
        (faults, steps)
    };
    let mut faults = Faults::default();
    let mut steps = 0;
    std::thread::scope(|scope| {
        let workers = std::thread::available_parallelism().map_or(1, |n| n.get().min(6));
        let workers: Vec<_> = (0..workers).map(|_| scope.spawn(work)).collect();
        for worker in workers {
            let (found, tried) = worker.join().unwrap();
            faults.wrong.extend(found.wrong);
            faults.asides.extend(found.asides);
            steps += tried;
        }
    });
    assert!(steps > 0);
    let Faults { wrong, asides } = faults;
    if let Some(out) = std::env::var_os("GLOWBERRY_EVENT_FAULTS") {
        let asides = asides.iter().map(|fault| format!("aside: {fault}"));
        let all: Vec<_> = wrong.iter().cloned().chain(asides).collect();
        std::fs::write(out, all.join("\n")).unwrap();
    }
    assert!(wrong.is_empty(), "{} faults in {steps}", wrong.len());
}
