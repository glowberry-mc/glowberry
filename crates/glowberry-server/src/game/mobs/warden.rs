//! A warden's turn: what it hears and smells, whom it blames and what it does
//! about them. Its sight plays no part, except in a brawl.

use glowberry_protocol::{
    encode,
    packets::play::{self, VibrationTarget},
};
use smallvec::SmallVec;

use super::{
    Game, GameMode, HitSource, Mob, Pursuit, Slot, Target, distance_squared,
    hostile::{melee_reach, mob_eyes, sees},
};
use crate::{
    entity::{
        intersects,
        mob::vanilla::warden::{
            AGITATED, ANGRY, Act, EARSHOT, PATIENCE, SNIFF, Suspect, Timer, UNSET, mind, mind_mut,
        },
        physics,
    },
    game::effects::Living,
    vitals::DamageKind,
    world::vibrations::{Flight, Hearing, Listens},
};

const DISTURBED: u8 = 35;
const GRAZED: u8 = 10;
const HURT: u8 = 100;
const ROUSED: u8 = 20;

const CLIMBED: u8 = 137;
const ROAR: u8 = 85;
const BOOM: u8 = 61;
const BURIAL: u8 = 101;
/// The ticks between seconds, when it calms down a little.
const BEAT: u32 = 20;
const SNIFF_REST: u32 = 100;

const SWING: u8 = 19;
const DAMAGE: f32 = 30.;
const BOOM_DAMAGE: f32 = 10.;
const BOOM_RANGE: [f64; 2] = [15., 20.];
/// Where the boom leaves its chest.
const CHEST: f64 = 1.6;

const SCENT_REACH: [f64; 2] = [6., 20.];
/// Someone further off gets away with a shot.
const THROW_RANGE: f64 = 30.;
/// A blow from this close brings it straight over.
const BRAWL: f64 = 5.;

const DARKNESS_RANGE: f64 = 20.;
const DARKNESS_EVERY: u32 = 120;

/// Files its ears where it ended up.
pub(crate) fn listen(game: &mut Game, slot: Slot) {
    #[cfg(test)]
    tests::pin(game, slot);
    let mob = game.entities.mob(slot);
    if mob.no_ai {
        return;
    }
    let mind = mind(mob);
    let hearing = if mind.flight.is_some() {
        Hearing::Waiting
    } else if mind.running(Timer::Hearing) || mind.buried() || mob.health <= 0. {
        // Even a dying one can be slipped past.
        Hearing::Shut
    } else {
        Hearing::Open
    };
    game.world.file_ears(
        (mob.id, mob.uuid.as_u128()),
        mob_eyes(mob),
        EARSHOT,
        (Listens::Prey, hearing),
    );
}

/// Something bumped into it, or it into them.
pub(crate) fn touched(game: &mut Game, slot: Slot, other: Living) {
    let mob = game.entities.mob(slot);
    if mob.no_ai || mob.health <= 0. || mind(mob).running(Timer::Touch) {
        return;
    }
    mind_mut(game.entities.mob_mut(slot)).set(Timer::Touch, BEAT);
    if let Some(uuid) = game.blamable(other) {
        game.disturb_warden(slot, uuid, DISTURBED);
    }
    game.settle_warden(slot);
}

/// Hurt by somebody, with their own hands or not.
pub(crate) fn struck(game: &mut Game, slot: Slot, attacker: i32, direct: bool) {
    let mob = game.entities.mob(slot);
    if mob.no_ai || mind(mob).buried() {
        return;
    }
    let Some((other, uuid, feet)) = game.creature(attacker) else {
        return;
    };
    let near = distance_squared(mob.pos, feet) < BRAWL * BRAWL;
    let blamed = game.blamable(other).is_some();
    let mind = mind_mut(game.entities.mob_mut(slot));
    if blamed {
        mind.provoke(uuid, HURT);
        mind.set(Timer::Dig, PATIENCE);
    }
    if mind.target == 0 && (direct || near) {
        mind.set(Timer::Boom, 200);
        mind.begin(Act::Idle);
        mind.target = uuid;
        mind.startled = true;
        game.entities.mob_mut(slot).sync.dirty = true;
    }
}

/// Its whole turn before it moves.
pub(crate) fn think(game: &mut Game, slot: Slot, _: Option<Target>) -> Option<Target> {
    let mob = game.entities.mob(slot);
    if mob.no_ai || mob.health <= 0. {
        return None;
    }
    let age = mob.ticks.wrapping_add(1);
    if age
        .wrapping_add(mob.id as u32)
        .is_multiple_of(DARKNESS_EVERY)
    {
        game.darken(mob.pos, DARKNESS_RANGE);
    }
    game.hear_vibration(slot);
    let target = game.warden_act(slot);
    if age.is_multiple_of(BEAT) {
        game.calm_warden(slot);
    }
    target
}

impl Game {
    fn creature(&self, id: i32) -> Option<(Living, u128, [f64; 3])> {
        if let Some(index) = self.players.iter().position(|p| p.entity_id == id) {
            let player = &self.players[index];
            return Some((
                Living::Player(index),
                player.uuid.as_u128(),
                player.position,
            ));
        }
        let slot = self.entities.by_id(id).filter(|slot| slot.is_mob())?;
        let mob = self.entities.mob(slot);
        Some((Living::Mob(slot), mob.uuid.as_u128(), mob.pos))
    }

    /// The UUID of someone it can hold a grudge against.
    fn blamable(&self, who: Living) -> Option<u128> {
        match who {
            Living::Player(index) => {
                let player = &self.players[index];
                (matches!(player.game_mode, GameMode::Survival | GameMode::Adventure)
                    && !player.vitals.is_dead())
                .then(|| player.uuid.as_u128())
            }
            Living::Mob(slot) => {
                let mob = self.entities.mob(slot);
                (mob.health > 0. && mob.death_ticks < 20 && !mob.ty.hooks.hushed)
                    .then(|| mob.uuid.as_u128())
            }
            // Wardens leave armour stands alone.
            Living::Stand(_) => None,
        }
    }

    fn living(&self, uuid: u128) -> Option<Living> {
        if uuid == 0 {
            return None;
        }
        self.players
            .iter()
            .position(|p| p.uuid.as_u128() == uuid)
            .map(Living::Player)
            .or_else(|| self.entities.find_mob_by_uuid(uuid).map(Living::Mob))
    }

    fn suspect(&self, uuid: u128) -> Option<Living> {
        self.living(uuid)
            .filter(|&who| self.blamable(who).is_some())
    }

    /// Makes it angrier with somebody, and heard to be.
    fn disturb_warden(&mut self, slot: Slot, uuid: u128, by: u8) {
        let mind = mind_mut(self.entities.mob_mut(slot));
        mind.provoke(uuid, by);
        if mind.act != Act::Roaring {
            let sound = if mind.mood() < AGITATED {
                "minecraft:entity.warden.listening"
            } else {
                "minecraft:entity.warden.listening_angry"
            };
            self.warden_noise(slot, sound, 10.);
        }
    }

    /// There is somebody about, so it stays, and has no need to sniff.
    fn settle_warden(&mut self, slot: Slot) {
        let mind = mind_mut(self.entities.mob_mut(slot));
        if mind.act != Act::Digging {
            mind.set(Timer::Dig, PATIENCE);
        }
        if mind.mood() < ANGRY {
            mind.set(Timer::Sniff, SNIFF_REST);
        }
    }

    fn warden_noise(&mut self, slot: Slot, name: &str, volume: f32) {
        let pitch = (self.rng.next_f32() - self.rng.next_f32()) * 0.2 + 1.;
        self.warden_voice(slot, name, volume, pitch);
    }

    fn warden_status(&mut self, slot: Slot, event: u8) {
        let entity_id = self.entities.mob(slot).id;
        self.broadcast_entity(entity_id, encode(&play::EntityEvent { entity_id, event }));
    }

    fn hear_vibration(&mut self, slot: Slot) {
        let mob = self.entities.mob_mut(slot);
        let (id, uuid, eyes) = (mob.id, mob.uuid.as_u128(), mob_eyes(mob));
        let height = mob.dimensions()[2] as f32;
        let mind = mind_mut(mob);
        if mind.buried() {
            return;
        }
        if mind.flight.is_none() {
            mind.flight = self.world.take_heard(uuid);
        }
        let Some(flight) = &mut mind.flight else {
            return;
        };
        let shown = flight.show(eyes);
        let arrived = flight.advance().then(|| mind.flight.take()).flatten();
        if let Some((from, ticks)) = shown {
            self.show_vibration(from, ticks, VibrationTarget::Entity { id, height });
        }
        if let Some(flight) = arrived {
            self.answer_vibration(slot, flight);
        }
    }

    fn answer_vibration(&mut self, slot: Slot, flight: Flight) {
        mind_mut(self.entities.mob_mut(slot)).set(Timer::Hearing, 40);
        self.warden_status(slot, 61);
        self.warden_noise(slot, "minecraft:entity.warden.tendril_clicks", 5.);
        let mut place = flight.source;
        let cause = flight.cause;
        if cause.projectile {
            let pos = self.entities.mob(slot).pos;
            let thrower = self
                .living(cause.owner)
                .filter(|&who| distance_squared(self.stands(who), pos) < THROW_RANGE * THROW_RANGE);
            let again = mind(self.entities.mob(slot)).running(Timer::Projectile);
            if let Some(who) = thrower {
                if again {
                    place = self.stands(who);
                }
                if let Some(uuid) = self.blamable(who) {
                    self.disturb_warden(slot, uuid, if again { DISTURBED } else { GRAZED });
                }
            }
            mind_mut(self.entities.mob_mut(slot)).set(Timer::Projectile, 100);
        } else if self.suspect(cause.entity).is_some() {
            self.disturb_warden(slot, cause.entity, DISTURBED);
        }
        self.settle_warden(slot);
        let mind = mind_mut(self.entities.mob_mut(slot));
        if mind.mood() < ANGRY {
            if mind.act == Act::Sniffing {
                mind.abandon_sniff(Act::Idle);
            }
            mind.follow(place);
        }
    }

    fn stands(&self, who: Living) -> [f64; 3] {
        match who {
            Living::Player(index) => self.players[index].position,
            Living::Mob(slot) => self.entities.mob(slot).pos,
            Living::Stand(slot) => self.entities.stand(slot).pos,
        }
    }

    /// Once a second its anger fades a little, and it forgets anyone it can no
    /// longer be angry with.
    fn calm_warden(&mut self, slot: Slot) {
        let mut mind = std::mem::take(mind_mut(self.entities.mob_mut(slot)));
        if mind.suspects.iter().any(|suspect| !suspect.known) {
            // It takes one or two beats to place those from its save.
            if mind.recall == 0 {
                mind.recall = if self.rng.below(3) == 0 { 2 } else { 1 };
            }
            mind.recall -= 1;
        }
        let recalls = mind.recall == 0;
        let about = self.suspects_about(&mind.suspects);
        mind.suspects.retain_mut(|suspect| {
            let found = about
                .binary_search_by_key(&suspect.uuid, |&(uuid, _)| uuid)
                .ok()
                .and_then(|index| about[index].1);
            suspect.known = (suspect.known || recalls) && found.is_some();
            suspect.anger = suspect.anger.saturating_sub(1);
            suspect.anger > 0
                && (!suspect.known || found.is_some_and(|who| self.blamable(who).is_some()))
        });
        let mob = self.entities.mob_mut(slot);
        let dirty = mind.show_mood();
        *mind_mut(mob) = mind;
        mob.sync.dirty |= dirty;
    }

    /// Finds the suspects in one pass over the dimension, in UUID order.
    fn suspects_about(&self, suspects: &[Suspect]) -> SmallVec<[(u128, Option<Living>); 4]> {
        let mut about = suspects
            .iter()
            .map(|suspect| (suspect.uuid, None))
            .collect::<SmallVec<[_; 4]>>();
        if about.is_empty() {
            return about;
        }
        about.sort_unstable_by_key(|&(uuid, _)| uuid);
        let mut note = |uuid: u128, who: Living| {
            if let Ok(index) = about.binary_search_by_key(&uuid, |&(uuid, _)| uuid) {
                about[index].1.get_or_insert(who);
            }
        };
        for (index, player) in self.players.iter().enumerate() {
            note(player.uuid.as_u128(), Living::Player(index));
        }
        for slot in self.entities.mob_slots() {
            note(self.entities.mob(slot).uuid.as_u128(), Living::Mob(slot));
        }
        about
    }

    /// The one it is angriest with, players first.
    fn worst_suspect(&self, slot: Slot) -> u128 {
        mind(self.entities.mob(slot))
            .suspects
            .iter()
            .filter(|suspect| suspect.known && suspect.anger >= ANGRY)
            .filter_map(|suspect| {
                let player = matches!(self.suspect(suspect.uuid)?, Living::Player(_));
                Some((player, suspect.anger, std::cmp::Reverse(suspect.uuid)))
            })
            .max()
            .map_or(0, |(.., uuid)| uuid.0)
    }

    fn warden_act(&mut self, slot: Slot) -> Option<Target> {
        self.smell(slot);
        let mob = self.entities.mob_mut(slot);
        let walking = mob.has_path();
        let riding = mob.vehicle != 0;
        let mind = mind_mut(mob);
        // It only turns to something else the turn after it is free to.
        let settled = mind.trail == 0;
        let bored = mind.bored && !mind.running(Timer::Dig);
        let ended = mind.count_down();
        mind.trail = mind.trail.saturating_sub(1);
        mind.bored = !mind.running(Timer::Dig);
        let over = |timer: Timer| ended & 1 << timer as u16 != 0;
        if riding && mind.running(Timer::Dig) {
            mind.set(Timer::Dig, PATIENCE);
        }
        mind.clock = mind.clock.saturating_add(1);
        let clock = mind.clock;
        if mind.nose > 0 {
            mind.nose -= 1;
            if mind.nose == 0 {
                self.finish_sniff(slot);
            }
        }
        let mind = mind_mut(self.entities.mob_mut(slot));
        let resumes = mind.resumed && mind.act != Act::Emerging && clock == 1;
        if std::mem::take(&mut mind.startled) || resumes {
            return self.hold_warden(slot, None);
        }
        match mind.act {
            Act::Emerging => {
                if clock == 1 {
                    mind_mut(self.entities.mob_mut(slot)).itching = self.catches_scent(slot);
                }
                if clock == 2 {
                    self.pose_warden(slot);
                    self.warden_voice(slot, "minecraft:entity.warden.emerge", 5., 1.);
                }
                let mind = mind_mut(self.entities.mob_mut(slot));
                if mind.itching && clock >= CLIMBED - 3 {
                    mind.begin(Act::Sniffing);
                    mind.resumed = true;
                } else if clock >= CLIMBED {
                    self.warden_begins(slot, Act::Idle);
                } else if clock == CLIMBED - 1 {
                    self.sniff_about(slot);
                }
                return self.hold_warden(slot, None);
            }
            Act::Digging => {
                if clock >= BURIAL {
                    self.entities.mob_mut(slot).death_ticks = 20;
                }
                return self.hold_warden(slot, None);
            }
            Act::Roaring => {
                let target = mind.target;
                if over(Timer::Roar) {
                    mind.set(Timer::Roared, 59);
                    self.warden_voice(slot, "minecraft:entity.warden.roar", 3., 1.);
                }
                if clock >= ROAR {
                    self.warden_begins(slot, Act::Idle);
                    let mind = mind_mut(self.entities.mob_mut(slot));
                    mind.set(Timer::Boom, 200);
                }
                return self.hold_warden(slot, self.suspect(target));
            }
            _ => {}
        }

        let target = mind.target;
        if target != 0 {
            mind.set(Timer::Dig, PATIENCE);
            let angry = mind.anger(target) >= ANGRY;
            let victim = self.suspect(target);
            if angry && let Some(victim) = victim {
                return self.fight(slot, victim);
            }
            let gone = self.living(target).is_none();
            let mind = mind_mut(self.entities.mob_mut(slot));
            mind.target = 0;
            if victim.is_some() {
                // It has calmed down, but still bears what grudge is left.
            } else if gone {
                for suspect in &mut mind.suspects {
                    suspect.known &= suspect.uuid != target;
                }
            } else {
                mind.suspects.retain(|suspect| suspect.uuid != target);
            }
            if mind.act != Act::Booming {
                self.warden_begins(slot, Act::Idle);
            }
        }
        if mind_mut(self.entities.mob_mut(slot)).act == Act::Booming {
            // The charge runs its course with nobody left to fire at, while
            // the warden goes about its business.
            self.charge_boom(slot, None);
        }

        let mind = mind_mut(self.entities.mob_mut(slot));
        let roused = std::mem::take(&mut mind.roused);
        if roused != 0 && self.suspect(roused).is_some() {
            let mind = mind_mut(self.entities.mob_mut(slot));
            mind.provoke(roused, ROUSED);
            mind.target = roused;
            mind.set(Timer::Roar, 25);
            mind.set(Timer::Dig, PATIENCE);
            self.warden_begins(slot, Act::Roaring);
            return self.hold_warden(slot, self.suspect(roused));
        }
        let worst = self.worst_suspect(slot);
        let mind = mind_mut(self.entities.mob_mut(slot));
        mind.roused = worst;

        if mind.act == Act::Sniffing {
            let mind = mind_mut(self.entities.mob_mut(slot));
            let clock = clock - u8::from(mind.resumed);
            let stays = mind.running(Timer::Dig);
            if clock == 1 {
                self.warden_voice(slot, "minecraft:entity.warden.sniff", 5., 1.);
            } else if clock == 2 && std::mem::take(&mut mind.itching) {
                self.pose_warden(slot);
            }
            if clock >= SNIFF && stays {
                self.warden_begins(slot, Act::Idle);
                self.finish_sniff(slot);
            }
            // Its patience ran out over the scent.
            if !bored {
                return self.hold_warden(slot, None);
            }
            mind_mut(self.entities.mob_mut(slot)).abandon_sniff(Act::Idle);
        }
        if worst != 0 {
            return self.hold_warden(slot, None);
        }
        if bored && self.bury_warden(slot, walking) {
            return self.hold_warden(slot, None);
        }
        if settled && !bored && self.sniff_about(slot) {
            return self.hold_warden(slot, None);
        }
        self.wander_warden(slot, bored, walking)
    }

    /// True once there is something to sniff at and its nose has rested.
    fn catches_scent(&mut self, slot: Slot) -> bool {
        let mind = mind_mut(self.entities.mob_mut(slot));
        let caught = mind.scent != 0 && !mind.running(Timer::Sniff);
        if caught {
            mind.set(Timer::Sniff, SNIFF_REST + self.rng.below(101));
        }
        caught
    }

    fn sniff_about(&mut self, slot: Slot) -> bool {
        let caught = self.catches_scent(slot);
        if caught {
            self.warden_begins(slot, Act::Sniffing);
        }
        caught
    }

    fn warden_begins(&mut self, slot: Slot, act: Act) {
        mind_mut(self.entities.mob_mut(slot)).begin(act);
        self.pose_warden(slot);
    }

    fn pose_warden(&mut self, slot: Slot) {
        self.entities.mob_mut(slot).sync.dirty = true;
    }

    /// Stands still, facing somebody if there is anybody to face.
    fn hold_warden(&self, slot: Slot, facing: Option<Living>) -> Option<Target> {
        let mut target = facing.map_or(
            Target {
                feet: self.entities.mob(slot).pos,
                eyes: None,
                pursuit: None,
            },
            |who| self.melee_target(who).0,
        );
        target.pursuit = Some(Pursuit::Hold);
        Some(target)
    }

    /// Looks round now and then, and picks up the nearest scent. It prefers a
    /// player's.
    fn smell(&mut self, slot: Slot) {
        let mob = self.entities.mob_mut(slot);
        let (pos, area, range) = (mob.pos, mob.bbox(), mob.follow_range());
        let mind = mind_mut(mob);
        if mind.scan == UNSET {
            mind.scan = self.rng.below(BEAT) as u8;
        }
        if mind.scan > 0 {
            mind.scan -= 1;
            return;
        }
        mind.scan = BEAT as u8 - 1;
        let mut near = std::mem::take(&mut mind.near);
        near.clear();
        let area = glowberry_data::Aabb {
            min: area.min.map(|v| v - range),
            max: area.max.map(|v| v + range),
        };
        // The nearest player, then the nearest mob.
        let mut nearest = [None::<(f64, u128)>; 2];
        let mut notice = |kind: usize, at, uuid| {
            near.push(uuid);
            let distance = distance_squared(at, pos);
            if nearest[kind].is_none_or(|(best, _)| distance < best) {
                nearest[kind] = Some((distance, uuid));
            }
        };
        for (index, player) in self.players.iter().enumerate() {
            if intersects(&player.hitbox(), &area)
                && let Some(uuid) = self.blamable(Living::Player(index))
            {
                notice(0, player.position, uuid);
            }
        }
        self.entities.visit_sections(&area, |other| {
            if other == slot || !other.is_mob() {
                return;
            }
            let mob = self.entities.mob(other);
            if intersects(&mob.bbox(), &area)
                && let Some(uuid) = self.blamable(Living::Mob(other))
            {
                notice(1, mob.pos, uuid);
            }
        });
        let [player, other] = nearest;
        let mind = mind_mut(self.entities.mob_mut(slot));
        mind.near = near;
        mind.scent = player.or(other).map_or(0, |(_, uuid)| uuid);
    }

    fn finish_sniff(&mut self, slot: Slot) {
        self.pose_warden(slot);
        let mob = self.entities.mob_mut(slot);
        let pos = mob.pos;
        let scent = mind(mob).scent;
        let feet = self.suspect(scent).map(|who| self.stands(who));
        if feet.is_some_and(|feet| within(pos, feet, SCENT_REACH)) {
            self.disturb_warden(slot, scent, DISTURBED);
        }
        // A noise that took its mind off the sniff comes first.
        if mind(self.entities.mob(slot)).trail > 0 {
            return;
        }
        self.settle_warden(slot);
        if let Some(feet) = feet {
            mind_mut(self.entities.mob_mut(slot)).follow(feet);
        }
    }

    /// Goes back down, if it has its feet on the ground. True once it has begun.
    fn bury_warden(&mut self, slot: Slot, walking: bool) -> bool {
        let mob = self.entities.mob_mut(slot);
        let afloat = physics::fluid_over(&self.world, mob.pos).is_some();
        if walking || !(mob.on_ground || afloat) {
            return false;
        }
        if afloat {
            mob.death_ticks = 20;
            return true;
        }
        let mind = mind_mut(self.entities.mob_mut(slot));
        let nose = mind.nose;
        mind.begin(Act::Digging);
        mind.nose = nose;
        self.pose_warden(slot);
        self.warden_voice(slot, "minecraft:entity.warden.dig", 5., 1.);
        true
    }

    fn wander_warden(&mut self, slot: Slot, bored: bool, walking: bool) -> Option<Target> {
        let mob = self.entities.mob_mut(slot);
        let pos = mob.pos;
        let mind = mind_mut(mob);
        if mind.trail > 0 {
            // It waits where the trail went cold.
            let lead = mind.lead;
            let pursuit = if distance_squared(pos, lead) > f64::from(LEAD_REACH * LEAD_REACH) {
                Pursuit::Visit {
                    speed: 0.7,
                    close: LEAD_REACH,
                }
            } else {
                Pursuit::Hold
            };
            return Some(Target {
                feet: lead,
                eyes: Some(lead[1]),
                pursuit: Some(pursuit),
            });
        }
        if walking || bored {
            return None;
        }
        // Two times in three it sets off again, else it waits a while.
        if mind.rest > 0 {
            mind.rest -= 1;
        } else if self.rng.below(3) == 0 {
            mind.rest = 30 + self.rng.below(31) as u8;
        } else {
            mind.stroll = true;
        }
        None
    }

    fn fight(&mut self, slot: Slot, victim: Living) -> Option<Target> {
        let (mut target, eyes, bounds) = self.melee_target(victim);
        let mob = self.entities.mob_mut(slot);
        let pos = mob.pos;
        let mind = mind_mut(mob);
        mind.swing = mind.swing.saturating_sub(1);
        let near = within(pos, target.feet, BOOM_RANGE);
        if mind.act == Act::Booming {
            target.pursuit = Some(Pursuit::Hold);
            self.charge_boom(slot, near.then_some((victim, eyes)));
            return Some(target);
        }
        if !mind.running(Timer::Boom) && near {
            mind.begin(Act::Booming);
            mind.set(Timer::Charge, 34);
            target.pursuit = Some(Pursuit::Hold);
            self.warden_status(slot, 62);
            self.warden_voice(slot, "minecraft:entity.warden.sonic_charge", 3., 1.);
            return Some(target);
        }
        let mob = self.entities.mob(slot);
        if mind_ready(mob)
            && melee_reach(mob.bbox(), bounds, 0.828_285_648_512_600_4)
            && sees(mob, eyes, &self.world)
            && noticed(mob)
        {
            let mind = mind_mut(self.entities.mob_mut(slot));
            mind.swing = SWING;
            mind.set(Timer::Boom, 40);
            self.warden_status(slot, 4);
            self.warden_noise(slot, "minecraft:entity.warden.attack_impact", 10.);
            self.strike_living(slot, victim, DAMAGE);
        }
        Some(target)
    }

    /// Works up to a boom, fires it at whoever is in range and rests.
    fn charge_boom(&mut self, slot: Slot, victim: Option<(Living, [f64; 3])>) {
        let mind = mind_mut(self.entities.mob_mut(slot));
        if mind.clock >= BOOM {
            // It may have set off after a noise since it lost its target.
            mind.act = Act::Idle;
            mind.set(Timer::Boom, 40);
        } else if !mind.running(Timer::Charge) && !mind.running(Timer::Boomed) {
            mind.set(Timer::Boomed, 26);
            if let Some((victim, eyes)) = victim {
                self.sonic_boom(slot, victim, eyes);
            }
        }
    }

    /// Goes through walls, armour and shields alike.
    fn sonic_boom(&mut self, slot: Slot, victim: Living, eyes: [f64; 3]) {
        let mob = self.entities.mob(slot);
        let (id, pos) = (mob.id, mob.pos);
        let from = [pos[0], pos[1] + CHEST, pos[2]];
        let reach = distance_squared(from, eyes).sqrt();
        let aim: [f64; 3] = std::array::from_fn(|axis| (eyes[axis] - from[axis]) / reach);
        for step in 1..reach.floor() as i32 + 7 {
            let at = std::array::from_fn(|axis| from[axis] + aim[axis] * f64::from(step));
            self.send_particles("minecraft:sonic_boom", at, [0.; 3], 0., 1);
        }
        self.warden_voice(slot, "minecraft:entity.warden.sonic_boom", 3., 1.);
        let push = |scale: f64| {
            [
                aim[0] * 2.5 * scale,
                aim[1] * 0.5 * scale,
                aim[2] * 2.5 * scale,
            ]
        };
        match victim {
            Living::Player(index) => {
                let mut hit = HitSource::melee(Some((id, pos)));
                hit.push = push(self.players[index].knockback_scale());
                self.hurt_with_source(index, DamageKind::SonicBoom, BOOM_DAMAGE, hit);
            }
            Living::Mob(other) => {
                if self.damage_mob(
                    other,
                    BOOM_DAMAGE,
                    DamageKind::SonicBoom.registry_name(),
                    Some((id, pos)),
                    0,
                    false,
                ) {
                    let mob = self.entities.mob_mut(other);
                    let push = push(mob.knockback_scale());
                    for (speed, extra) in mob.vel.iter_mut().zip(push) {
                        *speed += extra;
                    }
                }
            }
            Living::Stand(_) => {}
        }
    }
}

/// How close it gets to where it heard something.
const LEAD_REACH: f32 = 1.5;

fn mind_ready(mob: &Mob) -> bool {
    mind(mob).swing == 0
}

/// Whether its target was about when it last looked round.
fn noticed(mob: &Mob) -> bool {
    let mind = mind(mob);
    mind.near.contains(&mind.target)
}

fn within(a: [f64; 3], b: [f64; 3], [across, up]: [f64; 2]) -> bool {
    (a[0] - b[0]).hypot(a[2] - b[2]) < across && (a[1] - b[1]).abs() < up
}

#[cfg(test)]
mod tests;
