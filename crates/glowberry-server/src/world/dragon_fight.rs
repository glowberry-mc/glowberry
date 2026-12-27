//! What the End remembers of its dragon: whether there is one, how far a
//! respawn has got and where the fountain stands. `game/dragon_fight.rs` acts
//! on it. The End alone keeps this record, and drops it when it closes.

use glowberry_nbt::{Compound, Tag};
use glowberry_protocol::packets::block::BlockPos;
use glowberry_terrain::random::{Legacy, Rng};

use super::{ChunkPos, LevelFile, Request, View, World, block};
use crate::entity::saved::{read_uuid, uuid_words};

pub(super) const FILE: &str = "dimensions/minecraft/the_end/data/minecraft/ender_dragon_fight.dat";
/// How many chunks either side of the middle one the fight takes in.
const ARENA: i32 = 8;
const ARENA_VIEW: View = View {
    center: ChunkPos { x: 0, z: 0 },
    radius: ARENA,
};
/// How many gateways a world's kills can open.
const GATEWAYS: i32 = 20;
/// Ours, beside vanilla's own keys. Vanilla leaves it out when it saves.
const AFTERMATH: &str = "glowberry:aftermath";

/// How far four placed crystals have got in bringing the dragon back.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Stage {
    /// The crystals have only just been put down.
    Start,
    Preparing,
    /// The spikes are rebuilt one after another.
    Pillars,
    Dragon,
}

impl Stage {
    const NAMES: [(Self, &str); 4] = [
        (Self::Start, "start"),
        (Self::Preparing, "preparing_to_summon_pillars"),
        (Self::Pillars, "summoning_pillars"),
        (Self::Dragon, "summoning_dragon"),
    ];
}

/// What a dead dragon still has to leave behind, in this order. Each waits
/// until the chunks it goes into are loaded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Aftermath {
    Exit,
    /// Only the first dragon leaves one.
    Egg,
    Gateway,
}

impl Aftermath {
    const NAMES: [(Self, &str); 3] = [
        (Self::Exit, "exit"),
        (Self::Egg, "egg"),
        (Self::Gateway, "gateway"),
    ];
}

/// The part that is saved.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Record {
    /// Nobody has looked over the island yet.
    pub unseen: bool,
    pub killed: bool,
    pub killed_before: bool,
    /// The dragon's UUID, or zero.
    pub dragon: u128,
    /// The middle of the fountain, level with its rim.
    pub exit: Option<BlockPos>,
    /// Which gateways are still to open. The last goes first.
    pub gateways: Vec<u8>,
    pub stage: Option<Stage>,
    pub time: i32,
    /// The crystals on the rim, kept even after they have gone.
    pub crystals: Vec<u128>,
    /// What comes next of a death that isn't over. Until then `killed_before`
    /// and `gateways` stay as they were, so they never promise too much.
    pub aftermath: Option<Aftermath>,
    unknown: Compound,
}

impl Record {
    /// Where the next part of the aftermath goes. Only the column counts.
    pub fn aftermath_at(&self) -> Option<BlockPos> {
        let middle = BlockPos::new(0, 0, 0);
        match self.aftermath? {
            Aftermath::Exit => Some(self.exit.unwrap_or(middle)),
            Aftermath::Egg => Some(middle),
            Aftermath::Gateway => self.gateways.last().map(|&it| gateway_at(it)),
        }
    }

    fn new(seed: i64) -> Self {
        let mut random = Legacy::new(seed);
        let mut gateways: Vec<_> = (0..GATEWAYS as u8).collect();
        for end in (1..gateways.len()).rev() {
            gateways.swap(end, random.next_int_below(end as i32 + 1) as usize);
        }
        Self {
            unseen: true,
            killed: false,
            killed_before: false,
            dragon: 0,
            exit: None,
            gateways,
            stage: None,
            time: 0,
            crystals: Vec::new(),
            aftermath: None,
            unknown: Compound::new(),
        }
    }

    fn read(mut data: Compound, seed: i64) -> Self {
        let new = Self::new(seed);
        let flag = |key, usual| data.bool(key).unwrap_or(usual);
        let record = Self {
            unseen: flag("needs_state_scanning", true),
            killed: flag("dragon_killed", false),
            killed_before: flag("previously_killed", false),
            dragon: read_uuid(&data, "dragon_uuid").unwrap_or(0),
            exit: data
                .int_array("exit_portal_location")
                .and_then(|at| <[i32; 3]>::try_from(at).ok())
                .map(|[x, y, z]| BlockPos::new(x, y, z)),
            gateways: data.list("gateways").map_or(new.gateways, |list| {
                list.iter()
                    .filter_map(|tag| u8::try_from(tag.as_int()?).ok())
                    .filter(|&gate| i32::from(gate) < GATEWAYS)
                    .collect()
            }),
            stage: data.str("respawn_stage").and_then(|name| {
                let known = Stage::NAMES.iter().find(|(_, it)| *it == name);
                known.map(|&(stage, _)| stage)
            }),
            time: data.int("respawn_time").unwrap_or(0),
            crystals: data.list("respawn_crystals").map_or(Vec::new(), |list| {
                let uuid = |tag: &Tag| {
                    let holder = Compound::new().with("uuid", tag.clone());
                    read_uuid(&holder, "uuid")
                };
                list.iter().filter_map(uuid).collect()
            }),
            aftermath: data.str(AFTERMATH).and_then(|name| {
                let known = Aftermath::NAMES.iter().find(|(_, it)| *it == name);
                known.map(|&(part, _)| part)
            }),
            unknown: Compound::new(),
        };
        for key in [
            "needs_state_scanning",
            "dragon_killed",
            "previously_killed",
            "dragon_uuid",
            "exit_portal_location",
            "gateways",
            "respawn_stage",
            "respawn_time",
            "respawn_crystals",
            AFTERMATH,
        ] {
            data.remove(key);
        }
        Self {
            unknown: data,
            ..record
        }
    }

    /// Leave a contradictory file untouched. In particular, never start a
    /// respawn while a previous death is still building its exit.
    fn consistent(&self) -> bool {
        if let Some(at) = self.exit {
            let height = super::Dimension::End.settings();
            let exit = View {
                center: ChunkPos::of_block(at),
                radius: 1,
            };
            // Only the anchor has to fit. The podium can extend above
            // the ceiling or below an existing portal on the bottom layer.
            if !exit.chunks().all(|pos| ARENA_VIEW.contains(pos))
                || !(height.min_y..height.min_y + height.height).contains(&at.y)
            {
                return false;
            }
        }
        if self.stage.is_some() {
            return self.killed
                && self.killed_before
                && !self.unseen
                && self.aftermath.is_none()
                && self.time >= 0
                && self.crystals.len() >= 4;
        }
        match self.aftermath {
            Some(part) => {
                self.killed
                    && !self.unseen
                    && match part {
                        Aftermath::Exit => true,
                        Aftermath::Egg => !self.killed_before,
                        Aftermath::Gateway => self.killed_before,
                    }
            }
            None => !self.killed || self.killed_before || self.unseen,
        }
    }

    pub(crate) fn write(&self) -> Compound {
        let mut data = self.unknown.clone();
        data.insert("needs_state_scanning", self.unseen);
        data.insert("dragon_killed", self.killed);
        data.insert("previously_killed", self.killed_before);
        data.insert("respawn_time", self.time);
        let gateways: Vec<_> = self
            .gateways
            .iter()
            .map(|&it| Tag::Int(it.into()))
            .collect();
        data.insert("gateways", gateways);
        if self.dragon != 0 {
            data.insert("dragon_uuid", Tag::int_array(uuid_words(self.dragon)));
        }
        if let Some(BlockPos { x, y, z }) = self.exit {
            data.insert("exit_portal_location", Tag::int_array(vec![x, y, z]));
        }
        if let Some(stage) = self.stage {
            let (_, name) = Stage::NAMES.iter().find(|(it, _)| *it == stage).unwrap();
            data.insert("respawn_stage", *name);
        }
        if !self.crystals.is_empty() {
            let uuids = self.crystals.iter();
            let uuids: Vec<_> = uuids.map(|&it| Tag::int_array(uuid_words(it))).collect();
            data.insert("respawn_crystals", uuids);
        }
        if let Some(part) = self.aftermath {
            let (_, name) = Aftermath::NAMES.iter().find(|(it, _)| *it == part).unwrap();
            data.insert(AFTERMATH, *name);
        }
        data
    }
}

/// Where the gateway with this number stands.
pub(crate) fn gateway_at(gateway: u8) -> BlockPos {
    let angle = 2. * (f64::from(gateway) * std::f64::consts::PI / 20. - std::f64::consts::PI);
    let [x, z] = [angle.cos(), angle.sin()].map(|v| (96. * v).floor() as i32);
    BlockPos::new(x, 75, z)
}

pub(crate) struct Fight {
    pub record: Record,
    saved: Option<Record>,
    /// Ticks since the End opened.
    pub ticks: u32,
    /// Who is near enough to see the bar, whether or not there is one.
    pub viewers: Vec<i32>,
    pub bar: uuid::Uuid,
    pub shown: bool,
    pub progress: f32,
    /// The dragon's own name, if it has one.
    pub title: Option<Tag>,
    /// The chunks held as of the last tick, and whether they are the whole
    /// arena with every chunk of it in.
    pub held: Option<View>,
    pub settled: bool,
    /// The arena or aftermath needs an unreadable chunk. Retry on reopening.
    pub barred: bool,
    /// Ticks since its dragon was last about.
    pub missing: u32,
    /// Crystals over the spikes when they were last counted, and the ticks
    /// since then.
    pub crystals: u32,
    pub counted: u32,
}

impl Fight {
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn open(world: &std::path::Path, seed: i64) -> Option<Box<Self>> {
        let saved = glowberry_anvil::world_state::read_saved_data(&world.join(FILE))
            .map_err(|error| error.to_string())
            .and_then(|file| match file {
                Some((_, version)) if version != glowberry_data::WORLD_VERSION => {
                    Err(format!("unsupported data version {version}"))
                }
                _ => Ok(file.map(|(data, _)| data)),
            });
        Self::load(saved, seed)
    }

    /// `None` leaves the End without a fight, as when its file can't be read.
    pub(super) fn load(saved: Result<Option<Compound>, String>, seed: i64) -> Option<Box<Self>> {
        let saved = saved
            .inspect_err(|error| {
                tracing::warn!("leaving the dragon fight alone, cannot read {FILE}: {error}");
            })
            .ok()?
            .map(|data| Record::read(data, seed));
        if saved.as_ref().is_some_and(|record| !record.consistent()) {
            tracing::warn!("leaving the dragon fight alone, inconsistent data in {FILE}");
            return None;
        }
        Some(Box::new(Self {
            record: saved.clone().unwrap_or_else(|| Record::new(seed)),
            saved,
            ticks: 0,
            viewers: Vec::new(),
            bar: crate::host::uuid(),
            shown: false,
            progress: 1.,
            title: None,
            held: None,
            settled: false,
            barred: false,
            missing: 0,
            crystals: 0,
            counted: 0,
        }))
    }

    /// The chunks it keeps loaded: the arena while anybody is near, which
    /// goes on after the dragon's death, or else what its aftermath needs.
    pub(crate) fn holds(&self) -> Option<View> {
        if self.barred {
            return None;
        }
        if !self.viewers.is_empty() {
            return Some(ARENA_VIEW);
        }
        self.aftermath_view()
    }

    pub(crate) fn aftermath_view(&self) -> Option<View> {
        self.record.aftermath_at().map(|at| View {
            center: ChunkPos::of_block(at),
            radius: 1,
        })
    }
}

impl World {
    /// Asks for whatever is missing of the arena. True once it is all in.
    pub(crate) fn load_arena(&mut self) -> Result<bool, ChunkPos> {
        let mut ready = true;
        for x in -ARENA..=ARENA {
            for z in -ARENA..=ARENA {
                let pos = ChunkPos { x, z };
                if self.failed_to_load(pos) {
                    return Err(pos);
                }
                ready &= self.chunk(pos).is_some();
            }
        }
        Ok(ready)
    }

    /// Asks for whatever is missing of a view. True once it is all in.
    pub(crate) fn load_view(&mut self, view: View) -> bool {
        view.chunks()
            .fold(true, |ready, pos| ready & self.chunk(pos).is_some())
    }

    /// The height of a portal block that somebody could leave through.
    pub(crate) fn open_exit(&self) -> Option<i32> {
        (-ARENA..=ARENA)
            .flat_map(|x| (-ARENA..=ARENA).map(move |z| ChunkPos { x, z }))
            .filter_map(|pos| Some((pos, self.loaded(pos)?)))
            .flat_map(|(pos, chunk)| {
                let entities = chunk.block_entities.iter();
                entities.map(move |entity| entity.pos.world_pos(pos))
            })
            .find(|&at| self.block(at) == block::END_PORTAL)
            .map(|at| at.y)
    }

    pub(super) fn save_fight(&mut self) {
        let Some(fight) = &mut self.fight else {
            return;
        };
        if fight.saved.as_ref() != Some(&fight.record) {
            fight.saved = Some(fight.record.clone());
            let data = Box::new(fight.record.write());
            self.io.send(Request::File(LevelFile::EndFight(data)));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_record_survives_a_save() {
        let mut record = Record::new(42);
        assert_eq!(Record::read(record.write(), 7), record);
        record.unseen = false;
        record.killed = true;
        record.killed_before = true;
        record.dragon = 0x1234_5678_9abc_def0_1234_5678_9abc_def0;
        record.exit = Some(BlockPos::new(0, 61, 0));
        record.gateways.pop();
        record.stage = Some(Stage::Pillars);
        record.time = 17;
        record.crystals = vec![1, u128::MAX, 3, 4];
        for part in [Aftermath::Exit, Aftermath::Egg, Aftermath::Gateway] {
            record.aftermath = Some(part);
            assert_eq!(Record::read(record.write(), 7), record);
        }
        record.unknown.insert("later", 1);
        assert_eq!(Record::read(record.write(), 7), record);
    }

    #[test]
    fn inconsistent_fights_are_left_on_disk() {
        let mut record = Record::new(42);
        record.unseen = false;
        record.killed = true;
        record.aftermath = Some(Aftermath::Exit);
        let opens = |record: &Record| Fight::load(Ok(Some(record.write())), 42).is_some();
        assert!(opens(&record));
        record.exit = Some(BlockPos::new(i32::MAX, 60, 0));
        assert!(!opens(&record));
        record.exit = None;
        record.killed = false;
        assert!(!opens(&record));
        record.killed = true;
        record.killed_before = true;
        record.crystals = vec![1, 2, 3, 4];
        record.stage = Some(Stage::Pillars);
        assert!(!opens(&record));
        record.aftermath = None;
        assert!(opens(&record));
    }

    #[test]
    fn each_unfinished_step_holds_its_own_chunks() {
        let mut fight = Fight::load(Ok(None), 42).unwrap();
        let exit = BlockPos::new(33, 61, 2);
        fight.record.exit = Some(exit);
        let next = gateway_at(*fight.record.gateways.last().unwrap());
        for (part, at) in [
            (Aftermath::Exit, exit),
            (Aftermath::Egg, BlockPos::new(0, 0, 0)),
            (Aftermath::Gateway, next),
        ] {
            fight.record.aftermath = Some(part);
            let held = fight.holds().unwrap();
            assert_eq!(held.center, ChunkPos::of_block(at));
            assert_eq!(held.chunks().count(), 9);
        }
        fight.record.gateways.clear();
        assert!(fight.holds().is_none());
    }

    #[test]
    fn a_found_exit_saves_as_in_vanilla() {
        let Ok(dir) = std::env::var("GLOWBERRY_END_PROBE") else {
            return;
        };
        let path = std::path::Path::new(&dir)
            .join("worlds/explosion")
            .join(FILE);
        let (expected, version) = glowberry_anvil::world_state::read_saved_data(&path)
            .unwrap()
            .unwrap();
        assert_eq!(version, glowberry_data::WORLD_VERSION);
        let mut record = Record::new(0);
        record.unseen = false;
        record.killed = true;
        record.killed_before = true;
        assert_eq!(record.write(), expected);
    }
}
