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

/// Tries that come out differently for a reason of their own, so what is heard
/// does too: what was tried, what with (or anything) and why.
const GAPS: [(&str, &str, &str); 3] = [
    ("S minecraft:end_portal", "", "is closed unless asked for"),
    (
        "put ravager 8.5 85 8.5",
        "",
        "accelerates, but target acquisition varies the tick and position of its first step",
    ),
    (
        "S ",
        "top:egg",
        "chance decides which eggs hatch on blocks that react to a chick",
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
        crate::block::Blocks::set_block(&mut self.game.world, pos, state);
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
fn matrix(text: &str, faults: &mut Vec<String>) -> usize {
    let mut replay = Replay::new();
    replay.attend();
    let mut shot_time: Option<i64> = None;
    let mut lists = [Vec::new(), Vec::new()];
    let mut block = "";
    let mut tries = 0;
    let lines: Vec<_> = text.lines().collect();
    for rows in lines.chunk_by(|_, next| next.contains(" @ ")) {
        let (kind, what) = rows[0].split_once(' ').unwrap();
        match kind {
            "clock" => {
                shot_time = Some(what.parse().unwrap());
                continue;
            }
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
        let mut wrong: std::collections::BTreeMap<String, Vec<&str>> = Default::default();
        let nothing = [String::new()];
        for with in &lists[usize::from(!full)] {
            // Each shot takes four ticks, including those still in GAPS.
            // Older recordings lack the phase of periodic block updates.
            if let Some(time) = &mut shot_time {
                if replay.game.world.game_time() != *time {
                    replay.game.world.tick_at(*time);
                }
                *time += 4;
            } else if kind == "S"
                && matches!(
                    name,
                    "minecraft:daylight_detector"
                        | "minecraft:potent_sulfur"
                        | "minecraft:trial_spawner"
                )
            {
                continue;
            }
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
                let fault = format!("{}, not {}", ours.join(" | "), wanted.join(" | "));
                wrong.entry(fault).or_default().push(with);
            }
        }
        for (fault, withs) in wrong {
            let fault = format!("{kind} {what} @ {} @ {fault}", withs.join(" "));
            faults.push(fault);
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
            player.projectile_fire = 0;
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
    for line in text.lines() {
        if let Some(line) = line.strip_prefix("> ") {
            if line == "plot" || steps.is_empty() {
                steps.push(Vec::new());
            }
            steps.last_mut().unwrap().push(Step {
                line,
                rows: Vec::new(),
            });
        } else if let Some(said) = line.strip_prefix("V ") {
            let (tick, row) = said.split_once(' ').unwrap();
            // StandProbe starts the clock again for every command and tick batch.
            let tick = tick.parse().unwrap();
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
    faults: &mut Vec<String>,
) -> usize {
    use std::hash::{DefaultHasher, Hasher};

    let steps = recorded(text);
    let mut replay = Replay::new();
    // Give each recording its own repeatable stream of gameplay draws.
    let mut seed = DefaultHasher::new();
    seed.write(text.as_bytes());
    replay.game.rng = crate::rng::Rng::seeded(seed.finish());
    let heard = |rows: &[(usize, String)]| -> Vec<(usize, String)> {
        let heard = |row: &&(usize, String)| in_earshot(&row.1);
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
        for attempt in 0..if chance { 256 } else { 1 } {
            if attempt >= 4 && wanted.is_subset(&seen) {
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
            faults.push(format!("{said}\n{}", wrong.join("\n")));
        }
    }
    count
}

#[test]
fn scheduled_ticks_require_every_recorded_event() {
    let mut faults = Vec::new();
    matrix(
        "I stone
B minecraft:stone
B minecraft:stone @ stone @ block_destroy 8.5000,80.5000,8.5000 - stone
B minecraft:dispenser[facing=north,triggered=false]
B minecraft:dispenser[facing=north,triggered=false] @ stone @ block_activate 8.5000,80.5000,8.5000 - dispenser | block_destroy 8.5000,80.5000,8.5000 - stone",
        &mut faults,
    );
    assert_eq!(faults.len(), 2, "{:?}", faults);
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

#[test]
fn an_item_landing_on_cactus_takes_damage_before_the_thud() {
    let mut replay = Replay::new();
    for step in [
        "Bob at 0.5 80 0.5",
        "Alice at 0.5 80 0.5",
        "cmd setblock 8 79 8 sand",
        "cmd setblock 8 80 8 cactus",
        "put item{Item:{id:stone},Health:2s} 8.5 81 8.5",
        "tick 2",
    ] {
        replay.step(step);
    }
    let events: Vec<_> = replay
        .said
        .iter()
        .map(|(tick, row)| (*tick, row.as_str()))
        .collect();
    assert_eq!(
        events,
        [
            (1, "entity_damage 8.5000,80.9600,8.5000 - -"),
            (2, "entity_damage 8.5000,80.9375,8.5000 - -"),
            (2, "hit_ground 8.5000,80.9375,8.5000 item -"),
        ]
    );
}

#[test]
fn a_burn_and_a_harder_landing_can_both_hurt_on_the_same_tick() {
    let mut replay = Replay::new();
    for step in [
        "Bob at 0.5 80 0.5",
        "put pig{attributes:[{id:movement_speed,base:0}],Fire:192s} 8.5 85 8.5",
        "tick 13",
    ] {
        replay.step(step);
    }
    let heard: Vec<_> = replay
        .said
        .iter()
        .map(|(tick, row)| (*tick, row.as_str()))
        .collect();
    assert_eq!(
        heard,
        [
            (13, "entity_damage 8.5000,80.1555,8.5000 pig -"),
            (13, "entity_damage 8.5000,80.0000,8.5000 pig -"),
            (13, "hit_ground 8.5000,80.0000,8.5000 pig -"),
        ]
    );
}

/// A teleport moves the thud away from the place that took the hit.
#[test]
fn a_fall_is_not_felt_where_it_was_left() {
    let mut replay = Replay::new();
    let mut left = false;
    for _ in 0..16 {
        replay.step("plot");
        replay.step("cmd summon enderman 8.5 85 8.5 {NoAI:0b}");
        replay.said.clear();
        replay.step("tick 13");
        let at = |event: &str| {
            replay
                .said
                .iter()
                .find_map(|(_, row)| row.starts_with(event).then(|| place(row)))
        };
        let impact = at("entity_damage ").unwrap();
        let thud = at("hit_ground ").unwrap();
        let moved = at("teleport ").is_some();
        assert_eq!(impact != thud, moved);
        left |= moved;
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
        let mut faults = Vec::new();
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
    let mut faults = Vec::new();
    let mut steps = 0;
    std::thread::scope(|scope| {
        let workers = std::thread::available_parallelism().map_or(1, |n| n.get().min(6));
        let workers: Vec<_> = (0..workers).map(|_| scope.spawn(work)).collect();
        for worker in workers {
            let (found, tried) = worker.join().unwrap();
            faults.extend(found);
            steps += tried;
        }
    });
    if steps == 0 {
        crate::checks::incomplete_recording("no event steps recorded");
    }
    if let Some(out) = std::env::var_os("GLOWBERRY_EVENT_FAULTS") {
        std::fs::write(out, faults.join("\n")).unwrap();
    }
    assert!(faults.is_empty(), "{} faults in {steps}", faults.len());
}

/// Unlike a chance plot, every repetition gets exactly one run on both servers.
#[test]
fn repeated_mob_events_match_vanilla() {
    let Some(path) = std::env::var_os("GLOWBERRY_EVENT_RATES") else {
        return;
    };
    let text = std::fs::read_to_string(path).unwrap();
    let mut replay = Replay::new();
    replay.game.rng = crate::rng::Rng::seeded(47281);
    let mut samples = HashMap::<&str, [usize; 3]>::new();
    for plot in recorded(&text) {
        let mut event = None;
        let mut seen = [false; 2];
        for step in plot {
            replay.said.clear();
            if let Some(name) = step.line.strip_prefix("rate ") {
                event = Some(name);
                continue;
            }
            replay.step(step.line);
            if let Some(name) = event {
                for (heard, rows) in seen.iter_mut().zip([&step.rows, &replay.said]) {
                    *heard |= rows
                        .iter()
                        .any(|(_, row)| in_earshot(row) && gist(row) == name);
                }
            }
        }
        if let Some(name) = event {
            let counts = samples.entry(name).or_default();
            counts[0] += 1;
            counts[1] += usize::from(seen[0]);
            counts[2] += usize::from(seen[1]);
        }
    }
    assert!(!samples.is_empty());
    for (event, [n, expected, actual]) in samples {
        assert!(n >= 128);
        // Two independent samples of n plots, with a shared event probability.
        let pooled = (actual + expected) as f64 / (2 * n) as f64;
        let variance = (2 * n) as f64 * pooled * (1. - pooled);
        let difference = actual.abs_diff(expected);
        eprintln!("{event}: vanilla {expected}/{n}, ours {actual}/{n}");
        assert!(
            if expected == n || expected == 0 {
                difference == 0
            } else {
                actual > 0 && difference as f64 <= 4. * variance.sqrt()
            },
            "{event}: vanilla {expected}/{n}, ours {actual}/{n}"
        );
    }
}

/// One free flight, on both servers.
struct Flight {
    /// How high the ghast was after 30 ticks. Ours is missing if the ghast is.
    heights: (f64, Option<f64>),
    /// Whether it was gone by the end.
    gone: (bool, bool),
    /// Whether it was heard to step on the floor.
    stepped: (bool, bool),
}

/// Flies every recorded ghast here too, to the end or only until it is measured.
/// The height test is a known failure, so nothing wrong with the recording may
/// look like one.
fn ghast_flights(to_the_end: bool) -> Option<Vec<Flight>> {
    let path = std::env::var_os("GLOWBERRY_GHAST_FLIGHTS")?;
    let text = crate::checks::read_recording(path.as_ref());
    let bad = |what: &str| -> ! { crate::checks::incomplete_recording(what) };
    let theirs: Vec<(f64, bool)> = text
        .split("> plot\n")
        .skip(1)
        .map(|plot| {
            // Measured after 30 ticks and at the end.
            let heights = plot.split("> cmd data get entity ").skip(1).map(|said| {
                said.lines()
                    .take_while(|line| !line.starts_with("> "))
                    .find_map(|line| match line.strip_prefix("R ")? {
                        "false 0" => Some(None),
                        found => Some(Some(found.strip_prefix("true ")?.parse::<i32>().ok()?)),
                    })
                    .unwrap_or_else(|| bad("a ghast without an answer"))
            });
            match heights.collect::<Vec<_>>()[..] {
                [Some(height), end] => (f64::from(height) / 1000., end.is_none()),
                _ => bad("a ghast that wasn't measured"),
            }
        })
        .collect();
    let plots = recorded(&text);
    // Whatever comes before the first plot has a place of its own.
    let plots = &plots[plots.len() - theirs.len()..];
    if plots.len() < 128 {
        bad("too few flights");
    }
    let whole = |plot: &Vec<Step>| {
        let steps = plot.iter().filter_map(|step| match step.line {
            line if line.starts_with("cmd data get entity ") => Some("measure"),
            line => line.starts_with("tick ").then_some(line),
        });
        steps.eq(["tick 30", "measure", "tick 270", "measure"])
    };
    if !plots.iter().all(whole) {
        bad("a flight cut short");
    }
    let mut replay = Replay::new();
    replay.game.rng = crate::rng::Rng::seeded(47281);
    let stepped = |rows: &[(usize, String)]| {
        rows.iter()
            .any(|(_, row)| in_earshot(row) && gist(row) == "step ghast -")
    };
    let fly = |(plot, (theirs, gone)): (&Vec<Step>, (f64, bool))| {
        let mut ghast = None;
        let mut flight = Flight {
            heights: (theirs, None),
            gone: (gone, false),
            stepped: (false, false),
        };
        for step in plot {
            if step.line.starts_with("cmd data get entity ") {
                let entities = &replay.game.entities;
                let slot = ghast.and_then(|id| entities.by_id(id));
                // A dead one is on its way out.
                let alive = slot
                    .map(|slot| entities.mob(slot))
                    .filter(|mob| mob.health > 0.);
                flight.gone.1 = alive.is_none();
                flight.heights.1 = flight.heights.1.or(alive.map(|mob| mob.pos[1]));
                if !to_the_end {
                    break;
                }
                continue;
            }
            replay.said.clear();
            replay.step(step.line);
            flight.stepped.0 |= stepped(&step.rows);
            flight.stepped.1 |= stepped(&replay.said);
            if step.line.starts_with("put ghast ") {
                ghast = replay.newest();
            }
        }
        flight
    };
    Some(plots.iter().zip(theirs).map(fly).collect())
}

/// Over open ground, a ghast that sees nobody is as likely to climb here as in vanilla.
#[test]
fn free_ghasts_fly_as_high_as_vanillas() {
    let Some(flights) = ghast_flights(false) else {
        return;
    };
    let summary = |heights: Vec<f64>| {
        let n = heights.len() as f64;
        let mean = heights.iter().sum::<f64>() / n;
        let variance = heights.iter().map(|y| (y - mean).powi(2)).sum::<f64>() / (n - 1.);
        (mean, variance / n)
    };
    // A plain failure here would pass for the known one.
    let ours = flights.iter().map(|flight| {
        let missing = || crate::checks::incomplete_recording("one of our ghasts vanished");
        flight.heights.1.unwrap_or_else(missing)
    });
    let (ours, a) = summary(ours.collect());
    let (theirs, b) = summary(flights.iter().map(|flight| flight.heights.0).collect());
    eprintln!("mean height: vanilla {theirs:.2}, ours {ours:.2}");
    assert!((ours - theirs).abs() <= 4. * (a + b).sqrt());
}

/// About one flight in 200 touches the floor, so a recording can well hold none.
/// `event-rates` has ghasts that always do.
#[test]
fn free_ghasts_step_on_the_floor_as_rarely_as_vanillas() {
    let Some(flights) = ghast_flights(true) else {
        return;
    };
    let missing = flights.iter().filter(|flight| flight.heights.1.is_none());
    assert_eq!(missing.count(), 0, "ghasts vanished before 30 ticks");
    let n = flights.len();
    let compare = |what: &str, seen: fn(&Flight) -> (bool, bool)| {
        let theirs = flights.iter().filter(|flight| seen(flight).0).count();
        let ours = flights.iter().filter(|flight| seen(flight).1).count();
        eprintln!("{what}: vanilla {theirs}/{n}, ours {ours}/{n}");
        let pooled = (theirs + ours) as f64 / (2 * n) as f64;
        let variance = (2 * n) as f64 * pooled * (1. - pooled);
        let close = ours.abs_diff(theirs) as f64 <= 4. * variance.sqrt();
        assert!(close, "{what}: vanilla {theirs}/{n}, ours {ours}/{n}");
    };
    // A ghast can die or despawn on its way, though few do.
    compare("gone", |flight| flight.gone);
    compare("steps", |flight| flight.stepped);
}

#[test]
fn powder_snow_cushions_a_vertical_fall_even_on_the_landing_tick() {
    let mut replay = Replay::new();
    replay.step("cmd setblock 8 80 8 powder_snow");
    replay.step("cmd summon pig 8.5 91 8.5 {attributes:[{id:movement_speed,base:0}]}");
    let slot = replay
        .game
        .entities
        .by_id(replay.newest().unwrap())
        .unwrap();
    replay.step("tick 30");
    let pig = replay.game.entities.mob(slot);
    assert_eq!(pig.health, 10.);
    assert_eq!(pig.pos[1], 80.);
    replay.step("cmd setblock 8 79 8 air");
    replay.step("tick 1");
    let pig = replay.game.entities.mob(slot);
    assert!(
        (pig.pos[1] - 79.88239999771118).abs() < 1e-7,
        "{:?}",
        pig.pos
    );
}

#[test]
fn bamboo_rays_shift_by_column_and_icicles_stay_centred() {
    let mut replay = Replay::new();
    for (block, x, collision, outline) in [
        ("bamboo", 5, 0b001, 0b011),
        ("bamboo", 6, 0b100, 0b100),
        ("bamboo", 8, 0b100, 0b110),
        ("bamboo_sapling", 5, 0, 0b011),
        ("bamboo_sapling", 6, 0, 0b110),
        ("icicle", 5, 0b010, 0b010),
        ("icicle", 6, 0b010, 0b010),
        ("icicle", 8, 0b010, 0b010),
    ] {
        let pos = BlockPos { x, ..AT };
        replay.put(pos, probe_block(block));
        for (bit, dx) in [(1, 0.3), (2, 0.5), (4, 0.7)] {
            let x = f64::from(x) + dx;
            let ray = crate::game::ray::Ray::between([x, 80.5, 6.5], [x, 80.5, 10.5]);
            let world = &replay.game.world;
            assert_eq!(
                ray.collision(world).is_some(),
                collision & bit != 0,
                "{block} at {x}"
            );
            assert_eq!(
                ray.target(world, false).is_some(),
                outline & bit != 0,
                "{block} at {x}"
            );
        }
    }
}

#[test]
fn burning_shots_respect_the_rules_of_each_block() {
    let mut replay = Replay::new();
    for (shot, source) in [
        ("arrow", "survival"),
        ("arrow", "adventure"),
        ("arrow", "skeleton"),
        ("arrow", "dispenser"),
        ("small_fireball", "blaze"),
        ("small_fireball", "dispenser"),
    ] {
        for griefing in [true, false] {
            replay.step("plot");
            replay.step(&format!("cmd gamerule mob_griefing {griefing}"));
            let mob = matches!(source, "skeleton" | "blaze");
            let owner = if mob {
                replay.step(&format!("cmd summon {source} 1.5 80 2.5 {{NoAI:1b}}"));
                let entities = &replay.game.entities;
                entities
                    .identity(entities.by_id(replay.newest().unwrap()).unwrap())
                    .1
            } else if source == "dispenser" {
                0
            } else {
                replay.step(&format!("cmd gamemode {source} Alice"));
                replay.game.players[0].uuid.as_u128()
            };
            let [a, b, c, d] = crate::world::scoreboard::uuid_words(Uuid::from_u128(owner));
            let fire = if shot == "arrow" { "Fire:200s," } else { "" };
            let interacts = !mob || griefing;
            let melted = if shot == "arrow" { "air" } else { "fire" };
            let cases = [
                ("powder_snow", melted, griefing),
                (
                    "water_cauldron[level=3]",
                    "water_cauldron[level=2]",
                    interacts,
                ),
                (
                    "powder_snow_cauldron[level=3]",
                    "water_cauldron[level=2]",
                    interacts,
                ),
                ("candle", "candle[lit=true]", true),
                ("candle_cake", "candle_cake[lit=true]", true),
                ("campfire[lit=false]", "campfire[lit=true]", interacts),
                ("tnt", "air", interacts && source != "adventure"),
            ];
            let columns = [2, 4, 6, 8, 10, 12, 14];
            for (x, (start, _, _)) in columns.into_iter().zip(cases) {
                replay.step(&format!("cmd setblock {x} 80 8 {start}"));
                replay.step(&format!("cmd summon {shot} {x}.5 82.2 8.5 {{{fire}Owner:[I;{a},{b},{c},{d}],NoGravity:1b,Motion:[0d,-1d,0d]}}"));
            }
            replay.step("tick 4");
            for (x, (start, end, changes)) in columns.into_iter().zip(cases) {
                assert_eq!(
                    replay.game.world.block(BlockPos { x, ..AT }),
                    probe_block(if changes { end } else { start }),
                    "{shot} from {source}, mob_griefing {griefing}, {start}"
                );
            }
        }
    }
}

#[test]
fn ravager_speed_reaches_viewers_on_movement_updates() {
    use glowberry_protocol::{Clientbound, Reader, encode};
    let mut replay = Replay::new();
    replay.step("cmd summon ravager 8.5 85 8.5 {NoAI:1b}");
    replay.step("cmd attribute @e[type=ravager,limit=1] movement_speed base set 0");
    let id = replay.newest().unwrap();
    let mut sent = Vec::new();
    for tick in 1..=8 {
        replay.game_tick();
        while let Ok(packet) = replay.packets[1].try_recv() {
            let mut reader = Reader::new(&packet);
            if reader.varint().unwrap() == play::UpdateAttributes::ID
                && reader.varint().unwrap() == id
            {
                sent.push((tick, packet));
            }
        }
    }
    let expected = [
        (1, 0.03),
        (4, 0.10317000000000001),
        (7, 0.15651093000000002),
    ]
    .map(|(tick, base)| {
        (
            tick,
            encode(&play::UpdateAttributes {
                entity_id: id,
                attributes: &[(glowberry_data::attribute::MOVEMENT_SPEED.into(), base, &[])],
            }),
        )
    });
    assert_eq!(sent, expected);
}

#[test]
fn first_arrow_tick_through_a_gateway() {
    let mut replay = Replay::new();
    for (data, at) in [
        ("", "8.5000,80.5000,7.8000"),
        (
            "{exit_portal:[I;4,80,4],ExactTeleport:1b}",
            "4.5000,80.0000,4.5000",
        ),
    ] {
        replay.step("plot");
        replay.step("Bob at 0.5 80 0.5");
        replay.step("Alice at 0.5 80 0.5");
        replay.step(&format!("cmd setblock 8 80 8 end_gateway{data}"));
        replay.step("cmd summon arrow 8.5 80.5 6.8 {NoGravity:1b,Motion:[0d,0d,1d]}");
        replay.said.clear();
        replay.step("tick 4");
        assert_eq!(replay.said, [(1, format!("projectile_shoot {at} - -"))]);
    }
}

#[test]
fn a_falling_pig_counts_vertical_travel_only_once_its_feet_reach_powder() {
    let mut replay = Replay::new();
    for (speed, height, first) in [
        (0.6, 81.2, 4),
        (0.605, 81.2, 3),
        (0.65, 81.23364, 3),
        (0.65, 81.23365, 4),
    ] {
        replay.step("plot");
        replay.step("Bob at 0.5 80 0.5");
        replay.step("Alice at 0.5 80 0.5");
        replay.step("cmd fill 5 80 8 11 80 8 powder_snow");
        replay.step(&format!(
            "put pig{{Motion:[{speed},0.0,0.0]}} 5.5 {height} 8.5"
        ));
        replay.step("cmd attribute @e[type=!player,limit=1] movement_speed base set 0");
        replay.said.clear();
        replay.step("tick 5");
        let step = replay.said.iter().find(|(_, row)| row.starts_with("step "));
        assert_eq!(
            step.map(|(tick, _)| *tick),
            Some(first),
            "{speed} at {height}"
        );
    }
}
