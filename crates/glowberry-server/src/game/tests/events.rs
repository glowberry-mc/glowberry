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
        block::{BlockHit, DIRECTIONS_3D, UseItem},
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
    let rows = outcome.split(" + ").filter(|row| !is_puppet(row));
    let rows = rows.map(|row| {
        let left = row
            .strip_prefix("left ")
            .map(|row| row.split(' ').next().unwrap());
        left.map_or_else(|| dampened(row), |state| left_behind(probe_block(state)))
    });
    let rows: Vec<_> = rows.collect();
    rows.join(" + ")
}

/// The events the comparison was made for.
const LISTED: [&str; 17] = [
    "item_interact_start",
    "jukebox_play",
    "jukebox_stop_play",
    "flap",
    "swim",
    "splash",
    "hit_ground",
    "step",
    "block_change",
    "eat",
    "drink",
    "entity_interact",
    "equip",
    "unequip",
    "shear",
    "entity_action",
    "teleport",
];

const FIREBALL: &str = "side:small_fireball top:small_fireball";
const FISH: &str = "pufferfish_bucket salmon_bucket cod_bucket tropical_fish_bucket cod salmon \
                    tropical_fish pufferfish cooked_cod cooked_salmon";
/// Tries that come out differently for a reason of their own, so what is heard
/// does too: what was tried, what with (or anything) and why.
const GAPS: [(&str, &str, &str); 40] = [
    (
        "T ",
        "golden_dandelion",
        "doesn't keep a young animal young",
    ),
    (
        "T mule",
        "golden_apple enchanted_golden_apple golden_carrot",
        "refused at full health",
    ),
    ("T ocelot", "", "takes no notice of an owner"),
    ("T parrot", "", "sits when told to in the air"),
    ("T skeleton_horse", "saddle", "only takes one when tame"),
    ("T sulfur_cube", "fire_charge", "doesn't light a fuse"),
    ("T zombie_nautilus", "lead", "is mounted instead"),
    (
        "copper_golem_statue",
        "",
        "only takes a pose from an empty hand or an axe",
    ),
    (
        "U minecraft:chiseled_bookshelf",
        "",
        "its state promises books it doesn't hold",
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
        FIREBALL,
        "outlives the fire beside it",
    ),
    (
        "S minecraft:chorus_plant",
        FIREBALL,
        "outlives the fire beside it",
    ),
    (
        "S minecraft:lily_pad",
        FIREBALL,
        "outlives the fire beside it",
    ),
    (
        "S minecraft:pitcher_crop",
        FIREBALL,
        "outlives the fire beside it",
    ),
    (
        "S ",
        "side:egg top:egg",
        "may hatch, and the chick has feet",
    ),
    ("T bee", "wither_rose", "takes no harm from one"),
    ("T zombie_nautilus", FISH, "eats nothing at full health"),
    ("put cod 8.5 83 8.5", "", "keeps off the bottom of the pool"),
    (
        "summon dolphin 8.5 80 8.5 {CanPickUpLoot:1b",
        "",
        "picks nothing up",
    ),
    (
        "summon camel 8.5 80 8.5 {Tame:1b,NoAI:0b} ;",
        "",
        "walks off with a rider but no saddle",
    ),
    ("S minecraft:sculk_sensor", "", "hears the shot"),
    ("S minecraft:calibrated_sculk_sensor", "", "hears the shot"),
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
        .filter(|row| row.starts_with("left ") || LISTED.contains(&row.split(' ').next().unwrap()))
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
                seen.insert(replay.attempt(kind, what, with));
                tries += 1;
            }
            // A vanilla tick can bring one of several events, or none.
            seen.retain(|said| !(chance && said.is_empty()) && !wanted.contains(said));
            // Ours starts a meal with the click on the block, vanilla with the
            // one on the air that follows it.
            let meal = |said: &String| {
                listed(said)
                    .iter()
                    .all(|row| row.starts_with("item_interact_start"))
                    && crate::game::food::meal(&probe_stack(with)).is_some()
            };
            if kind == "U" && wanted == nothing && seen.iter().all(meal) {
                continue;
            }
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

/// `known` is everything vanilla was ever heard to do.
fn plots(text: &str, known: &BTreeSet<String>, faults: &mut Faults) -> usize {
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
    let mut replay = Replay::new();
    let heard = |rows: &[(usize, String)]| -> Vec<(usize, String)> {
        let heard = |row: &&(usize, String)| in_earshot(&row.1) && !listed(&row.1).is_empty();
        rows.iter().filter(heard).cloned().collect()
    };
    let mut count = 0;
    for plot in &steps {
        let said: Vec<_> = plot.iter().map(|step| step.line).collect();
        let said = said.join(" ; ");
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
                let (theirs, ours) = (heard(&step.rows), heard(&replay.said));
                if chance {
                    let gists = |rows: Vec<(usize, String)>| {
                        let rows = rows.into_iter().filter(|(_, row)| !is_puppet(row));
                        rows.map(|(_, row)| gist(&row)).collect::<Vec<_>>()
                    };
                    wanted.extend(gists(theirs));
                    seen.extend(gists(ours));
                    continue;
                }
                let same = |(a, b): (&(usize, String), &(usize, String))| {
                    let near = place(&a.1)
                        .iter()
                        .zip(place(&b.1))
                        .all(|(a, b)| (a - b).abs() < 2e-3);
                    a.0 == b.0 && near && gist(&a.1) == gist(&b.1)
                };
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
        let (extra, missing) = (list(&seen, known), list(&wanted, &seen));
        if !extra.is_empty() || !missing.is_empty() {
            wrong.push(format!("  extra [{extra}] missing [{missing}]"));
        }
        if !wrong.is_empty() {
            faults.wrong.push(format!("{said}\n{}", wrong.join("\n")));
        }
    }
    count
}

/// The rules most easily broken, for wherever there is no recording.
#[test]
fn events_keep_their_order_and_their_cause() {
    let mut replay = Replay::new();
    for (tried, expected) in [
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
            // Gone before the thud.
            "cmd summon enderman 8.5 85 8.5 {NoAI:0b} ; tick 13",
            "entity_damage enderman, teleport enderman",
        ),
        (
            "cmd setblock 8 80 8 jukebox ; \
             cmd item replace entity Alice hotbar.0 with music_disc_13 ; \
             Alice use 8 80 8 north 0.5 0.4 0 ; tick 3 ; cmd setblock 8 80 8 stone",
            "block_change -, block_change Alice, jukebox_play -, jukebox_stop_play -",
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
    for line in texts.iter().flat_map(|text| text.lines()) {
        if let Some((_, row)) = line.strip_prefix("V ").and_then(|row| row.split_once(' ')) {
            known.insert(gist(&dampened(row)));
        }
    }
    let mut faults = Faults::default();
    let mut steps = 0;
    for text in &texts {
        steps += if text.starts_with("> matrix") {
            matrix(text, &mut faults)
        } else {
            plots(text, &known, &mut faults)
        };
    }
    assert!(steps > 0);
    let Faults { wrong, asides } = faults;
    if let Some(out) = std::env::var_os("GLOWBERRY_EVENT_FAULTS") {
        let asides = asides.iter().map(|fault| format!("aside: {fault}"));
        let all: Vec<_> = wrong.iter().cloned().chain(asides).collect();
        std::fs::write(out, all.join("\n")).unwrap();
    }
    assert!(wrong.is_empty(), "{} faults in {steps}", wrong.len());
}
