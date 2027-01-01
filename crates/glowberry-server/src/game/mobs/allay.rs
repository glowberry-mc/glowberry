//! An allay's turn: what it hears, where it flies, and what it picks up and
//! hands over on the way.

use glowberry_data::{Aabb, SoundEventId, tags};
use glowberry_protocol::{
    encode,
    item::ItemStack,
    packets::{
        block::{BlockPos, EntitySound, Hand},
        play::{self, VibrationTarget},
    },
};
use smallvec::SmallVec;

use super::{
    Game, GameMode, Mob, Pursuit, Slot, Target, distance_squared, earshot,
    hostile::{mob_eyes, sees},
};
use crate::{
    block_entity::BlockEntityData,
    entity::{
        ITEMS, intersects,
        item::HALF_WIDTH,
        mob::{
            approach_angle, block_at, heading,
            vanilla::allay::{
                COPY_REST, EARSHOT, Errand, THROW_REST, TUNE, copy_rest, dancing, holding, mind,
                mind_mut, rest, rested, set_copy_rest, stroll, tidy, wants, wants_stroll,
            },
        },
        physics,
    },
    inventory,
    world::vibrations::{Hearing, Listens, centre},
};

#[cfg(test)]
pub(super) mod tests;

/// How far it looks for items, across and up or down.
const SIGHT: [f64; 2] = [32., 16.];
const SEARCH_EVERY: u32 = 20;
/// It loses track of whoever it brings things to beyond this.
const DEVOTION: f64 = 64.;
/// It catches up from this far off.
const STRAYED: f64 = 16.;
const THROW_RANGE: f64 = 3.;
/// A delivery lasts this many turns, with one to catch its breath.
const DELIVERY: u8 = 21;
const CURIOSITY: f64 = 6.;
/// How many cells short of them it stops.
const VISIT: u32 = 3;
const DANCE_FLOOR: f64 = 10.;

const FETCH_PACE: f32 = 1.75;
const HOME_PACE: f32 = 2.25;

const GIVEN: &str = "minecraft:entity.allay.item_given";
const TAKEN: &str = "minecraft:entity.allay.item_taken";
const THROWN: &str = "minecraft:entity.allay.item_thrown";
const COPIED: &str = "minecraft:block.amethyst_block.chime";
/// A throw only makes a sound once in this many ticks.
const THROW_BEAT: i64 = 7;
const THROW_PITCHES: [f32; 15] = [
    0.5625, 0.625, 0.75, 0.9375, 1., 1.125, 1.25, 1.5, 1.875, 2., 2.25, 2.5, 3., 3.75, 4.,
];
const HEARTS: u8 = 18;

/// Whoever or whatever it brings things to.
#[derive(Clone, Copy)]
struct Home {
    feet: [f64; 3],
    /// Where it aims a throw.
    aim: [f64; 3],
    note: Option<BlockPos>,
}

/// Uses what a player holds on it, or takes back what it has.
pub(crate) fn offer(game: &mut Game, index: usize, slot: Slot, hand: Hand) -> bool {
    let at = super::super::bows::hand_slot(&game.players[index], hand);
    let held = game.players[index].inventory.slot(at).clone();
    let mob = game.entities.mob(slot);
    if tags::item::DUPLICATES_ALLAYS.contains(held.item().0)
        && !held.is_empty()
        && dancing(mob)
        && copy_rest(mob) == 0
    {
        game.copy_allay(slot);
        game.allay_sound(slot, COPIED, 2., 1., Some(index));
        game.players[index].inventory.consume(hand == Hand::Off, 1);
        return true;
    }
    if holding(mob) {
        if hand != Hand::Main || !held.is_empty() {
            return false;
        }
        let stack = mob.equipment("mainhand");
        let left = game.players[index].inventory.add(stack);
        game.mob_drop(game.entities.mob(slot).pos, left);
        game.allay_hand(slot, &ItemStack::EMPTY);
        game.allay_sound(slot, TAKEN, 2., 1., Some(index));
        let mob = game.entities.mob_mut(slot);
        let [x, y, z] = mob.pos;
        let y = y + mob.dimensions()[2] - 0.3_f32 as f64;
        let uuid = mob.uuid.as_u128();
        if mind(mob).is_some() {
            let mind = mind_mut(mob);
            mind.friend = 0;
            let stack = std::mem::take(&mut mind.pocket);
            tidy(mob);
            game.spawn_item([x, y, z], [0.; 3], stack, 10, Some(uuid));
        }
        return true;
    }
    if held.is_empty() {
        return false;
    }
    let friend = game.players[index].uuid.as_u128();
    game.allay_hand(slot, &held.with_count(1));
    mind_mut(game.entities.mob_mut(slot)).friend = friend;
    game.allay_sound(slot, GIVEN, 2., 1., Some(index));
    game.players[index].inventory.consume(hand == Hand::Off, 1);
    true
}

/// Listens from where it ended up, and picks up what it came for.
pub(crate) fn after_move(game: &mut Game, slot: Slot) {
    #[cfg(test)]
    tests::pin(game, slot);
    let mob = game.entities.mob(slot);
    if mob.no_ai || mob.health <= 0. {
        return;
    }
    game.stop_dancing(slot);
    let mob = game.entities.mob(slot);
    let hearing = match mind(mob) {
        Some(mind) if mind.flight.is_some() => Hearing::Waiting,
        // Devoted to one note block, it is deaf to the rest.
        Some(mind) if let Some((_, at)) = mind.note => Hearing::Only(at),
        _ => Hearing::Open,
    };
    game.world.file_ears(
        (mob.id, mob.uuid.as_u128()),
        mob_eyes(mob),
        EARSHOT,
        (Listens::Tunes, hearing),
    );
    if holding(mob) && mind(mob).is_none_or(|mind| mind.tired == 0) && game.entities.has_items() {
        game.fill_pocket(slot);
    }
    tidy(game.entities.mob_mut(slot));
}

/// The steps between two places along the grid.
fn cells(from: [f64; 3], to: [f64; 3]) -> u32 {
    let (from, to) = (block_at(from), block_at(to));
    from.x.abs_diff(to.x) + from.y.abs_diff(to.y) + from.z.abs_diff(to.z)
}

/// Turns towards `to` and pushes off. The way up or down gets as much of a
/// push as the way ahead.
pub(super) fn fly(mob: &mut Mob, to: [f64; 3], push: f64) {
    let [dx, dy, dz] = [0, 1, 2].map(|axis| to[axis] - mob.pos[axis]);
    mob.yaw = approach_angle(mob.yaw, heading(dx, dz), 90.);
    let (sin, cos) = f64::from(mob.yaw).to_radians().sin_cos();
    mob.vel[0] -= sin * push;
    mob.vel[1] += if dy > 0. { push } else { -push };
    mob.vel[2] += cos * push;
    if !mob.flags.no_gravity() {
        mob.flags.set_no_gravity();
        mob.sync.dirty = true;
    }
}

impl Game {
    pub(super) fn fly_allay(&mut self, slot: Slot) {
        let mob = self.entities.mob_mut(slot);
        if mob.no_ai || mob.health <= 0. {
            mob.reset_navigation();
            return;
        }
        // Its head comes round after its body.
        mob.head_yaw = approach_angle(mob.head_yaw, mob.yaw, 10.);
        mob.clear_small_motion();
        let water = physics::in_water(&self.world, mob.pos);
        if water && self.rng.below(5) != 0 {
            mob.vel[1] += 0.04;
        }
        if mind(mob).is_some() {
            self.keep_time(slot);
        }
        let mob = self.entities.mob(slot);
        if holding(mob)
            && mob
                .ticks
                .wrapping_add(mob.id as u32)
                .is_multiple_of(SEARCH_EVERY)
        {
            let found = self.spot_item(slot);
            if found != 0 || mind(self.entities.mob(slot)).is_some() {
                mind_mut(self.entities.mob_mut(slot)).spotted = found;
            }
        }
        if mind(self.entities.mob(slot)).is_some() {
            self.run_errands(slot);
        }
        self.hear_tune(slot);
        self.steer_allay(slot);
        tidy(self.entities.mob_mut(slot));
    }

    /// Forgets what has run out.
    fn keep_time(&mut self, slot: Slot) {
        let mob = self.entities.mob(slot);
        let mind = mind(mob).expect("an allay's memory");
        let forget = mind.note.is_some_and(|(dimension, at)| {
            mind.tune == 0
                || dimension != self.world.dimension()
                || self.world.loaded(super::ChunkPos::of_block(at)).is_some()
                    && self.world.block(at).block() != glowberry_data::block::NOTE_BLOCK.block()
        });
        let mind = mind_mut(self.entities.mob_mut(slot));
        if forget {
            mind.note = None;
        }
        mind.tune = mind.tune.saturating_sub(1);
    }

    /// Ends a dance with its music, or where the move took it out of range.
    fn stop_dancing(&mut self, slot: Slot) {
        let mob = self.entities.mob(slot);
        let stop = mind(mob).and_then(|mind| mind.jukebox).is_some_and(|at| {
            let playing = self.world.block_entity(at).is_some_and(
                |entity| matches!(&entity.data, BlockEntityData::Display(d) if d.contents.playing()),
            );
            !playing
                || mob.ticks.is_multiple_of(20)
                    && distance_squared(mob.pos, centre(at)) > DANCE_FLOOR * DANCE_FLOOR
        });
        if stop {
            let mob = self.entities.mob_mut(slot);
            mob.sync.dirty = true;
            mind_mut(mob).jukebox = None;
        }
    }

    fn hear_tune(&mut self, slot: Slot) {
        let mob = self.entities.mob(slot);
        let (id, eyes, height) = (mob.id, mob_eyes(mob), mob.dimensions()[2] as f32);
        if mind(mob).is_none_or(|mind| mind.flight.is_none()) {
            let Some(flight) = self.world.take_heard(mob.uuid.as_u128()) else {
                return;
            };
            mind_mut(self.entities.mob_mut(slot)).flight = Some(flight);
        }
        let dimension = self.world.dimension();
        let mind = mind_mut(self.entities.mob_mut(slot));
        let flight = mind.flight.as_mut().expect("a tune on its way");
        let shown = flight.show(eyes);
        if flight.advance() {
            let at = block_at(flight.source);
            mind.flight = None;
            mind.note = Some((dimension, at));
            mind.tune = TUNE + 1;
        }
        if let Some((from, ticks)) = shown {
            self.show_vibration(from, ticks, VibrationTarget::Entity { id, height });
        }
    }

    /// Whom it brings things to. A note block it has just heard comes first.
    fn allay_home(&self, slot: Slot) -> Option<Home> {
        let mind = mind(self.entities.mob(slot))?;
        if let Some((_, at)) = mind.note {
            let above = BlockPos::new(at.x, at.y + 1, at.z);
            let aim = centre(above);
            return Some(Home {
                feet: [aim[0], f64::from(above.y), aim[2]],
                aim,
                note: Some(at),
            });
        }
        let friend = self.players.iter().find(|player| {
            player.uuid.as_u128() == mind.friend
                && player.game_mode != GameMode::Spectator
                && !player.vitals.is_dead()
        })?;
        let [x, y, z] = friend.position;
        Some(Home {
            feet: friend.position,
            aim: [x, y + f64::from(friend.eye_height()), z],
            note: None,
        })
    }

    /// The nearest item in sight that it wants, or zero.
    fn spot_item(&self, slot: Slot) -> i32 {
        if !self.entities.has_items() || !self.griefing() {
            return 0;
        }
        let mob = self.entities.mob(slot);
        let held = mob.equipment("mainhand");
        if held.is_empty() {
            return 0;
        }
        let [across, up] = SIGHT;
        let reach = [across, up, across];
        let area = Aabb {
            min: [0, 1, 2].map(|axis| mob.pos[axis] - reach[axis]),
            max: [0, 1, 2].map(|axis| mob.pos[axis] + reach[axis]),
        };
        let (mut found, mut nearest) = (0, across * across);
        self.entities.visit_sections(&area, |other| {
            if other.pool() != ITEMS {
                return;
            }
            let item = self.entities.item(other);
            let distance = distance_squared(mob.pos, item.pos);
            if distance < nearest
                && !item.removed
                && intersects(&area, &item.bbox())
                && wants(mob, &held, &item.stack)
                && sees(
                    mob,
                    [item.pos[0], item.pos[1] + HALF_WIDTH, item.pos[2]],
                    &self.world,
                )
            {
                (found, nearest) = (item.id, distance);
            }
        });
        found
    }

    fn griefing(&self) -> bool {
        let rules = self.world.game_rules();
        rules.get_bool("minecraft:mob_griefing", true)
    }

    /// Decides where to go next, and hands over what it can on the way.
    fn run_errands(&mut self, slot: Slot) {
        let home = self.allay_home(slot);
        let mob = self.entities.mob(slot);
        let away = home.map_or(f64::INFINITY, |home| {
            distance_squared(mob.pos, home.feet).sqrt()
        });
        let item = self
            .entities
            .by_id(mind(mob).map_or(0, |mind| mind.spotted))
            .map(|item| self.entities.item(item))
            .filter(|item| !item.removed);
        let known = item.is_some();
        let lay = item.map(|item| block_at(item.pos));
        let ready = holding(mob);
        let mind = mind_mut(self.entities.mob_mut(slot));
        if let Some(lay) = lay {
            mind.lay = lay;
        }
        let tired = mind.tired > 0;
        let seeking = ready && !tired && mind.spotted != 0;
        if mind.pocket.is_empty() || mind.round > DELIVERY {
            mind.round = 0;
        }
        if mind.round > 0 {
            mind.round += 1;
        } else if !mind.pocket.is_empty() && away < DEVOTION {
            mind.round = 1;
        }
        let delivering = (1..=DELIVERY).contains(&mind.round) && home.is_some();
        // Starting a delivery sets its destination even if another item is
        // in sight. Fetching can take over on the next turn without stopping the round.
        if delivering && mind.round == 1 {
            mind.errand = Some(Errand::Deliver);
        } else if seeking {
            mind.errand = Some(Errand::Fetch(mind.spotted));
        } else if !delivering && !known && (STRAYED..DEVOTION).contains(&away) {
            mind.errand = Some(Errand::Follow);
        }
        if delivering && let Some(home) = home {
            self.throw_from_pocket(slot, home);
        }
        let mind = mind_mut(self.entities.mob_mut(slot));
        if tired {
            mind.tired -= 1;
        }
        if mind.tired > 0 && matches!(mind.errand, Some(Errand::Fetch(_))) {
            mind.errand = None;
        }
    }

    fn throw_from_pocket(&mut self, slot: Slot, home: Home) {
        let mob = self.entities.mob_mut(slot);
        let eyes = mob_eyes(mob);
        if distance_squared(eyes, home.aim) >= THROW_RANGE * THROW_RANGE {
            return;
        }
        let ([x, y, z], uuid) = (mob.pos, mob.uuid.as_u128());
        let mind = mind_mut(mob);
        let stack = inventory::take(&mut mind.pocket, 1);
        if stack.is_empty() {
            return;
        }
        mind.tired = THROW_REST + 1;
        let friend = mind.friend;
        let throw = [home.aim[0] - x, home.aim[1] + 1. - y, home.aim[2] - z];
        let length = throw.iter().map(|v| v * v).sum::<f64>().sqrt();
        // Right on top of its target there is no way to throw, so it drops it.
        let vel = if length < 1e-5 {
            [0.; 3]
        } else {
            [0, 1, 2]
                .map(|axis| throw[axis] / length * f64::from([0.2_f32, 0.3_f32, 0.2_f32][axis]))
        };
        let hand = [x, eyes[1] - 0.2_f32 as f64, z];
        self.spawn_item(hand, vel, stack.clone(), 10, Some(uuid));
        if self.world.game_time() % THROW_BEAT == 0 && self.rng.next_f32() < 0.9 {
            let pitch = THROW_PITCHES[self.rng.below(THROW_PITCHES.len() as u32) as usize];
            self.allay_sound(slot, THROWN, 1., pitch, None);
        }
        if let Some(at) = home.note
            && let Some(index) = self
                .players
                .iter()
                .position(|player| player.uuid.as_u128() == friend)
        {
            self.trigger(
                index,
                "minecraft:allay_drop_item_on_block",
                super::super::advancements::Event {
                    item: Some(&stack),
                    at: Some(at),
                    ..Default::default()
                },
            );
        }
    }

    /// Where its errand takes it, how many cells short it may stop and how
    /// fast it goes.
    fn errand_target(&self, slot: Slot) -> Option<([f64; 3], u32, f32)> {
        let mob = self.entities.mob(slot);
        let errand = mind(mob)?.errand?;
        // It still goes to see where something was.
        let last = || mob.path_target().map(centre);
        let home = || {
            self.allay_home(slot)
                .map_or_else(last, |home| Some(home.feet))
        };
        Some(match errand {
            Errand::Fetch(id) => {
                let item = self.entities.by_id(id).map(|slot| self.entities.item(slot));
                let lay = || centre(mind(mob).map_or_else(Default::default, |mind| mind.lay));
                (item.map_or_else(lay, |item| item.pos), 0, FETCH_PACE)
            }
            Errand::Deliver => (home()?, 3, HOME_PACE),
            Errand::Follow => (home()?, 4, HOME_PACE),
            Errand::Visit(id) => {
                let player = self.players.iter().find(|player| player.entity_id == id)?;
                (player.position, VISIT, 1.)
            }
        })
    }

    fn steer_allay(&mut self, slot: Slot) {
        let panicking = self.entities.mob(slot).panicking();
        let target = self.errand_target(slot);
        let mob = self.entities.mob_mut(slot);
        let idle = !panicking && target.is_none() && mob.path_target().is_none();
        if target.is_none() && mind(mob).is_some_and(|mind| mind.errand.is_some()) {
            mind_mut(mob).errand = None;
        }
        if rested(mob) && idle && !wants_stroll(mob) {
            self.amuse_allay(slot);
        }
        let mob = self.entities.mob_mut(slot);
        let on_course = mob.path_target().is_some();
        let step = if let Some((feet, close, pace)) = target
            && !panicking
        {
            stroll(mob, false);
            let step = self.call_on(slot, feet, close, pace);
            let mob = self.entities.mob_mut(slot);
            if mob.path_target().is_none() {
                mind_mut(mob).errand = None;
            }
            step.map(|point| (point, pace.into()))
        } else if panicking || !idle || wants_stroll(mob) {
            let pace = if panicking { mob.ty.panic_speed } else { 1. };
            mob.navigate(&self.world, &mut self.pathfinder, None, &mut self.rng)
                .map(|step| (step.point, pace))
        } else {
            mob.wait_to_plan();
            None
        };
        let mob = self.entities.mob_mut(slot);
        mob.calm();
        // It plans on one tick and sets off on the next.
        if let Some((point, pace)) = step
            && on_course
            && mob.vehicle == 0
        {
            let speed = if mob.on_ground {
                mob.speed()
            } else {
                mob.registered_attribute("minecraft:flying_speed")
                    .unwrap_or_default()
            };
            fly(mob, point, (speed * pace).powi(2));
        }
    }

    /// Heads for `feet` until it is `close` cells off, and says where to push
    /// off to next.
    pub(super) fn call_on(
        &mut self,
        slot: Slot,
        feet: [f64; 3],
        close: u32,
        pace: f32,
    ) -> Option<[f64; 3]> {
        let mob = self.entities.mob_mut(slot);
        let there = cells(mob.pos, feet) <= close;
        let step = if there && mob.path_target().is_none()
            || !there
                && !mob.begin_visit(
                    &self.world,
                    &mut self.pathfinder,
                    block_at(feet),
                    &mut self.rng,
                ) {
            None
        } else {
            let target = Target {
                feet,
                eyes: None,
                pursuit: Some(Pursuit::Visit {
                    speed: pace,
                    close: 0.,
                }),
            };
            mob.navigate(
                &self.world,
                &mut self.pathfinder,
                Some(&target),
                &mut self.rng,
            )
        };
        if there {
            mob.reset_navigation();
        }
        step.map(|step| step.point)
    }

    /// Finds something to do: drift off, see who that is, or stay put.
    fn amuse_allay(&mut self, slot: Slot) {
        let wait = 30 + self.rng.below(31) as u8;
        let choice = self.rng.below(5);
        let mob = self.entities.mob(slot);
        let near = self
            .players
            .iter()
            .filter(|player| player.game_mode != GameMode::Spectator)
            .filter(|player| cells(mob.pos, player.position) > VISIT)
            .map(|player| (distance_squared(player.position, mob.pos), player.entity_id))
            .filter(|&(distance, _)| distance < CURIOSITY * CURIOSITY)
            .min_by(|a, b| a.0.total_cmp(&b.0));
        let choice = if near.is_none() && (2..4).contains(&choice) {
            // With nobody to look at, the other two share its turn.
            self.rng.below(3) * 2
        } else {
            choice
        };
        let mob = self.entities.mob_mut(slot);
        rest(mob, wait);
        match (choice, near) {
            (0..2, _) => stroll(mob, true),
            (2..4, Some((_, id))) => mind_mut(mob).errand = Some(Errand::Visit(id)),
            (2, None) => stroll(mob, true),
            _ => {}
        }
    }

    fn fill_pocket(&mut self, slot: Slot) {
        if !self.griefing() {
            return;
        }
        let mob = self.entities.mob(slot);
        let bounds = mob.bbox();
        let area = Aabb {
            min: bounds.min.map(|v| v - 1.),
            max: bounds.max.map(|v| v + 1.),
        };
        let collector = mob.id;
        let mut found = SmallVec::<[Slot; 8]>::new();
        self.entities
            .visit_items_in(&area, |dropped| found.push(dropped));
        if found.is_empty() {
            return;
        }
        let held = mob.equipment("mainhand");
        for dropped in found {
            let item = self.entities.item(dropped);
            if item.removed
                || item.pickup_delay != 0
                || !wants(self.entities.mob(slot), &held, &item.stack)
            {
                continue;
            }
            let mut left = item.stack.clone();
            let pocket = &mut mind_mut(self.entities.mob_mut(slot)).pocket;
            let amount = (inventory::max_size(&left) - pocket.count()).min(left.count());
            let taken = inventory::take(&mut left, amount);
            *pocket = taken.with_count(pocket.count() + amount);
            let item = self.entities.item_mut(dropped);
            let id = item.id;
            item.removed = left.is_empty();
            item.sync.stack_changed = !item.removed;
            item.stack = left;
            self.broadcast_entity(
                id,
                encode(&play::TakeItemEntity {
                    item_entity_id: id,
                    collector_entity_id: collector,
                    amount,
                }),
            );
        }
    }

    /// Everybody in earshot of the jukebox at `pos` who isn't dancing yet
    /// joins in.
    pub(in crate::game) fn start_dancing(&mut self, pos: BlockPos) {
        for id in self.world.audience(pos) {
            let Some(slot) = self.entities.by_id(id) else {
                continue;
            };
            let mob = self.entities.mob_mut(slot);
            if mob.health > 0. && !dancing(mob) {
                mind_mut(mob).jukebox = Some(pos);
                mob.sync.dirty = true;
            }
        }
    }

    fn copy_allay(&mut self, slot: Slot) {
        let ty = self
            .world
            .mob_registry()
            .get(self.entities.mob(slot).type_id);
        let mob = self.entities.mob_mut(slot);
        set_copy_rest(mob, COPY_REST);
        let (id, pos) = (mob.id, mob.pos);
        let mut copy = Mob::new(
            ty.expect("registered mob type"),
            crate::host::uuid().as_u128(),
            pos,
        );
        set_copy_rest(&mut copy, COPY_REST);
        copy.persist();
        copy.id = self.next_entity_id;
        self.next_entity_id += 1;
        self.entities.add_mob(copy, self.world.mob_registry());
        self.broadcast_entity(
            id,
            encode(&play::EntityEvent {
                entity_id: id,
                event: HEARTS,
            }),
        );
    }

    fn allay_hand(&mut self, slot: Slot, stack: &ItemStack) {
        let old = self.entities.mob(slot).equipment("mainhand");
        self.gear_event(slot, &old, stack);
        let mob = self.entities.mob_mut(slot);
        mob.hold(stack);
        let id = mob.id;
        self.broadcast_entity(
            id,
            encode(&play::SetEquipment {
                entity_id: id,
                slots: &[(0, stack.clone())],
            }),
        );
    }

    fn allay_sound(
        &mut self,
        slot: Slot,
        name: &str,
        volume: f32,
        pitch: f32,
        except: Option<usize>,
    ) {
        let mob = self.entities.mob(slot);
        if mob.flags.silent() {
            return;
        }
        let (entity_id, pos) = (mob.id, mob.pos);
        let sound = SoundEventId::from_name(name).expect("vanilla sound");
        self.broadcast_entity_sound(pos, earshot(volume), except, |seed| {
            encode(&EntitySound {
                sound,
                source: 6,
                entity_id,
                volume,
                pitch,
                seed,
            })
        });
    }
}
