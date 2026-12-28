//! Sulphur cubes against the recordings of `tools/mob-probe/cubes`.
use std::collections::BTreeMap;

use super::{
    stands::{compare, hex, metadata, name_of, unordered},
    *,
};
use crate::{
    entity::{ITEMS, Slot, intersects, mob::vanilla::sulfur, saved::StoredEntity},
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
    packets::{
        block::{BlockHit, DIRECTIONS_3D, UseItem},
        play::MovePlayer,
    },
};

/// What a client knows about a cube: its size, fuse and block.
#[derive(Clone, Debug, PartialEq)]
struct Seen {
    size: i32,
    baby: bool,
    locked: bool,
    fuse: i32,
    caught: bool,
    block: String,
}

impl Seen {
    const NEW: Self = Self {
        size: 1,
        baby: false,
        locked: false,
        fuse: -1,
        caught: false,
        block: String::new(),
    };

    fn data(&mut self, bytes: &[u8]) {
        for (slot, value) in metadata(bytes) {
            let mut value = Reader::new(value);
            let kind = value.varint().unwrap();
            match (slot, kind) {
                (16, 8) => self.baby = value.bool().unwrap(),
                (17, 8) => self.locked = value.bool().unwrap(),
                (18, 1) => self.size = value.varint().unwrap(),
                (19, 1) => self.fuse = value.varint().unwrap(),
                (20, 8) => self.caught = value.bool().unwrap(),
                _ => {}
            }
        }
    }

    fn gear(&mut self, bytes: &[u8]) {
        let mut reader = Reader::new(bytes);
        loop {
            let slot = reader.u8().unwrap();
            let at = bytes.len() - reader.remaining();
            ItemStack::decode_optional(&mut reader, StackCodec::Trusted).unwrap();
            if slot & 127 == 6 {
                let stack = &bytes[at..bytes.len() - reader.remaining()];
                self.block = if stack == [0] {
                    String::new()
                } else {
                    unordered(stack)
                };
            }
            if slot & 128 == 0 {
                break;
            }
        }
    }
}

struct Client {
    name: &'static str,
    packets: OutboundReceiver,
    seen: BTreeMap<i32, Seen>,
}

struct Replay {
    _dir: TestWorld,
    game: Game,
    clients: Vec<Client>,
    /// Vanilla's label for each cube with our id.
    ids: BTreeMap<u32, i32>,
    known: BTreeMap<(String, u32), Seen>,
    tick: usize,
    said: Vec<String>,
    states: Vec<(usize, i32, bool, Compound)>,
    /// Cubes that have hopped about at random.
    strayed: Vec<i32>,
    /// Cubes a player has walked into. The push moves the player too, which
    /// is up to their client here and to the server in vanilla.
    nudged: Vec<i32>,
    /// Alice's attack damage and knockback.
    might: [f64; 2],
    faults: Vec<String>,
}

fn label(word: &str) -> Option<u32> {
    word.strip_prefix('e')?.parse().ok()
}

impl Replay {
    fn new() -> Self {
        let dir =
            TestWorld(std::env::temp_dir().join(format!("glowberry-cubes-{}", Uuid::new_v4())));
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
            _dir: dir,
            game,
            clients: Vec::new(),
            ids: BTreeMap::new(),
            known: BTreeMap::new(),
            tick: 0,
            said: Vec::new(),
            states: Vec::new(),
            strayed: Vec::new(),
            nudged: Vec::new(),
            might: [1., 0.],
            faults: Vec::new(),
        };
        for name in ["Alice", "Bob"] {
            let packets = join_reader(&mut replay.game, replay.clients.len() as ConnId + 1, name);
            let player = replay.game.players.last_mut().unwrap();
            player.position = [8.5, 80.0, 5.5];
            player.awaiting_teleport = None;
            player.game_mode = GameMode::Survival;
            replay.clients.push(Client {
                name,
                packets,
                seen: BTreeMap::new(),
            });
        }
        for x in -1..=1 {
            for z in -1..=1 {
                entity_chunks::tests::load(&mut replay.game, ChunkPos { x, z });
            }
        }
        replay
    }

    fn cubes(&self) -> Vec<Slot> {
        let entities = &self.game.entities;
        let mut slots: Vec<_> = entities
            .mob_slots()
            .filter(|&slot| !entities.removed(slot))
            .filter(|&slot| entities.mob(slot).ty.translation == "entity.minecraft.sulfur_cube")
            .collect();
        slots.sort_by_key(|&slot| entities.mob(slot).id);
        slots
    }

    fn states(&mut self) {
        for slot in self.cubes() {
            let mob = self.game.entities.mob(slot).clone();
            let id = mob.id;
            let mut nbt = StoredEntity::Mob(mob).into_nbt().unwrap();
            nbt.remove("id");
            nbt.remove("UUID");
            let strayed = self.strayed.contains(&id) || self.nudged.contains(&id);
            self.states.push((self.tick, id, strayed, nbt));
        }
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
        for slot in self.cubes() {
            let mob = self.game.entities.mob(slot);
            if !mob.no_ai && sulfur::body(mob).is_empty() {
                self.strayed.push(mob.id);
            }
            let touched = |player: &Player| intersects(&player.hitbox(), &mob.bbox());
            if self.game.players.iter().any(touched) {
                self.nudged.push(mob.id);
            }
        }
        self.game.tick();
        self.listen();
    }

    fn listen(&mut self) {
        self.game.send_block_changes();
        let trace = self.game.world.trace.replace(Vec::new());
        for traced in trace.into_iter().flatten() {
            if let Traced::Heard(event, pos) = traced {
                let name = name_of(event);
                // As far as the probe's listeners reach.
                let cell = (pos[1] / 16.).floor();
                let near = [pos[0] - 8.5, pos[1] - cell * 16. - 0.5, pos[2] - 8.5];
                if EVENTS.contains(&name)
                    && matches!(cell, 5. | 6.)
                    && near.iter().map(|d| d * d).sum::<f64>() <= 64.
                {
                    self.said.push(format!("V {} {name}", self.tick));
                }
            }
        }
        for client in &mut self.clients {
            let who = format!("{} {}", client.name, self.tick);
            while let Ok(packet) = client.packets.try_recv() {
                let mut reader = Reader::new(&packet);
                let kind = reader.varint().unwrap();
                let body = reader.bytes(reader.remaining()).unwrap();
                let mut reader = Reader::new(body);
                match kind {
                    clientbound::ADD_ENTITY => {
                        let id = reader.varint().unwrap();
                        reader.uuid().unwrap();
                        let ty = glowberry_data::EntityTypeId::from_name(sulfur::NAME).unwrap();
                        if reader.varint().unwrap() == i32::from(ty.0) {
                            client.seen.insert(id, Seen::NEW);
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
                    clientbound::LEVEL_PARTICLES => {
                        if let Some(kind) = growth_particle(body) {
                            self.said.push(format!("{who} particles {kind}"));
                        }
                    }
                    clientbound::SOUND => {
                        if let Some(sound) = sound(&body[..body.len() - 8]) {
                            self.said.push(format!("{who} sound {sound}"));
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    fn clear(&mut self) {
        let gone = self.game.entities.remove_where(|_, _| true);
        self.game.untrack_entities(&gone);
    }

    fn entity(&self, name: &str) -> i32 {
        if let Some(id) = label(name).and_then(|label| self.ids.get(&label)) {
            return *id;
        }
        let entities = &self.game.entities;
        entities
            .all_slots()
            .filter(|slot| slot.pool() != ITEMS && !entities.removed(*slot))
            .map(|slot| entities.identity(slot).0)
            .max()
            .unwrap_or(-1)
    }

    fn step(&mut self, line: &str) {
        self.tick = 0;
        let words: Vec<_> = line.split(' ').collect();
        let number = |at: usize| words[at].parse::<f64>().unwrap();
        match words[0] {
            "plot" => {
                for index in 0..self.game.players.len() {
                    self.game.dismount(index);
                    self.game.set_game_mode(index, GameMode::Survival);
                    let player = &mut self.game.players[index];
                    player.sneaking = false;
                    player.sprinting = false;
                    [player.yaw, player.pitch] = [0.0; 2];
                    player.position = [8.5, 80.0, 5.5];
                    player.vitals = Default::default();
                    player.effects.clear(None);
                    for slot in 0..46 {
                        player.inventory.set_slot(slot, ItemStack::EMPTY);
                    }
                }
                self.clear();
                self.command("fill 0 78 0 15 90 15 air");
                self.command("fill 0 79 0 15 79 15 stone");
                self.clear();
                self.game_tick();
                self.game_tick();
                self.ids.clear();
                self.known.clear();
                self.said.clear();
                self.strayed.clear();
                self.nudged.clear();
                self.game.world.trace = Some(Vec::new());
                self.tick = 0;
            }
            "cmd" => self.command(&line[4..]),
            "tick" => (0..number(1) as usize).for_each(|_| self.game_tick()),
            "trace" => {
                for _ in 0..number(1) as usize {
                    self.game_tick();
                    self.states();
                }
            }
            "rules" => {
                let pos = BlockPos::new(number(3) as i32, number(4) as i32, number(5) as i32);
                let ok = spawning::tests::one_allowed(&mut self.game, words[1], words[2], pos);
                self.said.push(format!("P {ok}"));
            }
            who => {
                let index = usize::from(who == "Bob");
                let off = words.last() == Some(&"off");
                let hand = if off { Hand::Off } else { Hand::Main };
                let packet = match words[1] {
                    "at" => {
                        let player = &mut self.game.players[index];
                        player.position = [number(2), number(3), number(4)];
                        if words.len() > 5 {
                            player.yaw = number(5) as f32;
                            player.pitch = number(6) as f32;
                        }
                        None
                    }
                    "sneak" => {
                        self.game.players[index].sneaking = words[2] == "true";
                        None
                    }
                    "sprint" => {
                        self.game.players[index].sprinting = words[2] == "true";
                        None
                    }
                    "move" => Some(play::Serverbound::MovePlayer(MovePlayer {
                        position: Some([number(2), number(3), number(4)]),
                        rotation: None,
                        on_ground: true,
                    })),
                    "use" => {
                        let face = DIRECTIONS_3D
                            .into_iter()
                            .find(|face| format!("{face:?}").eq_ignore_ascii_case(words[5]))
                            .unwrap();
                        Some(play::Serverbound::UseItemOn(UseItemOn {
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
                        }))
                    }
                    "air" => {
                        let player = &self.game.players[index];
                        Some(play::Serverbound::UseItem(UseItem {
                            hand,
                            sequence: 1,
                            yaw: player.yaw,
                            pitch: player.pitch,
                        }))
                    }
                    "tap" => Some(play::Serverbound::Interact {
                        entity_id: self.entity(words[2]),
                        hand,
                        location: [3, 4, 5].map(number),
                        secondary: self.game.players[index].sneaking,
                    }),
                    "hit" => {
                        self.arm();
                        Some(play::Serverbound::Attack(self.entity(words[2])))
                    }
                    other => panic!("{other}"),
                };
                if let Some(packet) = packet {
                    self.game.handle_packet(index, packet);
                }
                if words[1] == "move" {
                    self.game
                        .handle_packet(index, play::Serverbound::ClientTickEnd);
                }
            }
        }
        self.game.sweep_entities();
        self.game.sync_entities();
        self.listen();
        self.states();
    }

    /// Stands in for `/attribute`: a stick with Alice's strength.
    fn arm(&mut self) {
        let [damage, knockback] = self.might;
        let mut text = format!(
            "stick[attribute_modifiers=[{{type:\"minecraft:attack_damage\",id:\"probe:a\",amount:{}d,\
             operation:\"add_value\"}},{{type:\"minecraft:attack_speed\",id:\"probe:b\",amount:1000d,\
             operation:\"add_value\"}}]",
            damage - 1.
        );
        if knockback > 0. {
            text += &format!(",enchantments={{\"minecraft:knockback\":{knockback}}}");
        }
        let inventory = &mut self.game.players[0].inventory;
        if inventory.main_hand().is_empty()
            || inventory.main_hand().item().name().ends_with("stick")
        {
            inventory.set_slot(HOTBAR.start, probe_stack(&(text + "]")));
        }
        self.game.players[0].last_attack = None;
    }

    /// Runs a command, or does by hand what vanilla's would if Glowberry
    /// doesn't have it.
    fn command(&mut self, line: &str) {
        let words: Vec<_> = line.splitn(6, ' ').collect();
        match words[..] {
            ["item", "replace", "entity", "Alice", slot, rest] => {
                let inventory = &self.game.players[0].inventory;
                let stack = match rest.strip_prefix("with ") {
                    None => inventory.slot(HOTBAR.start + 1).clone(),
                    Some("air") => ItemStack::EMPTY,
                    Some(text) => probe_stack(text),
                };
                let slot = match slot {
                    "weapon.mainhand" => HOTBAR.start,
                    other => panic!("{other}"),
                };
                self.game.players[0].inventory.set_slot(slot, stack);
            }
            ["item", "replace", "entity", _, "contents", _] => {
                let held = self.game.players[0].inventory.main_hand().clone();
                let entities = &mut self.game.entities;
                let mut items = entities.all_slots().filter(|slot| slot.pool() == ITEMS);
                if let Some(slot) = items.next() {
                    drop(items);
                    entities.item_mut(slot).stack = held;
                }
            }
            ["damage", target, ..] if target.starts_with('@') => {
                let words: Vec<_> = line.split(' ').collect();
                let kind = DamageKind::named(&format!("minecraft:{}", words[3])).unwrap();
                let by = (words.len() > 4).then(|| {
                    let player = &self.game.players[0];
                    (player.entity_id, player.position)
                });
                let amount = words[2].parse().unwrap();
                for slot in self.cubes() {
                    let kind = kind.registry_name();
                    self.game.damage_mob(slot, amount, kind, by, 0, false);
                }
            }
            ["attribute", "Alice", name, "base", "set", value] => {
                let value = value.parse().unwrap();
                match name {
                    "attack_damage" => self.might[0] = value,
                    "attack_knockback" => self.might[1] = value,
                    _ => {}
                }
            }
            ["attribute", _, name, "base", "set", value] => {
                let row = format!("{{attributes:[{{id:\"minecraft:{name}\",base:{value}d}}]}}");
                for slot in self.cubes() {
                    self.edit(slot, probe_tag(&row));
                }
            }
            ["setblock", x, y, z, ..] if line.contains("{Items") => {
                // The bare names in the scripts are the probe's own.
                let state = words[4].split('{').next().unwrap();
                let data = &line[line.find('{').unwrap()..];
                let [x, y, z] = [x, y, z].map(|n| n.parse().unwrap());
                let pos = BlockPos::new(x, y, z);
                self.game.world.set_block(pos, probe_block(state));
                console(
                    &mut self.game,
                    &format!("data merge block {x} {y} {z} {data}"),
                );
            }
            ["clear", "Alice", _] => {
                let inventory = &mut self.game.players[0].inventory;
                for slot in 0..46 {
                    if inventory.slot(slot).item().name() == "minecraft:bucket" {
                        inventory.set_slot(slot, ItemStack::EMPTY);
                    }
                }
            }
            ["data", "get", ..] | ["scoreboard", ..] | ["advancement", ..] => {}
            _ => console(&mut self.game, line),
        }
    }

    /// Changes what a cube saves, as a command does.
    fn edit(&mut self, slot: Slot, change: Compound) {
        let mut nbt = self.game.entities.snapshot_data(slot).unwrap();
        for (key, value) in change.iter() {
            nbt.insert(key, value.clone());
        }
        assert!(self.game.edit_entity(slot, nbt));
    }

    /// Compares a step's outcome with what vanilla's was.
    fn check(&mut self, at: &str, lines: &[&str]) {
        // Entities are labelled in the order they appear, which is id order.
        let mut fresh: Vec<_> = lines
            .iter()
            .filter_map(|line| {
                let words: Vec<_> = line.split(' ').take(5).collect();
                match words[..] {
                    ["E", _, name, "sulfur_cube", ..] | [_, _, "add", name, "sulfur_cube"] => {
                        label(name)
                    }
                    _ => None,
                }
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
            .filter(|id| !taken.contains(id))
            .collect();
        ours.sort_unstable();
        ours.dedup();
        if ours.len() != fresh.len() {
            self.faults.push(format!(
                "{at}: {} new cubes, not {}",
                ours.len(),
                fresh.len()
            ));
        }
        self.ids.extend(fresh.into_iter().zip(ours));
        self.check_states(at, lines);
        self.check_packets(at, lines);
    }

    fn check_states(&mut self, at: &str, lines: &[&str]) {
        for line in lines.iter().filter(|line| line.starts_with("E ")) {
            let mut words = line.splitn(5, ' ').skip(1);
            let tick: usize = words.next().unwrap().parse().unwrap();
            let name = label(words.next().unwrap()).unwrap();
            let kind = words.next().unwrap();
            let Some(id) = self.ids.get(&name) else {
                continue;
            };
            let ours = self
                .states
                .iter()
                .find(|state| state.0 == tick && state.1 == *id);
            match (kind, ours) {
                ("sulfur_cube", Some((.., strayed, ours))) => {
                    let mut theirs = probe_tag(words.next().unwrap());
                    let mut ours = ours.clone();
                    // Random, written by vanilla alone, or left out by it
                    // until used.
                    // Glowberry doesn't keep what a feeding leaves in the
                    // forced age.
                    for key in [
                        "Brain",
                        "HurtTime",
                        "ForcedAge",
                        "LeftHanded",
                        "current_impulse_context_reset_grace_time",
                        // Kept apart from the mob until it is saved.
                        "leash",
                        "home_pos",
                        "home_radius",
                    ] {
                        theirs.remove(key);
                        ours.remove(key);
                    }
                    // It comes out of a bucket facing anywhere.
                    if ours.bool("from_bucket") == Some(true) {
                        theirs.remove("Rotation");
                        ours.remove("Rotation");
                    }
                    for key in [
                        "last_hurt_by_mob",
                        "last_hurt_by_player",
                        "last_hurt_by_player_memory_time",
                        "ticks_since_last_hurt_by_mob",
                    ] {
                        theirs.remove(key);
                    }
                    if *strayed {
                        for key in [
                            "Pos",
                            "Motion",
                            "Rotation",
                            "OnGround",
                            "wasOnGround",
                            "fall_distance",
                        ] {
                            theirs.remove(key);
                            ours.remove(key);
                        }
                    }
                    for key in ["Pos", "Motion", "fall_distance"] {
                        let (a, b) = (doubles(&theirs, key), doubles(&ours, key));
                        if a.len() == b.len()
                            && a.iter().zip(&b).all(|(a, b)| (a - b).abs() < DRIFT)
                        {
                            theirs.remove(key);
                            ours.remove(key);
                        }
                    }
                    let mut differ = Vec::new();
                    compare("", &theirs, &ours, &mut differ);
                    if !differ.is_empty() {
                        self.faults
                            .push(format!("{at} @{tick} e{name}: {}", differ.join("; ")));
                    }
                }
                ("gone", Some(_)) => self
                    .faults
                    .push(format!("{at} @{tick} e{name}: still there")),
                ("sulfur_cube", None) => self.faults.push(format!("{at} @{tick} e{name}: missing")),
                _ => {}
            }
        }
    }

    fn check_packets(&mut self, at: &str, lines: &[&str]) {
        let mut wanted = Vec::new();
        // What other entities did, which ours may report as well.
        let mut others = Vec::new();
        let loose = !self.strayed.is_empty();
        for line in lines {
            let line = line.split(" # ").next().unwrap();
            let words: Vec<_> = line.split(' ').collect();
            if words[0] == "P" {
                // A spawner doesn't look at the floor.
                let floor = words[1] == "true" || at.contains(" SPAWNER ");
                wanted.push(format!("P {}", floor && words[2] != "0"));
            }
            let whose = ["Alice", "sulfur_cube"].contains(&words[words.len() - 1]);
            let own = ["bounce", "hit_ground", "entity_damage", "entity_die"];
            if words[0] == "V" && EVENTS.contains(&words[2]) {
                let line = words[..3].join(" ");
                if words[words.len() - 1] == "sulfur_cube" || whose && !own.contains(&words[2]) {
                    wanted.push(line);
                } else {
                    others.push(line);
                }
            }
            if !["Alice", "Bob"].contains(&words[0]) {
                continue;
            }
            let who = format!("{} {}", words[0], words[1]);
            let key = words
                .get(3)
                .and_then(|word| label(word))
                .map(|label| (words[0].to_owned(), label));
            match words[2] {
                "add" if words[4] == "sulfur_cube" => {
                    self.known.insert(key.unwrap(), Seen::NEW);
                }
                "data" | "equip" => {
                    if let Some(seen) = key.and_then(|key| self.known.get_mut(&key)) {
                        let bytes = storage::bytes(words[4]);
                        if words[2] == "data" {
                            seen.data(&bytes);
                        } else {
                            seen.gear(&bytes);
                        }
                    }
                }
                "particles" => {
                    if let Some(kind) = growth_particle(&storage::bytes(words[3])) {
                        wanted.push(format!("{who} particles {kind}"));
                    }
                }
                "sound" => {
                    if let Some(sound) = sound(&storage::bytes(words[3])) {
                        wanted.push(format!("{who} sound {sound}"));
                    }
                }
                _ => {}
            }
        }
        let random = |line: &str| {
            loose
                && [".jump", "squish", "bounce", "hit_ground"]
                    .iter()
                    .any(|k| line.contains(k))
        };
        // Nobody can say where a cube has hopped to.
        if loose {
            for line in wanted.iter_mut().chain(&mut self.said) {
                line.truncate(line.find('@').unwrap_or(line.len()));
            }
        }
        for line in &self.said {
            if let Some(found) = wanted.iter().position(|other| other == line) {
                wanted.swap_remove(found);
            } else if !random(line) && !others.contains(line) {
                self.faults.push(format!("{at}: extra {line}"));
            }
        }
        for line in wanted.iter().filter(|line| !random(line)) {
            self.faults.push(format!("{at}: missing {line}"));
        }
        let ticked = at.contains("] tick ") || at.contains("] trace ");
        for ((who, name), theirs) in self.known.iter().filter(|_| ticked) {
            let client = self.clients.iter().find(|client| client.name == who);
            let (Some(client), Some(id)) = (client, self.ids.get(name)) else {
                continue;
            };
            if self.game.entities.by_id(*id).is_none() {
                continue;
            }
            let ours = client.seen.get(id);
            if ours != Some(theirs) {
                self.faults
                    .push(format!("{at}: {who} sees e{name} {ours:?}, not {theirs:?}"));
            }
        }
        for line in lines
            .iter()
            .filter(|line| line.starts_with("H Alice main "))
        {
            let theirs = line.split(' ').nth(3).unwrap();
            let main = self.game.players[0].inventory.main_hand();
            let ours = if main.is_empty() {
                "-".into()
            } else {
                let mut out = Vec::new();
                main.encode_optional(&mut out, StackCodec::Trusted);
                unordered(&out)
            };
            let theirs = match theirs {
                "-" => "-".into(),
                stack => unordered(&storage::bytes(stack)),
            };
            if ours != theirs && !main.item().name().ends_with("stick") {
                self.faults
                    .push(format!("{at}: Alice holds {ours}, not {theirs}"));
            }
        }
    }
}

/// Vanilla looks its sines up in a table, which adds up over a long slide.
const DRIFT: f64 = 1.5e-3;

fn doubles(tag: &Compound, key: &str) -> Vec<f64> {
    match tag.get(key) {
        Some(Tag::List(list)) => list.iter().filter_map(Tag::as_double).collect(),
        Some(value) => value.as_double().into_iter().collect(),
        None => Vec::new(),
    }
}

fn growth_particle(bytes: &[u8]) -> Option<&'static str> {
    let id = Reader::new(bytes).varint().unwrap();
    let kind = StaticRegistry::get("minecraft:particle_type")?.entries[id as usize];
    match kind {
        "minecraft:pause_mob_growth" | "minecraft:reset_mob_growth" => Some(kind),
        _ => None,
    }
}

const EVENTS: [&str; 11] = [
    "equip",
    "unequip",
    "entity_interact",
    "shear",
    "prime_fuse",
    "entity_place",
    "bounce",
    "hit_ground",
    "explode",
    "entity_damage",
    "entity_die",
];

/// The sounds a cube or its bucket makes, with the pitch left out where it
/// is random.
fn sound(bytes: &[u8]) -> Option<String> {
    let id = Reader::new(bytes).varint().unwrap();
    let name = match id {
        0 => return None,
        id => {
            StaticRegistry::get("minecraft:sound_event")
                .unwrap()
                .entries[id as usize - 1]
        }
    };
    let own = [
        "golden_dandelion",
        "sulfur_cube",
        "tnt.primed",
        "flintandsteel",
    ];
    if !own.iter().any(|part| name.contains(part)) {
        return None;
    }
    let float = |at: usize| {
        let at = bytes.len() - at;
        f32::from_be_bytes(bytes[at..at + 4].try_into().unwrap())
    };
    let place = &bytes[bytes.len() - 20..bytes.len() - 8];
    let placed = if ["jump", "squish", "hurt", "death"]
        .iter()
        .any(|k| name.contains(k))
    {
        String::new()
    } else {
        hex(place)
    };
    Some(format!("{name} {} @{placed}", float(8)))
}

#[test]
fn a_hoglins_growth_lock_and_conversion_immunity_are_independent() {
    let mut replay = Replay::new();
    for (kind, locked) in [
        ("hoglin", true),
        ("piglin", false),
        ("zoglin", false),
        ("zombie", false),
    ] {
        replay.step("plot lock");
        replay.step("Alice at 8.5 80 6.5");
        replay.step(&format!(
            "cmd summon {kind} 8.5 80 8.5 {{Age:-100,IsBaby:1b,NoAI:1b}}"
        ));
        replay.step("tick 2");
        replay.step("cmd item replace entity Alice weapon.mainhand with golden_dandelion 3");
        replay.step("Alice tap e1 0 0.25 0");
        replay.step("tick 1");
        let entities = &replay.game.entities;
        let mob = entities.mob(entities.mob_slots().next().unwrap());
        assert_eq!(mob.flags.age_locked(), locked, "{kind}");
        if locked {
            let packets = crate::game::mobs::pairing(mob);
            let mut reader = Reader::new(&packets[1]);
            assert_eq!(reader.varint().unwrap(), clientbound::SET_ENTITY_DATA);
            assert_eq!(reader.varint().unwrap(), mob.id);
            let fields = metadata(reader.bytes(reader.remaining()).unwrap());
            for (key, expected) in [(16, 1), (17, 1), (18, 0)] {
                assert!(fields.contains(&(key, &[8, expected][..])), "{fields:?}");
            }
        }
    }
}

#[test]
fn locked_babies_keep_their_age_when_fed() {
    let mut replay = Replay::new();
    for (kind, food, left) in [
        ("horse", "hay_block", 3),
        ("llama", "hay_block", 2),
        ("nautilus", "pufferfish", 3),
        ("dolphin", "cod", 2),
    ] {
        replay.step("plot feeding");
        replay.step("Alice at 8.5 80 6.5");
        replay.step(&format!(
            "cmd summon {kind} 8.5 80 8.5 {{Age:-10,AgeLocked:1b,NoAI:1b}}"
        ));
        replay.step("tick 2");
        replay.step(&format!(
            "cmd item replace entity Alice weapon.mainhand with {food} 3"
        ));
        replay.step("Alice tap e1 0 0.25 0");
        replay.step("tick 1");
        let entities = &replay.game.entities;
        let baby = entities.mob(entities.mob_slots().next().unwrap());
        assert_eq!(baby.age, -10, "{kind}");
        assert_eq!(
            replay.game.players[0].inventory.main_hand().count(),
            left,
            "{kind}"
        );
    }
}

#[test]
fn a_flower_locks_growth_for_at_least_forty_ticks() {
    let mut replay = Replay::new();
    for line in include_str!("../../../../../tools/mob-probe/cubes/flowers.txt")
        .lines()
        .take(6)
    {
        replay.step(line);
    }
    let slot = replay.cubes()[0];
    let tap = "Alice tap e1 0 0.25 0";
    replay.step("tick 39");
    replay.step(tap);
    let baby = replay.game.entities.mob(slot);
    assert!(baby.flags.age_locked());
    assert_eq!(baby.age, -24000);
    replay.step("tick 1");
    replay.step(tap);
    replay.step("tick 1");
    let baby = replay.game.entities.mob(slot);
    assert!(!baby.flags.age_locked());
    assert_eq!(baby.age, -23999);
    assert_eq!(replay.game.players[0].inventory.main_hand().count(), 1);
}

#[test]
fn courtship_does_not_cut_short_the_flower_particles() {
    let mut replay = Replay::new();
    for line in include_str!("../../../../../tools/mob-probe/cubes/flowers.txt")
        .lines()
        .skip_while(|line| *line != "plot courtship")
    {
        replay.step(line);
    }
    let entities = &replay.game.entities;
    assert!(
        entities
            .mob_slots()
            .any(|slot| entities.mob(slot).goals.courtship_ticks() > 0)
    );
    for client in &replay.clients {
        let particles = replay.said.iter().filter(|line| {
            line.starts_with(client.name) && line.ends_with("particles minecraft:pause_mob_growth")
        });
        assert_eq!(particles.count(), 20);
    }
}

#[test]
fn commands_change_the_block_seen_by_both_viewers() {
    let mut replay = Replay::new();
    let mut expected = ["", "stone 3", "stone 3", "stone 3", "dirt", ""].into_iter();
    for line in include_str!("../../../../../tools/mob-probe/cubes/commands.txt").lines() {
        replay.step(line);
        if line != "tick 2" {
            continue;
        }
        let slot = replay.cubes()[0];
        let mob = replay.game.entities.mob(slot);
        let block = match expected.next().unwrap() {
            "" => String::new(),
            item => {
                let mut bytes = Vec::new();
                probe_stack(item).encode_optional(&mut bytes, StackCodec::Trusted);
                unordered(&bytes)
            }
        };
        for client in &replay.clients {
            assert_eq!(client.seen[&mob.id].block, block);
        }
    }
    assert_eq!(expected.next(), None);
}

#[test]
fn cold_cubes_freeze_water_one_tick_after_crossing_on_the_ground() {
    use glowberry_data::block;
    let mut replay = Replay::new();
    for step in [
        "plot frost",
        "cmd fill 0 79 0 15 79 15 water",
        "cmd setblock 8 79 9 stone",
        r#"cmd summon sulfur_cube 8.5 80 9.5 {Size:1,equipment:{body:{id:"minecraft:blue_ice",count:1}}}"#,
        "tick 3",
        "cmd data merge entity @e[type=sulfur_cube,limit=1] {Motion:[0.6d,-0.08d,0.0d]}",
    ] {
        replay.step(step);
    }
    let below = BlockPos::new(9, 79, 9);
    for expected in [block::WATER, block::WATER, block::FROSTED_ICE] {
        assert_eq!(replay.game.world.block(below).block(), expected.block());
        replay.game_tick();
    }
}

#[test]
fn a_spear_launches_a_rolling_cube_along_the_thrust() {
    let mut replay = Replay::new();
    for step in [
        "plot charge",
        "Bob at 1 80 1",
        "Alice at 8.5 80 5.5 0 10",
        r#"cmd summon sulfur_cube 9.0 80 8.5 {Size:2,equipment:{body:{id:"minecraft:dirt",count:1}}}"#,
        "tick 3",
        "cmd item replace entity Alice weapon.mainhand with iron_spear",
        "tick 35",
        "Alice air",
        "tick 12",
        "cmd data merge entity @e[type=sulfur_cube,limit=1] {Motion:[0d,0d,0.2d]}",
        "Alice move 8.5 80 5.8",
        "tick 1",
    ] {
        replay.step(step);
    }
    let cube = replay.game.entities.mob(replay.cubes()[0]);
    assert_eq!(cube.health, 12.);
    for (actual, expected) in cube.vel.into_iter().zip([0.218056, 0.262171, 0.952781]) {
        assert!((actual - expected).abs() < DRIFT, "{:?}", cube.vel);
    }
}

#[test]
fn a_small_fireball_has_to_cross_into_the_target() {
    let mut replay = Replay::new();
    // The front of the cow is at Z 8.05. Start just inside and just outside.
    for (z, health) in [(8.051, 10.), (8.04, 5.)] {
        replay.step("plot charge");
        replay.step("cmd summon cow 8.5 80 8.5 {NoAI:1b}");
        replay.step("tick 2");
        replay.step(&format!(
            "cmd summon small_fireball 8.5 80.5 {z} {{Motion:[0d,0d,1d]}}"
        ));
        replay.step("tick 2");
        let entities = &replay.game.entities;
        let cow = entities.mob_slots().next().unwrap();
        assert_eq!(entities.mob(cow).health, health);
    }
}

#[test]
fn a_charge_leaves_an_invulnerable_cube_and_the_spear_untouched() {
    let mut replay = Replay::new();
    for step in [
        "plot charge",
        "Bob at 1 80 1",
        "Alice at 8.5 80 5.5 0 10",
        r#"cmd summon sulfur_cube 9.0 80 8.5 {Size:2,Invulnerable:1b,equipment:{body:{id:"minecraft:dirt",count:1}}}"#,
        "tick 3",
        "cmd item replace entity Alice weapon.mainhand with iron_spear",
        "tick 35",
        "Alice air",
        "tick 12",
        "Alice move 8.5 80 5.8",
        "tick 1",
    ] {
        replay.step(step);
    }
    let cube = replay.game.entities.mob(replay.cubes()[0]);
    assert_eq!(cube.vel[2], 0.);
    assert_eq!(
        replay.game.players[0]
            .inventory
            .main_hand()
            .integer_component("minecraft:damage", Some(0)),
        Some(0)
    );
}

/// `GLOWBERRY_CUBE_TRACE` is a directory of recordings.
#[test]
fn cubes_match_vanilla() {
    let Some(dir) = std::env::var_os("GLOWBERRY_CUBE_TRACE") else {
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
        let lines: Vec<_> = text.lines().collect();
        for block in lines.chunk_by(|_, next| !next.starts_with("> ")) {
            let step = &block[0][2..];
            if let Some(name) = step.strip_prefix("plot ") {
                plot = name.to_owned();
            }
            replay.step(step);
            if !step.starts_with("plot ") {
                replay.check(&format!("{file} [{plot}] {step}"), &block[1..]);
            }
            replay.said.clear();
            replay.states.clear();
            steps += 1;
        }
        faults.append(&mut replay.faults);
    }
    assert!(steps > 0);
    if let Some(out) = std::env::var_os("GLOWBERRY_CUBE_FAULTS") {
        std::fs::write(out, faults.join("\n")).unwrap();
    }
    assert!(
        faults.is_empty(),
        "{} faults in {steps} steps",
        faults.len()
    );
}
