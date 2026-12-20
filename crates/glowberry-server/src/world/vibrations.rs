//! Only listener chunks store positions. Sleeping sensors keep their place
//! in the shared block entity order without reading their chunk.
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
        // We save the selected event directly. A vanilla selector candidate
        // that has yet to start travelling is not imported.
        if let Some(listener) = data.compound("listener")
            && let Some(event) = listener.compound("event")
            && let Some(name) = event.str("game_event")
            && let Some(id) = StaticRegistry::get("minecraft:game_event")
                .unwrap()
                .id_of(name)
            && let Some([Tag::Double(x), Tag::Double(y), Tag::Double(z)]) = event.list("pos")
            && let Some(distance) = event.float("distance").filter(|d| (0.0..=17.0).contains(d))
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

#[derive(Clone, Copy)]
pub(crate) struct GameEvent {
    pub id: u16,
    pub source: [f64; 3],
    pub origin: BlockPos,
    pub sneaking: bool,
    pub affected: Option<BlockState>,
}

impl GameEvent {
    pub(crate) fn in_range(self, pos: BlockPos, radius: u8) -> bool {
        let delta = [
            self.origin.x.abs_diff(pos.x),
            self.origin.y.abs_diff(pos.y),
            self.origin.z.abs_diff(pos.z),
        ];
        let radius = u32::from(radius);
        delta.iter().all(|&d| d <= radius)
            && delta.iter().map(|d| d * d).sum::<u32>() <= radius * radius
    }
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

    pub(super) fn begin_tick(&mut self) {
        self.starts.clear();
    }

    pub(super) fn load(&mut self, rules: &Rules, pos: ChunkPos, chunk: &super::chunk::Chunk) {
        for &(kind, _) in &rules.listeners {
            chunk.block_positions(pos, kind, |at| {
                self.add(at);
                let local = super::LocalPos::from_block(at).unwrap();
                if matches!(chunk.block_entity(local).map(|be| &be.data),
                    Some(BlockEntityData::Sensor(sensor)) if sensor.reading().remaining != 0)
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

impl World {
    pub(crate) fn listening(&self) -> bool {
        !self.listeners.chunks.is_empty()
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
        if !self.listening() {
            return;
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
                },
            );
        }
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
        for pos in targets {
            let state = self.block(pos);
            for receive in rules.handlers(state) {
                receive(self, rules, pos, state, event);
            }
        }
    }

    // An entity straddling an edge or farmland can still be supported by a
    // neighbouring block in its footprint.
    pub(crate) fn step_floor(&self, pos: [f64; 3], before: [f64; 3], half: f64) -> BlockState {
        let [x, y, z] = pos;
        let at = crate::entity::mob::block_at([x, y - 0.01, z]);
        // A landing can carry the feet past the edge that caught the fall.
        for [x, _, z] in [pos, before] {
            let mut floor = None;
            let mut nearest = f64::INFINITY;
            for bx in (x - half).floor() as i32..=(x + half).floor() as i32 {
                for bz in (z - half).floor() as i32..=(z + half).floor() as i32 {
                    let state = self.block(BlockPos::new(bx, at.y, bz));
                    let d = (x - f64::from(bx) - 0.5).powi(2) + (z - f64::from(bz) - 0.5).powi(2);
                    if d < nearest
                        && state
                            .data()
                            .collision
                            .boxes()
                            .iter()
                            .any(|shape| (f64::from(at.y) + shape.max[1] - y).abs() < 1e-6)
                    {
                        nearest = d;
                        floor = Some(state);
                    }
                }
            }
            if let Some(floor) = floor {
                return floor;
            }
        }
        self.block(at)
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
        let GameEvent {
            id,
            origin,
            source,
            sneaking,
            affected,
        } = event;
        let freq = rules.frequency(id);
        if freq == 0
            || !tags::game_event::VIBRATIONS.contains(id)
            || sneaking && tags::game_event::IGNORE_VIBRATIONS_SNEAKING.contains(id)
            || affected.is_some_and(|s| tags::block::DAMPENS_VIBRATIONS.contains(s.block().0))
            || pos == origin && matches!(id, BLOCK_PLACE | BLOCK_DESTROY)
            || state.get(SCULK_SENSOR_PHASE) != Some(SculkListeningPhase::Inactive)
        {
            return;
        }
        if !event.in_range(pos, range(state)) {
            return;
        }
        let target = centre(pos);
        let distance = (0..3)
            .map(|i| (source[i] - target[i]).powi(2))
            .sum::<f64>()
            .sqrt() as f32;
        let mut sensor = match self.block_entity(pos).map(|be| &be.data) {
            Some(BlockEntityData::Sensor(sensor)) => *sensor.reading(),
            None => Reading::new(state),
            _ => return,
        };
        if sensor.remaining != 0
            && (self.listeners.starts.get(&pos) != Some(&Start::Choosing)
                || distance > sensor.distance
                || distance == sensor.distance && freq <= rules.frequency(sensor.event))
        {
            return;
        }
        if range(state) == 16 {
            let filter =
                BlockWorld::new(self, rules, &mut Changes::default()).sensor_filter(pos, state);
            if filter != 0 && filter != freq {
                return;
            }
        }
        if crate::game::ray::vibration_blocked(self, centre(origin), target) {
            return;
        }
        if sensor.remaining == 0 {
            self.listeners.starts.insert(pos, Start::Choosing);
            self.wake_inventory_at(pos);
        }
        sensor.event = id;
        sensor.distance = distance;
        sensor.remaining = (distance as u8).max(1);
        sensor.offset = [origin.x - pos.x, origin.y - pos.y, origin.z - pos.z].map(|n| n as i8);
        if let Some(be) = self.block_entity_mut(pos) {
            if let BlockEntityData::Sensor(current) = &mut be.data {
                *current.reading_mut() = sensor;
            }
        } else {
            self.set_block_entity(pos, BlockEntityData::Sensor(Sensor::Plain(sensor)));
        }
    }

    pub(crate) fn tick_sensor(
        &mut self,
        index: usize,
        pos: BlockPos,
        rules: &Rules,
        changes: &mut Changes,
    ) -> Vec<crate::block::Effect> {
        if self.listeners.starts.contains_key(&pos)
            || !super::scheduled::TickStorage::ready(self, ChunkPos::of_block(pos))
        {
            return Vec::new();
        }
        let Some(BlockEntityData::Sensor(sensor)) =
            self.block_entity_mut(pos).map(|be| &mut be.data)
        else {
            return Vec::new();
        };
        let sensor = sensor.reading_mut();
        sensor.remaining = sensor.remaining.saturating_sub(1);
        if sensor.remaining != 0 {
            return Vec::new();
        }
        let freq = rules.frequency(sensor.event);
        sensor.last = freq;
        // Power uses the two block centres. Flight time used the exact source.
        let distance = sensor
            .offset
            .iter()
            .map(|&v| f32::from(v).powi(2))
            .sum::<f32>()
            .sqrt();
        self.sleep_inventory(index);
        let state = self.block(pos);
        if freq != 0 && state.get(SCULK_SENSOR_PHASE) == Some(SculkListeningPhase::Inactive) {
            let mut level = BlockWorld::new(self, rules, changes);
            level.activate_sensor(pos, state, distance, freq);
            return level.effects;
        }
        Vec::new()
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use std::sync::Arc;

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
            assert_eq!(data.reading().remaining, 0);
            // In #minecraft:vibrations, so the sensor hears it with the overridden frequency.
            world.game_event(&rules, STEP, [0.5; 3], false, None);
            let BlockEntityData::Sensor(data) = &world.block_entity(sensor).unwrap().data else {
                panic!()
            };
            assert_eq!(data.reading().remaining, 2);
            assert_eq!(rules.frequency(data.reading().event), 15);
            assert!(rx.try_recv().is_err());
            world.set_block(sensor, block::AIR);
            assert!(!world.listening());
        });
    }
}
