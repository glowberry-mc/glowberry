//! Only listener chunks store positions. Sleeping sensors keep their place
//! in the shared block entity order without reading their chunk.
use super::{World, chunk::ChunkPos};
use crate::{
    block::{BlockWorld, Changes, Rules},
    block_entity::BlockEntityData,
    entity::saved,
};
use glowberry_block_updates::block::vanilla::redstone::sensor::range;
use glowberry_data::{
    BlockState, StaticRegistry, block,
    game_event::*,
    property::{SCULK_SENSOR_PHASE, SHRIEKING, SculkListeningPhase},
    tags,
};
use glowberry_nbt::{Compound, Tag};
use glowberry_protocol::packets::block::BlockPos;
use std::collections::HashMap;

impl Rules {
    pub(crate) fn register_listener(
        &mut self,
        block: glowberry_data::BlockId,
        handler: impl Fn(&mut World, &Rules, BlockPos, BlockState, GameEvent) + Send + Sync + 'static,
    ) {
        if let Some((_, listeners)) = self.listeners.iter_mut().find(|(id, _)| *id == block) {
            listeners.push(Box::new(handler));
        } else {
            self.listeners.push((block, vec![Box::new(handler)]));
        }
    }

    fn handlers(&self, state: BlockState) -> &[Listener] {
        self.listeners
            .iter()
            .find(|(id, _)| *id == state.block())
            .map_or(&[], |(_, list)| list)
    }

    pub(crate) fn register_vibration(&mut self, event: u16, frequency: u8) {
        assert!((1..=15).contains(&frequency));
        self.frequencies[usize::from(event)] = frequency;
    }

    pub(crate) fn register_vanilla_vibrations(&mut self) {
        for state in [block::SCULK_SENSOR, block::CALIBRATED_SCULK_SENSOR] {
            self.register_listener(state.block(), World::hear_sensor);
        }
        self.register_listener(block::SCULK_SHRIEKER.block(), World::hear_shrieker);
        let groups: &[&[u16]] = &[
            &[STEP, SWIM, FLAP, RESONATE_1],
            &[BOUNCE, HIT_GROUND, PROJECTILE_LAND, SPLASH, RESONATE_2],
            &[
                INSTRUMENT_PLAY,
                ITEM_INTERACT_FINISH,
                PROJECTILE_SHOOT,
                RESONATE_3,
            ],
            &[ELYTRA_GLIDE, ENTITY_ACTION, UNEQUIP, RESONATE_4],
            &[ENTITY_DISMOUNT, EQUIP, RESONATE_5],
            &[ENTITY_INTERACT, ENTITY_MOUNT, SHEAR, RESONATE_6],
            &[ENTITY_DAMAGE, RESONATE_7],
            &[DRINK, EAT, RESONATE_8],
            &[
                BLOCK_CLOSE,
                BLOCK_DETACH,
                BLOCK_DEACTIVATE,
                CONTAINER_CLOSE,
                RESONATE_9,
            ],
            &[
                BLOCK_ATTACH,
                BLOCK_OPEN,
                BLOCK_ACTIVATE,
                CONTAINER_OPEN,
                NOTE_BLOCK_PLAY,
                PRIME_FUSE,
                RESONATE_10,
            ],
            &[BLOCK_CHANGE, RESONATE_11],
            &[BLOCK_DESTROY, FLUID_PICKUP, RESONATE_12],
            &[BLOCK_PLACE, FLUID_PLACE, RESONATE_13],
            &[ENTITY_PLACE, LIGHTNING_STRIKE, TELEPORT, RESONATE_14],
            &[ENTITY_DIE, EXPLODE, RESONATE_15],
        ];
        for (index, group) in groups.iter().enumerate() {
            for &event in *group {
                self.register_vibration(event, index as u8 + 1);
            }
        }
    }

    fn frequency(&self, event: u16) -> u8 {
        self.frequencies
            .get(usize::from(event))
            .copied()
            .unwrap_or_default()
    }
}

pub(crate) fn centre(pos: BlockPos) -> [f64; 3] {
    [pos.x, pos.y, pos.z].map(|n| f64::from(n) + 0.5)
}

/// Who set off a game event, for the listeners that hold somebody to account.
/// Zero stands for nobody.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Cause {
    pub entity: u128,
    /// Who shot the entity, threw it or holds its reins.
    pub owner: u128,
    pub projectile: bool,
    /// A player answers for it.
    pub player: bool,
    /// Wardens take no notice.
    pub hushed: bool,
}

/// A vibration on its way to the listener that picked it.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Flight {
    pub event: u16,
    pub source: [f64; 3],
    pub distance: f32,
    /// Ticks to go.
    pub remaining: u8,
    /// Clients have been shown where it is heading.
    pub shown: bool,
    pub cause: Cause,
}

impl Flight {
    fn length(distance: f32) -> u8 {
        distance as u8
    }

    /// Where it has got to and how long clients should draw it for. After a
    /// reload it sets off again from the middle.
    pub fn show(&mut self, target: [f64; 3]) -> Option<([f64; 3], i32)> {
        if std::mem::replace(&mut self.shown, true) {
            return None;
        }
        let length = Self::length(self.distance);
        let left = self.remaining.min(length);
        let share = if length == 0 {
            0.
        } else {
            f64::from(length - left) / f64::from(length)
        };
        let from = std::array::from_fn(|i| self.source[i] + (target[i] - self.source[i]) * share);
        Some((from, left.into()))
    }

    /// Counts a tick and says whether it arrives on this one.
    pub fn advance(&mut self) -> bool {
        self.remaining = self.remaining.saturating_sub(1);
        self.remaining == 0
    }

    /// We save the selected event directly. A vanilla selector candidate
    /// that has yet to start travelling is not imported.
    pub fn load(listener: &Compound, range: f32) -> Option<Self> {
        let event = listener.compound("event")?;
        let id = StaticRegistry::get("minecraft:game_event")?.id_of(event.str("game_event")?)?;
        let Some([Tag::Double(x), Tag::Double(y), Tag::Double(z)]) = event.list("pos") else {
            return None;
        };
        let distance = event
            .float("distance")
            .filter(|d| (0.0..=range + 1.).contains(d))?;
        let owner = saved::read_uuid(event, "projectile_owner").unwrap_or_default();
        Some(Self {
            event: id as u16,
            source: [*x, *y, *z],
            distance,
            remaining: listener.int("event_delay").unwrap_or(1).clamp(0, 16) as u8,
            shown: false,
            cause: Cause {
                entity: saved::read_uuid(event, "source").unwrap_or_default(),
                owner,
                projectile: owner != 0,
                // The one who picks it up looks for them again.
                player: true,
                hushed: false,
            },
        })
    }

    /// A listener's saved form, with or without something in flight.
    pub fn save(flight: Option<&Self>) -> Compound {
        let mut listener = Compound::new()
            .with("event_delay", flight.map_or(0, |f| i32::from(f.remaining)))
            .with("selector", Compound::new().with("tick", -1i64));
        if let Some(flight) = flight {
            let name = StaticRegistry::get("minecraft:game_event").unwrap().entries
                [usize::from(flight.event)];
            let mut event = Compound::new()
                .with("game_event", name)
                .with("distance", flight.distance)
                .with("pos", Tag::list(flight.source.map(Tag::Double)));
            let Cause {
                entity,
                owner,
                projectile,
                ..
            } = flight.cause;
            for (key, uuid) in [
                ("source", entity),
                ("projectile_owner", if projectile { owner } else { 0 }),
            ] {
                if uuid != 0 {
                    event.insert(key, saved::uuid_words(uuid));
                }
            }
            listener.insert("event", event);
        }
        listener
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Sensor,
    Calibrated,
    Shrieker,
}

/// A block that listens. Only a vibration in flight or unknown saved keys
/// need an allocation.
#[derive(Clone, Debug)]
pub struct Sensor {
    kind: Kind,
    /// The frequency a sensor heard last, or the warning a shrieker is giving.
    pub last: u8,
    held: Option<Box<Held>>,
}

#[derive(Clone, Debug, Default)]
struct Held {
    extra: Compound,
    flight: Option<Flight>,
}

impl Sensor {
    pub fn new(state: BlockState) -> Self {
        Self {
            kind: if state.block() == block::SCULK_SHRIEKER.block() {
                Kind::Shrieker
            } else if range(state) == 16 {
                Kind::Calibrated
            } else {
                Kind::Sensor
            },
            last: 0,
            held: None,
        }
    }

    pub fn id(&self) -> &'static str {
        match self.kind {
            Kind::Sensor => "minecraft:sculk_sensor",
            Kind::Calibrated => "minecraft:calibrated_sculk_sensor",
            Kind::Shrieker => "minecraft:sculk_shrieker",
        }
    }

    /// The name of the number each kind saves.
    fn memory(&self) -> &'static str {
        match self.kind {
            Kind::Shrieker => "warning_level",
            _ => "last_vibration_frequency",
        }
    }

    pub fn extra(&self) -> Option<&Compound> {
        self.held.as_ref().map(|held| &held.extra)
    }

    pub(crate) fn flight(&self) -> Option<&Flight> {
        self.held.as_ref()?.flight.as_ref()
    }

    fn set_flight(&mut self, flight: Option<Flight>) {
        if flight.is_none() && self.extra().is_none_or(Compound::is_empty) {
            self.held = None;
        } else {
            self.held.get_or_insert_default().flight = flight;
        }
    }

    pub fn load(mut data: Compound) -> BlockEntityData {
        let mut sensor = Self {
            kind: match data.str("id") {
                Some("minecraft:calibrated_sculk_sensor") => Kind::Calibrated,
                Some("minecraft:sculk_shrieker") => Kind::Shrieker,
                _ => Kind::Sensor,
            },
            last: 0,
            held: None,
        };
        let memory = sensor.memory();
        sensor.last = data.int(memory).unwrap_or_default().clamp(0, 15) as u8;
        let flight = data
            .compound("listener")
            .and_then(|listener| Flight::load(listener, 16.));
        for key in ["id", "x", "y", "z", "keepPacked", memory, "listener"] {
            data.remove(key);
        }
        if data.compound("components").is_some_and(Compound::is_empty) {
            data.remove("components");
        }
        if flight.is_some() || !data.is_empty() {
            sensor.held = Some(Box::new(Held {
                extra: data,
                flight,
            }));
        }
        BlockEntityData::Sensor(sensor)
    }

    pub fn save(&self, mut data: Compound) -> Compound {
        data.insert("components", Compound::new());
        for (key, value) in self.extra().into_iter().flat_map(Compound::iter) {
            data.insert(key, value.clone());
        }
        data.with(self.memory(), i32::from(self.last))
            .with("listener", Flight::save(self.flight()))
    }
}

#[derive(Clone, Copy)]
pub(crate) struct GameEvent {
    pub id: u16,
    pub source: [f64; 3],
    pub origin: BlockPos,
    pub sneaking: bool,
    pub affected: Option<BlockState>,
    pub cause: Cause,
}

fn distance(a: [f64; 3], b: [f64; 3]) -> f32 {
    (0..3).map(|i| (a[i] - b[i]).powi(2)).sum::<f64>().sqrt() as f32
}

impl GameEvent {
    fn quiet(self) -> bool {
        self.sneaking && tags::game_event::IGNORE_VIBRATIONS_SNEAKING.contains(self.id)
    }

    /// Quiet feet and wool make no vibrations.
    fn muffled(self) -> bool {
        self.quiet()
            || self
                .affected
                .is_some_and(|s| tags::block::DAMPENS_VIBRATIONS.contains(s.block().0))
    }

    fn flight(self, distance: f32) -> Flight {
        Flight {
            event: self.id,
            source: self.source,
            distance,
            remaining: Flight::length(distance).max(1),
            shown: false,
            cause: self.cause,
        }
    }

    pub(crate) fn in_range(self, pos: BlockPos, radius: u8) -> bool {
        within(self.origin, pos, radius)
    }
}

pub(super) fn within(a: BlockPos, b: BlockPos, radius: u8) -> bool {
    let delta = [a.x.abs_diff(b.x), a.y.abs_diff(b.y), a.z.abs_diff(b.z)];
    let radius = u32::from(radius);
    delta.iter().all(|&d| d <= radius)
        && delta.iter().map(|d| d * d).sum::<u32>() <= radius * radius
}

pub(crate) type Listener =
    Box<dyn Fn(&mut World, &Rules, BlockPos, BlockState, GameEvent) + Send + Sync>;

pub(super) struct Listeners {
    chunks: HashMap<ChunkPos, Vec<BlockPos>, std::hash::BuildHasherDefault<super::ChunkHasher>>,
    // Fold the chunk grid onto a 16 by 16 tile. A collision only causes
    // an extra search. Counts change once per occupied chunk, not per event.
    nearby: [u32; 256],
    // A loaded flight also waits one turn, but cannot be replaced.
    starts: HashMap<BlockPos, Start>,
    /// Listeners that move share the counts above, but not the positions.
    ears: Option<Box<MobListeners>>,
    /// Who kept something from hearing them by sneaking.
    slipped: Vec<u128>,
}

/// Dispatch in registration order. Only a mob's own turn uses the index.
#[derive(Default)]
struct MobListeners {
    ordered: Vec<Ear>,
    slots: HashMap<u128, usize>,
    prey: usize,
}

/// What a mob has ears for.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Listens {
    /// Anything a warden can hunt by. It also counts who slips past.
    Prey,
    /// Note blocks and jukeboxes.
    Tunes,
}

impl Listens {
    fn hears(self, event: u16) -> bool {
        match self {
            Self::Prey => tags::game_event::WARDEN_CAN_LISTEN,
            Self::Tunes => tags::game_event::ALLAY_CAN_LISTEN,
        }
        .contains(event)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Hearing {
    Open,
    /// It has ears for this place alone.
    Only(BlockPos),
    /// A vibration is on its way already.
    Waiting,
    Shut,
}

/// What a mob hears. It takes the event on its own turn.
struct Ear {
    entity: u128,
    /// Its network id, which removals go by.
    id: i32,
    eyes: [f64; 3],
    chunk: ChunkPos,
    range: u8,
    listens: Listens,
    /// When it last moved. One that stops saying where it is has stopped
    /// listening.
    seen: i64,
    /// It has no attention to spare.
    hearing: Hearing,
    heard: Option<(i64, Flight)>,
}

#[derive(PartialEq)]
enum Start {
    Choosing,
    Resuming,
}

impl Default for Listeners {
    fn default() -> Self {
        Self {
            chunks: HashMap::default(),
            nearby: [0; 256],
            starts: HashMap::new(),
            ears: None,
            slipped: Vec::new(),
        }
    }
}

fn tile(pos: ChunkPos) -> usize {
    ((pos.x & 15) | (pos.z & 15) << 4) as usize
}

impl Listeners {
    fn count(&mut self, pos: ChunkPos, add: bool) {
        for x in pos.x - 1..=pos.x + 1 {
            for z in pos.z - 1..=pos.z + 1 {
                let count = &mut self.nearby[tile(ChunkPos { x, z })];
                if add {
                    *count += 1;
                } else {
                    *count -= 1;
                }
            }
        }
    }

    fn ordered(&self) -> &[Ear] {
        self.ears.as_ref().map_or(&[], |ears| &ears.ordered)
    }

    pub(super) fn begin_tick(&mut self, time: i64) {
        self.starts.clear();
        if self.ordered().iter().any(|ear| ear.seen + 1 < time) {
            self.keep_ears(|ear| ear.seen + 1 >= time);
        }
    }

    fn keep_ears(&mut self, keep: impl Fn(&Ear) -> bool) {
        let Some(mut ears) = self.ears.take() else {
            return;
        };
        // Stable compaction moves the survivors. Reindex them as we go.
        ears.slots.clear();
        ears.prey = 0;
        ears.ordered.retain(|ear| {
            if keep(ear) {
                ears.slots.insert(ear.entity, ears.slots.len());
                ears.prey += usize::from(ear.listens == Listens::Prey);
                true
            } else {
                self.count(ear.chunk, false);
                false
            }
        });
        // Free both tables when the last listener goes.
        if !ears.ordered.is_empty() {
            self.ears = Some(ears);
        }
    }

    pub(super) fn load(&mut self, rules: &Rules, pos: ChunkPos, chunk: &super::chunk::Chunk) {
        for &(kind, _) in &rules.listeners {
            chunk.block_positions(pos, kind, |at| {
                self.add(at);
                let local = super::LocalPos::from_block(at).unwrap();
                if matches!(chunk.block_entity(local).map(|be| &be.data),
                    Some(BlockEntityData::Sensor(sensor)) if sensor.flight().is_some())
                {
                    self.starts.insert(at, Start::Resuming);
                }
            });
        }
    }

    fn add(&mut self, pos: BlockPos) {
        let key = ChunkPos::of_block(pos);
        let list = self.chunks.entry(key).or_default();
        list.push(pos);
        if list.len() == 1 {
            self.count(key, true);
        }
    }

    pub(super) fn changed(
        &mut self,
        rules: &Rules,
        pos: BlockPos,
        old: BlockState,
        state: BlockState,
    ) {
        if !rules.handlers(old).is_empty() {
            self.starts.remove(&pos);
            let key = ChunkPos::of_block(pos);
            if let Some(list) = self.chunks.get_mut(&key) {
                list.retain(|p| *p != pos);
                if list.is_empty() {
                    self.chunks.remove(&key);
                    self.count(key, false);
                }
            }
        }
        if !rules.handlers(state).is_empty() {
            self.add(pos);
        }
    }

    pub(super) fn unload(&mut self, chunk: ChunkPos) {
        if let Some(list) = self.chunks.remove(&chunk) {
            self.count(chunk, false);
            for pos in list {
                self.starts.remove(&pos);
            }
        }
    }
}

const JUKEBOX_REACH: u8 = 10;

impl World {
    pub(crate) fn listening(&self) -> bool {
        !self.listeners.chunks.is_empty() || self.listeners.ears.is_some()
    }

    /// Files a mob's ears where it now stands.
    pub(crate) fn file_ears(
        &mut self,
        (id, entity): (i32, u128),
        eyes: [f64; 3],
        range: u8,
        (listens, hearing): (Listens, Hearing),
    ) {
        let time = self.game_time();
        let chunk = ChunkPos::containing(eyes[0], eyes[2]);
        let listeners = &mut self.listeners;
        let ears = listeners.ears.get_or_insert_default();
        let previous = ears.slots.get(&entity).copied();
        if let Some(queue) = &mut self.debug_events
            && queue.subscriptions.listeners
            && previous.is_none_or(|index| {
                let ear = &ears.ordered[index];
                ear.chunk != chunk
                    || (ear.eyes[1].floor() as i32 >> 4) != (eyes[1].floor() as i32 >> 4)
            })
        {
            use glowberry_protocol::packets::play::EntityListener;
            queue.listener(super::DebugUpdate::Entity(EntityListener(id, range)));
            if listens == Listens::Tunes {
                queue.listener(super::DebugUpdate::Entity(EntityListener(
                    id,
                    JUKEBOX_REACH,
                )));
            }
        }
        let Some(index) = previous else {
            ears.slots.insert(entity, ears.ordered.len());
            ears.prey += usize::from(listens == Listens::Prey);
            ears.ordered.push(Ear {
                entity,
                id,
                eyes,
                chunk,
                range,
                listens,
                seen: time,
                hearing,
                heard: None,
            });
            listeners.count(chunk, true);
            return;
        };
        let ear = &mut ears.ordered[index];
        let old = ear.chunk;
        ear.id = id;
        (ear.eyes, ear.chunk, ear.seen, ear.hearing) = (eyes, chunk, time, hearing);
        if old != chunk {
            listeners.count(old, false);
            listeners.count(chunk, true);
        }
    }

    /// How many mobs are listening and whether that takes any memory.
    #[cfg(test)]
    pub(crate) fn ears(&self) -> (usize, bool) {
        (
            self.listeners.ordered().len(),
            self.listeners.ears.is_some(),
        )
    }

    /// The network ids of those who can hear the jukebox at `pos`.
    pub(crate) fn audience(&self, pos: BlockPos) -> Vec<i32> {
        let ears = self.listeners.ordered().iter();
        ears.filter(|ear| ear.listens == Listens::Tunes)
            .filter(|ear| within(pos, crate::entity::mob::block_at(ear.eyes), JUKEBOX_REACH))
            .map(|ear| ear.id)
            .collect()
    }

    /// Entities that have left the world hear nothing more.
    pub(crate) fn close_ears(&mut self, gone: &[i32]) {
        if self
            .listeners
            .ordered()
            .iter()
            .any(|ear| gone.contains(&ear.id))
        {
            self.listeners.keep_ears(|ear| !gone.contains(&ear.id));
        }
    }

    /// Whoever has slipped past a listener since the last call.
    pub(crate) fn take_slipped(&mut self) -> Vec<u128> {
        std::mem::take(&mut self.listeners.slipped)
    }

    /// Notes who slipped past something at `pos`. It needn't have been able to
    /// hear them, only not to have a vibration on its way already.
    fn slip_past(&mut self, event: GameEvent, pos: BlockPos, range: u8, waiting: bool) {
        if !waiting && event.cause.player && event.quiet() && event.in_range(pos, range) {
            self.listeners.slipped.push(event.cause.entity);
        }
    }

    /// What a mob caught before this tick, now that it turns to it.
    pub(crate) fn take_heard(&mut self, entity: u128) -> Option<Flight> {
        let time = self.game_time();
        let ears = self.listeners.ears.as_mut()?;
        let ear = &mut ears.ordered[*ears.slots.get(&entity)?];
        let (_, flight) = ear.heard.take_if(|(at, _)| *at < time)?;
        Some(flight)
    }

    /// Holds `cause` responsible for the events until it is called again.
    pub(crate) fn blame(&mut self, cause: Cause) -> Cause {
        std::mem::replace(&mut self.cause, cause)
    }

    /// [`Self::game_event`] for an event with a cause of its own.
    pub(crate) fn caused_event(
        &mut self,
        rules: &Rules,
        id: u16,
        source: [f64; 3],
        sneaking: bool,
        cause: Cause,
    ) {
        let before = self.blame(cause);
        self.game_event(rules, id, source, sneaking, None);
        self.blame(before);
    }

    #[inline]
    pub(crate) fn game_event(
        &mut self,
        rules: &Rules,
        id: u16,
        source: [f64; 3],
        sneaking: bool,
        affected: Option<BlockState>,
    ) {
        self.post_event(rules, id, source, sneaking, affected);
    }

    /// Return whether the listener grid found an audience for local effects.
    #[inline]
    pub(crate) fn post_event(
        &mut self,
        rules: &Rules,
        id: u16,
        source: [f64; 3],
        sneaking: bool,
        affected: Option<BlockState>,
    ) -> bool {
        #[cfg(test)]
        if let Some(trace) = &mut self.trace {
            trace.push(super::Traced::Heard(id, source));
            trace.push(super::Traced::Sent(id, source, self.cause, affected));
        }
        if !self.listening() {
            return false;
        }
        let [x, y, z] = source.map(|v| v.floor() as i32);
        let origin = BlockPos::new(x, y, z);
        let chunk = ChunkPos::of_block(origin);
        if self.listeners.nearby[tile(chunk)] != 0 {
            self.dispatch(
                rules,
                chunk,
                GameEvent {
                    id,
                    source,
                    origin,
                    sneaking,
                    affected,
                    cause: self.cause,
                },
            );
            return true;
        }
        false
    }

    #[inline(never)]
    fn dispatch(&mut self, rules: &Rules, chunk: ChunkPos, event: GameEvent) {
        // A callback can change blocks. Snapshot the recipients before delivery.
        let mut targets = smallvec::SmallVec::<[BlockPos; 8]>::new();
        for x in chunk.x - 1..=chunk.x + 1 {
            for z in chunk.z - 1..=chunk.z + 1 {
                if let Some(list) = self.listeners.chunks.get(&ChunkPos { x, z }) {
                    targets.extend_from_slice(list);
                }
            }
        }
        if let Some(queue) = &mut self.debug_events
            && (!targets.is_empty() || self.listeners.ears.is_some())
        {
            queue.push(glowberry_protocol::packets::play::DebugEvent::Game(
                event.id,
                event.source,
            ));
        }
        for pos in targets {
            let state = self.block(pos);
            for receive in rules.handlers(state) {
                receive(self, rules, pos, state, event);
            }
        }
        self.reach_ears(rules, event);
    }

    fn reach_ears(&mut self, rules: &Rules, event: GameEvent) {
        let Some(ears) = &self.listeners.ears else {
            return;
        };
        let count = ears.ordered.len();
        let prey = ears.prey > 0 && Listens::Prey.hears(event.id);
        let tunes = ears.prey < count && Listens::Tunes.hears(event.id);
        if !prey && !tunes {
            return;
        }
        if event.quiet() {
            for index in 0..count {
                let ear = &self.listeners.ordered()[index];
                if ear.listens != Listens::Prey {
                    continue;
                }
                let at = crate::entity::mob::block_at(ear.eyes);
                self.slip_past(
                    event,
                    at,
                    ear.range,
                    ear.hearing == Hearing::Waiting || ear.heard.is_some(),
                );
            }
        }
        if event.muffled() {
            return;
        }
        let time = self.game_time();
        let freq = rules.frequency(event.id);
        for index in 0..count {
            let ear = &self.listeners.ordered()[index];
            let at = crate::entity::mob::block_at(ear.eyes);
            let attentive = match ear.hearing {
                Hearing::Open => true,
                Hearing::Only(place) => place == event.origin,
                Hearing::Waiting | Hearing::Shut => false,
            };
            let interested = match ear.listens {
                Listens::Prey => prey,
                Listens::Tunes => tunes,
            };
            if !attentive
                || !interested
                || ear.listens == Listens::Prey && event.cause.hushed
                || ear.entity == event.cause.entity
                || !event.in_range(at, ear.range)
            {
                continue;
            }
            let distance = distance(event.source, ear.eyes);
            if ear.heard.is_some_and(|(when, held)| {
                when != time
                    || distance > held.distance
                    || distance == held.distance && freq <= rules.frequency(held.event)
            }) || crate::game::ray::vibration_blocked(self, centre(event.origin), centre(at))
            {
                continue;
            }
            self.listeners.ears.as_mut().unwrap().ordered[index].heard =
                Some((time, event.flight(distance)));
        }
    }

    // An entity straddling an edge or farmland can still be supported by a
    // neighbouring block in its footprint.
    pub(crate) fn step_floor(&self, pos: [f64; 3], before: [f64; 3], half: f64) -> BlockState {
        let [x, y, z] = pos;
        match self.support(pos, before, half) {
            Some(at) => self.block(at),
            None => self.block(crate::entity::mob::block_at([x, y - 0.01, z])),
        }
    }

    /// The block whose sound a step on that floor makes, which is the one
    /// under anything as thin as a carpet.
    pub(crate) fn tread_floor(&self, pos: [f64; 3], before: [f64; 3], half: f64) -> BlockState {
        let [x, y, z] = pos;
        let below = crate::entity::mob::block_at([x, y - 0.2, z]);
        self.block(match self.support(pos, before, half) {
            // A fence reaches up into the cell above its own.
            Some(at) if at.y < below.y => at,
            Some(at) => BlockPos { y: below.y, ..at },
            None => below,
        })
    }

    /// The block that holds up a body `half` as wide again at `pos`.
    fn support(&self, pos: [f64; 3], before: [f64; 3], half: f64) -> Option<BlockPos> {
        let y = pos[1];
        let top = (y - 0.01).floor() as i32;
        // A landing can carry the feet past the edge that caught the fall.
        for [x, _, z] in [pos, before] {
            let mut floor = None;
            let mut nearest = f64::INFINITY;
            for bx in (x - half).floor() as i32..=(x + half).floor() as i32 {
                for bz in (z - half).floor() as i32..=(z + half).floor() as i32 {
                    let d = (x - f64::from(bx) - 0.5).powi(2) + (z - f64::from(bz) - 0.5).powi(2);
                    let holds = |at: &BlockPos| {
                        let shape = self.block(*at).data().collision;
                        let up = y - f64::from(at.y);
                        shape.boxes().iter().any(|b| (b.max[1] - up).abs() < 1e-6)
                    };
                    let cells = [top, top - 1].map(|by| BlockPos::new(bx, by, bz));
                    if d < nearest
                        && let Some(at) = cells.into_iter().find(holds)
                    {
                        nearest = d;
                        floor = Some(at);
                    }
                }
            }
            if floor.is_some() {
                return floor;
            }
        }
        None
    }

    pub(crate) fn foot_event(
        &mut self,
        rules: &Rules,
        id: u16,
        source: [f64; 3],
        before: [f64; 3],
        half: f64,
        sneaking: bool,
    ) {
        #[cfg(test)]
        if !self.listening()
            && let Some(trace) = &mut self.trace
        {
            trace.push(super::Traced::Heard(id, source));
        }
        if !self.listening() {
            return;
        }
        let origin = BlockPos::new(
            source[0].floor() as i32,
            source[1].floor() as i32,
            source[2].floor() as i32,
        );
        if self.listeners.nearby[tile(ChunkPos::of_block(origin))] != 0 {
            let floor = self.step_floor(source, before, half);
            self.game_event(rules, id, source, sneaking, Some(floor));
        }
    }

    fn hear_sensor(&mut self, rules: &Rules, pos: BlockPos, state: BlockState, event: GameEvent) {
        let freq = rules.frequency(event.id);
        if freq == 0 || !tags::game_event::VIBRATIONS.contains(event.id) {
            return;
        }
        if event.quiet() {
            let waiting = self.block_entity(pos).is_some_and(
                |be| matches!(&be.data, BlockEntityData::Sensor(s) if s.flight().is_some()),
            );
            self.slip_past(event, pos, range(state), waiting);
        }
        if event.muffled()
            || pos == event.origin && matches!(event.id, BLOCK_PLACE | BLOCK_DESTROY)
            || state.get(SCULK_SENSOR_PHASE) != Some(SculkListeningPhase::Inactive)
        {
            return;
        }
        self.catch_event(rules, pos, state, event, range(state));
    }

    /// Shriekers only care for a sensor's click, and for who made it.
    fn hear_shrieker(&mut self, rules: &Rules, pos: BlockPos, state: BlockState, event: GameEvent) {
        if tags::game_event::SHRIEKER_CAN_LISTEN.contains(event.id)
            && event.cause.player
            && state.get(SHRIEKING) == Some(false)
        {
            self.catch_event(rules, pos, state, event, 8);
        }
    }

    fn catch_event(
        &mut self,
        rules: &Rules,
        pos: BlockPos,
        state: BlockState,
        event: GameEvent,
        radius: u8,
    ) {
        if !event.in_range(pos, radius) {
            return;
        }
        let target = centre(pos);
        let distance = distance(event.source, target);
        let freq = rules.frequency(event.id);
        let held = match self.block_entity(pos).map(|be| &be.data) {
            Some(BlockEntityData::Sensor(sensor)) => sensor.flight().copied(),
            None => None,
            _ => return,
        };
        if held.is_some_and(|held| {
            self.listeners.starts.get(&pos) != Some(&Start::Choosing)
                || distance > held.distance
                || distance == held.distance && freq <= rules.frequency(held.event)
        }) {
            return;
        }
        if radius == 16 {
            let filter =
                BlockWorld::new(self, rules, &mut Changes::default()).sensor_filter(pos, state);
            if filter != 0 && filter != freq {
                return;
            }
        }
        if crate::game::ray::vibration_blocked(self, centre(event.origin), target) {
            return;
        }
        if held.is_none() {
            self.listeners.starts.insert(pos, Start::Choosing);
            self.wake_inventory_at(pos);
        }
        let flight = Some(event.flight(distance));
        if let Some(be) = self.block_entity_mut(pos) {
            if let BlockEntityData::Sensor(sensor) = &mut be.data {
                sensor.set_flight(flight);
            }
        } else {
            let mut sensor = Sensor::new(state);
            sensor.set_flight(flight);
            self.set_block_entity(pos, BlockEntityData::Sensor(sensor));
        }
    }

    pub(crate) fn tick_sensor(
        &mut self,
        index: usize,
        pos: BlockPos,
        rules: &Rules,
        changes: &mut Changes,
        view: crate::game::Present<'_>,
    ) -> Listened {
        let mut listened = Listened::default();
        if self.listeners.starts.contains_key(&pos)
            || !super::scheduled::TickStorage::ready(self, ChunkPos::of_block(pos))
        {
            return listened;
        }
        let Some(BlockEntityData::Sensor(sensor)) =
            self.block_entity_mut(pos).map(|be| &mut be.data)
        else {
            return listened;
        };
        let Some(flight) = sensor.held.as_mut().and_then(|held| held.flight.as_mut()) else {
            self.sleep_inventory(index);
            return listened;
        };
        listened.shown = flight.show(centre(pos));
        if !flight.advance() {
            return listened;
        }
        let flight = *flight;
        sensor.set_flight(None);
        let freq = rules.frequency(flight.event);
        if sensor.kind != Kind::Shrieker {
            sensor.last = freq;
        }
        let shrieker = sensor.kind == Kind::Shrieker;
        self.sleep_inventory(index);
        if shrieker {
            listened.shriek = Some(flight.cause);
            return listened;
        }
        // Power uses the two block centres. Flight time used the exact source.
        let distance = distance(flight.source.map(|v| v.floor() + 0.5), centre(pos));
        let state = self.block(pos);
        if freq != 0 && state.get(SCULK_SENSOR_PHASE) == Some(SculkListeningPhase::Inactive) {
            let before = self.blame(flight.cause);
            let mut level = BlockWorld::new(self, rules, changes).with_entities(view.for_blocks());
            level.activate_sensor(pos, state, distance, freq);
            listened.effects = level.effects;
            self.blame(before);
        }
        listened
    }

    /// The warning a shrieker is halfway through giving.
    pub(crate) fn shrieker_warning(&self, pos: BlockPos) -> u8 {
        match self.block_entity(pos).map(|be| &be.data) {
            Some(BlockEntityData::Sensor(sensor)) => sensor.last,
            _ => 0,
        }
    }

    pub(crate) fn set_shrieker_warning(&mut self, pos: BlockPos, level: u8) {
        if self.shrieker_warning(pos) == level {
            return;
        }
        if let Some(BlockEntityData::Sensor(sensor)) =
            self.block_entity_mut(pos).map(|be| &mut be.data)
        {
            sensor.last = level;
        }
    }
}

/// What came of a listening block's turn.
#[derive(Default)]
pub(crate) struct Listened {
    /// A vibration set off from here and takes this long.
    pub shown: Option<([f64; 3], i32)>,
    pub effects: Vec<crate::block::Effect>,
    /// It reached a shrieker.
    pub shriek: Option<Cause>,
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn moving_listeners_match_an_ordered_list() {
        use crate::checks::compare;

        #[derive(Clone, Copy, Debug)]
        enum Step {
            File(i32, i32),
            Remove(i32),
            Play(u16, i32),
        }
        let kind = |id: i32| {
            if id % 2 == 0 {
                Listens::Tunes
            } else {
                Listens::Prey
            }
        };
        let eyes = |x: i32| [f64::from(x) + 0.5, 64.5, 0.5];
        let rules = Rules::vanilla();
        super::super::tests::scratch_world("moving-listeners", |world| {
            compare(
                0..48,
                |rng| {
                    (0..160)
                        .map(|_| {
                            let id = rng.below(16) as i32 + 1;
                            let x = rng.below(48) as i32 - 16;
                            match rng.below(12) {
                                0 => Step::Remove(id),
                                1 => Step::Play(STEP, x),
                                2 => Step::Play(NOTE_BLOCK_PLAY, x),
                                _ => Step::File(id, x),
                            }
                        })
                        .collect()
                },
                |_| vec![],
                |steps| {
                    world.listeners = Listeners::default();
                    let mut plain = Vec::<(i32, i32, i64)>::new();
                    for &step in steps {
                        match step {
                            Step::File(id, x) => {
                                world.file_ears(
                                    (id, id as u128),
                                    eyes(x),
                                    16,
                                    (kind(id), Hearing::Open),
                                );
                                let entry = (id, x, world.game_time());
                                if let Some(old) = plain.iter_mut().find(|old| old.0 == id) {
                                    *old = entry;
                                } else {
                                    plain.push(entry);
                                }
                            }
                            Step::Remove(id) => {
                                world.close_ears(&[id]);
                                plain.retain(|ear| ear.0 != id);
                            }
                            Step::Play(event, x) => {
                                world.game_event(&rules, event, eyes(x), false, None);
                                let expected: Vec<_> = plain
                                    .iter()
                                    .filter(|&&(id, at, _)| {
                                        kind(id).hears(event) && at.abs_diff(x) <= 16
                                    })
                                    .map(|ear| ear.0)
                                    .collect();
                                let actual: Vec<_> = world
                                    .listeners
                                    .ordered()
                                    .iter()
                                    .filter(|ear| ear.heard.is_some())
                                    .map(|ear| ear.id)
                                    .collect();
                                assert_eq!(actual, expected);
                                world.begin_tick(world.game_time() + 1);
                                plain.retain(|ear| ear.2 + 1 >= world.game_time());
                                for &(id, _, _) in &plain {
                                    let heard =
                                        world.take_heard(id as u128).map(|flight| flight.event);
                                    assert_eq!(heard, expected.contains(&id).then_some(event));
                                }
                            }
                        }
                        assert_eq!(world.ears(), (plain.len(), !plain.is_empty()));
                    }
                    Ok(())
                },
            );
        });
    }

    /// Only the listener work of an idle tick, without AI or world generation.
    #[test]
    #[ignore = "timing, run in release mode"]
    fn idle_listener_benchmark() {
        use std::{
            hint::black_box,
            time::{Duration, Instant},
        };
        eprintln!("Mob: {} bytes", size_of::<crate::entity::mob::Mob>());
        super::super::tests::scratch_world("idle-listeners", |world| {
            for count in [10, 100, 500] {
                let mut tick = || {
                    world.begin_tick(world.game_time() + 1);
                    for id in 1..=count {
                        let uuid = id as u128;
                        black_box(world.take_heard(uuid));
                        world.file_ears(
                            (id, uuid),
                            [f64::from(id % 16), 64., f64::from(id / 16)],
                            16,
                            (Listens::Tunes, Hearing::Open),
                        );
                    }
                };
                tick();
                let start = Instant::now();
                let mut ticks = 0;
                while start.elapsed() < Duration::from_secs(9) {
                    for _ in 0..100 {
                        tick();
                    }
                    ticks += 100;
                }
                let elapsed = start.elapsed();
                eprintln!("{count} idle listeners: {:?} per tick", elapsed / ticks);
            }
        });
    }

    #[test]
    fn registered_blocks_receive_events_independently_of_sensor_filters() {
        super::super::tests::scratch_world("event-listener", |world| {
            let mut rules = Rules::vanilla();
            for &id in tags::game_event::VIBRATIONS.ids() {
                assert_ne!(rules.frequency(id), 0, "missing event {id}");
            }
            use glowberry_mod_api::Registrar;
            let mut mods = crate::compiled_mods::Registrations::default();
            let (tx, rx) = std::sync::mpsc::channel();
            mods.listen(
                "minecraft:lodestone",
                1,
                Box::new(move |event| tx.send(event).unwrap()),
            )
            .unwrap();
            mods.vibration("minecraft:item_interact_start", 6).unwrap();
            mods.vibration("minecraft:step", 15).unwrap();
            mods.install_events(&mut rules);
            let rules = Arc::new(rules);
            world.block_rules = rules.clone();
            let at = BlockPos::new(-1, 0, 0);
            let sensor = BlockPos::new(2, 0, 0);
            world.set_block(at, block::LODESTONE);
            world.set_block(sensor, block::SCULK_SENSOR);
            world.game_event(&rules, ITEM_INTERACT_START, [0.5; 3], true, None);
            let heard = rx.try_recv().unwrap();
            assert_eq!(heard.event, "minecraft:item_interact_start");
            assert!(heard.sneaking);
            world.set_block(at, block::AIR);
            // Not in #minecraft:vibrations, so the sensor ignores it despite a frequency.
            world.game_event(&rules, ITEM_INTERACT_START, [0.5; 3], false, None);
            let BlockEntityData::Sensor(data) = &world.block_entity(sensor).unwrap().data else {
                panic!()
            };
            assert!(data.flight().is_none());
            // In #minecraft:vibrations, so the sensor hears it with the overridden frequency.
            world.game_event(&rules, STEP, [0.5; 3], false, None);
            let BlockEntityData::Sensor(data) = &world.block_entity(sensor).unwrap().data else {
                panic!()
            };
            let flight = data.flight().unwrap();
            assert_eq!(flight.remaining, 2);
            assert_eq!(rules.frequency(flight.event), 15);
            assert!(rx.try_recv().is_err());
            world.set_block(sensor, block::AIR);
            assert!(!world.listening());
        });
    }
}
