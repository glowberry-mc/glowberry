//! A player's health, hunger and falling, as vanilla keeps them. Pure
//! state and arithmetic: the game thread applies the outcomes (packets,
//! death) and decides who is exempt by game mode.

use crate::block::LandingRule;
pub use glowberry_anvil::Difficulty;

pub const MAX_HEALTH: f32 = 20.0;
pub const MAX_FOOD: i32 = 20;
/// Falls up to this far are harmless.
pub const SAFE_FALL_DISTANCE: f64 = 3.0;
/// Exhaustion over this costs saturation, then food.
const EXHAUSTION_PER_POINT: f32 = 4.0;
const SATURATED_HEAL_TICKS: i32 = 10;
const FOOD_EFFECT_TICKS: i32 = 80;
const HEAL_EXHAUSTION: f32 = 6.0;

enum FoodEffect {
    Heal { exhaustion: f32 },
    Starve,
}

pub use glowberry_data::DamageKind;

#[derive(Clone, Debug, PartialEq)]
pub struct Vitals {
    pub health: f32,
    pub food: i32,
    pub saturation: f32,
    pub exhaustion: f32,
    /// Ticks towards the next heal or starvation hit.
    pub food_timer: i32,
    /// Player age modulo 20, independent of the food timer and game rules.
    pub peaceful_ticks: u8,
    pub fall_distance: f64,
    /// Ticks of protection left after a hit; only a bigger hit gets through
    /// while more than half remain.
    pub invulnerable_ticks: i32,
    /// The hit that started the protection.
    pub last_hurt: f32,
    /// How far the fall that last hurt them was, for the death message.
    pub last_fall_distance: f64,
    /// What hurt them last, for the death message.
    pub last_damage: Option<DamageKind>,
}

impl Default for Vitals {
    fn default() -> Self {
        Self {
            health: MAX_HEALTH,
            food: MAX_FOOD,
            saturation: 5.0,
            exhaustion: 0.0,
            food_timer: 0,
            peaceful_ticks: 0,
            fall_distance: 0.0,
            invulnerable_ticks: 0,
            last_hurt: 0.0,
            last_fall_distance: 0.0,
            last_damage: None,
        }
    }
}

impl Vitals {
    pub fn is_dead(&self) -> bool {
        self.health <= 0.0
    }

    pub fn heal(&mut self, amount: f32, max_health: f32) {
        if !self.is_dead() {
            self.health = (self.health + amount).clamp(0.0, max_health);
        }
    }

    pub fn eat(&mut self, nutrition: i32, saturation: f32) {
        self.food = (self.food + nutrition).clamp(0, MAX_FOOD);
        self.saturation = (self.saturation + saturation).clamp(0.0, self.food as f32);
    }

    pub fn add_exhaustion(&mut self, amount: f32) {
        self.exhaustion = (self.exhaustion + amount).min(40.0);
    }

    /// One tick of the food clock. On Peaceful with natural regeneration,
    /// `peaceful_ticks` first refills a food point every 10 ticks and a
    /// health and saturation point every 20. Then exhaustion eats
    /// saturation then food, a full stomach heals and an empty one starves.
    /// Returns starvation damage to deal, if any. Callers skip dead players.
    pub fn tick_food(
        &mut self,
        difficulty: Difficulty,
        natural_regeneration: bool,
        max_health: f32,
    ) -> Option<f32> {
        // The hunger timer sees the refill and any health regained this tick.
        self.peaceful_ticks = (self.peaceful_ticks + 1) % 20;
        if difficulty == Difficulty::Peaceful && natural_regeneration {
            if self.peaceful_ticks.is_multiple_of(10) && self.food < MAX_FOOD {
                self.food += 1;
            }
            if self.peaceful_ticks == 0 {
                self.heal(1.0, max_health);
                // Vanilla adds a whole point even at 19.5 saturation.
                if self.saturation < MAX_FOOD as f32 {
                    self.saturation += 1.0;
                }
            }
        }
        if self.exhaustion > EXHAUSTION_PER_POINT {
            self.exhaustion -= EXHAUSTION_PER_POINT;
            if self.saturation > 0.0 {
                self.saturation = (self.saturation - 1.0).max(0.0);
            } else if difficulty != Difficulty::Peaceful {
                self.food = (self.food - 1).max(0);
            }
        }
        let can_heal = natural_regeneration && self.health > 0.0 && self.health < max_health;
        let (effect, interval) = match self.food {
            ..=0 => (FoodEffect::Starve, FOOD_EFFECT_TICKS),
            MAX_FOOD.. if can_heal && self.saturation > 0.0 => (
                FoodEffect::Heal {
                    exhaustion: self.saturation.min(HEAL_EXHAUSTION),
                },
                SATURATED_HEAL_TICKS,
            ),
            18.. if can_heal => (
                FoodEffect::Heal {
                    exhaustion: HEAL_EXHAUSTION,
                },
                FOOD_EFFECT_TICKS,
            ),
            _ => {
                self.food_timer = 0;
                return None;
            }
        };
        self.food_timer += 1;
        if self.food_timer < interval {
            return None;
        }
        self.food_timer = 0;
        match effect {
            FoodEffect::Heal { exhaustion } => {
                self.heal(exhaustion / HEAL_EXHAUSTION, max_health);
                self.add_exhaustion(exhaustion);
                None
            }
            FoodEffect::Starve => {
                let health_floor = match difficulty {
                    Difficulty::Hard => return Some(1.0),
                    Difficulty::Normal => 1.0,
                    Difficulty::Easy | Difficulty::Peaceful => 10.0,
                };
                (self.health > health_floor).then_some(1.0)
            }
        }
    }

    /// Counts a vertical move towards the fall. On landing, returns the
    /// distance fallen if there is any, and starts counting afresh.
    pub fn fall(&mut self, dy: f64, on_ground: bool, in_water: bool) -> Option<f64> {
        if !in_water && dy < 0.0 {
            self.fall_distance -= f64::from(dy as f32);
        }
        if on_ground {
            let fallen = std::mem::take(&mut self.fall_distance);
            return (fallen > 0.0).then_some(fallen);
        }
        None
    }

    /// Returns the damage that got past the cooldown, before armour.
    pub fn hurt(
        &mut self,
        kind: DamageKind,
        amount: f32,
        max_health: f32,
        mitigate: impl FnOnce(f32) -> f32,
    ) -> Option<f32> {
        if self.is_dead() || amount < 0.0 || (amount == 0.0 && kind != DamageKind::Thrown) {
            return None;
        }
        let dealt = if self.invulnerable_ticks > 10
            && !kind.has(glowberry_data::tags::damage_type::BYPASSES_COOLDOWN)
        {
            if amount <= self.last_hurt {
                return None;
            }
            let extra = amount - self.last_hurt;
            self.last_hurt = amount;
            extra
        } else {
            self.last_hurt = amount;
            self.invulnerable_ticks = 20;
            amount
        };
        self.health = after_hit(self.health, mitigate(dealt), max_health);
        self.last_damage = Some(kind);
        Some(dealt)
    }

    /// Counts down the protection from the last hit.
    pub fn tick(&mut self) {
        if self.invulnerable_ticks > 0 {
            self.invulnerable_ticks -= 1;
        }
    }
}

/// The health a hit leaves. Only one that costs some brings it down to a
/// maximum that has just been lowered. Otherwise that waits for the next turn.
pub fn after_hit(health: f32, lost: f32, most: f32) -> f32 {
    if lost == 0.0 {
        return health;
    }
    (health - lost).max(0.0).min(most)
}

/// Armour points are less effective against harder blows.
#[cfg(test)]
pub fn after_armour(damage: f32, points: f32, toughness: f32) -> f32 {
    damage * (1.0 - armour_fraction(damage, points, toughness))
}

pub fn armour_fraction(damage: f32, points: f32, toughness: f32) -> f32 {
    let points = points.clamp(0.0, 30.0);
    let toughness = toughness.clamp(0.0, 20.0);
    let absorbed = (points - damage / (2.0 + toughness / 4.0)).clamp(points * 0.2, 20.0);
    absorbed / 25.0
}

/// The mount and all its passengers land on the same block. Each has
/// its own safe fall distance from Jump Boost.
#[derive(Clone, Copy)]
pub struct Landing {
    pub distance: f64,
    pub rule: LandingRule,
}

impl Landing {
    /// `[safe, hurt]` is how far the body falls unharmed and what each block
    /// after that costs.
    pub fn damage(self, [safe, hurt]: [f64; 2], crouching: bool) -> (DamageKind, f32) {
        let cost =
            |distance: f64, softened: f32| fall_damage(distance - safe, f64::from(softened) * hurt);
        if self.rule == LandingRule::Stalagmite {
            return (DamageKind::Stalagmite, cost(self.distance + 2.5, 2.0));
        }
        // A bed halves the distance before the safe allowance. Hay and
        // honey reduce the damage after that allowance.
        let (distance, multiplier) = match self.rule {
            LandingRule::Cushioned | LandingRule::Sticky => (self.distance, 0.2),
            LandingRule::Powder => (self.distance, 0.0),
            LandingRule::Slime if !crouching => (self.distance, 0.0),
            LandingRule::Bed => (self.distance * 0.5, 1.0),
            _ => (self.distance, 1.0),
        };
        (DamageKind::Fall, cost(distance, multiplier))
    }
}

fn fall_damage(harmful: f64, multiplier: f64) -> f32 {
    ((harmful + 1.0e-6) * multiplier).floor().max(0.0) as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fall_damage_matches_vanilla() {
        let fall_damage = |distance, multiplier| fall_damage(distance - 3.0, multiplier);
        // A jump is about 1.25 blocks; 4 blocks costs 1 health, 23 kills.
        assert_eq!(fall_damage(1.25, 1.0), 0.0);
        assert_eq!(fall_damage(3.0, 1.0), 0.0);
        assert_eq!(fall_damage(4.0, 1.0), 1.0);
        assert_eq!(fall_damage(3.999, 1.0), 0.0);
        assert_eq!(fall_damage(23.0, 1.0), 20.0);
        // Hay bales take 80% off.
        assert_eq!(fall_damage(23.0, 0.2), 4.0);
    }

    #[test]
    fn falls_accumulate_until_landing() {
        let mut vitals = Vitals::default();
        for _ in 0..10 {
            assert_eq!(vitals.fall(-0.5, false, false), None);
        }
        assert_eq!(vitals.fall(-0.5, true, false), Some(5.5));
        assert_eq!(vitals.fall_distance, 0.0);
        // Water stops the count.
        vitals.fall(-3.0, false, false);
        vitals.fall(-3.0, false, true);
        assert_eq!(vitals.fall(0.0, true, true), Some(3.0));
    }

    #[test]
    fn exhaustion_drains_saturation_then_food() {
        let mut vitals = Vitals::default();
        // Sprinting a block costs 0.1; 40 blocks spends one point.
        vitals.add_exhaustion(4.1);
        vitals.tick_food(Difficulty::Easy, true, MAX_HEALTH);
        assert_eq!(vitals.saturation, 4.0);
        assert_eq!(vitals.food, 20);
        vitals.saturation = 0.0;
        vitals.add_exhaustion(4.1);
        vitals.tick_food(Difficulty::Easy, true, MAX_HEALTH);
        assert_eq!(vitals.food, 19);
        // Peaceful never costs food.
        vitals.add_exhaustion(4.1);
        vitals.tick_food(Difficulty::Peaceful, true, MAX_HEALTH);
        assert_eq!(vitals.food, 19);
    }

    #[test]
    fn peaceful_recovery_follows_player_ticks_across_rule_changes() {
        let mut vitals = Vitals {
            health: 10.0,
            food: 0,
            saturation: 0.0,
            ..Vitals::default()
        };
        let mut changes = Vec::new();
        for tick in 1..=60 {
            let before = (vitals.health, vitals.food, vitals.saturation);
            vitals.tick_food(Difficulty::Peaceful, !(35..=45).contains(&tick), MAX_HEALTH);
            let after = (vitals.health, vitals.food, vitals.saturation);
            if before != after {
                changes.push((tick, after));
            }
        }
        assert_eq!(
            changes,
            [
                (10, (10.0, 1, 0.0)),
                (20, (11.0, 2, 1.0)),
                (30, (11.0, 3, 1.0)),
                (50, (11.0, 4, 1.0)),
                (60, (12.0, 5, 2.0)),
            ]
        );
    }

    #[test]
    fn peaceful_matches_vanilla_trace() {
        use std::fmt::Write;

        let Some(path) = std::env::var_os("GLOWBERRY_PEACEFUL_TRACE") else {
            return;
        };
        let trace = std::fs::read_to_string(path).unwrap();
        for case in trace.strip_prefix("case ").unwrap().split("\ncase ") {
            let (initial, ticks) = case.split_once('\n').unwrap();
            let mut fields = initial.split_ascii_whitespace();
            let mut vitals = Vitals {
                health: fields.next().unwrap().parse().unwrap(),
                food: fields.next().unwrap().parse().unwrap(),
                saturation: fields.next().unwrap().parse().unwrap(),
                ..Vitals::default()
            };
            let mut sent = None;
            for (index, expected) in ticks.lines().enumerate() {
                let tick = index + 1;
                let enabled = expected
                    .split_ascii_whitespace()
                    .nth(1)
                    .unwrap()
                    .parse()
                    .unwrap();
                vitals.tick();
                if let Some(damage) = vitals.tick_food(Difficulty::Peaceful, enabled, MAX_HEALTH) {
                    vitals.hurt(DamageKind::Starve, damage, MAX_HEALTH, |hit| hit);
                }
                let mut actual = format!(
                    "{tick} {enabled} {} {:?} {:?}",
                    vitals.food_timer, vitals.exhaustion, vitals.saturation
                );
                // As in Player::sync_vitals, only crossing zero sends a saturation-only change.
                let now = (vitals.health, vitals.food, vitals.saturation == 0.0);
                if sent.replace(now) != Some(now) {
                    write!(
                        actual,
                        " {:?} {} {:?}",
                        vitals.health, vitals.food, vitals.saturation
                    )
                    .unwrap();
                }
                assert_eq!(
                    actual, expected,
                    "initial health, food and saturation {initial}"
                );
            }
        }
    }

    #[test]
    fn full_players_heal_from_saturation_every_half_second() {
        let mut vitals = Vitals {
            health: 10.0,
            ..Vitals::default()
        };
        for _ in 0..9 {
            vitals.tick_food(Difficulty::Easy, true, MAX_HEALTH);
        }
        assert_eq!(vitals.health, 10.0);
        vitals.tick_food(Difficulty::Easy, true, MAX_HEALTH);
        // 5 saturation heals 5/6 and costs 5 exhaustion.
        assert!((vitals.health - (10.0 + 5.0 / 6.0)).abs() < 1e-6);
        assert_eq!(vitals.exhaustion, 5.0);
    }

    #[test]
    fn fed_players_heal_every_four_seconds() {
        let mut vitals = Vitals {
            health: 10.0,
            food: 18,
            saturation: 0.0,
            ..Vitals::default()
        };
        for _ in 0..79 {
            vitals.tick_food(Difficulty::Easy, true, MAX_HEALTH);
        }
        assert_eq!(vitals.health, 10.0);
        vitals.tick_food(Difficulty::Easy, true, MAX_HEALTH);
        assert_eq!(vitals.health, 11.0);
        assert_eq!(vitals.exhaustion, 6.0);
    }

    #[test]
    fn starvation_stops_at_half_health_on_easy() {
        let mut vitals = Vitals {
            health: 11.0,
            food: 0,
            saturation: 0.0,
            ..Vitals::default()
        };
        let mut hits = 0;
        for _ in 0..240 {
            if let Some(damage) = vitals.tick_food(Difficulty::Easy, true, MAX_HEALTH) {
                vitals.health -= damage;
                hits += 1;
            }
        }
        assert_eq!((hits, vitals.health), (1, 10.0));
        assert!((0..80).any(|_| {
            vitals
                .tick_food(Difficulty::Hard, false, MAX_HEALTH)
                .is_some()
        }));
    }

    #[test]
    fn protection_after_a_hit_absorbs_smaller_ones() {
        let mut vitals = Vitals::default();
        assert_eq!(
            vitals.hurt(DamageKind::OutOfWorld, 4.0, MAX_HEALTH, |damage| damage),
            Some(4.0)
        );
        // The void hits every tick but only lands every ten.
        for _ in 0..9 {
            vitals.tick();
            assert_eq!(
                vitals.hurt(DamageKind::OutOfWorld, 4.0, MAX_HEALTH, |damage| damage),
                None
            );
        }
        vitals.tick();
        assert_eq!(
            vitals.hurt(DamageKind::OutOfWorld, 4.0, MAX_HEALTH, |damage| damage),
            Some(4.0)
        );
        assert_eq!(vitals.health, 12.0);
        // A bigger hit during protection deals the difference.
        vitals.tick();
        assert_eq!(
            vitals.hurt(DamageKind::Fall, 6.0, MAX_HEALTH, |damage| damage),
            Some(2.0)
        );
        assert_eq!(vitals.health, 10.0);
    }
}
