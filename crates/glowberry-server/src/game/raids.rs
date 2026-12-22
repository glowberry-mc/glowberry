//! Raids: the omen that calls one, its waves, the bar above them and the
//! ways it ends. `world/raids.rs` holds what is saved. A dimension without
//! a raid pays one check on an empty list each tick.

use std::f32::consts::TAU;
use std::f64::consts::FRAC_PI_2;

use glowberry_anvil::Difficulty;
use glowberry_data::{
    EntityTypeId, SoundEventId, SyncedRegistry, block, custom_stat, property, tags,
};
use glowberry_nbt::Tag;
use glowberry_protocol::{
    encode,
    item::Enchantment,
    packets::{
        block::{BlockPos, Sound},
        play::{self, GameMode, SoundSource},
        scoreboard::{BossChange, BossEvent},
    },
    text::{Text, TranslationArg},
};
use smallvec::SmallVec;

use super::{Game, Player, advancements::Event, effects::Living, mobs::illager::enchant_weapon};
use crate::{
    block::{BlockWorld, set_door_open},
    effects::{Effect, EffectId},
    entity::{
        Slot, intersects,
        mob::{Mob, Pursuit, Target, block_at, vanilla::illager},
    },
    world::{
        chunk::ChunkPos,
        raids::{COUNTDOWN, Member, Raid, Raids, Status, Title, block_distance},
    },
};

const RAID_OMEN: &str = "minecraft:raid_omen";
const BAD_OMEN: &str = "minecraft:bad_omen";
const OMEN_POSITION: &str = "raid_omen_position";
const RAID_OMEN_TICKS: i32 = 600;
const MAX_OMEN: i32 = 5;

/// How near a raid counts as here: for the bar, for joining it and for a
/// second omen to feed it.
const RANGE: i64 = 96;
/// A raider this far out has left.
const LEASH: i64 = 112;
/// The claimed sites that place the centre of a new raid.
const VILLAGE: i64 = 64;
/// How often a raid looks around.
const INTERVAL: i64 = 20;
const EXPIRY: i64 = 48_000;
/// Ticks the result stays on the bar.
const RESULT: i32 = 600;
/// Quiet ticks after the last raider before the village has won.
const QUIET: i32 = 40;
const HERO_TICKS: i32 = 48_000;
/// Landing spots tried each time a raid looks for one.
const TRIES: u32 = 7;
/// The last seconds of a countdown, when a wave with nowhere else to land
/// may come up in the village itself.
const DESPERATE: i32 = 7;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    Vindicator,
    Evoker,
    Pillager,
    Witch,
    Ravager,
}

impl Kind {
    /// In the order a wave spawns them.
    const ALL: [Self; 5] = [
        Self::Vindicator,
        Self::Evoker,
        Self::Pillager,
        Self::Witch,
        Self::Ravager,
    ];

    const fn name(self) -> &'static str {
        match self {
            Self::Vindicator => "minecraft:vindicator",
            Self::Evoker => "minecraft:evoker",
            Self::Pillager => illager::PILLAGER,
            Self::Witch => "minecraft:witch",
            Self::Ravager => "minecraft:ravager",
        }
    }

    /// The least each wave brings, from the first to the seventh.
    const fn waves(self) -> [u8; 7] {
        match self {
            Self::Vindicator => [0, 2, 0, 1, 4, 2, 5],
            Self::Evoker => [0, 0, 0, 0, 1, 1, 2],
            Self::Pillager => [4, 3, 3, 4, 4, 4, 2],
            Self::Witch => [0, 0, 0, 3, 0, 0, 1],
            Self::Ravager => [0, 0, 1, 0, 1, 0, 2],
        }
    }

    fn bonus(
        self,
        wave: i32,
        extra: bool,
        difficulty: Difficulty,
        rng: &mut crate::rng::Rng,
    ) -> u32 {
        let easy = matches!(difficulty, Difficulty::Peaceful | Difficulty::Easy);
        match self {
            Self::Vindicator | Self::Pillager => match difficulty {
                Difficulty::Peaceful | Difficulty::Easy => {
                    let most = rng.below(2);
                    rng.below(most + 1)
                }
                Difficulty::Normal => rng.below(2),
                Difficulty::Hard => rng.below(3),
            },
            Self::Witch if !easy && wave > 2 && wave != 4 => rng.below(2),
            Self::Ravager if !easy && extra => rng.below(2),
            _ => 0,
        }
    }
}

/// The waves a difficulty calls for, before a stronger omen adds one.
const fn waves(difficulty: Difficulty) -> i32 {
    match difficulty {
        Difficulty::Peaceful => 0,
        Difficulty::Easy => 3,
        Difficulty::Normal => 5,
        Difficulty::Hard => 7,
    }
}

/// The chance of each raider's weapon being enchanted for the raid.
const fn enchanted(omen: i32) -> f32 {
    match omen {
        ..=1 => 0.,
        2 => 0.1,
        3 => 0.25,
        4 => 0.5,
        _ => 0.75,
    }
}

fn section(pos: BlockPos) -> [i32; 3] {
    [pos.x >> 4, pos.y >> 4, pos.z >> 4]
}

/// Whether a section touches one with a site a villager has claimed.
fn in_village(sites: &[BlockPos], [x, y, z]: [i32; 3]) -> bool {
    sites
        .iter()
        .map(|&site| section(site))
        .any(|[a, b, c]| a.abs_diff(x) <= 1 && b.abs_diff(y) <= 1 && c.abs_diff(z) <= 1)
}

/// The middle of the nearest section still in the village.
fn next_centre(sites: &[BlockPos], centre: BlockPos) -> Option<BlockPos> {
    let [x, y, z] = section(centre);
    let around = -2..=2;
    around
        .clone()
        .flat_map(|dx| {
            let around = around.clone();
            around
                .clone()
                .flat_map(move |dy| around.clone().map(move |dz| [x + dx, y + dy, z + dz]))
        })
        .filter(|&at| in_village(sites, at))
        .map(|at| {
            let [x, y, z] = at.map(|n| n * 16 + 8);
            BlockPos::new(x, y, z)
        })
        .min_by_key(|&at| block_distance(at, centre))
}

impl Player {
    fn sees_raid(&self, centre: BlockPos) -> bool {
        !self.vitals.is_dead() && block_distance(block_at(self.position), centre) < RANGE * RANGE
    }
}

impl Game {
    /// Bad Omen turns to Raid Omen in a village and Raid Omen calls a raid
    /// as it runs out. Returns whether this has done the tick's countdown
    /// of the player's effects: none count down as Raid Omen starts.
    pub(super) fn tick_omens(&mut self, index: usize) -> bool {
        let effects = &self.players[index].effects;
        let brewing = effects.level(RAID_OMEN);
        let bad = effects.level(BAD_OMEN);
        if brewing > 0
            && effects
                .iter()
                .any(|effect| effect.id.name() == RAID_OMEN && effect.duration == 1)
        {
            self.call_raid(index, i32::from(brewing));
        }
        if bad == 0 || !self.omen_takes(index) {
            return false;
        }
        let target = Living::Player(index);
        if brewing > 0 {
            self.tick_effects(target, self.ticks, false);
        }
        let at = block_at(self.players[index].position);
        if let Some(data) = &mut self.players[index].data {
            data.data
                .insert(OMEN_POSITION, Tag::int_array([at.x, at.y, at.z]));
        }
        let omen = EffectId::named(RAID_OMEN).unwrap();
        let level = u8::try_from(bad - 1).unwrap_or(u8::MAX);
        self.add_effect(target, Effect::new(omen, RAID_OMEN_TICKS, level, true));
        if brewing > 0 {
            self.clear_effects(target, EffectId::named(BAD_OMEN));
        }
        true
    }

    fn omen_takes(&self, index: usize) -> bool {
        let player = &self.players[index];
        let at = block_at(player.position);
        player.game_mode != GameMode::Spectator
            && self.world.difficulty() != Difficulty::Peaceful
            && in_village(&self.claimed_sites(Vec::new()), section(at))
            && self
                .world
                .raids
                .near(at, RANGE)
                .is_none_or(|raid| self.world.raids.list[raid].omen < MAX_OMEN)
    }

    fn raids_allowed(&self) -> bool {
        self.world.game_rules().get_bool("minecraft:raids", true)
    }

    fn call_raid(&mut self, index: usize, level: i32) {
        let player = &mut self.players[index];
        let saved = player
            .data
            .as_mut()
            .and_then(|data| data.data.remove(OMEN_POSITION));
        let at = match saved.as_ref().and_then(|tag| tag.as_int_array()) {
            Some(&[x, y, z]) => BlockPos::new(x, y, z),
            _ => block_at(player.position),
        };
        if player.game_mode == GameMode::Spectator
            || !self.raids_allowed()
            || !self.dimension().can_start_raid()
        {
            return;
        }
        self.players[index]
            .statistics
            .custom(custom_stat::RAID_TRIGGER);
        if let Some(raid) = self.world.raids.near(at, RANGE) {
            let raid = &mut self.world.raids.list[raid];
            raid.omen = (raid.omen + level).min(MAX_OMEN);
            return;
        }
        let mut sites = self.claimed_sites(Vec::new());
        sites.retain(|&site| block_distance(site, at) <= VILLAGE * VILLAGE);
        let count = sites.len() as i64;
        let mean = |axis: fn(&BlockPos) -> i32| {
            (sites.iter().map(|site| i64::from(axis(site))).sum::<i64>()).div_euclid(count) as i32
        };
        let centre = if count == 0 {
            at
        } else {
            BlockPos::new(mean(|s| s.x), mean(|s| s.y), mean(|s| s.z))
        };
        let id = self.world.raids.next_id();
        let mut raid = Raid::new(id, centre, waves(self.world.difficulty()));
        raid.omen = level.min(MAX_OMEN);
        self.world.raids.list.push(raid);
    }

    /// The beds, bells and job sites villagers hold here. Loaded villagers
    /// know their own. The claims file has those across a chunk border.
    fn claimed_sites(&self, mut sites: Vec<BlockPos>) -> Vec<BlockPos> {
        sites.clear();
        let here = self.dimension() as u8;
        for slot in self.entities.mob_slots() {
            let Some(villager) = self.entities.mob(slot).villager() else {
                continue;
            };
            let held = &villager.memories;
            sites.extend(
                [
                    held.home,
                    held.job_site.or(held.potential_job_site),
                    held.meeting_point,
                ]
                .into_iter()
                .flatten()
                .filter(|site| site.dimension == here)
                .map(|site| site.pos),
            );
        }
        sites.extend(self.world.claims.sites());
        sites.sort_unstable_by_key(|site| site.packed());
        sites.dedup();
        sites
    }

    pub(super) fn tick_raids(&mut self) {
        if self.world.raids.list.is_empty() {
            return;
        }
        let mut raids = std::mem::take(&mut self.world.raids);
        raids.tick();
        raids.sites = self.claimed_sites(std::mem::take(&mut raids.sites));
        self.muster(&mut raids);
        let Raids { list, sites, .. } = &mut raids;
        list.retain_mut(|raid| self.tick_raid(raid, sites));
        if raids.list.is_empty() {
            raids.list = Vec::new();
            raids.sites = Vec::new();
        }
        self.world.raids = raids;
    }

    /// Finds the raiders that are here, including any whose chunk has just
    /// loaded, and brings in those nearby that would join.
    fn muster(&mut self, raids: &mut Raids) {
        let raiders: SmallVec<[Slot; 32]> = self
            .entities
            .mob_slots()
            .filter(|&slot| {
                let mob = self.entities.mob(slot);
                tags::entity_type::RAIDERS.contains(mob.type_id.0) && mob.health > 0.
            })
            .collect();
        for &slot in &raiders {
            let mob = self.entities.mob(slot);
            let looks = i64::from(mob.ticks) % INTERVAL == 0;
            if let Some(id) = illager::raid(mob) {
                let (id, health, member) = (id, mob.health, mob.id);
                let Some(raid) = raids.list.iter().position(|raid| raid.id == id) else {
                    continue;
                };
                let raid = &mut raids.list[raid];
                if raid.met(member, health) {
                    self.measure_raid(raid);
                }
                if looks && !mob.no_ai {
                    self.recruit(slot, &raiders, raid);
                }
            } else if looks
                && illager::joins_raids(mob)
                && let Some(raid) = raids.near(block_at(mob.pos), RANGE)
            {
                self.enlist(slot, &mut raids.list[raid]);
            }
        }
        for raid in &mut raids.list {
            self.raise_banner(raid);
            self.raider_doors(raid);
        }
    }

    /// A raider brings in those around it, however far they are from the
    /// village.
    fn recruit(&mut self, slot: Slot, raiders: &[Slot], raid: &mut Raid) {
        if raid.status != Status::Ongoing {
            return;
        }
        let mut around = self.entities.mob(slot).bbox();
        around.min = around.min.map(|n| n - 16.);
        around.max = around.max.map(|n| n + 16.);
        for &other in raiders {
            let mob = self.entities.mob(other);
            if illager::raid(mob).is_none()
                && illager::joins_raids(mob)
                && intersects(&around, &mob.bbox())
            {
                self.enlist(other, raid);
            }
        }
    }

    fn enlist(&mut self, slot: Slot, raid: &mut Raid) {
        let mob = self.entities.mob_mut(slot);
        illager::join_raid(mob, raid.id, raid.wave);
        raid.total_health += mob.health;
        raid.members.push(Member::new(mob.id, mob.health));
        self.measure_raid(raid);
    }

    /// One tick of a raid. Returns whether it is still on the list.
    fn tick_raid(&mut self, raid: &mut Raid, sites: &[BlockPos]) -> bool {
        if !self.raids_allowed() {
            self.hide_raid(raid);
            return false;
        }
        if raid.status == Status::Stopped {
            return false;
        }
        if self.world.difficulty() == Difficulty::Peaceful {
            self.stop_raid(raid);
            return true;
        }
        raid.active = self
            .world
            .ticking_chunk(ChunkPos::of_block(raid.centre))
            .is_some();
        if !raid.active {
            return true;
        }
        if raid.status.decided() {
            raid.since += 1;
            if i64::from(raid.since) % INTERVAL == 0 {
                self.show_raid(raid);
                let title = if raid.status == Status::Victory {
                    Title::Victory
                } else {
                    Title::Defeat
                };
                self.name_raid(raid, title);
            }
            if raid.since >= RESULT {
                self.stop_raid(raid);
            }
            return true;
        }
        let village = in_village(sites, section(raid.centre));
        if raid.waiting(village) {
            return true;
        }

        let fighting = !raid.members.is_empty();
        if !village {
            if let Some(centre) = next_centre(sites, raid.centre) {
                raid.centre = centre;
            } else if raid.wave > 0 {
                raid.status = Status::Loss;
            } else {
                self.stop_raid(raid);
            }
        }
        raid.ticks += 1;
        if raid.ticks >= EXPIRY {
            self.stop_raid(raid);
        }
        if !fighting && raid.more_waves() {
            self.count_down(raid, sites);
        }
        if raid.status == Status::Stopped {
            return true;
        }
        if raid.ticks % INTERVAL == 0 {
            self.show_raid(raid);
            self.dismiss_raiders(raid);
            let title = match raid.members.len() {
                left @ 1..=2 => Title::Remaining(left as u8),
                _ => Title::Plain,
            };
            self.name_raid(raid, title);
        }
        if raid.status == Status::Ongoing {
            // Raiders let go a moment ago don't hold the next wave up.
            if raid.countdown == 0 && raid.members.is_empty() && raid.more_waves() {
                match raid
                    .landing
                    .take()
                    .or_else(|| self.landing_spot(raid, sites))
                {
                    Some(at) => self.spawn_wave(raid, at),
                    // Nowhere at all to land calls the whole raid off.
                    None => self.stop_raid(raid),
                }
            }
            if !fighting && raid.wave > 0 && !raid.more_waves() {
                if raid.quiet < QUIET {
                    raid.quiet += 1;
                } else {
                    self.win_raid(raid);
                }
            }
        }
        true
    }

    fn count_down(&mut self, raid: &mut Raid, sites: &[BlockPos]) {
        if raid.countdown <= 0 && raid.wave > 0 {
            raid.countdown = COUNTDOWN;
            raid.landing = None;
            self.name_raid(raid, Title::Plain);
            return;
        }
        if raid.landing.is_none() && raid.countdown % 5 == 0 {
            raid.landing = self.landing_spot(raid, sites);
        }
        if raid.countdown == COUNTDOWN || raid.ticks % INTERVAL == 0 {
            self.show_raid(raid);
        }
        raid.countdown = (raid.countdown - 1).max(0);
        let progress = (COUNTDOWN - raid.countdown) as f32 / COUNTDOWN as f32;
        self.fill_bar(raid, progress);
    }

    /// Somewhere outside the village for the next wave. The ring closes in
    /// by the second, so a village at sea is reached from its own shore.
    fn landing_spot(&mut self, raid: &Raid, sites: &[BlockPos]) -> Option<BlockPos> {
        let spread = 0.22 * (raid.countdown / 20) as f32 - 0.24;
        let step = spread.floor() as i32;
        let desperate = raid.countdown / 20 <= DESPERATE;
        let ty = self
            .world
            .mob_registry()
            .get(EntityTypeId::from_name(illager::PILLAGER)?)?;
        for _ in 0..TRIES {
            let (sin, cos) = (self.rng.next_f32() * TAU).sin_cos();
            let mut along =
                |way: f32| (way * 32. * spread).floor() as i32 + self.rng.below(3) as i32 * step;
            let (x, z) = (raid.centre.x + along(cos), raid.centre.z + along(sin));
            let Some(chunk) = self
                .world
                .ticking_chunk(ChunkPos::of_block(BlockPos::new(x, 0, z)))
            else {
                continue;
            };
            let y = chunk.height(0, (x & 15) as usize, (z & 15) as usize);
            let at = BlockPos::new(x, y, z);
            if (desperate || !in_village(sites, section(at)))
                && ty.has_spawn_ground(self.world.block(BlockPos::new(x, y - 1, z)))
                && self.world.block(at).allows_spawn_inside()
                && self
                    .world
                    .block(BlockPos::new(x, y + 1, z))
                    .allows_spawn_inside()
            {
                return Some(at);
            }
        }
        None
    }

    fn spawn_wave(&mut self, raid: &mut Raid, at: BlockPos) {
        raid.wave += 1;
        raid.started = true;
        raid.total_health = 0.;
        raid.members.clear();
        let extra = raid.wave > raid.waves;
        let row = (raid.wave.min(raid.waves).clamp(1, 7) - 1) as usize;
        let difficulty = self.world.difficulty();
        let mut captain = false;
        let mut ridden = 0;
        for kind in Kind::ALL {
            let count = u32::from(kind.waves()[row])
                + kind.bonus(raid.wave, extra, difficulty, &mut self.rng);
            for _ in 0..count {
                let Some(slot) = self.spawn_raider(raid, kind, at) else {
                    continue;
                };
                if !captain && matches!(kind, Kind::Vindicator | Kind::Pillager) {
                    captain = true;
                    let mob = self.entities.mob_mut(slot);
                    illager::banner(mob);
                    std::sync::Arc::make_mut(mob.extra.as_mut().unwrap())
                        .insert("Patrolling", true);
                }
                if kind == Kind::Ravager {
                    let rider = match raid.wave {
                        5 => Some(Kind::Pillager),
                        7.. if ridden == 0 => Some(Kind::Evoker),
                        7.. => Some(Kind::Vindicator),
                        _ => None,
                    };
                    ridden += 1;
                    if let Some(rider) = rider.and_then(|kind| self.spawn_raider(raid, kind, at)) {
                        self.entities.mount(slot, rider);
                    }
                }
            }
        }
        self.fill_bar(raid, 1.);
        self.sound_horn(raid, at);
    }

    fn spawn_raider(&mut self, raid: &mut Raid, kind: Kind, at: BlockPos) -> Option<Slot> {
        let ty = self
            .world
            .mob_registry()
            .get(EntityTypeId::from_name(kind.name())?)?;
        let mut mob = Mob::new(
            ty,
            crate::host::uuid().as_u128(),
            [
                f64::from(at.x) + 0.5,
                f64::from(at.y) + 1.,
                f64::from(at.z) + 0.5,
            ],
        );
        illager::equip(&mut mob);
        if kind == Kind::Pillager {
            let factor = self.world.spawn_equipment_factor(ChunkPos::of_block(at));
            enchant_weapon(&mut mob, factor, &mut self.rng);
        }
        let enchantment = match (kind, raid.wave) {
            (Kind::Vindicator, ..=5) => Some(("minecraft:sharpness", 1)),
            (Kind::Vindicator, _) => Some(("minecraft:sharpness", 2)),
            (Kind::Pillager, 4..=5) => Some(("minecraft:quick_charge", 1)),
            (Kind::Pillager, 6..) => Some(("minecraft:quick_charge", 2)),
            _ => None,
        };
        if let Some((name, level)) = enchantment
            && self.rng.next_f32() < enchanted(raid.omen)
            && let Some(id) = SyncedRegistry::get("minecraft:enchantment")?.id_of(name)
        {
            let weapon = crate::enchantments::with_list(
                &mob.equipment("mainhand"),
                false,
                &[Enchantment {
                    id: id as i32,
                    level,
                }],
            );
            mob.set_equipment("mainhand", &weapon, None);
        }
        if kind == Kind::Witch {
            illager::recruit_witch(&mut mob);
        }
        illager::join_raid(&mut mob, raid.id, raid.wave);
        mob.id = self.next_entity_id;
        self.next_entity_id += 1;
        raid.total_health += mob.health;
        raid.members.push(Member::new(mob.id, mob.health));
        Some(self.entities.add_mob(mob, self.world.mob_registry()))
    }

    /// Everybody near the wave, and everybody who can see the bar, hears
    /// the horn from its direction.
    fn sound_horn(&mut self, raid: &Raid, at: BlockPos) {
        let sound = SoundEventId::from_name("minecraft:event.raid.horn").expect("a vanilla sound");
        let seed = self.rng.next_u64() as i64;
        for player in &self.players {
            let [x, y, z] = player.position;
            let (dx, dz) = (f64::from(at.x) + 0.5 - x, f64::from(at.z) + 0.5 - z);
            let away = dx.hypot(dz);
            if away > 64. && !raid.bar.viewers.contains(&player.entity_id) {
                continue;
            }
            let reach = 13. / away.max(f64::MIN_POSITIVE);
            player.send(&Sound {
                sound,
                source: SoundSource::Neutral as i32,
                position: [x + dx * reach, y, z + dz * reach],
                volume: 64.,
                pitch: 1.,
                seed,
            });
        }
    }

    /// Lets go of raiders that have gone or strayed. Their health comes
    /// off the bar's total, where a kill leaves it alone.
    fn dismiss_raiders(&mut self, raid: &mut Raid) {
        let (centre, before) = (raid.centre, raid.members.len());
        let mut lost = 0.;
        raid.members.retain(|member| {
            let here = self.entities.by_id(member.id).filter(|&slot| slot.is_mob());
            if let Some(slot) = here {
                let mob = self.entities.mob_mut(slot);
                if block_distance(block_at(mob.pos), centre) <= LEASH * LEASH {
                    return true;
                }
                illager::leave_raid(mob);
            }
            lost += member.health;
            false
        });
        if raid.members.len() != before {
            raid.total_health -= lost;
            self.measure_raid(raid);
        }
    }

    fn win_raid(&mut self, raid: &mut Raid) {
        raid.status = Status::Victory;
        let hero = Effect::omen(
            "minecraft:hero_of_the_village",
            HERO_TICKS,
            (raid.omen - 1).max(0) as u8,
        );
        for index in 0..self.players.len() {
            let player = &mut self.players[index];
            if player.game_mode == GameMode::Spectator
                || !raid.heroes.contains(&player.uuid.as_u128())
            {
                continue;
            }
            player.statistics.custom(custom_stat::RAID_WIN);
            self.add_effect(Living::Player(index), hero.clone());
            self.trigger(index, "minecraft:hero_of_the_village", Event::default());
        }
    }

    fn stop_raid(&mut self, raid: &mut Raid) {
        raid.status = Status::Stopped;
        raid.active = false;
        self.hide_raid(raid);
    }

    /// The raid a raider is fighting in, if it is still being fought.
    fn raid_of(&self, slot: Slot) -> Option<usize> {
        let raids = &self.world.raids.list;
        if raids.is_empty() {
            return None;
        }
        let id = illager::raid(self.entities.mob(slot))?;
        raids.iter().position(|raid| raid.id == id)
    }

    /// Brings the bar up to date as a raider is hit. Vanilla measures
    /// before the blow lands, so the bar runs one hit behind until a kill.
    pub(super) fn raider_hit(&mut self, slot: Slot) {
        if let Some(index) = self.raid_of(slot) {
            let mut raid = self.world.raids.list.swap_remove(index);
            self.measure_raid(&mut raid);
            self.return_raid(index, raid);
        }
    }

    pub(super) fn raider_killed(&mut self, slot: Slot, killer: Option<i32>) {
        let Some(index) = self.raid_of(slot) else {
            return;
        };
        let mut raid = self.world.raids.list.swap_remove(index);
        let id = self.entities.mob(slot).id;
        raid.members.retain(|member| member.id != id);
        if let Some(player) = self
            .players
            .iter()
            .find(|player| Some(player.entity_id) == killer)
            && !raid.heroes.contains(&player.uuid.as_u128())
        {
            raid.heroes.push(player.uuid.as_u128());
        }
        self.measure_raid(&mut raid);
        self.return_raid(index, raid);
    }

    fn return_raid(&mut self, index: usize, raid: Raid) {
        let list = &mut self.world.raids.list;
        list.push(raid);
        let last = list.len() - 1;
        list.swap(index, last);
    }

    fn measure_raid(&self, raid: &mut Raid) {
        let standing: f32 = raid
            .members
            .iter()
            .filter_map(|member| self.entities.by_id(member.id))
            .filter(|slot| slot.is_mob())
            // An empty sum is -0, which the bar would send.
            .fold(0., |sum, slot| sum + self.entities.mob(slot).health.max(0.));
        let progress = if raid.total_health > 0. {
            (standing / raid.total_health).clamp(0., 1.)
        } else {
            0.
        };
        self.fill_bar(raid, progress);
    }

    fn raid_viewers<'a>(&'a self, raid: &'a Raid) -> impl Iterator<Item = &'a Player> {
        self.all_players()
            .filter(|player| raid.bar.viewers.contains(&player.entity_id))
    }

    fn change_bar(&self, raid: &Raid, change: BossChange<'_>) {
        let packet = encode(&BossEvent(raid.bar.uuid, change));
        for player in self.raid_viewers(raid) {
            player.send_bytes(packet.clone());
        }
    }

    fn fill_bar(&self, raid: &mut Raid, progress: f32) {
        if raid.bar.progress != progress {
            raid.bar.progress = progress;
            self.change_bar(raid, BossChange::Progress(progress));
        }
    }

    fn name_raid(&self, raid: &mut Raid, title: Title) {
        if raid.bar.title != title {
            raid.bar.title = title;
            self.change_bar(raid, BossChange::Title(&title_text(title).to_nbt()));
        }
    }

    /// Shows the bar to whoever is in range now and takes it from whoever
    /// has left, even to another dimension.
    fn show_raid(&self, raid: &mut Raid) {
        if raid.status == Status::Stopped {
            return;
        }
        let near = |player: &Player| player.sees_raid(raid.centre);
        let viewers: Vec<i32> = self
            .players
            .iter()
            .filter(|player| near(player))
            .map(|player| player.entity_id)
            .collect();
        if viewers == raid.bar.viewers {
            return;
        }
        let gone = encode(&BossEvent(raid.bar.uuid, BossChange::Remove));
        for player in self.raid_viewers(raid) {
            if !viewers.contains(&player.entity_id) {
                player.send_bytes(gone.clone());
            }
        }
        let shown = encode(&BossEvent(
            raid.bar.uuid,
            BossChange::Add {
                title: &title_text(raid.bar.title).to_nbt(),
                progress: raid.bar.progress,
                colour: 2,
                overlay: 2,
                flags: 0,
            },
        ));
        for player in &self.players {
            if viewers.contains(&player.entity_id) && !raid.bar.viewers.contains(&player.entity_id)
            {
                player.send_bytes(shown.clone());
            }
        }
        raid.bar.viewers = viewers;
    }

    fn hide_raid(&self, raid: &mut Raid) {
        self.change_bar(raid, BossChange::Remove);
        raid.bar.viewers = Vec::new();
    }

    /// With its captain gone, a raid's illagers go for the banner it
    /// dropped and the first to reach it takes over.
    fn raise_banner(&mut self, raid: &mut Raid) {
        raid.banner = None;
        if raid.status != Status::Ongoing || raid.members.is_empty() || !self.entities.has_items() {
            return;
        }
        let mut hands = SmallVec::<[Slot; 16]>::new();
        for member in &raid.members {
            let Some(slot) = self.entities.by_id(member.id).filter(|&slot| slot.is_mob()) else {
                continue;
            };
            let mob = self.entities.mob(slot);
            if illager::is_captain(mob) {
                return;
            }
            if tags::entity_type::ILLAGER.contains(mob.type_id.0) && !mob.no_ai {
                hands.push(slot);
            }
        }
        for slot in hands {
            let at = self.entities.mob(slot).pos;
            let mut reach = self.entities.mob(slot).bbox();
            for (axis, by) in [16., 8., 16.].into_iter().enumerate() {
                reach.min[axis] -= by;
                reach.max[axis] += by;
            }
            let mut found: Option<(f64, Slot)> = None;
            self.entities.visit_items_in(&reach, |item| {
                let dropped = self.entities.item(item);
                let away = super::mobs::distance_squared(at, dropped.pos);
                if !dropped.removed
                    && illager::is_ominous(&dropped.stack)
                    && found.is_none_or(|(nearest, _)| away < nearest)
                {
                    found = Some((away, item));
                }
            });
            let Some((away, item)) = found else {
                continue;
            };
            if away < 2. {
                self.take_banner(slot, item);
                raid.banner = None;
                return;
            }
            raid.banner = Some(self.entities.item(item).pos);
        }
    }

    fn take_banner(&mut self, slot: Slot, item: Slot) {
        let dropped = self.entities.item_mut(item);
        dropped.removed = true;
        let (item, amount) = (dropped.id, dropped.stack.count());
        let banner = dropped.stack.with_count(1);
        let mob = self.entities.mob_mut(slot);
        illager::banner(mob);
        let id = mob.id;
        self.broadcast_entity(
            item,
            encode(&play::TakeItemEntity {
                item_entity_id: item,
                collector_entity_id: id,
                amount,
            }),
        );
        self.broadcast_entity(
            id,
            encode(&play::SetEquipment {
                entity_id: id,
                slots: &[(5, banner)],
            }),
        );
    }

    /// Raiders whose paths may cross closed doors open the one in their
    /// way and shut it behind them.
    fn raider_doors(&mut self, raid: &mut Raid) {
        for member in &mut raid.members {
            let Some(slot) = self.entities.by_id(member.id).filter(|&slot| slot.is_mob()) else {
                continue;
            };
            let mob = self.entities.mob(slot);
            if mob.no_ai || mob.ty.hooks.opens_doors.is_none() {
                continue;
            }
            let from = |door: BlockPos| {
                [
                    f64::from(door.x) + 0.5 - mob.pos[0],
                    f64::from(door.z) + 0.5 - mob.pos[2],
                ]
            };
            if let Some((door, ahead)) = member.door {
                let [x, z] = from(door);
                if x * ahead[0] + z * ahead[1] <= 0. || x.hypot(z) > 3. {
                    member.door = None;
                    let mut level =
                        BlockWorld::new(&mut self.world, &self.rules, &mut self.changes);
                    set_door_open(&mut level, door, false);
                }
                continue;
            }
            if !mob.horizontal_collision() {
                continue;
            }
            let door = mob.path_door_candidates().into_iter().find(|&at| {
                let state = self.world.block(at);
                let [x, z] = from(at);
                tags::block::MOB_INTERACTABLE_DOORS.contains(state.block().0)
                    && state.get(property::OPEN) == Some(false)
                    && x.hypot(z) < 1.5
            });
            if let Some(door) = door {
                member.door = Some((door, from(door)));
                let mut level = BlockWorld::new(&mut self.world, &self.rules, &mut self.changes);
                set_door_open(&mut level, door, true);
            }
        }
    }

    /// Whether a raider without a target has a raid to follow. One whose
    /// raid has gone forgets it.
    pub(super) fn raiding(&mut self, slot: Slot) -> bool {
        let Some(id) = illager::raid(self.entities.mob(slot)) else {
            return false;
        };
        let on = self
            .world
            .raids
            .list
            .iter()
            .any(|raid| raid.id == id && raid.status != Status::Stopped);
        if !on {
            illager::leave_raid(self.entities.mob_mut(slot));
        }
        on
    }

    /// Where a raider with nobody to fight goes: to a dropped banner, to
    /// the village, then from one claimed bed to the next.
    pub(super) fn raid_goal(&mut self, slot: Slot) -> Option<Target> {
        let raid = self.raid_of(slot)?;
        let mut raids = std::mem::take(&mut self.world.raids);
        let goal = self.raid_route(slot, &mut raids.list[raid], &raids.sites);
        self.world.raids = raids;
        goal
    }

    fn raid_route(&mut self, slot: Slot, raid: &mut Raid, sites: &[BlockPos]) -> Option<Target> {
        let mob = self.entities.mob(slot);
        let walk = |feet, speed| {
            Some(Target {
                feet,
                eyes: None,
                pursuit: Some(Pursuit::Walk { speed }),
            })
        };
        let middle = |at: BlockPos| {
            [
                f64::from(at.x) + 0.5,
                f64::from(at.y),
                f64::from(at.z) + 0.5,
            ]
        };
        if let Some(banner) = raid.banner
            && tags::entity_type::ILLAGER.contains(mob.type_id.0)
            && banner
                .iter()
                .zip(mob.pos)
                .zip([17., 9., 17.])
                .all(|((a, b), reach)| (a - b).abs() <= reach)
        {
            return walk(middle(block_at(banner)), 1.15);
        }
        if raid.status != Status::Ongoing {
            return None;
        }
        let here = in_village(sites, section(block_at(mob.pos)));
        let leg = mob.path_target();
        if !here {
            if let Some(leg) = leg {
                return walk(middle(leg), 1.);
            }
            let [x, _, z] = mob.pos;
            let bearing =
                (f64::from(raid.centre.z) + 0.5 - z).atan2(f64::from(raid.centre.x) + 0.5 - x);
            for _ in 0..10 {
                let angle = bearing + self.rng.between_f64(-FRAC_PI_2, FRAC_PI_2);
                let reach = self.rng.next_f64().sqrt() * 15. * 2_f64.sqrt();
                let (dx, dz) = (reach * angle.cos(), reach * angle.sin());
                if dx.abs() > 15. || dz.abs() > 15. {
                    continue;
                }
                let (x, z) = ((x + dx).floor() as i32, (z + dz).floor() as i32);
                let Some(chunk) = self
                    .world
                    .loaded(ChunkPos::of_block(BlockPos::new(x, 0, z)))
                else {
                    continue;
                };
                let y = chunk.height(3, (x & 15) as usize, (z & 15) as usize);
                let ground = self.world.block(BlockPos::new(x, y - 1, z));
                if ground.block() != block::WATER.block() && ground.block() != block::LAVA.block() {
                    return walk(middle(BlockPos::new(x, y, z)), 1.);
                }
            }
            return None;
        }
        let member = raid.members.iter_mut().find(|member| member.id == mob.id)?;
        // Its own strolls and the march in both give way to a bed.
        if let Some(leg) = leg
            && sites.contains(&leg)
        {
            return walk(middle(leg), 1.05);
        }
        let bed = |at: BlockPos| tags::block::BEDS.contains(self.world.block(at).block().0);
        for &site in sites {
            if block_distance(site, block_at(mob.pos)) <= 4 && bed(site) {
                member.seen(site);
            }
        }
        let mut chosen = None;
        let mut count = 0;
        for &site in sites {
            if !member.saw(site) && bed(site) {
                count += 1;
                if self.rng.below(count) == 0 {
                    chosen = Some(site);
                }
            }
        }
        walk(middle(chosen?), 1.05)
    }
}

fn title_text(title: Title) -> Text {
    let raid = || Text::translate("event.minecraft.raid", vec![]);
    match title {
        Title::Plain => raid(),
        Title::Remaining(left) => raid().append(Text::plain(" - ")).append(Text::translate(
            "event.minecraft.raid.raiders_remaining",
            vec![TranslationArg::Number(i32::from(left))],
        )),
        Title::Victory => Text::translate("event.minecraft.raid.victory.full", vec![]),
        Title::Defeat => Text::translate("event.minecraft.raid.defeat.full", vec![]),
    }
}

#[cfg(test)]
mod tests;
