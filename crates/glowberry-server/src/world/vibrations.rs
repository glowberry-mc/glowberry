//! Only chunks with listeners have an index. The tick list contains only
//! sensors choosing or receiving a vibration, never idle listeners.
use super::{World, chunk::ChunkPos};
use crate::{
    block::{BlockWorld, Changes, Rules},
    block_entity::BlockEntityData,
};
use glowberry_block_updates::block::vanilla::redstone::sensor::range;
use glowberry_data::{
    BlockState, StaticRegistry, block,
    game_event::*,
    property::{SCULK_SENSOR_PHASE, SculkListeningPhase},
    tags,
};
use glowberry_nbt::{Compound, Tag};
use glowberry_protocol::packets::block::BlockPos;
use std::collections::HashMap;

fn frequency(event: u16) -> u8 {
    match event {
        STEP | SWIM | FLAP | RESONATE_1 => 1,
        BOUNCE | HIT_GROUND | PROJECTILE_LAND | SPLASH | RESONATE_2 => 2,
        INSTRUMENT_PLAY | ITEM_INTERACT_FINISH | PROJECTILE_SHOOT | RESONATE_3 => 3,
        ELYTRA_GLIDE | ENTITY_ACTION | UNEQUIP | RESONATE_4 => 4,
        ENTITY_DISMOUNT | EQUIP | RESONATE_5 => 5,
        ENTITY_INTERACT | ENTITY_MOUNT | SHEAR | RESONATE_6 => 6,
        ENTITY_DAMAGE | RESONATE_7 => 7,
        DRINK | EAT | RESONATE_8 => 8,
        BLOCK_CLOSE | BLOCK_DETACH | BLOCK_DEACTIVATE | CONTAINER_CLOSE | RESONATE_9 => 9,
        BLOCK_ATTACH | BLOCK_OPEN | BLOCK_ACTIVATE | CONTAINER_OPEN | NOTE_BLOCK_PLAY
        | PRIME_FUSE | RESONATE_10 => 10,
        BLOCK_CHANGE | RESONATE_11 => 11,
        BLOCK_DESTROY | FLUID_PICKUP | RESONATE_12 => 12,
        BLOCK_PLACE | FLUID_PLACE | RESONATE_13 => 13,
        ENTITY_PLACE | LIGHTNING_STRIKE | TELEPORT | RESONATE_14 => 14,
        ENTITY_DIE | EXPLODE | RESONATE_15 => 15,
        _ => 0,
    }
}

pub(super) fn is_sensor(state: BlockState) -> bool {
    state.block() == block::SCULK_SENSOR.block()
        || state.block() == block::CALIBRATED_SCULK_SENSOR.block()
}

pub(crate) fn centre(pos: BlockPos) -> [f64; 3] {
    [pos.x, pos.y, pos.z].map(|n| f64::from(n) + 0.5)
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Reading {
    distance: f32,
    event: u16,
    offset: [i8; 3],
    pub(super) remaining: u8,
    pub last: u8,
    calibrated: bool,
}

// The usual sensor fits beside the block entity discriminant. Only imported
// sensors carrying extra keys need a separate allocation.
#[derive(Clone, Debug)]
pub enum Sensor {
    Plain(Reading),
    Custom(Box<(Reading, Compound)>),
}

impl Sensor {
    pub fn reading(&self) -> &Reading {
        match self {
            Self::Plain(value) => value,
            Self::Custom(data) => &data.0,
        }
    }
    fn reading_mut(&mut self) -> &mut Reading {
        match self {
            Self::Plain(value) => value,
            Self::Custom(data) => &mut data.0,
        }
    }
    pub fn extra(&self) -> Option<&Compound> {
        match self {
            Self::Plain(_) => None,
            Self::Custom(data) => Some(&data.1),
        }
    }
}

impl Reading {
    pub fn new(state: BlockState) -> Self {
        Self {
            calibrated: range(state) == 16,
            ..Self::default()
        }
    }
    pub fn id(self) -> &'static str {
        if self.calibrated {
            "minecraft:calibrated_sculk_sensor"
        } else {
            "minecraft:sculk_sensor"
        }
    }
    pub fn load(mut data: Compound) -> BlockEntityData {
        let mut sensor = Self {
            calibrated: data.str("id") == Some("minecraft:calibrated_sculk_sensor"),
            last: data
                .int("last_vibration_frequency")
                .unwrap_or_default()
                .clamp(0, 15) as u8,
            ..Self::default()
        };
        if let Some(listener) = data.compound("listener")
            && let Some(event) = listener.compound("event")
            && let Some(name) = event.str("game_event")
            && let Some(id) = StaticRegistry::get("minecraft:game_event")
                .unwrap()
                .id_of(name)
            && frequency(id as u16) != 0
            && let Some([Tag::Double(x), Tag::Double(y), Tag::Double(z)]) = event.list("pos")
            && let Some(distance) = event.float("distance").filter(|d| (0.0..=16.0).contains(d))
        {
            sensor.event = id as u16;
            sensor.distance = distance;
            sensor.remaining = listener.int("event_delay").unwrap_or(1).clamp(1, 16) as u8;
            sensor.offset = [("x", x), ("y", y), ("z", z)]
                .map(|(key, n)| (n.floor() - f64::from(data.int(key).unwrap_or_default())) as i8);
        }
        for key in [
            "id",
            "x",
            "y",
            "z",
            "keepPacked",
            "last_vibration_frequency",
            "listener",
        ] {
            data.remove(key);
        }
        if data.compound("components").is_some_and(Compound::is_empty) {
            data.remove("components");
        }
        BlockEntityData::Sensor(if data.is_empty() {
            Sensor::Plain(sensor)
        } else {
            Sensor::Custom(Box::new((sensor, data)))
        })
    }
    pub fn save(self, pos: BlockPos, mut data: Compound, extra: Option<&Compound>) -> Compound {
        let mut listener = Compound::new()
            .with("event_delay", i32::from(self.remaining))
            .with("selector", Compound::new().with("tick", -1i64));
        if self.remaining > 0 {
            let source = centre(pos);
            let coords: [Tag; 3] =
                std::array::from_fn(|i| Tag::Double(source[i] + f64::from(self.offset[i])));
            let name =
                StaticRegistry::get("minecraft:game_event").unwrap().entries[self.event as usize];
            listener.insert(
                "event",
                Compound::new()
                    .with("game_event", name)
                    .with("distance", self.distance)
                    .with("pos", Tag::list(coords)),
            );
        }
        data.insert("components", Compound::new());
        if let Some(extra) = extra {
            for (key, value) in extra.iter() {
                data.insert(key, value.clone());
            }
        }
        data.with("last_vibration_frequency", i32::from(self.last))
            .with("listener", listener)
    }
}

#[derive(Default)]
pub(super) struct Listeners {
    chunks: HashMap<ChunkPos, Vec<BlockPos>>,
    pending: Vec<(BlockPos, i64)>,
}

impl Listeners {
    pub(super) fn add(&mut self, pos: BlockPos, resume: Option<i64>) {
        self.chunks
            .entry(ChunkPos::of_block(pos))
            .or_default()
            .push(pos);
        // The first block entity pass installs a loaded listener. Its
        // remaining travel time starts counting down on the next pass.
        if let Some(tick) = resume {
            self.pending.push((pos, tick));
        }
    }
    pub(super) fn remove(&mut self, pos: BlockPos) {
        let key = ChunkPos::of_block(pos);
        if let Some(list) = self.chunks.get_mut(&key) {
            list.retain(|p| *p != pos);
            if list.is_empty() {
                self.chunks.remove(&key);
            }
        }
        self.pending.retain(|(p, _)| *p != pos);
    }
    pub(super) fn unload(&mut self, chunk: ChunkPos) {
        if self.chunks.remove(&chunk).is_some() {
            self.pending
                .retain(|(p, _)| ChunkPos::of_block(*p) != chunk);
        }
    }
}

impl World {
    #[inline]
    pub(crate) fn listening(&self) -> bool {
        !self.listeners.chunks.is_empty()
    }

    #[inline]
    pub(crate) fn game_event(
        &mut self,
        rules: &Rules,
        event: u16,
        source: [f64; 3],
        sneaking: bool,
        affected: Option<BlockState>,
    ) {
        if self.listening() {
            self.dispatch(rules, event, source, sneaking, affected);
        }
    }

    #[inline(never)]
    fn dispatch(
        &mut self,
        rules: &Rules,
        event: u16,
        source: [f64; 3],
        sneaking: bool,
        affected: Option<BlockState>,
    ) {
        if !tags::game_event::VIBRATIONS.contains(event)
            || sneaking && tags::game_event::IGNORE_VIBRATIONS_SNEAKING.contains(event)
            || affected.is_some_and(|s| tags::block::DAMPENS_VIBRATIONS.contains(s.block().0))
        {
            return;
        }
        let freq = frequency(event);
        if freq == 0 {
            return;
        }
        let [x, y, z] = source.map(|v| v.floor() as i32);
        let origin = BlockPos::new(x, y, z);
        let chunk = ChunkPos::of_block(origin);
        let mut check_floor = affected.is_none() && matches!(event, STEP | HIT_GROUND);
        for cx in chunk.x - 1..=chunk.x + 1 {
            for cz in chunk.z - 1..=chunk.z + 1 {
                let key = ChunkPos { x: cx, z: cz };
                let Some(list) = self.listeners.chunks.get(&key) else {
                    continue;
                };
                for index in 0..list.len() {
                    let pos = self.listeners.chunks[&key][index];
                    if pos == origin && matches!(event, BLOCK_PLACE | BLOCK_DESTROY) {
                        continue;
                    }
                    let target = centre(pos);
                    let squared = (0..3).map(|i| (source[i] - target[i]).powi(2)).sum::<f64>();
                    if squared > 256.0 {
                        continue;
                    }
                    let state = self.block(pos);
                    if state.get(SCULK_SENSOR_PHASE) != Some(SculkListeningPhase::Inactive)
                        || squared > f64::from(range(state)).powi(2)
                    {
                        continue;
                    }
                    // Defer the terrain read until a listener is actually in range.
                    if check_floor {
                        check_floor = false;
                        let floor = BlockPos::new(x, (source[1] - 0.2).floor() as i32, z);
                        if tags::block::DAMPENS_VIBRATIONS.contains(self.block(floor).block().0) {
                            return;
                        }
                    }
                    let distance = squared.sqrt() as f32;
                    let mut sensor = match self.block_entity(pos).map(|be| &be.data) {
                        Some(BlockEntityData::Sensor(sensor)) => *sensor.reading(),
                        None => Reading::new(state),
                        _ => continue,
                    };
                    // Only candidates from the emission tick compete. A closer
                    // source wins, with frequency breaking equal-distance ties.
                    if sensor.remaining != 0
                        && (distance > sensor.distance
                            || distance == sensor.distance && freq <= frequency(sensor.event)
                            || !self.listeners.pending.contains(&(pos, self.time)))
                    {
                        continue;
                    }
                    if range(state) == 16 {
                        let filter = BlockWorld::new(self, rules, &mut Changes::default())
                            .sensor_filter(pos, state);
                        if filter != 0 && filter != freq {
                            continue;
                        }
                    }
                    if crate::game::ray::vibration_blocked(self, centre(origin), target) {
                        continue;
                    }
                    if sensor.remaining == 0 {
                        self.listeners.pending.push((pos, self.time));
                    }
                    sensor.event = event;
                    sensor.distance = distance;
                    sensor.remaining = (distance as u8).max(1);
                    sensor.offset = [x - pos.x, y - pos.y, z - pos.z].map(|n| n as i8);
                    if let Some(be) = self.block_entity_mut(pos) {
                        if let BlockEntityData::Sensor(current) = &mut be.data {
                            *current.reading_mut() = sensor;
                        }
                    } else {
                        self.set_block_entity(pos, BlockEntityData::Sensor(Sensor::Plain(sensor)));
                    }
                }
            }
        }
    }

    pub(crate) fn tick_vibrations(
        &mut self,
        rules: &Rules,
        changes: &mut Changes,
    ) -> Vec<crate::block::Effect> {
        if self.listeners.pending.is_empty() {
            return Vec::new();
        }
        // Resonance can enqueue another flight while we activate a sensor.
        // It starts travelling on the following tick.
        let mut pending = std::mem::take(&mut self.listeners.pending);
        let mut effects = Vec::new();
        pending.retain(|&(pos, tick)| {
            if tick == self.time {
                return true;
            }
            if !super::scheduled::TickStorage::ready(self, ChunkPos::of_block(pos)) {
                return true;
            }
            let Some(BlockEntityData::Sensor(sensor)) =
                self.block_entity_mut(pos).map(|be| &mut be.data)
            else {
                return false;
            };
            let sensor = sensor.reading_mut();
            if sensor.remaining == 0 {
                return false;
            }
            sensor.remaining -= 1;
            if sensor.remaining > 0 {
                return true;
            }
            sensor.last = frequency(sensor.event);
            let (distance, freq) = (sensor.distance, sensor.last);
            let state = self.block(pos);
            if state.get(SCULK_SENSOR_PHASE) == Some(SculkListeningPhase::Inactive) {
                let mut level = BlockWorld::new(self, rules, changes);
                level.activate_sensor(pos, state, distance, freq);
                effects.append(&mut level.effects);
            }
            false
        });
        pending.append(&mut self.listeners.pending);
        self.listeners.pending = pending;
        effects
    }
}
