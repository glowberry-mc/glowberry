//! A villager's day: claiming a bed, a job site and a bell, walking to them
//! as its schedule says, working, sleeping, opening doors on its way and
//! running from zombies.
//!
//! Search loaded palettes, accounting for the reservations that still
//! belong to villagers in other, unloaded chunks.

use glowberry_data::{
    Aabb, BlockState,
    property::{OCCUPIED, PART, Part},
    tags,
    villagers::{Activity, activity},
};
use glowberry_protocol::{encode, packets::block::BlockPos, packets::play};

use super::super::Game;
use crate::{
    block::{flags, set_door_open},
    entity::{
        Slot,
        mob::{
            Pursuit, Target,
            villager::{Place, Places, RESTOCK_LIMIT, job_sites, profession_at},
        },
    },
    world::{Dimension, chunk::ChunkPos},
};

mod alarms;
mod gifts;

/// How far a villager looks for a bed, job site or bell.
const SCAN_RANGE: i32 = 48;
/// Its walking speed, as a share of its movement speed.
const WALK: f32 = 0.5;
/// How long it keeps walking to a job site it hasn't reached.
const JOB_SITE_PATIENCE: i64 = 1200;
const WORK_INTERVAL: i64 = 300;
const WORK_REACH: f64 = 1.73;

/// The hostile mobs a villager runs from, and from how far.
const THREATS: [(&str, f64); 11] = [
    ("minecraft:drowned", 8.0),
    ("minecraft:evoker", 12.0),
    ("minecraft:husk", 8.0),
    ("minecraft:illusioner", 12.0),
    ("minecraft:pillager", 15.0),
    ("minecraft:ravager", 12.0),
    ("minecraft:vex", 8.0),
    ("minecraft:vindicator", 10.0),
    ("minecraft:zoglin", 10.0),
    ("minecraft:zombie", 8.0),
    ("minecraft:zombie_villager", 8.0),
];

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Bed,
    Bell,
    /// A job site for this profession, or for any when `None`.
    JobSite(Option<&'static str>),
}

impl Kind {
    fn matches(self, state: BlockState) -> bool {
        match self {
            Self::Bed => {
                tags::block::BEDS.contains(state.block().0) && state.get(PART) == Some(Part::Head)
            }
            Self::Bell => state.block().name() == "minecraft:bell",
            Self::JobSite(Some(profession)) => {
                job_sites(profession).contains(&state.block().name())
            }
            Self::JobSite(None) => profession_at(state.block().name()).is_some(),
        }
    }
}

fn centre(pos: BlockPos) -> [f64; 3] {
    [pos.x, pos.y, pos.z].map(|axis| f64::from(axis) + 0.5)
}

fn closer_than(pos: BlockPos, point: [f64; 3], distance: f64) -> bool {
    let [x, y, z] = centre(pos);
    (x - point[0]).powi(2) + (y - point[1]).powi(2) + (z - point[2]).powi(2) < distance * distance
}

fn visit(pos: BlockPos, speed: f32, close: f32) -> Target {
    Target {
        feet: [
            f64::from(pos.x) + 0.5,
            f64::from(pos.y),
            f64::from(pos.z) + 0.5,
        ],
        eyes: None,
        pursuit: Some(Pursuit::Visit { speed, close }),
    }
}

fn dimension_index(dimension: Dimension) -> u8 {
    dimension as u8
}

impl Game {
    /// Where a villager goes this tick, or `None` to wander.
    pub(in crate::game) fn villager_goal(&mut self, slot: Slot) -> Option<Target> {
        let now = self.world.game_time();
        let mob = self.entities.mob(slot);
        if mob.health <= 0.0 {
            self.end_courtship(slot);
            self.wake_villager(slot, now);
            return None;
        }
        if mob.no_ai {
            self.end_courtship(slot);
            return None;
        }
        let here = dimension_index(self.world.dimension());
        self.villager_doors(slot);
        self.forget_lost_places(slot, here);
        let mob = self.entities.mob(slot);
        let villager = mob.villager()?;
        let hold = Target {
            feet: mob.pos,
            eyes: None,
            pursuit: Some(Pursuit::Hold),
        };
        let pos = mob.pos;
        let activity = activity(self.world.day_time(), mob.age < 0);
        if villager.customer.is_some() {
            let at_work = activity == Activity::Work
                && villager.memories.job_site.is_some_and(|site| {
                    site.dimension == here && closer_than(site.pos, pos, WORK_REACH)
                });
            self.end_courtship(slot);
            self.wake_villager(slot, now);
            if at_work {
                self.work_at(slot, now);
            }
            return Some(hold);
        }
        if let Some(threat) = self.nearest_threat(slot) {
            if now.rem_euclid(100) == 0 {
                self.summon_defender(slot, 3);
            }
            self.end_courtship(slot);
            self.wake_villager(slot, now);
            // Run directly away from it.
            let away = [pos[0] - threat[0], pos[2] - threat[2]];
            let length = away[0].hypot(away[1]).max(0.01);
            let feet = [
                pos[0] + away[0] / length * 8.0,
                pos[1],
                pos[2] + away[1] / length * 8.0,
            ];
            return Some(Target {
                feet,
                eyes: None,
                pursuit: Some(Pursuit::Visit {
                    speed: WALK * 1.5,
                    close: 1.0,
                }),
            });
        }
        if mob.panicking() {
            self.end_courtship(slot);
            self.wake_villager(slot, now);
            return None;
        }
        if let Some(target) = self.shelter_goal(slot, here, now) {
            return Some(target);
        }
        let villager = self.entities.mob(slot).villager()?;
        if let Some(bed) = villager.sleeping {
            let state = self.world.block(bed);
            let resting = activity == Activity::Rest && Kind::Bed.matches(state);
            let here = crate::entity::mob::block_at(pos) == bed;
            if resting && here && state.get(OCCUPIED) == Some(true) {
                self.end_courtship(slot);
                return Some(hold);
            }
            // A loaded sleeper can take a free bed below, or walk back
            // still asleep if the bed was already occupied.
            if !resting || villager.brain.went_to_bed {
                self.wake_villager(slot, now);
            }
        }
        if now >= self.entities.mob(slot).villager()?.brain.next_search {
            self.villager_search(slot, here, now);
        }

        let mob = self.entities.mob(slot);
        let villager = mob.villager()?;
        let activity = match activity {
            Activity::Work if villager.memories.job_site.is_none() => Activity::Idle,
            Activity::Meet if villager.memories.meeting_point.is_none() => Activity::Idle,
            activity => activity,
        };
        if self.world.raids.has_hero
            && let Some(target) = self.gift_goal(slot)
        {
            return Some(target);
        }
        if let Some(target) = self.villager_social_goal(slot, activity, now) {
            return Some(target);
        }
        let villager = self.entities.mob(slot).villager()?;
        let here_place =
            |place: Option<Place>| place.filter(|p| p.dimension == here).map(|p| p.pos);
        if let Some(site) = here_place(villager.memories.potential_job_site) {
            if now.saturating_sub(villager.brain.chose_job_site) > JOB_SITE_PATIENCE {
                self.entities
                    .mob_mut(slot)
                    .villager_mut()?
                    .memories
                    .potential_job_site = None;
            } else if self.world.loaded(ChunkPos::of_block(site)).is_some()
                && closer_than(site, pos, 2.0)
            {
                self.take_job_site(slot, site);
            } else {
                return Some(visit(site, WALK, 1.0));
            }
        }
        let mob = self.entities.mob(slot);
        let villager = mob.villager()?;
        match activity {
            Activity::Work => {
                if let Some(site) = here_place(villager.memories.job_site) {
                    if villager.profession_name() == "minecraft:farmer"
                        && self.tend_crops(slot, now)
                    {
                        return Some(hold);
                    }
                    if closer_than(site, pos, WORK_REACH) {
                        self.work_at(slot, now);
                        return Some(hold);
                    }
                    return Some(visit(site, WALK, 1.0));
                }
            }
            Activity::Meet => {
                if let Some(bell) = here_place(villager.memories.meeting_point)
                    && !closer_than(bell, pos, 6.0)
                {
                    return Some(visit(bell, WALK, 6.0));
                }
            }
            Activity::Rest => {
                if let Some(bed) = here_place(villager.memories.home) {
                    let rested = villager
                        .memories
                        .last_woken
                        .is_none_or(|woken| !(0..100).contains(&now.saturating_sub(woken)));
                    if closer_than(bed, pos, 2.0) && rested {
                        let state = self.world.block(bed);
                        if Kind::Bed.matches(state) && state.get(OCCUPIED) == Some(false) {
                            self.sleep_in(slot, bed, now);
                            return Some(hold);
                        }
                    }
                    return Some(visit(bed, WALK, 1.0));
                }
            }
            Activity::Idle | Activity::Play => {}
        }
        if let Some(food) = self.villager_food_goal(slot, now) {
            return Some(food);
        }
        if activity != Activity::Rest {
            return None;
        }
        // Without a bed it alternates a local walk with a short rest.
        let mob = self.entities.mob_mut(slot);
        if mob.strolling() {
            return None;
        }
        if mob.ticks < 2 || mob.state[2] > 0 {
            mob.state[2] = mob.state[2].saturating_sub(1);
            return Some(hold);
        }
        let odds = if mob.ticks == 2 { 4 } else { 2 };
        if self.rng.below(odds) == 0
            && let Some(to) = self.stroll_place(slot, [15, 0])
            && self.entities.mob_mut(slot).set_off(
                &self.world,
                &mut self.pathfinder,
                to,
                crate::entity::mob::navigation::Errand::Stroll,
            )
        {
            // Count from arrival. A new route on the very next turn is rare.
            self.entities.mob_mut(slot).state[2] = self.rng.below(41) as u8;
            return None;
        }
        self.entities.mob_mut(slot).state[2] = 20 + self.rng.below(21) as u8;
        Some(hold)
    }

    /// The nearest hostile close enough to scare it, if any.
    fn nearest_threat(&self, slot: Slot) -> Option<[f64; 3]> {
        let pos = self.entities.mob(slot).pos;
        let area = Aabb {
            min: [pos[0] - 15.0, pos[1] - 15.0, pos[2] - 15.0],
            max: [pos[0] + 15.0, pos[1] + 15.0, pos[2] + 15.0],
        };
        let mut nearest: Option<(f64, [f64; 3])> = None;
        self.entities.visit_sections(&area, |other| {
            if !crate::entity::Entities::is_mob(other) || other == slot {
                return;
            }
            let mob = self.entities.mob(other);
            let name = mob.type_id.name();
            let Some(&(_, range)) = THREATS.iter().find(|(threat, _)| *threat == name) else {
                return;
            };
            let distance = (0..3)
                .map(|axis| (mob.pos[axis] - pos[axis]).powi(2))
                .sum::<f64>();
            if mob.health > 0.0
                && distance <= range * range
                && nearest.is_none_or(|(best, _)| distance < best)
                && !crate::game::ray::Ray::between(
                    super::breeding::eye(self.entities.mob(slot)),
                    super::breeding::eye(mob),
                )
                .hits_collision(&self.world)
            {
                nearest = Some((distance, mob.pos));
            }
        });
        nearest.map(|(_, pos)| pos)
    }

    /// Experienced workers can only take another site of the same trade.
    fn villager_search(&mut self, slot: Slot, here: u8, now: i64) {
        let delay = 20 + i64::from(self.rng.below(20));
        let mob = self.entities.mob(slot);
        let origin = crate::entity::mob::block_at(mob.pos);
        let adult = mob.age >= 0;
        let Some(villager) = mob.villager() else {
            return;
        };
        let needs_home = villager.memories.home.is_none();
        let needs_bell = villager.memories.meeting_point.is_none();
        let profession = villager.profession_name();
        let needs_job = adult
            && profession != "minecraft:nitwit"
            && villager.memories.job_site.is_none()
            && villager.memories.potential_job_site.is_none();
        let home = needs_home
            .then(|| self.find_place(slot, origin, Kind::Bed))
            .flatten();
        let bell = needs_bell
            .then(|| self.find_place(slot, origin, Kind::Bell))
            .flatten();
        let job = needs_job
            .then(|| {
                self.find_place(
                    slot,
                    origin,
                    Kind::JobSite((profession != "minecraft:none").then_some(profession)),
                )
            })
            .flatten();
        let mob = self.entities.mob_mut(slot);
        let id = mob.id;
        let Some(villager) = mob.villager_mut() else {
            return;
        };
        villager.brain.next_search = now + delay;
        let place = |pos| Place {
            dimension: here,
            pos,
        };
        let mut claimed = false;
        if let Some(pos) = home {
            villager.memories.home = Some(place(pos));
            claimed = true;
        }
        if let Some(pos) = bell {
            villager.memories.meeting_point = Some(place(pos));
        }
        if let Some(pos) = job {
            villager.memories.potential_job_site = Some(place(pos));
            villager.brain.chose_job_site = now;
        }
        // Vanilla shows happy particles when a villager claims its bed.
        if claimed {
            self.broadcast_entity(
                id,
                encode(&play::EntityEvent {
                    entity_id: id,
                    event: 14,
                }),
            );
        }
    }

    /// A block in a sealed room cannot be reserved through its wall.
    fn find_place(&mut self, slot: Slot, origin: BlockPos, kind: Kind) -> Option<BlockPos> {
        let mut tried = 0;
        for (_, pos) in self.places_near(origin, kind) {
            if self.claimed(Some(slot), pos, kind) {
                continue;
            }
            // A villager beside the site can already use it, even when
            // the far side of that block is outside the loaded world.
            let adjacent =
                origin.y == pos.y && origin.x.abs_diff(pos.x) + origin.z.abs_diff(pos.z) <= 1;
            if adjacent
                || self
                    .pathfinder
                    .can_reach_place(&self.world, self.entities.mob(slot), pos)
            {
                return Some(pos);
            }
            tried += 1;
            if tried == 5 {
                break;
            }
        }
        None
    }

    pub(in crate::game) fn caravan_centre(&self, origin: BlockPos) -> BlockPos {
        self.places_near(origin, Kind::Bell)
            .first()
            .map_or(origin, |&(_, pos)| pos)
    }

    fn places_near(&self, origin: BlockPos, kind: Kind) -> Vec<(i64, BlockPos)> {
        let mut found = Vec::new();
        self.visit_places(origin, origin, SCAN_RANGE, kind, |pos| {
            let distance = crate::world::raids::block_distance(pos, origin);
            if distance <= i64::from(SCAN_RANGE * SCAN_RANGE) {
                found.push((distance, pos));
            }
        });
        found.sort_by_key(|&(distance, _)| distance);
        found
    }

    /// Visit each loaded section once, including when the listeners of
    /// a single bell have overlapping search areas.
    fn visit_places(
        &self,
        low: BlockPos,
        high: BlockPos,
        range: i32,
        kind: Kind,
        mut visit: impl FnMut(BlockPos),
    ) {
        let y_range = low.y - range..=high.y + range;
        for cx in (low.x - range) >> 4..=(high.x + range) >> 4 {
            for cz in (low.z - range) >> 4..=(high.z + range) >> 4 {
                let Some(chunk) = self.world.loaded(ChunkPos { x: cx, z: cz }) else {
                    continue;
                };
                chunk.find_blocks(
                    y_range.clone(),
                    |state| kind.matches(state),
                    |x, y, z| visit(BlockPos::new(cx * 16 + x as i32, y, cz * 16 + z as i32)),
                );
            }
        }
    }

    pub(super) fn bed_for_child(&mut self, slot: Slot) -> Option<Place> {
        let origin = crate::entity::mob::block_at(self.entities.mob(slot).pos);
        let dimension = dimension_index(self.world.dimension());
        self.places_near(origin, Kind::Bed)
            .into_iter()
            .map(|(_, pos)| pos)
            .find(|&pos| {
                !self.claimed(None, pos, Kind::Bed)
                    && self
                        .pathfinder
                        .can_reach_place(&self.world, self.entities.mob(slot), pos)
            })
            .map(|pos| Place { dimension, pos })
    }

    fn claimed(&self, except: Option<Slot>, pos: BlockPos, kind: Kind) -> bool {
        let here = dimension_index(self.world.dimension());
        let capacity = if kind == Kind::Bell { 32 } else { 1 };
        let mut count = self.world.claims.count(pos);
        if count >= capacity {
            return true;
        }
        for other in self.entities.mob_slots() {
            let mob = self.entities.mob(other);
            if Some(other) == except || mob.health <= 0.0 {
                continue;
            }
            let Some(v) = mob.villager() else { continue };
            let m = &v.memories;
            if [m.home, m.job_site, m.potential_job_site, m.meeting_point].contains(&Some(Place {
                dimension: here,
                pos,
            })) {
                count += 1;
                if count == capacity {
                    return true;
                }
            }
        }
        false
    }

    /// A site may have been broken and claimed anew during the absence
    /// of this villager. Do not let its old memory evict the new owner.
    pub(in crate::game) fn restore_villager_claims(
        &self,
        v: &mut crate::entity::mob::villager::Villager,
    ) {
        let here = dimension_index(self.world.dimension());
        let m = &mut v.memories;
        for (site, kind) in [
            (&mut m.home, Kind::Bed),
            (&mut m.meeting_point, Kind::Bell),
            (&mut m.job_site, Kind::JobSite(None)),
            (&mut m.potential_job_site, Kind::JobSite(None)),
        ] {
            if site.is_some_and(|p| p.dimension == here && self.claimed(None, p.pos, kind)) {
                *site = None;
            }
        }
        v.brain.chose_job_site = self.world.game_time();
    }

    /// Has a villager let go of a place an edit gave it that somebody else
    /// already has.
    pub(in crate::game) fn check_villager_places(&mut self, slot: Slot, before: Places) {
        let here = dimension_index(self.world.dimension());
        let kinds = [
            Kind::Bed,
            Kind::JobSite(None),
            Kind::JobSite(None),
            Kind::Bell,
        ];
        let Some(after) = self.entities.villager_places(slot) else {
            return;
        };
        let taken: [bool; 4] = std::array::from_fn(|i| {
            after[i] != before[i]
                && after[i].is_some_and(|place| {
                    place.dimension == here && self.claimed(Some(slot), place.pos, kinds[i])
                })
        });
        if let Some(villager) = self.entities.mob_mut(slot).villager_mut() {
            for (site, taken) in villager.memories.places_mut().into_iter().zip(taken) {
                if taken {
                    *site = None;
                }
            }
        }
    }

    /// Forgets remembered blocks that have gone, and a profession that
    /// hasn't been worked at once its job site has.
    fn forget_lost_places(&mut self, slot: Slot, here: u8) {
        let Some(villager) = self.entities.mob(slot).villager() else {
            return;
        };
        let profession = villager.profession_name();
        let memories = &villager.memories;
        let gone = |place: Option<Place>, kind: Kind| {
            place.is_some_and(|place| {
                place.dimension == here
                    && self.world.loaded(ChunkPos::of_block(place.pos)).is_some()
                    && !kind.matches(self.world.block(place.pos))
            })
        };
        let lost = [
            gone(memories.home, Kind::Bed),
            gone(memories.meeting_point, Kind::Bell),
            gone(memories.job_site, Kind::JobSite(Some(profession))),
            gone(memories.potential_job_site, Kind::JobSite(None)),
        ];
        let mob = self.entities.mob_mut(slot);
        let Some(villager) = mob.villager_mut() else {
            return;
        };
        let memories = &mut villager.memories;
        for (lost, place) in lost.into_iter().zip([
            &mut memories.home,
            &mut memories.meeting_point,
            &mut memories.job_site,
            &mut memories.potential_job_site,
        ]) {
            if lost {
                *place = None;
            }
        }
        if villager.memories.job_site.is_none()
            && villager.trades()
            && villager.xp == 0
            && villager.level <= 1
        {
            villager.set_profession("minecraft:none");
            mob.sync.dirty = true;
        }
    }

    /// The villager reached the job site it chose: it takes it, and the
    /// profession that goes with it if it has none.
    fn take_job_site(&mut self, slot: Slot, site: BlockPos) {
        let block = self.world.block(site).block().name();
        let mob = self.entities.mob_mut(slot);
        let id = mob.id;
        let Some(villager) = mob.villager_mut() else {
            return;
        };
        villager.memories.job_site = villager.memories.potential_job_site.take();
        if villager.profession_name() == "minecraft:none"
            && let Some(profession) = profession_at(block)
        {
            villager.set_profession(profession);
            mob.sync.dirty = true;
        }
        self.broadcast_entity(
            id,
            encode(&play::EntityEvent {
                entity_id: id,
                event: 14,
            }),
        );
    }

    /// Works at its job site every fifteen seconds or so, restocking when
    /// its offers have been used.
    fn work_at(&mut self, slot: Slot, now: i64) {
        let day = self.world.day_time().div_euclid(24_000);
        let trader = self.entities.mob(slot).id;
        let origin = crate::entity::mob::block_at(self.entities.mob(slot).pos);
        let Some(villager) = self.entities.mob(slot).villager() else {
            return;
        };
        if now < villager.brain.next_work.max(WORK_INTERVAL) || self.rng.below(2) != 0 {
            return;
        }
        let subject = self.entities.mob(slot).trade_subject(false);
        let villager = self
            .entities
            .mob_mut(slot)
            .villager_mut()
            .expect("villager");
        villager.brain.next_work = now + WORK_INTERVAL;
        villager.memories.last_worked_at_poi = Some(now);
        let profession = villager.profession_name();
        let prior = villager.restocks_today;
        let offers_updated = villager.restock_at_work(now, day, |v| {
            v.add_level_offers(
                &mut self.world,
                &mut self.trade_draws,
                trader,
                origin,
                v.level,
                subject.as_deref(),
            )
        });
        if offers_updated
            && villager.offers.is_none()
            && let Some(draw) = self
                .trade_draws
                .iter_mut()
                .find(|draw| draw.trader == trader)
        {
            draw.missed = RESTOCK_LIMIT.wrapping_sub(prior);
        }
        let customer = villager.customer;
        if profession == "minecraft:farmer"
            && let Some(site) = villager.memories.job_site
        {
            self.work_composter(slot, site.pos);
        }
        if let Some(path) = profession.strip_prefix("minecraft:") {
            self.villager_says(slot, &format!("minecraft:entity.villager.work_{path}"));
        }
        if offers_updated
            && let Some(customer) = customer
            && let Some(index) = self.players.iter().position(|p| p.entity_id == customer)
        {
            self.reprice_for(index, slot);
        }
    }

    fn sleep_in(&mut self, slot: Slot, bed: BlockPos, now: i64) {
        let state = self.world.block(bed);
        if let Some(occupied) = state.with(OCCUPIED, true) {
            let mut level = blocks!(self);
            level.set_block(bed, occupied, flags::DEFAULT);
        }
        let mob = self.entities.mob_mut(slot);
        let before = mob.pos;
        mob.pos = [
            f64::from(bed.x) + 0.5,
            f64::from(bed.y) + 0.6875,
            f64::from(bed.z) + 0.5,
        ];
        mob.sync.dirty = true;
        self.entities.refile(slot, before);
        let mob = self.entities.mob_mut(slot);
        if let Some(villager) = mob.villager_mut() {
            villager.sleeping = Some(bed);
            villager.brain.went_to_bed = true;
            villager.memories.last_slept = Some(now);
        }
    }

    /// Gets out of bed, if it is in one, and frees the bed.
    pub(in crate::game) fn wake_villager(&mut self, slot: Slot, now: i64) {
        let mob = self.entities.mob_mut(slot);
        let Some(villager) = mob.villager_mut() else {
            return;
        };
        let Some(bed) = villager.sleeping.take() else {
            return;
        };
        villager.brain.went_to_bed = false;
        villager.memories.last_woken = Some(now);
        let before = mob.pos;
        let facing = [mob.yaw, mob.pitch];
        // It gets up beside the bed even if it was moved while asleep.
        if let Some((pos, [yaw, pitch])) = self.free_bed(bed, facing) {
            let mob = self.entities.mob_mut(slot);
            (mob.pos, mob.yaw, mob.pitch) = (pos, yaw, pitch);
            mob.sync.dirty = true;
            self.entities.refile(slot, before);
        }
    }

    /// Opens wooden doors on its path and closes the ones behind it, as
    /// vanilla checks once a second while the path stays on one node.
    fn villager_doors(&mut self, slot: Slot) {
        let mob = self.entities.mob(slot);
        let pos = mob.pos;
        let doorway = mob.path_doorway();
        let Some(villager) = self.entities.mob_mut(slot).villager_mut() else {
            return;
        };
        let Some((from, to)) = doorway else {
            return;
        };
        let brain = &mut villager.brain;
        if brain.door_node == Some(to) {
            brain.door_cooldown = 20;
        } else {
            brain.door_cooldown = brain.door_cooldown.saturating_sub(1);
            if brain.door_cooldown > 0 {
                return;
            }
        }
        brain.door_node = Some(to);
        let mut doors = std::mem::take(&mut brain.doors);
        let mut level = blocks!(self);
        for (door, always) in [(from, true), (to, false)] {
            if !tags::block::MOB_INTERACTABLE_DOORS.contains(level.block(door).block().0) {
                continue;
            }
            let opened = set_door_open(&mut level, door, true);
            if (always || opened) && !doors.contains(&door) {
                doors.push(door);
            }
        }
        doors.retain(|&door| {
            if door == from || door == to {
                return true;
            }
            // A door it has left behind closes only from close by.
            if closer_than(door, pos, 3.0) {
                set_door_open(&mut level, door, false);
            }
            false
        });
        if let Some(villager) = self.entities.mob_mut(slot).villager_mut() {
            villager.brain.doors = doors;
        }
    }
}
