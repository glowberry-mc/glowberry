//! Armour stands against the recordings of `tools/mob-probe/stands`.
mod boarding;
mod contacts;
mod hazards;
mod placement;
use std::collections::BTreeMap;

use super::*;
use crate::{
    entity::{ITEMS, Slot, saved::StoredEntity, stand::Flags},
    game::commands::{console, probe_block, probe_stack, probe_tag},
    inventory::HOTBAR,
    world::Traced,
};
use glowberry_data::packets::play::clientbound;
use glowberry_data::{DamageKind, StaticRegistry};
use glowberry_nbt::{Compound, Tag};
use glowberry_protocol::{
    Reader,
    item::StackCodec,
    packets::block::{BlockHit, DIRECTIONS_3D},
};

/// What one client knows about a stand.
#[derive(Clone, Debug, Default, PartialEq)]
struct Seen {
    data: BTreeMap<u8, String>,
    gear: BTreeMap<u8, String>,
    velocity: [i64; 3],
}

impl Seen {
    fn new() -> Self {
        let plain = [
            (0, "0000"),
            (1, "01ac02"),
            (2, "0600"),
            (3, "0800"),
            (4, "0800"),
            (5, "0800"),
            (7, "0100"),
            (10, "1100"),
            (11, "0800"),
            (15, "0000"),
        ];
        Self {
            data: plain.map(|(slot, value)| (slot, value.into())).into(),
            ..Self::default()
        }
    }

    fn data(&mut self, bytes: &[u8]) {
        for (slot, value) in metadata(bytes) {
            // A stand never sleeps, though vanilla passes the place on.
            if ![6, 14].contains(&slot) {
                self.data.insert(slot, hex(value));
            }
        }
    }

    fn gear(&mut self, bytes: &[u8]) {
        let mut reader = Reader::new(bytes);
        loop {
            let slot = reader.u8().unwrap();
            let at = bytes.len() - reader.remaining();
            ItemStack::decode_optional(&mut reader, StackCodec::Trusted).unwrap();
            let stack = &bytes[at..bytes.len() - reader.remaining()];
            if stack == [0] {
                self.gear.remove(&(slot & 127));
            } else {
                self.gear.insert(slot & 127, unordered(stack));
            }
            if slot & 128 == 0 {
                break;
            }
        }
    }
}

/// The slots of a metadata packet, each with its serializer and value.
pub(super) fn metadata(bytes: &[u8]) -> Vec<(u8, &[u8])> {
    let mut fields = Vec::new();
    let mut reader = Reader::new(bytes);
    loop {
        let slot = reader.u8().unwrap();
        if slot == 255 {
            break;
        }
        let rest = &bytes[bytes.len() - reader.remaining()..];
        match reader.varint().unwrap() {
            0 | 8 => drop(reader.u8().unwrap()),
            1 | 20 => drop(reader.varint().unwrap()),
            3 => drop(reader.f32().unwrap()),
            6 => {
                if reader.bool().unwrap() {
                    let mut left = &bytes[bytes.len() - reader.remaining()..];
                    let before = left.len();
                    glowberry_nbt::read_network_slice(
                        &mut left,
                        glowberry_nbt::Limits::unlimited(),
                    )
                    .unwrap();
                    reader.bytes(before - left.len()).unwrap();
                }
            }
            9 => drop(reader.bytes(12).unwrap()),
            10 => drop(reader.bytes(8).unwrap()),
            41 => {
                // A profile: whole or in part, then its skin.
                if reader.bool().unwrap() {
                    reader.bytes(16).unwrap();
                    reader.string(16).unwrap();
                } else {
                    if reader.bool().unwrap() {
                        reader.string(16).unwrap();
                    }
                    if reader.bool().unwrap() {
                        reader.bytes(16).unwrap();
                    }
                }
                for _ in 0..reader.varint().unwrap() {
                    reader.string(64).unwrap();
                    reader.string(32_767).unwrap();
                    if reader.bool().unwrap() {
                        reader.string(1024).unwrap();
                    }
                }
                for _ in 0..3 {
                    if reader.bool().unwrap() {
                        reader.string(32_767).unwrap();
                    }
                }
                if reader.bool().unwrap() {
                    reader.bool().unwrap();
                }
            }
            42 => drop(reader.varint().unwrap()),
            11 => {
                if reader.bool().unwrap() {
                    reader.bytes(8).unwrap();
                }
            }
            17 => {
                for _ in 0..reader.varint().unwrap() {
                    // Only the usual swirl has a colour.
                    if reader.varint().unwrap() == glowberry_data::EFFECT_PARTICLE {
                        reader.bytes(4).unwrap();
                    }
                }
            }
            other => panic!("metadata serializer {other} in {}", hex(bytes)),
        }
        let value = &rest[..rest.len() - reader.remaining()];
        fields.push((slot, value));
    }
    fields
}

pub(super) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Vanilla sends components and their keys in the order of a hash map.
pub(super) fn unordered(stack: &[u8]) -> String {
    let mut bytes = stack.to_vec();
    bytes.sort_unstable();
    hex(&bytes)
}

pub(super) fn vector(text: &str) -> [f64; 3] {
    let mut parts = text.split(',').map(|n| n.parse().unwrap());
    std::array::from_fn(|_| parts.next().unwrap())
}

/// Clients get velocities packed into fifteen bits an axis at best.
pub(super) fn rough(velocity: [f64; 3]) -> [i64; 3] {
    velocity.map(|v| (v * 5_000.0).round() as i64)
}

pub(super) fn wire(stack: &ItemStack) -> String {
    if stack.is_empty() {
        return "-".into();
    }
    let mut out = Vec::new();
    stack.encode_optional(&mut out, StackCodec::Trusted);
    unordered(&out)
}

struct Client {
    name: &'static str,
    packets: OutboundReceiver,
    seen: BTreeMap<i32, Seen>,
}

struct Replay {
    boarding: Option<boarding::Trace>,
    _dir: TestWorld,
    game: Game,
    clients: Vec<Client>,
    /// Vanilla's label for each entity with our id.
    ids: BTreeMap<u32, i32>,
    /// What each client should know, by label.
    known: BTreeMap<(String, u32), Seen>,
    tick: usize,
    said: Vec<String>,
    sounds: Option<Vec<String>>,
    states: Vec<(usize, i32, Compound)>,
    faults: Vec<String>,
}

fn label(word: &str) -> Option<u32> {
    word.strip_prefix('e')?.parse().ok()
}

impl Replay {
    fn new() -> Self {
        let dir =
            TestWorld(std::env::temp_dir().join(format!("glowberry-stands-{}", Uuid::new_v4())));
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
        let mut replay = Self {
            boarding: None,
            _dir: dir,
            game,
            clients: Vec::new(),
            ids: BTreeMap::new(),
            known: BTreeMap::new(),
            tick: 0,
            said: Vec::new(),
            sounds: None,
            states: Vec::new(),
            faults: Vec::new(),
        };
        replay.join("Alice");
        replay.join("Bob");
        for x in -1..=1 {
            for z in -1..=1 {
                entity_chunks::tests::load(&mut replay.game, ChunkPos { x, z });
            }
        }
        replay
    }

    fn join(&mut self, name: &'static str) {
        let packets = join_reader(&mut self.game, self.clients.len() as ConnId + 1, name);
        let player = self.game.players.last_mut().unwrap();
        player.position = [8.5, 80.0, 5.5];
        player.awaiting_teleport = None;
        player.game_mode = GameMode::Survival;
        self.clients.push(Client {
            name,
            packets,
            seen: BTreeMap::new(),
        });
    }

    fn stands(&self) -> Vec<Slot> {
        let mut slots: Vec<_> = self
            .game
            .entities
            .stand_slots()
            .filter(|&slot| !self.game.entities.removed(slot))
            .collect();
        slots.sort_by_key(|&slot| self.game.entities.stand(slot).id);
        slots
    }

    fn states(&mut self) {
        for slot in self.stands() {
            let stand = self.game.entities.stand(slot).clone();
            let id = stand.id;
            let mut nbt = StoredEntity::Stand(stand).into_nbt().unwrap();
            nbt.remove("id");
            nbt.remove("UUID");
            self.states.push((self.tick, id, nbt));
        }
    }

    fn game_tick(&mut self) {
        self.tick += 1;
        for x in -1..=1 {
            for z in -1..=1 {
                for player in &mut self.game.players {
                    player.chunks.sent.insert(ChunkPos { x, z });
                    player.awaiting_teleport = None;
                }
            }
        }
        self.game.tick();
        self.listen();
    }

    /// Writes down what the clients and the listeners heard, the way the
    /// probe does.
    fn listen(&mut self) {
        self.game.send_block_changes();
        for traced in self
            .game
            .world
            .trace
            .replace(Vec::new())
            .into_iter()
            .flatten()
        {
            let Traced::Heard(event, pos) = traced else {
                continue;
            };
            let cell = pos[1].floor() as i32 >> 4;
            let centre = [8.5, f64::from(cell * 16) + 0.5, 8.5];
            let near = pos
                .iter()
                .zip(centre)
                .map(|(a, b)| (a - b).powi(2))
                .sum::<f64>()
                <= 64.0;
            // A player who is hurt or takes a step.
            let player = name_of(event) != "entity_place"
                && self.game.players.iter().any(|p| p.position == pos);
            if near && !player && matches!(cell, 5 | 6) {
                let name = name_of(event);
                let [x, y, z] = pos;
                self.said
                    .push(format!("V {} {name} {x:.5},{y:.5},{z:.5}", self.tick));
            }
        }
        for client in &mut self.clients {
            let who = format!("{} {}", client.name, self.tick);
            while let Ok(packet) = client.packets.try_recv() {
                if let Some(trace) = &mut self.boarding {
                    trace.observe(&who, &packet);
                }
                let mut reader = Reader::new(&packet);
                let kind = reader.varint().unwrap();
                if let Some(sounds) = &mut self.sounds
                    && matches!(kind, clientbound::SOUND | clientbound::SOUND_ENTITY)
                {
                    let mut sound = Reader::new(&packet);
                    sound.varint().unwrap();
                    let id = sound.varint().unwrap();
                    let name = StaticRegistry::get("minecraft:sound_event")
                        .unwrap()
                        .entries[id as usize - 1]
                        .trim_start_matches("minecraft:");
                    let packet = if kind == clientbound::SOUND {
                        "sound"
                    } else {
                        "voice"
                    };
                    sounds.push(format!("{} {packet} {name}", client.name));
                }
                let body = reader.bytes(reader.remaining()).unwrap();
                let mut reader = Reader::new(body);
                match kind {
                    clientbound::ADD_ENTITY => {
                        let id = reader.varint().unwrap();
                        reader.uuid().unwrap();
                        let ty = reader.varint().unwrap();
                        if ty == i32::from(stand_type()) {
                            client.seen.insert(id, Seen::new());
                            self.said.push(format!("{who} add {id}"));
                        }
                    }
                    clientbound::REMOVE_ENTITIES => {
                        for _ in 0..reader.varint().unwrap() {
                            let id = reader.varint().unwrap();
                            if client.seen.contains_key(&id) {
                                self.said.push(format!("{who} remove {id}"));
                            }
                        }
                    }
                    clientbound::SET_ENTITY_DATA | clientbound::SET_EQUIPMENT => {
                        let id = reader.varint().unwrap();
                        if let Some(seen) = client.seen.get_mut(&id) {
                            let rest = reader.bytes(reader.remaining()).unwrap();
                            if kind == clientbound::SET_EQUIPMENT {
                                seen.gear(rest);
                            } else {
                                seen.data(rest);
                            }
                        }
                    }
                    clientbound::SET_ENTITY_MOTION => {
                        let id = reader.varint().unwrap();
                        if let Some(seen) = client.seen.get_mut(&id) {
                            seen.velocity = rough(reader.packed_vector().unwrap());
                        }
                    }
                    clientbound::ENTITY_EVENT => {
                        let id = i32::from_be_bytes(reader.bytes(4).unwrap().try_into().unwrap());
                        if client.seen.contains_key(&id) {
                            let event = reader.u8().unwrap();
                            self.said.push(format!("{who} event {id} {event}"));
                        }
                    }
                    clientbound::SOUND => {
                        if let Some(sound) = sound(&body[..body.len() - 8]) {
                            self.said.push(format!("{who} sound {sound}"));
                        }
                    }
                    clientbound::LEVEL_PARTICLES => {
                        if let Some(burst) = burst(body) {
                            self.said.push(format!("{who} particles {burst}"));
                        }
                    }
                    clientbound::LEVEL_EVENT if clicks(body) => {
                        self.said.push(format!("{who} level {}", hex(body)));
                    }
                    _ => {}
                }
            }
        }
    }

    fn entity(&self, name: &str) -> i32 {
        if let Some(label) = label(name) {
            return self.ids[&label];
        }
        self.game
            .entities
            .all_slots()
            .filter(|slot| slot.pool() != ITEMS && !self.game.entities.removed(*slot))
            .map(|slot| self.game.entities.identity(slot).0)
            .max()
            .unwrap()
    }

    fn step(&mut self, line: &str) {
        self.tick = 0;
        let words: Vec<_> = line.split(' ').collect();
        let number = |at: usize| words[at].parse::<f64>().unwrap();
        match words[0] {
            "plot" => {
                for player in 0..self.game.players.len() {
                    self.game.dismount(player);
                    self.game.set_game_mode(player, GameMode::Survival);
                    let player = &mut self.game.players[player];
                    player.sneaking = false;
                    [player.yaw, player.pitch] = [0.0; 2];
                    player.position = [8.5, 80.0, 5.5];
                    for slot in 0..46 {
                        player.inventory.set_slot(slot, ItemStack::EMPTY);
                    }
                }
                // A bolt's later flashes would light the next plot.
                self.game.bolts.clear();
                // Discard the previous plot. Killing its slimes would leave their children here.
                self.game.entities.remove_where(|_, _| true);
                self.command("fill 0 78 0 15 90 15 air");
                self.command("fill 0 79 0 15 79 15 stone");
                self.game_tick();
                self.game_tick();
                self.ids.clear();
                self.known.clear();
                self.said.clear();
                self.game.world.trace = Some(Vec::new());
                self.tick = 0;
            }
            "leave" => {
                let name = words.get(1).copied().unwrap_or("Bob");
                let i = self.clients.iter().position(|c| c.name == name).unwrap();
                self.game.leave(self.game.players[i].conn, None);
                self.clients.remove(i);
                self.known.retain(|(who, _), _| who != name);
            }
            "join" => self.join("Bob"),
            "cmd" => self.command(&line[4..]),
            "drop" => {
                let pair: Vec<_> = self.game.entities.mob_slots().collect();
                assert_eq!(pair.len(), 2);
                for (slot, x) in pair.into_iter().zip([7.5, 9.5]) {
                    let mob = self.game.entities.mob_mut(slot);
                    mob.set_attribute("minecraft:movement_speed", 0.);
                    mob.pos[0] = x;
                }
            }
            "tick" => (0..number(1) as usize).for_each(|_| self.game_tick()),
            "trace" => {
                for _ in 0..number(1) as usize {
                    self.game_tick();
                    self.states();
                }
            }
            who => {
                let index = self
                    .clients
                    .iter()
                    .position(|client| client.name == who)
                    .unwrap();
                let off = words.last() == Some(&"off");
                let hand = if off { Hand::Off } else { Hand::Main };
                match words[1] {
                    "at" => {
                        let player = &mut self.game.players[index];
                        player.position = [number(2), number(3), number(4)];
                        if words.len() > 5 {
                            player.yaw = number(5) as f32;
                            player.pitch = number(6) as f32;
                        }
                    }
                    "sneak" => self.game.players[index].sneaking = words[2] == "true",
                    "input" => {
                        let input = glowberry_protocol::packets::block::PlayerInput(
                            if words[2] == "sneak" { 32 } else { 0 },
                        );
                        self.packet(index, play::Serverbound::PlayerInput(input));
                    }
                    "use" => {
                        let face = DIRECTIONS_3D
                            .into_iter()
                            .find(|face| format!("{face:?}").eq_ignore_ascii_case(words[5]))
                            .unwrap();
                        self.packet(
                            index,
                            play::Serverbound::UseItemOn(UseItemOn {
                                hand,
                                sequence: 1,
                                hit: BlockHit {
                                    pos: BlockPos::new(
                                        number(2) as i32,
                                        number(3) as i32,
                                        number(4) as i32,
                                    ),
                                    face,
                                    cursor: [6, 7, 8].map(|at| number(at) as f32),
                                    inside: false,
                                    world_border: false,
                                },
                            }),
                        );
                    }
                    "tap" => {
                        let entity_id = self.entity(words[2]);
                        self.packet(
                            index,
                            play::Serverbound::Interact {
                                entity_id,
                                hand,
                                location: [3, 4, 5].map(number),
                                secondary: false,
                            },
                        );
                    }
                    "hit" => {
                        let id = self.entity(words[2]);
                        self.packet(index, play::Serverbound::Attack(id));
                    }
                    other => panic!("{other}"),
                }
            }
        }
        if words[0] != "join" {
            self.pair();
        }
        self.listen();
        self.states();
    }

    /// Vanilla takes entities away and shows new ones between ticks.
    fn pair(&mut self) {
        self.game.sweep_entities();
        for slot in self.stands() {
            let stand = self.game.entities.stand(slot);
            for player in &mut self.game.players {
                if player.tracking.insert(stand.id) {
                    for packet in crate::game::stands::pairing(stand) {
                        player.send_bytes(packet);
                    }
                }
            }
        }
    }

    fn packet(&mut self, index: usize, packet: play::Serverbound) {
        self.game.handle_packet(index, packet);
    }

    /// Runs a command, or does by hand what vanilla's would if Glowberry
    /// doesn't have it.
    fn command(&mut self, line: &str) {
        let words: Vec<_> = if line.starts_with("setblock ") {
            line.splitn(5, ' ').collect()
        } else {
            line.splitn(6, ' ').collect()
        };
        match words[..] {
            ["item", "replace", "entity", who, slot, rest] => {
                let stack = match rest.strip_prefix("with ").unwrap() {
                    // No such item, so vanilla refused the command.
                    "glider" => return,
                    "air" => ItemStack::EMPTY,
                    text => {
                        let mut text = text.to_owned();
                        for name in ["knockback", "fire_aspect", "binding_curse"] {
                            text = text
                                .replace(&format!("{name}:"), &format!("\"minecraft:{name}\":"));
                        }
                        probe_stack(&text)
                    }
                };
                let index = match who {
                    "Alice" => 0,
                    "Bob" => 1,
                    _ => {
                        let slot = match slot {
                            "weapon.mainhand" => 0,
                            "weapon.offhand" => 1,
                            "armor.head" => 5,
                            _ => return,
                        };
                        for stand in self.stands() {
                            self.game.dress_stand(stand, slot, stack.clone());
                        }
                        return;
                    }
                };
                let slot = match slot {
                    "weapon.mainhand" => HOTBAR.start,
                    "weapon.offhand" => 45,
                    other => panic!("{other}"),
                };
                self.game.players[index].inventory.set_slot(slot, stack);
            }
            [
                "data",
                action @ ("merge" | "remove" | "modify"),
                "entity",
                _,
                ..,
            ] => {
                let rest = line.splitn(5, ' ').nth(4).unwrap();
                for slot in self.stands() {
                    self.edit(slot, |nbt| match action {
                        "merge" => merge(nbt, probe_tag(rest)),
                        "remove" => drop(nbt.remove(rest)),
                        _ => {
                            let mut pose = nbt.compound("Pose").unwrap().clone();
                            let mut turn = pose.list("Head").unwrap().to_vec();
                            turn[0] = Tag::Float(45.0);
                            pose.insert("Head", turn);
                            nbt.insert("Pose", pose);
                        }
                    });
                }
            }
            ["data", "merge", "block", ..] => {
                let pos = BlockPos::new(8, 80, 8);
                let data = line.splitn(7, ' ').nth(6).unwrap();
                let entity = self.game.world.block_entity(pos).unwrap();
                let mut nbt = entity.data.save_nbt(pos, self.game.world.game_time());
                merge(&mut nbt, probe_tag(data));
                self.game
                    .world
                    .set_block_entity(pos, BlockEntityData::from_nbt(Box::new(nbt)));
            }
            ["damage", ..] => {
                let words: Vec<_> = line.split(' ').collect();
                let kind = DamageKind::named(words[3]).unwrap();
                let source = if words.len() > 4 {
                    let player = &self.game.players[0];
                    crate::game::projectiles::HitSource::melee(Some((
                        player.entity_id,
                        player.position,
                    )))
                } else {
                    Default::default()
                };
                let amount = words[2].parse().unwrap();
                for slot in self.stands() {
                    self.game.damage_stand(slot, amount, kind, source);
                }
            }
            ["tp" | "rotate", _, ..] => {
                let numbers: Vec<f64> = line
                    .split(' ')
                    .skip(2)
                    .map(|n| n.parse().unwrap())
                    .collect();
                let turn = numbers.len() == 2;
                for slot in self.stands() {
                    let stand = self.game.entities.stand_mut(slot);
                    let before = stand.pos;
                    if !turn {
                        stand.pos = [numbers[0], numbers[1], numbers[2]];
                        stand.vel = [0.0; 3];
                        stand.set(Flags::GROUNDED, true);
                        stand.set(Flags::BOOTS_CHANGED, true);
                    }
                    if let Some([yaw, pitch]) = numbers.get(if turn { 0..2 } else { 3..5 }) {
                        [stand.yaw, stand.pitch] = [*yaw as f32, *pitch as f32];
                    }
                    stand.wake();
                    self.game.entities.refile(slot, before);
                }
            }
            ["attribute", _, "scale", "base", "set", value] => {
                let value: f64 = value.parse().unwrap();
                for slot in self.stands() {
                    self.edit(slot, |nbt| {
                        let row = Compound::new()
                            .with("id", "minecraft:scale")
                            .with("base", value);
                        nbt.insert("attributes", vec![Tag::compound(row)]);
                    });
                }
            }
            ["enchant", ..] | ["attribute", ..] => {}
            _ => console(&mut self.game, line),
        }
    }

    /// Sends a stand through its saved form.
    fn edit(&mut self, slot: Slot, change: impl FnOnce(&mut Compound)) {
        let before = self.game.entities.stand(slot).clone();
        let mut nbt = StoredEntity::Stand(before.clone()).into_nbt().unwrap();
        let pose = nbt.get("Pose").cloned();
        change(&mut nbt);
        // Vanilla keeps the pose when an edit takes the whole of it out.
        if let (Some(pose), None) = (pose, nbt.get("Pose")) {
            nbt.insert("Pose", pose);
        }
        let read = StoredEntity::read_counting(
            nbt,
            self.game.world.mob_registry(),
            &mut Default::default(),
        );
        let Some(StoredEntity::Stand(mut stand)) = read.ok() else {
            panic!("the stand did not survive");
        };
        stand.id = before.id;
        stand.vehicle = before.vehicle;
        stand.ticks = before.ticks;
        stand.tracking_phase = before.tracking_phase;
        stand.hit_tick = before.hit_tick;
        stand.sent_pos = before.sent_pos;
        stand.sent_vel = before.sent_vel;
        stand.sent_angles = before.sent_angles;
        for flag in [Flags::SENT_GROUNDED, Flags::WET] {
            stand.set(flag, before.is(flag));
        }
        let (old, new) = (before.pos, crate::game::stands::pairing(&stand));
        for slot in 0..crate::entity::stand::SLOTS.len() {
            if stand.worn(slot).is_empty() && !before.worn(slot).is_empty() {
                self.game.broadcast_entity(
                    stand.id,
                    encode(&play::SetEquipment {
                        entity_id: stand.id,
                        slots: &[(slot as u8, ItemStack::EMPTY)],
                    }),
                );
            }
        }
        for seen in self
            .clients
            .iter_mut()
            .filter_map(|c| c.seen.get_mut(&stand.id))
        {
            seen.data = Seen::new().data;
        }
        for packet in new.into_iter().skip(1) {
            self.game.broadcast_entity(stand.id, packet);
        }
        *self.game.entities.stand_mut(slot) = stand;
        self.game.entities.refile(slot, old);
    }

    /// Compares a step's outcome with what vanilla's was.
    fn check(&mut self, file: &str, plot: &str, step: &str, lines: &[&str]) {
        let at = format!("{file} [{plot}] {step}");
        // Entities are labelled in the order they appear, which is id order.
        let mut fresh: Vec<_> = lines
            .iter()
            .filter_map(|line| {
                let words: Vec<_> = line.split(' ').take(4).collect();
                let stand = match words[..] {
                    ["E", _, name, "armor_stand"] | [_, _, "add", name] => {
                        { words[0] == "E" || line.contains(" armor_stand ") }.then_some(name)
                    }
                    _ => None,
                };
                stand.and_then(label)
            })
            .filter(|label| !self.ids.contains_key(label))
            .collect();
        fresh.sort_unstable();
        fresh.dedup();
        let taken: Vec<_> = self.ids.values().copied().collect();
        let mut ours: Vec<_> = self
            .states
            .iter()
            .map(|state| state.1)
            .chain(self.said.iter().filter_map(|line| {
                let (_, id) = line.split_once(" add ")?;
                id.parse().ok()
            }))
            .filter(|id| !taken.contains(id))
            .collect();
        ours.sort_unstable();
        ours.dedup();
        if ours.len() != fresh.len() {
            self.faults.push(format!(
                "{at}: {} new stands, not {}",
                ours.len(),
                fresh.len()
            ));
        }
        self.ids.extend(fresh.into_iter().zip(ours));
        self.check_states(&at, lines);
        self.check_packets(&at, lines);
    }

    fn check_states(&mut self, at: &str, lines: &[&str]) {
        let mut wanted: BTreeMap<(usize, u32), Option<Compound>> = BTreeMap::new();
        for line in lines.iter().filter(|line| line.starts_with("E ")) {
            let mut words = line.splitn(5, ' ').skip(1);
            let tick: usize = words.next().unwrap().parse().unwrap();
            let name = label(words.next().unwrap()).unwrap();
            match words.next().unwrap() {
                "armor_stand" => {
                    wanted.insert((tick, name), Some(probe_tag(words.next().unwrap())));
                }
                "gone" if self.ids.contains_key(&name) => {
                    wanted.insert((tick, name), None);
                }
                _ => {}
            }
        }
        for ((tick, name), state) in wanted {
            let Some(id) = self.ids.get(&name) else {
                continue;
            };
            let ours = self
                .states
                .iter()
                .find(|state| state.0 == tick && state.1 == *id)
                .map(|state| &state.2);
            match (state, ours) {
                (None, None) => {}
                (Some(theirs), Some(ours)) => {
                    let mut differ = Vec::new();
                    compare("", &theirs, ours, &mut differ);
                    if !differ.is_empty() {
                        self.faults
                            .push(format!("{at} @{tick} e{name}: {}", differ.join("; ")));
                    }
                }
                (theirs, _) => self.faults.push(format!(
                    "{at} @{tick} e{name}: {}",
                    if theirs.is_some() {
                        "missing"
                    } else {
                        "still there"
                    }
                )),
            }
        }
    }

    fn check_packets(&mut self, at: &str, lines: &[&str]) {
        let named = |name: &str| label(name).and_then(|label| self.ids.get(&label));
        let mut wanted = Vec::new();
        let mut others = Vec::new();
        for line in lines {
            let line = line.split(" # ").next().unwrap();
            let words: Vec<_> = line.split(' ').collect();
            if words[0] == "V" {
                let heard = words[..4].join(" ");
                let own = words[4] == "armor_stand"
                    || words[4] == "slime" && words[2] == "hit_ground"
                    || words[4] == "-" && words[2].starts_with("entity_")
                    || matches!(
                        words[2],
                        "entity_place" | "entity_interact" | "equip" | "unequip"
                    );
                if own { &mut wanted } else { &mut others }.push(heard);
                continue;
            }
            if !["Alice", "Bob"].contains(&words[0]) {
                continue;
            }
            let who = format!("{} {}", words[0], words[1]);
            let target = words.get(3).copied().unwrap_or_default();
            let key = label(target).map(|label| (words[0].to_owned(), label));
            match words[2] {
                "add" if words[4] == "armor_stand" => {
                    self.known.insert(key.unwrap(), Seen::new());
                    if let Some(id) = named(target) {
                        wanted.push(format!("{who} add {id}"));
                    }
                }
                "remove" => {
                    if let Some(id) = named(target) {
                        wanted.push(format!("{who} remove {id}"));
                    }
                }
                "event" => {
                    // The separate contact plots check the slide, not landing particles.
                    if let Some(id) = named(target).filter(|_| words[4] != "54") {
                        wanted.push(format!("{who} event {id} {}", words[4]));
                    }
                }
                "data" | "equip" | "motion" => {
                    if let Some(seen) = key.and_then(|key| self.known.get_mut(&key)) {
                        match words[2] {
                            "data" => seen.data(&storage::bytes(words[4])),
                            "equip" => seen.gear(&storage::bytes(words[4])),
                            _ => seen.velocity = rough(vector(words[4])),
                        }
                    }
                }
                "sound" => {
                    if let Some(sound) = sound(&storage::bytes(words[3])) {
                        wanted.push(format!("{who} sound {sound}"));
                    }
                }
                "particles" => {
                    if let Some(burst) = burst(&storage::bytes(words[3])) {
                        wanted.push(format!("{who} particles {burst}"));
                    }
                }
                "level" if clicks(&storage::bytes(words[3])) => {
                    wanted.push(format!("{who} level {}", words[3]));
                }
                _ => {}
            }
        }
        for line in &self.said {
            if let Some(found) = wanted.iter().position(|other| other == line) {
                wanted.swap_remove(found);
            } else if let Some(found) = others.iter().position(|other| other == line) {
                others.swap_remove(found);
            } else if !line.contains(" explode ") {
                self.faults.push(format!("{at}: extra {line}"));
            }
        }
        for line in wanted {
            self.faults.push(format!("{at}: missing {line}"));
        }
        // Vanilla holds changes back for the next tick.
        let ticked = ["tick", "trace"]
            .iter()
            .any(|word| at.contains(&format!("] {word} ")));
        for ((who, name), theirs) in self.known.iter().filter(|_| ticked) {
            let (Some(client), Some(id)) = (
                self.clients.iter().find(|client| client.name == who),
                self.ids.get(name),
            ) else {
                continue;
            };
            if self.game.entities.by_id(*id).is_none() {
                continue;
            }
            match client.seen.get(id) {
                Some(ours) => {
                    let near = ours
                        .velocity
                        .iter()
                        .zip(theirs.velocity)
                        .all(|(a, b)| (a - b).abs() <= 2);
                    if ours.data != theirs.data || ours.gear != theirs.gear || !near {
                        let mut differ = Vec::new();
                        for (mine, other) in
                            [(&ours.data, &theirs.data), (&ours.gear, &theirs.gear)]
                        {
                            let mut slots: Vec<_> = mine.keys().chain(other.keys()).collect();
                            slots.sort_unstable();
                            slots.dedup();
                            for slot in slots {
                                let (mine, other) = (mine.get(slot), other.get(slot));
                                if mine != other {
                                    differ.push(format!("{slot} {mine:?}, not {other:?}"));
                                }
                            }
                        }
                        self.faults.push(format!(
                            "{at}: {who} sees e{name}: {} {:?}, not {:?}",
                            differ.join("; "),
                            ours.velocity,
                            theirs.velocity
                        ));
                    }
                }
                None => self.faults.push(format!("{at}: {who} can't see e{name}")),
            }
        }
        for line in lines.iter().filter(|line| line.starts_with("H ")) {
            let words: Vec<_> = line.split(' ').collect();
            let inventory = &self.game.players[usize::from(words[1] == "Bob")].inventory;
            let ours = [inventory.main_hand(), inventory.off_hand()].map(wire);
            let theirs = [words[3], words[5]].map(|stack| match stack {
                "-" => "-".into(),
                stack => unordered(&storage::bytes(stack)),
            });
            if ours != theirs {
                self.faults
                    .push(format!("{at}: {} holds {ours:?}, not {line}", words[1]));
            }
        }
    }
}

pub(super) fn name_of(event: u16) -> &'static str {
    StaticRegistry::get("minecraft:game_event").unwrap().entries[usize::from(event)]
        .trim_start_matches("minecraft:")
}

/// A dispenser's click and smoke.
fn clicks(bytes: &[u8]) -> bool {
    matches!(
        i32::from_be_bytes(bytes[..4].try_into().unwrap()),
        1000..=1002 | 2000
    )
}

/// Block chips in full. Bubbles rise at random, so those only by kind.
fn burst(bytes: &[u8]) -> Option<String> {
    match bytes[0] {
        1 => Some(hex(bytes)),
        kind @ (3 | 0x50) => Some(format!("{kind}")),
        _ => None,
    }
}

/// A sound a stand could make: its name, place and volume, and the pitch
/// where that isn't random.
fn sound(bytes: &[u8]) -> Option<String> {
    let id = Reader::new(bytes).varint().unwrap();
    let name = match id {
        0 => "inline",
        id => {
            StaticRegistry::get("minecraft:sound_event")
                .unwrap()
                .entries[id as usize - 1]
        }
    };
    let own = [
        "armor_stand",
        "armor.equip",
        "generic.splash",
        "extinguish_fire",
        ".step",
        ".fall",
        "trident.hit",
        "thorns.hit",
    ];
    // The source sits before three ints for the place, the volume and the
    // pitch. The players make noises of their own.
    let player = bytes[bytes.len() - 21] == 7;
    if player || !own.iter().any(|part| name.contains(part)) {
        return None;
    }
    let random = ["splash", "extinguish", "arrow", "thorns", "trident"]
        .iter()
        .any(|part| name.contains(part));
    let kept = if random { bytes.len() - 4 } else { bytes.len() };
    Some(format!("{name} {}", hex(&bytes[..kept])))
}

fn stand_type() -> u16 {
    glowberry_data::EntityTypeId::from_name(crate::entity::stand::NAME)
        .unwrap()
        .0
}

pub(super) fn merge(into: &mut Compound, from: Compound) {
    for (key, value) in from.iter() {
        if let (Some(inner), Some(outer)) = (value.as_compound(), into.compound(key)) {
            let mut outer = outer.clone();
            merge(&mut outer, inner.clone());
            into.insert(key, outer);
        } else {
            into.insert(key, value.clone());
        }
    }
}

pub(super) fn compare(path: &str, theirs: &Compound, ours: &Compound, differ: &mut Vec<String>) {
    for (key, value) in theirs.iter() {
        let path = format!("{path}{key}");
        // Vanilla lists attributes as something first asks for them.
        // Nothing a stand does reads or changes the rest once loaded.
        if [
            "attributes",
            "HurtTime",
            "FallFlying",
            "sleeping_pos",
            "Passengers",
        ]
        .contains(&&*path)
        {
            continue;
        }
        match (value, ours.get(key)) {
            (Tag::Compound(theirs), Some(Tag::Compound(ours))) => {
                compare(&format!("{path}."), theirs, ours, differ);
            }
            (theirs, Some(ours)) if close(theirs, ours) => {}
            (theirs, ours) => differ.push(format!("{path} {ours:?}, not {theirs:?}")),
        }
    }
    for (key, value) in ours.iter() {
        if theirs.get(key).is_none() && key != "attributes" {
            differ.push(format!("{path}{key} {value:?}, not there"));
        }
    }
}

fn close(a: &Tag, b: &Tag) -> bool {
    match (a, b) {
        (Tag::Double(a), Tag::Double(b)) => (a - b).abs() < 1.0e-6 || a.is_nan() && b.is_nan(),
        (Tag::Float(a), Tag::Float(b)) => (a - b).abs() < 1.0e-5 || a.is_nan() && b.is_nan(),
        (Tag::Compound(a), Tag::Compound(b)) => {
            let mut differ = Vec::new();
            compare("", a, b, &mut differ);
            differ.is_empty()
        }
        // Effects come out of a hash map.
        (Tag::List(a), Tag::List(b)) if matches!(a.first(), Some(Tag::Compound(_))) => {
            a.len() == b.len() && a.iter().all(|a| b.iter().any(|b| close(a, b)))
        }
        (Tag::List(a), Tag::List(b)) => {
            a.len() == b.len() && a.iter().zip(b.iter()).all(|(a, b)| close(a, b))
        }
        _ => a == b,
    }
}

/// `GLOWBERRY_STAND_TRACE` is a directory of recordings.
#[test]
fn stands_match_vanilla() {
    let Some(dir) = std::env::var_os("GLOWBERRY_STAND_TRACE") else {
        return;
    };
    let mut files: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|end| end == "txt"))
        .collect();
    files.sort();
    let mut faults = Vec::new();
    let mut steps = 0;
    for path in files {
        let text = std::fs::read_to_string(&path).unwrap();
        let file = path.file_stem().unwrap().to_str().unwrap();
        if !text.starts_with("> ") {
            continue;
        }
        let mut replay = Replay::new();
        let mut plot = String::new();
        let mut scene = String::new();
        let lines: Vec<_> = text.lines().collect();
        for block in lines.chunk_by(|_, next| !next.starts_with("> ")) {
            let step = &block[0][2..];
            if let Some(name) = step.strip_prefix("plot ") {
                plot = name.to_owned();
                scene.clear();
            }
            if let Some(what) = ["cmd setblock ", "cmd summon ", "cmd item replace entity "]
                .iter()
                .find_map(|start| step.strip_prefix(start))
                && !what.ends_with("air")
            {
                scene = format!("{plot} | {}", what.chars().take(90).collect::<String>());
            }
            replay.step(step);
            if !step.starts_with("plot ") {
                replay.check(
                    file,
                    if scene.is_empty() { &plot } else { &scene },
                    step,
                    &block[1..],
                );
            }
            replay.said.clear();
            replay.states.clear();
            steps += 1;
        }
        faults.append(&mut replay.faults);
    }
    if steps == 0 {
        crate::checks::incomplete_recording("no stand steps recorded");
    }
    if let Some(out) = std::env::var_os("GLOWBERRY_STAND_FAULTS") {
        std::fs::write(out, faults.join("\n")).unwrap();
    }
    assert!(faults.is_empty(), "{} of {steps} steps", faults.len());
}

fn gear(replay: &Replay, slot: Slot) -> Vec<&'static str> {
    let stand = replay.game.entities.stand(slot);
    stand.gear().map(|(_, stack)| stack.item().name()).collect()
}

#[test]
fn both_slimes_from_an_oozing_stand_land_on_the_fifth_tick() {
    let mut replay = Replay::new();
    for step in [
        "plot release",
        r#"cmd summon armor_stand 8.5 80 8.5 {active_effects:[{id:"minecraft:oozing",duration:200}]}"#,
        "tick 2",
        "cmd kill @e[type=armor_stand]",
        "drop",
        "tick 5",
    ] {
        replay.step(step);
    }
    let mut landings: Vec<_> = replay
        .said
        .iter()
        .filter(|s| s.contains(" hit_ground "))
        .collect();
    landings.sort_unstable();
    assert_eq!(
        landings,
        [
            "V 5 hit_ground 7.50000,80.00000,8.50000",
            "V 5 hit_ground 9.50000,80.00000,8.50000"
        ]
    );
}

#[test]
fn a_stand_can_be_placed_dressed_and_knocked_over() {
    let mut replay = Replay::new();
    for line in [
        "plot basics",
        "cmd item replace entity Alice weapon.mainhand with armor_stand 2",
        "Alice use 8 79 8 up 0.5 1 0.5",
        "tick 2",
        "cmd item replace entity Alice weapon.mainhand with iron_helmet",
        "Alice tap last 0 1 0",
    ] {
        replay.step(line);
    }
    let slot = replay.stands()[0];
    assert_eq!(replay.game.entities.stand(slot).yaw, -180.0);
    assert_eq!(gear(&replay, slot), ["minecraft:iron_helmet"]);
    assert!(replay.game.players[0].inventory.main_hand().is_empty());

    // An empty hand takes the helmet back off, at the height of the head only.
    replay.step("Alice tap last 0 1 0");
    assert_eq!(gear(&replay, slot), ["minecraft:iron_helmet"]);
    replay.step("Alice tap last 0 1.7 0");
    assert!(gear(&replay, slot).is_empty());

    replay.step("Alice hit last");
    replay.step("tick 6");
    replay.step("Alice hit last");
    assert_eq!(replay.stands().len(), 1, "the first hit had worn off");
    replay.step("tick 5");
    replay.step("Alice hit last");
    assert!(replay.stands().is_empty());
    let entities = &replay.game.entities;
    let drops: Vec<_> = entities
        .all_slots()
        .filter(|slot| slot.pool() == ITEMS)
        .map(|slot| entities.item(slot).stack.item().name())
        .collect();
    assert_eq!(drops, ["minecraft:armor_stand"]);
}

#[test]
fn a_settled_stand_notices_the_floor_going() {
    let mut replay = Replay::new();
    for line in ["plot floor", "cmd summon armor_stand 8.5 80 8.5", "tick 5"] {
        replay.step(line);
    }
    let slot = replay.stands()[0];
    assert!(replay.game.entities.stand(slot).resting());
    replay.step("cmd setblock 8 79 8 air");
    replay.step("tick 3");
    assert!(replay.game.entities.stand(slot).pos[1] < 80.0);
}

#[test]
fn a_stand_keeps_its_space_unless_it_is_a_marker() {
    let mut replay = Replay::new();
    for (marker, built) in [(0, false), (1, true)] {
        for line in [
            "plot space",
            &format!("cmd summon armor_stand 8.5 80 8.5 {{Marker:{marker}b}}"),
            "tick 1",
            "cmd item replace entity Alice weapon.mainhand with stone 2",
            "Alice use 8 79 8 up 0.5 1 0.5",
        ] {
            replay.step(line);
        }
        let cell = replay.game.world.block(BlockPos::new(8, 80, 8));
        assert_eq!(cell == glowberry_data::block::STONE, built);
    }
}

fn read_stored(game: &Game, nbt: Compound) -> StoredEntity {
    StoredEntity::read_counting(nbt, game.world.mob_registry(), &mut Default::default())
        .ok()
        .unwrap()
}

#[test]
fn a_saved_stand_comes_back_the_same() {
    let nbt = probe_tag(
        r#"{id:"minecraft:armor_stand",UUID:[I;1,2,3,4],Motion:[0.0d,0.0d,0.0d],Pos:[8.5d,80.0d,8.5d],Rotation:[45.0f,0.0f],Small:1b,ShowArms:1b,Marker:1b,DisabledSlots:4144959,CustomName:"Bert",Pose:{Head:[10.0f,20.0f,30.0f]},equipment:{head:{id:"minecraft:iron_helmet",count:1}},Tags:["a"]}"#,
    );
    let game = Replay::new().game;
    let read = |nbt| {
        let stored = read_stored(&game, nbt);
        assert!(matches!(stored, StoredEntity::Stand(_)));
        stored.into_nbt().unwrap()
    };
    let once = read(nbt.clone());
    let mut differ = Vec::new();
    for (key, value) in nbt.iter() {
        if !once.get(key).is_some_and(|ours| close(value, ours)) {
            differ.push(key);
        }
    }
    assert!(differ.is_empty(), "{differ:?}");
    assert_eq!(once, read(once.clone()));
}

#[test]
fn a_stand_keeps_gear_glowberry_cannot_read() {
    let nbt = probe_tag(
        r#"{id:"minecraft:armor_stand",UUID:[I;1,2,3,4],Motion:[0.0d,0.0d,0.0d],Pos:[8.5d,80.0d,8.5d],Rotation:[0.0f,0.0f],equipment:{head:{id:"mod:hat",count:1}}}"#,
    );
    let game = Replay::new().game;
    assert_eq!(read_stored(&game, nbt.clone()).into_nbt().unwrap(), nbt);
}

#[test]
fn broken_attributes_fall_back_to_the_defaults() {
    let attributes = ["max_health", "scale", "gravity"].map(|name| {
        Tag::compound(
            Compound::new()
                .with("id", format!("minecraft:{name}"))
                .with("base", f64::NAN),
        )
    });
    let nbt = probe_tag(
        r#"{id:"minecraft:armor_stand",UUID:[I;1,2,3,4],Motion:[0.0d,0.0d,0.0d],Pos:[8.5d,80.0d,8.5d],Rotation:[0.0f,0.0f]}"#,
    )
    .with("attributes", attributes.to_vec());
    let game = Replay::new().game;
    let StoredEntity::Stand(stand) = read_stored(&game, nbt) else {
        panic!("the stand should load")
    };
    assert_eq!(stand.health, 20.0);
    let plain = crate::entity::stand::Stand::new(1, [0.0; 3], 0.0);
    assert_eq!(stand.dimensions(), plain.dimensions());
}

#[test]
fn hazards_use_the_rules_at_destruction() {
    let mut replay = Replay::new();
    replay.step("plot");
    replay.step("cmd summon tnt 8.5 80 8.5 {fuse:3}");
    replay.step("tick 1");
    assert_eq!(replay.game.entities.len(), 1);
    replay.step("cmd gamerule tnt_explodes false");
    replay.step("tick 3");
    assert_eq!(replay.game.entities.len(), 0);
    assert_eq!(
        replay.game.world.block(BlockPos::new(8, 79, 8)),
        glowberry_data::block::STONE
    );

    replay.step("cmd gamerule block_drops false");
    replay.step("cmd summon armor_stand 8.5 80 8.5 {equipment:{head:{id:diamond_helmet,count:1}}}");
    replay.step("tick 2");
    assert_eq!(replay.stands().len(), 1);
    replay.step("Alice hit last");
    replay.step("tick 1");
    replay.step("Alice hit last");
    replay.step("tick 1");
    assert_eq!(replay.game.entities.len(), 0);
}

#[test]
fn listeners_match_vanilla() {
    let Some(path) = std::env::var_os("GLOWBERRY_LISTENER_TRACE") else {
        return;
    };
    let trace = std::fs::read_to_string(path).unwrap();
    let lines = trace.lines().collect::<Vec<_>>();
    let mut replay = Replay::new();
    replay.sounds = Some(Vec::new());
    let mut plots = 0;
    let mut plot = "";
    for step in lines.chunk_by(|_, line| !line.starts_with("> ")) {
        let action = &step[0][2..];
        if action.starts_with("plot ") {
            plots += 1;
            plot = action;
        }
        match action {
            "Alice air" => replay.game.use_equipped_item(
                0,
                glowberry_protocol::packets::block::UseItem {
                    hand: Hand::Main,
                    sequence: 1,
                    yaw: 0.,
                    pitch: 0.,
                },
            ),
            "Alice release" => replay.game.release_bow(0),
            _ => replay.step(action),
        }
        replay.listen();
        let got = std::mem::take(replay.sounds.as_mut().unwrap());
        if action.starts_with("plot ") {
            continue;
        }
        let expected = step
            .iter()
            .filter_map(|line| {
                let words = line.split_whitespace().collect::<Vec<_>>();
                match words.as_slice() {
                    [who, _, kind @ ("sound" | "voice"), _, "#", name, ..] => {
                        Some(format!("{who} {kind} {name}"))
                    }
                    _ => None,
                }
            })
            .collect::<Vec<_>>();
        assert_eq!(got, expected, "{plot} {action}");
    }
    assert_eq!(plots, 11);
    replay.game.world.shutdown();
}
