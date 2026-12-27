//! Aiming, strafing and drawing for mobs with a registered ranged weapon.

use glowberry_data::game_event;
use glowberry_protocol::packets::block::Hand;

use super::{
    Game, ItemStack, Mob, Pursuit, Slot, Target, ValueKind, distance_squared, encode, play,
};
use crate::enchantments::projectile_value;
use crate::entity::mob::vanilla::illager::PILLAGER;
use crate::game::{bows, effects::Living};
use crate::{
    entity::mob::{
        hostile::Ranged,
        nether::{CROSSBOW, PIGLIN},
    },
    game::projectiles::Shot,
    rng::Rng,
    vitals::Difficulty,
};

const CLOCKWISE: u8 = 1;
const BACKWARDS: u8 = 2;
const OFF_HAND: u8 = 4;
const STRAFE_AFTER_SIGHT_TICKS: i8 = 20;
const STRAFE_REROLL_TICKS: u8 = 20;
const STRAFE_TURN_CHANCE: f32 = 0.3;
const MAX_BLIND_DRAW_TICKS: i8 = 60;

fn bow_strafe(
    rng: &mut Rng,
    elapsed: &mut u8,
    flags: &mut u8,
    distance_squared: f64,
    range_squared: f64,
) -> Pursuit {
    *elapsed += 1;
    if *elapsed == STRAFE_REROLL_TICKS + 1 {
        *elapsed = 1;
        for direction in [CLOCKWISE, BACKWARDS] {
            if rng.next_f32() < STRAFE_TURN_CHANCE {
                *flags ^= direction;
            }
        }
    }
    let backwards = if distance_squared < range_squared * 0.25 {
        true
    } else {
        distance_squared <= range_squared * 0.75 && *flags & BACKWARDS != 0
    };
    *flags = (*flags & !BACKWARDS) | (u8::from(backwards) * BACKWARDS);
    Pursuit::Strafe {
        backwards,
        clockwise: *flags & CLOCKWISE != 0,
    }
}

pub(super) fn hand_state(mob: &Mob) -> u8 {
    if matches!(mob.type_id.name(), PIGLIN | PILLAGER) {
        return u8::from(mob.state[3] != 0);
    }
    if mob.state[2] == 0 {
        0
    } else {
        1 | ((mob.state[3] & OFF_HAND) >> 1)
    }
}

pub(super) fn clear(mob: &mut Mob) {
    mob.sync.dirty |= hand_state(mob) != 0;
    if mob.type_id.name() == PIGLIN {
        mob.state[3..].fill(0);
    } else if mob.type_id.name() == PILLAGER {
        mob.state.fill(0);
    } else {
        mob.state[..4].fill(0);
    }
}

impl Game {
    /// Gives a mob something else to hold, which can be heard.
    pub(super) fn mob_takes(&mut self, slot: Slot, hand: Hand, stack: ItemStack) {
        let name = if hand == Hand::Main {
            "mainhand"
        } else {
            "offhand"
        };
        let old = self.entities.mob(slot).equipment(name);
        self.gear_event(slot, &old, &stack);
        self.mob_hand(slot, hand, stack);
    }

    pub(super) fn mob_hand(&mut self, slot: Slot, hand: Hand, stack: ItemStack) {
        let mob = self.entities.mob_mut(slot);
        let id = mob.id;
        let (name, index) = if hand == Hand::Main {
            ("mainhand", 0)
        } else {
            ("offhand", 1)
        };
        if stack.is_empty() {
            mob.strip([index]);
        } else {
            mob.set_equipment(name, &stack, None);
        }
        mob.sync.dirty = true;
        self.broadcast_entity(
            id,
            encode(&play::SetEquipment {
                entity_id: id,
                slots: &[(index, stack)],
            }),
        );
    }

    /// Stops a mob drawing or loading its weapon.
    pub(super) fn lower_weapon(&mut self, slot: Slot) {
        let mob = self.entities.mob_mut(slot);
        let held = hand_state(mob) != 0;
        clear(mob);
        self.weapon_event(slot, held);
    }

    /// Lets whoever listens know that a mob raised or lowered its weapon since
    /// it `held` it up.
    fn weapon_event(&mut self, slot: Slot, held: bool) {
        let mob = self.entities.mob(slot);
        let (holds, pos) = (hand_state(mob) != 0, mob.pos);
        let event = match (held, holds) {
            (false, true) => game_event::ITEM_INTERACT_START,
            (true, false) => game_event::ITEM_INTERACT_FINISH,
            _ => return,
        };
        self.mob_event(slot, event, pos);
    }

    pub(super) fn ranged_goal(
        &mut self,
        slot: Slot,
        player: Living,
        ranged: &Ranged,
        hand: Hand,
        visible: bool,
        target: Target,
    ) -> Target {
        let held = hand_state(self.entities.mob(slot)) != 0;
        let target = self.take_aim(slot, player, ranged, hand, visible, target);
        self.weapon_event(slot, held);
        target
    }

    fn take_aim(
        &mut self,
        slot: Slot,
        player: Living,
        ranged: &Ranged,
        hand: Hand,
        visible: bool,
        mut target: Target,
    ) -> Target {
        if ranged.projectile.name == crate::entity::projectile::TRIDENT.name {
            let mob = self.entities.mob_mut(slot);
            let using = hand_state(mob);
            let [sight, _, draw, ..] = mob.state;
            let sight = if visible { sight.saturating_add(1) } else { 0 };
            let release = draw == ranged.draw && visible;
            if sight < 5 || distance_squared(mob.pos, target.feet) > ranged.range.powi(2) {
                target.pursuit = Some(Pursuit::Ranged);
            } else {
                target.pursuit = Some(Pursuit::Hold);
            }
            mob.state[0] = sight;
            mob.state[2] = if release {
                1
            } else {
                draw.saturating_add(1).min(ranged.draw)
            };
            mob.set_aggressive(true);
            mob.sync.dirty |= using != hand_state(mob);
            if release {
                self.shoot_mob_arrow(slot, player, ranged, hand, target.feet);
            }
            return target;
        }
        if ranged.weapon == CROSSBOW {
            return self.crossbow_goal(slot, player, ranged, hand, visible, target);
        }
        let mob = self.entities.mob_mut(slot);
        let was_using = hand_state(mob);
        let [sight, mut strafe, draw, mut flags, _] = mob.state;
        let sight = sight as i8;
        let sight = match (visible, sight) {
            (true, 1..) => sight.saturating_add(1),
            (false, ..=-1) => sight.saturating_sub(1),
            (true, _) => 1,
            (false, _) => -1,
        };
        let distance = distance_squared(mob.pos, target.feet);
        let range_squared = ranged.range.powi(2);
        target.pursuit = Some(
            if sight >= STRAFE_AFTER_SIGHT_TICKS && distance <= range_squared {
                bow_strafe(
                    &mut self.rng,
                    &mut strafe,
                    &mut flags,
                    distance,
                    range_squared,
                )
            } else {
                strafe = 0;
                Pursuit::Ranged
            },
        );

        let difficulty = self.world.difficulty();
        let mut state = mob.goals.hostile();
        let release = draw > 0 && visible && draw >= ranged.draw;
        let can_draw = sight >= -MAX_BLIND_DRAW_TICKS;
        let draw = match (draw, release, can_draw) {
            (_, true, _) => {
                state.attack_cooldown =
                    ranged.intervals[usize::from(difficulty == Difficulty::Hard)];
                0
            }
            (0, false, _) => {
                state.attack_cooldown = state.attack_cooldown.saturating_sub(1);
                let start = can_draw && state.attack_cooldown == 0;
                if start {
                    flags = (flags & !OFF_HAND) | (u8::from(hand == Hand::Off) * OFF_HAND);
                }
                u8::from(start)
            }
            (_, false, false) => 0,
            (ticks, false, true) => ticks.saturating_add(1),
        };
        mob.state[..4].copy_from_slice(&[sight as u8, strafe, draw, flags]);
        mob.goals.set_hostile(state);
        mob.set_aggressive(true);
        mob.sync.dirty |= was_using != hand_state(mob);

        if release {
            self.shoot_mob_arrow(slot, player, ranged, hand, target.feet);
        }
        target
    }

    fn crossbow_goal(
        &mut self,
        slot: Slot,
        player: Living,
        ranged: &Ranged,
        hand: Hand,
        visible: bool,
        mut target: Target,
    ) -> Target {
        let mob = self.entities.mob_mut(slot);
        mob.set_aggressive(true);
        let outside = distance_squared(mob.pos, target.feet) > ranged.range.powi(2);
        if mob.type_id.name() == PILLAGER {
            mob.state[0] = if visible {
                mob.state[0].saturating_add(1)
            } else {
                0
            };
            let approach = (outside || mob.state[0] < 5) && mob.state[4] == 0;
            target.pursuit = Some(if approach {
                Pursuit::Ranged
            } else {
                Pursuit::Hold
            });
            if approach && mob.state[3] == 0 || !visible && mob.state[4] == 1 {
                return target;
            }
        } else if !visible || outside {
            clear(mob);
            target.pursuit = Some(Pursuit::Ranged);
            return target;
        }
        let pillager = mob.type_id.name() == PILLAGER;
        let slot_name = if hand == Hand::Main {
            "mainhand"
        } else {
            "offhand"
        };
        let was_using = hand_state(mob) != 0;
        if pillager && !was_using && mob.state[4] == 0 {
            mob.state[1] = bows::charge_ticks(&mob.equipment(slot_name)).clamp(1, 255) as u8;
        }
        let draw = if pillager { mob.state[1] } else { ranged.draw };
        let delay = mob.state[4];
        let release = delay == 1;
        if delay != 0 {
            mob.state[4] -= 1;
        } else if mob.state[3] == draw {
            mob.state[4] = 20 + self.rng.below(20) as u8;
            mob.state[3] = 0;
        } else {
            mob.state[3] += 1;
        }
        mob.sync.dirty |= was_using != (hand_state(mob) != 0);
        if pillager && was_using && mob.state[3] == 0 {
            let weapon = mob.equipment(slot_name);
            let count =
                projectile_value(&weapon, ValueKind::ProjectileCount, 1.).clamp(1., 1024.) as usize;
            let loaded = bows::load_shots(&weapon, (ranged.ammunition)(&weapon), count, false);
            self.mob_hand(slot, hand, loaded);
        }
        if release {
            if pillager {
                let weapon = self.entities.mob(slot).equipment(slot_name).with_component(
                    glowberry_protocol::item::ComponentType::from_name(
                        "minecraft:charged_projectiles",
                    )
                    .unwrap(),
                    None,
                );
                self.mob_hand(slot, hand, weapon);
            }
            self.shoot_mob_arrow(slot, player, ranged, hand, target.feet);
        }
        target
    }

    pub(in crate::game) fn shoot_mob_arrow(
        &mut self,
        slot: Slot,
        player: Living,
        ranged: &Ranged,
        hand: Hand,
        feet: [f64; 3],
    ) {
        let mob = self.entities.mob(slot);
        let difficulty = self.world.difficulty();
        let [x, y, z] = mob.pos;
        let position = [x, y + mob.dimensions()[2] - f64::from(0.1_f32), z];
        let (_, _, bounds) = self.melee_target(player);
        let mut direction = [feet[0] - x, feet[1] - position[1], feet[2] - z];
        direction[1] += (bounds.max[1] - feet[1]) / 3.0;
        direction[1] += direction[0].hypot(direction[2]) * ranged.aim_lift;
        let weapon = mob.equipment(if hand == Hand::Main {
            "mainhand"
        } else {
            "offhand"
        });
        let base_damage = (ranged.base_damage)(difficulty, &mut self.rng);
        let (source, silent) = (mob.pos, mob.flags.silent());
        let owner = (mob.id, mob.uuid.as_u128());
        let pillager = mob.type_id.name() == PILLAGER;
        let count = if pillager {
            projectile_value(&weapon, ValueKind::ProjectileCount, 1.).clamp(1., 1024.) as usize
        } else {
            1
        };
        let spread = if count > 1 {
            projectile_value(&weapon, ValueKind::ProjectileSpread, 0.).to_radians() as f64
        } else {
            0.
        };
        for i in 0..count {
            let angle = if i == 0 {
                0.
            } else if i % 2 == 1 {
                -spread
            } else {
                spread
            };
            let (sin, cos) = angle.sin_cos();
            let [dx, dy, dz] = direction;
            let aim = [dx * cos - dz * sin, dy, dx * sin + dz * cos];
            self.launch_projectile(
                ranged.projectile,
                Shot {
                    owner,
                    position,
                    direction: aim,
                    inherited: [0.0; 3],
                    speed: ranged.velocity,
                    spread: (ranged.spread)(difficulty),
                    base_damage,
                    critical: false,
                    pickup: crate::entity::arrow::Pickup::Disallowed,
                    ammunition: (ranged.ammunition)(&weapon),
                    weapon: weapon.clone(),
                },
            );

            if pillager {
                let name = if hand == Hand::Main {
                    "mainhand"
                } else {
                    "offhand"
                };
                if self
                    .entities
                    .mob_mut(slot)
                    .wear_armour(name, 1, &mut self.rng)
                {
                    self.mob_hand(slot, hand, ItemStack::default());
                    break;
                }
            }
        }
        if !silent {
            let pitch = 1.0 / (self.rng.next_f32() * 0.4 + 0.8);
            self.entity_sound(ranged.sound, source, 1.0, pitch);
        }
    }
}
