//! A sniffer's turn: it scents, strolls and now and then sniffs out a place
//! to dig, walks there and digs up a seed.

use super::*;
use crate::entity::mob::{block_at, navigation::Errand};
use crate::game::tables::Stage;
use glowberry_data::BlockState;
use vanilla::sniffer::{self, Act, act, begin, count_down, rest, set_rest, set_wait, wait};

#[cfg(test)]
mod tests;

/// How far ahead of its middle its nose is.
const NOSE: f64 = 2.25;
const SEARCH_PACE: f32 = 1.25;
/// How far below its feet the ground still counts.
const SOLE: f64 = 0.2;
const RISING: u8 = 41;
/// How far it looks for a place to dig, a little further each time.
const RANGES: [i64; 5] = [10, 12, 14, 16, 18];
const STEEPEST: i64 = 3;
const STROLL: [i64; 2] = [10, 7];
/// How far from the other end of its lead it will go.
const TETHER: f64 = 5.;
const COURTING: u32 = 2;
const DIG: u8 = 63;

const SCENTING: &str = "minecraft:entity.sniffer.scenting";
const SNIFFING: &str = "minecraft:entity.sniffer.sniffing";
const DUG_UP: &str = "minecraft:entity.sniffer.drop_seed";
const GETS_UP: &str = "minecraft:entity.sniffer.digging_stop";
const PLEASED: &str = "minecraft:entity.sniffer.happy";

/// What it can turn to when it has nothing on. It waits twice as often as it
/// does any of the others.
#[derive(Clone, Copy, PartialEq)]
enum Whim {
    Scent,
    Sniff,
    Stroll,
    Wait,
}

fn below(at: BlockPos) -> BlockPos {
    BlockPos::new(at.x, at.y - 1, at.z)
}

fn diggable(state: BlockState) -> bool {
    tags::block::SNIFFER_DIGGABLE_BLOCK.contains(state.block().0)
}

/// The cell its nose is in.
fn nose(mob: &Mob) -> BlockPos {
    let (sin, cos) = f64::from(mob.yaw).to_radians().sin_cos();
    let [x, y, z] = mob.pos;
    block_at([x - sin * NOSE, y, z + cos * NOSE])
}

/// The block its nose is to. Mud and paths sit a little low.
fn under_nose(mob: &Mob) -> BlockPos {
    let at = nose(mob);
    BlockPos::new(at.x, (mob.pos[1] - SOLE).floor() as i32, at.z)
}

impl Game {
    pub(crate) fn sniffer_goal(&mut self, slot: Slot, target: Option<Target>) -> Option<Target> {
        let target = target.map(|t| self.sniffer_courts(slot, t));
        let mob = self.entities.mob_mut(slot);
        if mob.no_ai || mob.health <= 0. {
            return None;
        }
        let resting = rest(mob).saturating_sub(1);
        set_rest(mob, resting);
        // Its young wander by themselves.
        let target = target.filter(|t| !matches!(t.pursuit, Some(Pursuit::Parent)));
        let called = target.is_some_and(|t| t.pursuit.is_some());
        let busy = mob.panicking() || called;
        let startled = sniffer::distract(mob, busy);
        self.sniffer_act(slot, busy, startled);
        if !busy {
            self.sniffer_whim(slot);
        }

        let mob = self.entities.mob(slot);
        if called || mob.panicking() {
            return target;
        }
        if act(mob) == Act::Search
            && let Some(to) = mob.path_target()
        {
            let [x, y, z] = [to.x, to.y, to.z].map(f64::from);
            return Some(Target {
                feet: [x + 0.5, y, z + 0.5],
                eyes: None,
                pursuit: Some(Pursuit::Visit {
                    speed: SEARCH_PACE,
                    close: 0.,
                }),
            });
        }
        if mob.has_path() {
            return target;
        }
        let nose_down = matches!(act(mob), Act::Arrived | Act::Dig | Act::Dug | Act::Rise);
        let onlooker = target.filter(|_| !nose_down);
        Some(Target {
            feet: onlooker.map_or(mob.pos, |t| t.feet),
            eyes: onlooker.and_then(|t| t.eyes),
            pursuit: Some(Pursuit::Hold),
        })
    }

    /// A pair stops with room between them.
    fn sniffer_courts(&self, slot: Slot, target: Target) -> Target {
        let mob = self.entities.mob(slot);
        let [from, to] = [mob.pos, target.feet].map(block_at);
        let apart = from.x.abs_diff(to.x) + from.y.abs_diff(to.y) + from.z.abs_diff(to.z);
        match target.pursuit {
            Some(Pursuit::Breed) if apart <= COURTING => Target {
                pursuit: Some(Pursuit::Hold),
                ..target
            },
            _ => target,
        }
    }

    /// Sees to whatever it is in the middle of.
    fn sniffer_act(&mut self, slot: Slot, busy: bool, startled: bool) {
        let mob = self.entities.mob_mut(slot);
        let panicking = mob.panicking();
        let wet = mob.travel_fluid(&self.world).is_some();
        let settled = !busy && !wet && mob.on_ground && mob.vehicle == 0;
        let leashed = mob.flags.leashed();
        let in_love = mob.goals.in_love() > 0;
        match act(mob) {
            Act::Idle | Act::Lost => {}
            Act::Scent => {
                if count_down(mob) == 0 || startled {
                    self.sniffer_done(slot);
                }
            }
            Act::Sniff => {
                if !settled || leashed {
                    self.sniffer_done(slot);
                } else if count_down(mob) == 0 {
                    begin(mob, Act::Whiff, 0);
                }
            }
            Act::Whiff => {
                begin(mob, Act::Idle, 0);
                set_wait(mob, 1);
                if settled && !leashed && !in_love && self.sniff_out(slot) {
                    begin(self.entities.mob_mut(slot), Act::Search, 0);
                }
            }
            Act::Search => {
                if !settled || leashed || in_love {
                    mob.reset_navigation();
                    self.sniffer_done(slot);
                } else if !mob.has_path() {
                    let found = diggable(self.world.block(under_nose(mob)));
                    begin(mob, if found { Act::Arrived } else { Act::Lost }, 0);
                    set_wait(mob, 2);
                }
            }
            Act::Arrived | Act::Dig
                if !settled || in_love || !diggable(self.world.block(under_nose(mob))) =>
            {
                self.sniffer_done(slot);
            }
            Act::Arrived => {
                begin(mob, Act::Dig, 0);
                set_wait(mob, 160 + self.rng.below(20) as u8);
                self.sniffer_event(slot);
            }
            Act::Dig => {
                let dug = sniffer::dig(mob);
                if dug == sniffer::UNEARTHED {
                    self.unearth(slot);
                } else if dug >= wait(mob) {
                    set_rest(mob, sniffer::REST);
                    begin(mob, Act::Dug, 0);
                }
            }
            Act::Dug => {
                begin(mob, Act::Rise, RISING);
                self.sniffer_sound(slot, GETS_UP, 1.);
            }
            Act::Rise => {
                if panicking {
                    begin(mob, Act::Risen, 0);
                } else if count_down(mob) == 0 {
                    let [x, y, z] = mob.pos;
                    let at = block_at([x, y - SOLE, z]);
                    sniffer::remember(mob, self.world.dimension(), at);
                    begin(mob, Act::Risen, 0);
                }
            }
            Act::Risen => {
                begin(mob, Act::Happy, 41 + self.rng.below(61) as u8);
                set_wait(mob, 1);
                self.sniffer_sound(slot, PLEASED, 1.);
            }
            Act::Happy => {
                if count_down(mob) == 0 || startled {
                    begin(mob, Act::Idle, 0);
                }
            }
        }
    }

    fn sniffer_done(&mut self, slot: Slot) {
        let mob = self.entities.mob_mut(slot);
        begin(mob, Act::Idle, 0);
        // The next choice is a turn away.
        set_wait(mob, 2);
    }

    /// Finds itself something to do. A whim it can't follow gives way to the
    /// next.
    fn sniffer_whim(&mut self, slot: Slot) {
        let mob = self.entities.mob_mut(slot);
        let happy = match act(mob) {
            Act::Idle | Act::Lost => false,
            Act::Happy => true,
            _ => return,
        };
        let left = wait(mob).saturating_sub(1);
        set_wait(mob, left);
        if left > 0 {
            return;
        }
        let mut whims: SmallVec<[(Whim, u32); 4]> = SmallVec::from_slice(&[
            (Whim::Scent, 1),
            (Whim::Sniff, 1),
            (Whim::Stroll, 1),
            (Whim::Wait, 2),
        ]);
        while !whims.is_empty() {
            let mut draw = self.rng.below(whims.iter().map(|(_, weight)| weight).sum());
            let chosen = whims
                .iter()
                .position(|&(_, weight)| {
                    let here = draw < weight;
                    draw = draw.saturating_sub(weight);
                    here
                })
                .expect("a whim within the total");
            let mob = self.entities.mob(slot);
            let length = 41 + self.rng.below(41) as u8;
            let begun = match whims.swap_remove(chosen).0 {
                Whim::Scent => {
                    !happy && {
                        let pitch = if mob.age < 0 { 1.3 } else { 1. };
                        begin(self.entities.mob_mut(slot), Act::Scent, length);
                        self.sniffer_sound(slot, SCENTING, pitch);
                        true
                    }
                }
                Whim::Sniff => {
                    let ready = !happy
                        && mob.age >= 0
                        && rest(mob) == 0
                        && !mob.has_path()
                        && mob.on_ground
                        && mob.travel_fluid(&self.world).is_none()
                        && mob.vehicle == 0
                        && !mob.flags.leashed();
                    if ready {
                        begin(self.entities.mob_mut(slot), Act::Sniff, length);
                        self.sniffer_sound(slot, SNIFFING, 1.);
                    }
                    ready
                }
                Whim::Stroll => {
                    !mob.has_path() && mob.vehicle == 0 && {
                        let place = self.sniffer_place(slot, STROLL);
                        // Finding the way blocked takes up its turn too.
                        place
                            .inspect(|&to| {
                                self.sniffer_sets_off(slot, to, Errand::Stroll);
                            })
                            .is_some()
                    }
                }
                Whim::Wait => {
                    let ticks = 7 + self.rng.below(16) as u8;
                    set_wait(self.entities.mob_mut(slot), ticks);
                    true
                }
            };
            if begun {
                break;
            }
        }
        let mob = self.entities.mob_mut(slot);
        if wait(mob) == 0 {
            set_wait(mob, 1);
        }
    }

    /// Ten guesses at somewhere to go, grass before anything else.
    fn sniffer_place(&mut self, slot: Slot, [across, up]: [i64; 2]) -> Option<BlockPos> {
        let mob = self.entities.mob(slot);
        let from = block_at(mob.pos);
        let post = self.lead_post(slot);
        let mut other = None;
        for _ in 0..10 {
            let [x, y, z] = [across, up, across].map(|n| self.rng.between(-n, n) as i32);
            let guess = BlockPos::new(from.x + x, from.y + y, from.z + z);
            let found = self.pathfinder.surfaces(&self.world, mob, guess);
            let Some(at) = found.filter(|at| i64::from(at.y.abs_diff(from.y)) <= up) else {
                continue;
            };
            let feet = [at.x, at.y, at.z].map(|n| f64::from(n) + 0.5);
            if post.is_some_and(|post| distance_squared(post, feet) > TETHER * TETHER) {
                continue;
            }
            if self.world.block(below(at)).block() == glowberry_data::block::GRASS_BLOCK.block() {
                return Some(at);
            }
            other = other.or(Some(at));
        }
        other
    }

    /// Picks somewhere new to dig and makes for it.
    fn sniff_out(&mut self, slot: Slot) -> bool {
        RANGES.into_iter().any(|range| {
            let Some(at) = self.sniffer_place(slot, [range, STEEPEST]) else {
                return false;
            };
            let ground = below(at);
            diggable(self.world.block(ground))
                && !sniffer::has_dug(self.entities.mob(slot), self.world.dimension(), ground)
                // Only the cell on top is beside the ground on the flat.
                && self.sniffer_sets_off(slot, ground, Errand::Visit)
        })
    }

    fn sniffer_sets_off(&mut self, slot: Slot, to: BlockPos, errand: Errand) -> bool {
        let mob = self.entities.mob_mut(slot);
        mob.set_off(&self.world, &mut self.pathfinder, to, errand)
    }

    /// Drops what it dug up by its nose.
    fn unearth(&mut self, slot: Slot) {
        let mob = self.entities.mob(slot);
        let at = nose(mob);
        let pos = [at.x, at.y, at.z].map(f64::from);
        let stage = Stage::mob(&self.players, &self.entities, slot);
        let table = "minecraft:gameplay/sniffer_digging";
        for stack in loot::entity_roll(&mut self.world, table, mob, stage) {
            self.mob_drop(pos, stack);
        }
        self.sniffer_sound(slot, DUG_UP, 1.);
    }

    fn sniffer_event(&self, slot: Slot) {
        let id = self.entities.mob(slot).id;
        self.broadcast_entity(
            id,
            encode(&play::EntityEvent {
                entity_id: id,
                event: DIG,
            }),
        );
    }

    fn sniffer_sound(&mut self, slot: Slot, sound: &str, pitch: f32) {
        let mob = self.entities.mob(slot);
        if !mob.flags.silent() {
            self.entity_sound(sound, mob.pos, 1., pitch);
        }
    }
}
