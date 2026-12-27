//! The raids in one dimension, saved as vanilla saves them so a world can
//! move either way with a wave in the field. Running them is `game/raids.rs`.
//! A dimension without one keeps an empty list.

use glowberry_nbt::{Compound, Tag};
use glowberry_protocol::packets::block::BlockPos;

use crate::entity::{mob::Mob, saved::uuid_words};

pub(super) const FILE: &str = "data/minecraft/raids.dat";

/// Ticks before the first wave, and between waves.
pub(crate) const COUNTDOWN: i32 = 300;
/// Ticks one wave may spend waiting for chunks to load, over any number of
/// times its village unloads.
const PATIENCE: i32 = 4 * COUNTDOWN;
/// Quiet ticks after the last raider before the village has won.
pub(crate) const QUIET: i32 = 40;
/// Ticks a raid lasts at most.
pub(crate) const EXPIRY: i64 = 48_000;
pub(crate) const MAX_OMEN: i32 = 5;
/// The waves Hard calls for. A stronger omen adds one.
const MAX_WAVES: i32 = 7;
/// Further out than any world reaches.
const LIMIT: i32 = 30_000_000;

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
    pub uuid: uuid::Uuid,
    pub health: f32,
    /// The door it has opened and which way it was going.
    pub door: Option<(BlockPos, [f64; 2])>,
    /// The last two beds it reached. It goes to the others first.
    beds: [Option<BlockPos>; 2],
}

impl Member {
    pub fn new(mob: &Mob) -> Self {
        Self {
            id: mob.id,
            uuid: mob.uuid,
            health: mob.health,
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

/// A site a villager holds, and the villager if it is loaded. The claims
/// file has the rest.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Claim {
    pub site: BlockPos,
    pub villager: Option<i32>,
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
    /// Raiders let go of because their chunk went, whose health has come
    /// off the total. It goes back on if they return.
    pub away: Vec<uuid::Uuid>,
    pub bar: Bar,
    /// Where the next wave lands, once somewhere has been found.
    pub landing: Option<BlockPos>,
    /// Where its captain's banner lies, while it has no captain.
    pub banner: Option<[f64; 3]>,
    /// The beds, bells and job sites claimed around it when it last looked.
    pub sites: Vec<BlockPos>,
    /// The claim that last showed its centre is in the village.
    pub anchor: Option<Claim>,
    /// Ticks left for its villagers and raiders to load after a restart or
    /// after its village was unloaded.
    grace: i32,
    /// Ticks it may still wait like that before the next wave, so unloading
    /// its village again and again can't put off the end for ever.
    patience: i32,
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
            away: Vec::new(),
            bar: Bar {
                uuid: crate::host::uuid(),
                ..Default::default()
            },
            landing: None,
            banner: None,
            sites: Vec::new(),
            anchor: None,
            grace: 0,
            patience: PATIENCE,
            since: 0,
        }
    }

    /// Whether another wave is due. A stronger omen adds one, even to a
    /// raid already under way.
    pub fn more_waves(&self) -> bool {
        self.wave < self.waves + i32::from(self.omen > 1)
    }

    /// Counts a raider as here. One back after a restart is in the saved
    /// total already. Returns whether it is new here.
    pub fn met(&mut self, mob: &Mob) -> bool {
        if let Some(member) = self.members.iter_mut().find(|m| m.uuid == mob.uuid) {
            // It has a new id if its chunk was away.
            member.id = mob.id;
            member.health = mob.health;
            return false;
        }
        if let Some(at) = self.away.iter().position(|&uuid| uuid == mob.uuid) {
            self.away.swap_remove(at);
            self.total_health += mob.health;
        }
        self.members.push(Member::new(mob));
        true
    }

    /// Its village has unloaded, so what comes back does so bit by bit.
    pub fn sleep(&mut self) {
        self.grace = COUNTDOWN.min(self.patience);
    }

    /// Clears the field for the next wave.
    pub fn advance(&mut self) {
        self.wave += 1;
        self.started = true;
        self.total_health = 0.;
        self.members.clear();
        self.away.clear();
        self.patience = PATIENCE;
    }

    /// Whether raiders that aren't here may only be in chunks yet to load.
    pub fn expecting(&self) -> bool {
        self.grace > 0
    }

    /// Whether some of its villagers or raiders may still be loading after
    /// a restart or a sleep. That holds back the next wave, a win and a
    /// loss, but not a fight. The file doesn't say how many raiders were
    /// left, so with a wave in the field this waits for every chunk they
    /// could be in. Vanilla saves its villages apart from their villagers
    /// and doesn't wait for raiders, so it can call a second wave or a win
    /// while their chunks load.
    pub fn loading(&mut self, village: bool, everywhere: impl FnOnce() -> bool) -> bool {
        if self.grace == 0 {
            return false;
        }
        self.grace -= 1;
        self.patience -= 1;
        let fielded = self.wave > 0 && self.countdown == 0 && self.quiet <= 1;
        if village && (!fielded || everywhere()) {
            self.grace = 0;
        }
        self.grace > 0
    }

    /// A raid as saved. A file can hold anything, so its counts and timers
    /// are brought within what a raid can reach.
    fn decode(nbt: &Compound) -> Option<Self> {
        let &[x, y, z] = nbt.int_array("center")? else {
            return None;
        };
        let [x, y, z] = [x, y, z].map(|n| n.clamp(-LIMIT, LIMIT));
        let int = |key, most| nbt.int(key).unwrap_or_default().clamp(0, most);
        let waves = int("group_count", MAX_WAVES);
        let mut raid = Self::new(nbt.int("id")?, BlockPos::new(x, y, z), waves);
        raid.status = Status::named(nbt.str("status")?)?;
        raid.active = nbt.bool("active").unwrap_or(true);
        raid.started = nbt.bool("started").unwrap_or_default();
        raid.ticks = nbt
            .long("ticks_active")
            .unwrap_or_default()
            .clamp(0, EXPIRY);
        raid.omen = int("raid_omen_level", MAX_OMEN);
        raid.wave = int("groups_spawned", MAX_WAVES + 1);
        raid.countdown = int("cooldown_ticks", COUNTDOWN);
        raid.quiet = int("post_raid_ticks", QUIET);
        raid.total_health = nbt
            .float("total_health")
            .filter(|health| health.is_finite())
            .unwrap_or_default();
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
        raid.sleep();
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

/// Only a swinging bell keeps a list of the raiders that heard it.
#[derive(Debug)]
pub(crate) struct Bell {
    pub pos: BlockPos,
    pub ticks: u8,
    pub resonate: Option<u8>,
    pub raiders: Vec<i32>,
}

#[derive(Debug, Default)]
pub(crate) struct Raids {
    pub bells: Vec<Bell>,
    pub has_hero: bool,
    pub list: Vec<Raid>,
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
            last_id: data.int("next_id").unwrap_or(1),
            clock: data.int("tick").unwrap_or_default(),
            ..Self::default()
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn read(
        dir: &std::path::Path,
        dimension: super::Dimension,
        protect: impl FnOnce(&'static str),
    ) -> Self {
        let path = dimension.folder(dir).join(FILE);
        match glowberry_anvil::world_state::read_saved_data(&path) {
            Ok(Some((data, _))) => Self::decode(&data),
            Ok(None) => Self::default(),
            Err(error) => {
                protect(FILE);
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
        self.last_id = self.last_id.max(1).checked_add(1).unwrap_or(2);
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
