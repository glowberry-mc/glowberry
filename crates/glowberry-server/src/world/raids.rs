//! The raids in one dimension, saved as vanilla saves them so a world can
//! move either way with a wave in the field. Running them is `game/raids.rs`.
//! A dimension without one keeps an empty list.

use glowberry_nbt::{Compound, Tag};
use glowberry_protocol::packets::block::BlockPos;

use crate::entity::saved::uuid_words;

pub(super) const FILE: &str = "data/minecraft/raids.dat";

/// Ticks before the first wave, and between waves.
pub(crate) const COUNTDOWN: i32 = 300;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Status {
    Ongoing,
    Victory,
    Loss,
    Stopped,
}

impl Status {
    const NAMES: [(Self, &str); 4] = [
        (Self::Ongoing, "ongoing"),
        (Self::Victory, "victory"),
        (Self::Loss, "loss"),
        (Self::Stopped, "stopped"),
    ];

    fn name(self) -> &'static str {
        Self::NAMES.iter().find(|(s, _)| *s == self).unwrap().1
    }

    fn named(name: &str) -> Option<Self> {
        Self::NAMES
            .iter()
            .find(|(_, n)| *n == name)
            .map(|(s, _)| *s)
    }

    /// Won or lost, with its bar still up to say so.
    pub fn decided(self) -> bool {
        matches!(self, Self::Victory | Self::Loss)
    }
}

/// A raider taking part. Its health is kept so the total can shrink when
/// it leaves without dying.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Member {
    pub id: i32,
    pub health: f32,
    /// The door it has opened and which way it was going.
    pub door: Option<(BlockPos, [f64; 2])>,
    /// The last two beds it reached. It goes to the others first.
    beds: [Option<BlockPos>; 2],
}

impl Member {
    pub fn new(id: i32, health: f32) -> Self {
        Self {
            id,
            health,
            door: None,
            beds: [None; 2],
        }
    }

    pub fn saw(&self, bed: BlockPos) -> bool {
        self.beds.contains(&Some(bed))
    }

    pub fn seen(&mut self, bed: BlockPos) {
        if !self.saw(bed) {
            self.beds = [self.beds[1], Some(bed)];
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Title {
    #[default]
    Plain,
    Remaining(u8),
    Victory,
    Defeat,
}

/// What the players nearby are shown. None of it is saved.
#[derive(Debug, Default)]
pub(crate) struct Bar {
    pub uuid: uuid::Uuid,
    pub viewers: Vec<i32>,
    pub progress: f32,
    pub title: Title,
}

#[derive(Debug)]
pub(crate) struct Raid {
    pub id: i32,
    pub centre: BlockPos,
    pub status: Status,
    pub active: bool,
    /// Whether a wave has come yet.
    pub started: bool,
    pub ticks: i64,
    pub omen: i32,
    pub wave: i32,
    /// The waves its difficulty calls for, without the omen's extra one.
    pub waves: i32,
    pub countdown: i32,
    /// Ticks since the last raider of the last wave fell.
    pub quiet: i32,
    pub total_health: f32,
    pub heroes: Vec<u128>,
    pub members: Vec<Member>,
    pub bar: Bar,
    /// Where the next wave lands, once somewhere has been found.
    pub landing: Option<BlockPos>,
    /// Where its captain's banner lies, while it has no captain.
    pub banner: Option<[f64; 3]>,
    /// Ticks left for its villagers and raiders to load after a restart.
    expected: i32,
    /// Ticks since it was won or lost. Vanilla starts this again on load.
    pub since: i32,
}

impl Raid {
    pub fn new(id: i32, centre: BlockPos, waves: i32) -> Self {
        Self {
            id,
            centre,
            status: Status::Ongoing,
            active: true,
            started: false,
            ticks: 0,
            omen: 0,
            wave: 0,
            waves,
            countdown: COUNTDOWN,
            quiet: 0,
            total_health: 0.,
            heroes: Vec::new(),
            members: Vec::new(),
            bar: Bar {
                uuid: crate::host::uuid(),
                ..Default::default()
            },
            landing: None,
            banner: None,
            expected: 0,
            since: 0,
        }
    }

    /// Whether another wave is due. A stronger omen adds one, even to a
    /// raid already under way.
    pub fn more_waves(&self) -> bool {
        self.wave < self.waves + i32::from(self.omen > 1)
    }

    /// Counts a raider as here. One whose chunk was away comes back
    /// without adding to the total. Returns whether it is new here.
    pub fn met(&mut self, id: i32, health: f32) -> bool {
        if let Some(member) = self.members.iter_mut().find(|member| member.id == id) {
            member.health = health;
            return false;
        }
        self.members.push(Member::new(id, health));
        true
    }

    /// Whether to hold everything after a restart, until the village and
    /// any wave that was in the field have loaded. Vanilla saves its
    /// villages apart from their villagers but doesn't wait for raiders, so
    /// it can call a second wave or a win while their chunks load.
    pub fn waiting(&mut self, village: bool) -> bool {
        let fielded = self.wave > 0 && self.countdown == 0 && self.quiet <= 1;
        if village && !(fielded && self.members.is_empty()) {
            self.expected = 0;
        }
        self.expected = (self.expected - 1).max(0);
        self.expected > 0
    }

    fn decode(nbt: &Compound) -> Option<Self> {
        let &[x, y, z] = nbt.int_array("center")? else {
            return None;
        };
        let int = |key| nbt.int(key).unwrap_or_default();
        let mut raid = Self::new(nbt.int("id")?, BlockPos::new(x, y, z), int("group_count"));
        raid.status = Status::named(nbt.str("status")?)?;
        raid.active = nbt.bool("active").unwrap_or(true);
        raid.started = nbt.bool("started").unwrap_or_default();
        raid.ticks = nbt.long("ticks_active").unwrap_or_default();
        raid.omen = int("raid_omen_level");
        raid.wave = int("groups_spawned");
        raid.countdown = int("cooldown_ticks");
        raid.quiet = int("post_raid_ticks");
        raid.total_health = nbt.float("total_health").unwrap_or_default();
        raid.heroes = nbt
            .list("heroes_of_the_village")
            .into_iter()
            .flatten()
            .filter_map(|tag| <[i32; 4]>::try_from(tag.as_int_array()?).ok())
            .map(|words| {
                words
                    .iter()
                    .fold(0, |uuid, &word| (uuid << 32) | u128::from(word as u32))
            })
            .collect();
        raid.expected = COUNTDOWN;
        Some(raid)
    }

    pub fn encode(&self) -> Compound {
        let heroes: Vec<_> = self
            .heroes
            .iter()
            .map(|&uuid| Tag::int_array(uuid_words(uuid)))
            .collect();
        Compound::new()
            .with("id", self.id)
            .with("started", self.started)
            .with("active", self.active)
            .with("ticks_active", self.ticks)
            .with("raid_omen_level", self.omen)
            .with("groups_spawned", self.wave)
            .with("cooldown_ticks", self.countdown)
            .with("post_raid_ticks", self.quiet)
            .with("total_health", self.total_health)
            .with("group_count", self.waves)
            .with("status", self.status.name())
            .with(
                "center",
                Tag::int_array([self.centre.x, self.centre.y, self.centre.z]),
            )
            .with("heroes_of_the_village", Tag::list(heroes))
    }
}

#[derive(Debug, Default)]
pub(crate) struct Raids {
    pub list: Vec<Raid>,
    /// The beds, bells and job sites claimed by villagers, gathered again
    /// each tick of a raid.
    pub sites: Vec<BlockPos>,
    /// The last id given out. Vanilla starts from 2.
    last_id: i32,
    /// Vanilla counts every tick here and reads it for nothing but its
    /// own saves, so ours only runs with a raid.
    clock: i32,
    dirty: bool,
}

impl Raids {
    pub fn decode(data: &Compound) -> Self {
        Self {
            list: data
                .list("raids")
                .into_iter()
                .flatten()
                .filter_map(|tag| Raid::decode(tag.as_compound()?))
                .collect(),
            sites: Vec::new(),
            last_id: data.int("next_id").unwrap_or(1),
            clock: data.int("tick").unwrap_or_default(),
            dirty: false,
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn read(dir: &std::path::Path, dimension: super::Dimension) -> Self {
        let path = dimension.folder(dir).join(FILE);
        match glowberry_anvil::world_state::read_saved_data(&path) {
            Ok(Some((data, _))) => Self::decode(&data),
            Ok(None) => Self::default(),
            Err(error) => {
                tracing::warn!(%error, "could not read the raids");
                Self::default()
            }
        }
    }

    /// What to save, if a raid has run since the last save.
    pub fn snapshot(&mut self) -> Option<Compound> {
        std::mem::take(&mut self.dirty).then(|| {
            let mut data = Compound::new()
                .with("next_id", self.last_id.max(1))
                .with("tick", self.clock);
            if !self.list.is_empty() {
                let raids: Vec<_> = self
                    .list
                    .iter()
                    .map(|raid| Tag::compound(raid.encode()))
                    .collect();
                data.insert("raids", Tag::list(raids));
            }
            data
        })
    }

    /// Counts a tick with a raid on. The last one leaves the file to be
    /// written once more without it.
    pub fn tick(&mut self) {
        self.clock = self.clock.wrapping_add(1);
        self.dirty = true;
    }

    pub fn next_id(&mut self) -> i32 {
        self.last_id = self.last_id.max(1) + 1;
        self.dirty = true;
        self.last_id
    }

    /// The nearest raid still going within `range` blocks of `pos`.
    pub fn near(&self, pos: BlockPos, range: i64) -> Option<usize> {
        self.list
            .iter()
            .enumerate()
            .filter(|(_, raid)| raid.status == Status::Ongoing)
            .map(|(index, raid)| (block_distance(raid.centre, pos), index))
            .filter(|&(distance, _)| distance < range * range)
            .min()
            .map(|(_, index)| index)
    }
}

/// The squared distance between two blocks.
pub(crate) fn block_distance(a: BlockPos, b: BlockPos) -> i64 {
    [a.x - b.x, a.y - b.y, a.z - b.z]
        .map(|d| i64::from(d) * i64::from(d))
        .iter()
        .sum()
}
