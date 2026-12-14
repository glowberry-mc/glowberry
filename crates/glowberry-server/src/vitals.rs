//! A player's health, hunger and falling, as vanilla keeps them. Pure
//! state and arithmetic: the game thread applies the outcomes (packets,
//! death) and decides who is exempt by game mode.

pub use glowberry_anvil::Difficulty;

pub const MAX_HEALTH: f32 = 20.0;
pub const MAX_FOOD: i32 = 20;
/// Falls up to this far are harmless.
const SAFE_FALL_DISTANCE: f64 = 3.0;
/// Exhaustion over this costs saturation, then food.
const EXHAUSTION_PER_POINT: f32 = 4.0;
const SATURATED_HEAL_TICKS: i32 = 10;
const FOOD_EFFECT_TICKS: i32 = 80;
const HEAL_EXHAUSTION: f32 = 6.0;

enum FoodEffect {
    Heal { exhaustion: f32 },
    Starve,
}

/// Damage types the game knows so far, with what vanilla's registry says of them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DamageKind {
    Fall,
    /// Below the world.
    OutOfWorld,
    Starve,
    MobAttack,
    PlayerAttack,
    Spear,
    MaceSmash,
    Sting,
    Explosion,
    SourcedExplosion,
    BadRespawn,
    Arrow,
    Trident,
    Fireworks,
    Thrown,
    EnderPearl,
    WindCharge,
    Freeze,
    Anvil,
    Stalactite,
    Stalagmite,
    FallingBlock,
    // The sleep probe exercises Frost Walker before hot floor contact is simulated.
    #[cfg(test)]
    HotFloor,
    OnFire,
    Lava,
    BerryBush,
    Lightning,
    Fireball,
    /// A fireball whose shooter is gone.
    UnattributedFireball,
    Drown,
    FlyIntoWall,
    InWall,
    Magic,
    IndirectMagic,
    Wither,
    Thorns,
    /// `/kill`.
    GenericKill,
}

impl DamageKind {
    /// The id in the `minecraft:damage_type` registry.
    pub fn registry_name(self) -> &'static str {
        match self {
            DamageKind::Fall => "minecraft:fall",
            DamageKind::OutOfWorld => "minecraft:out_of_world",
            DamageKind::Starve => "minecraft:starve",
            DamageKind::MobAttack => "minecraft:mob_attack",
            Self::PlayerAttack => "minecraft:player_attack",
            Self::Spear => "minecraft:spear",
            Self::MaceSmash => "minecraft:mace_smash",
            DamageKind::Sting => "minecraft:sting",
            DamageKind::BadRespawn => "minecraft:bad_respawn_point",
            DamageKind::Explosion => "minecraft:explosion",
            DamageKind::SourcedExplosion => "minecraft:player_explosion",
            DamageKind::Arrow => "minecraft:arrow",
            DamageKind::Trident => "minecraft:trident",
            DamageKind::Fireworks => "minecraft:fireworks",
            DamageKind::Thrown => "minecraft:thrown",
            DamageKind::EnderPearl => "minecraft:ender_pearl",
            DamageKind::WindCharge => "minecraft:wind_charge",
            DamageKind::Freeze => "minecraft:freeze",
            DamageKind::Anvil => "minecraft:falling_anvil",
            DamageKind::Stalactite => "minecraft:falling_stalactite",
            DamageKind::Stalagmite => "minecraft:stalagmite",
            DamageKind::FallingBlock => "minecraft:falling_block",
            #[cfg(test)]
            DamageKind::HotFloor => "minecraft:hot_floor",
            DamageKind::OnFire => "minecraft:on_fire",
            DamageKind::Lava => "minecraft:lava",
            DamageKind::Lightning => "minecraft:lightning_bolt",
            DamageKind::BerryBush => "minecraft:sweet_berry_bush",
            DamageKind::Fireball => "minecraft:fireball",
            DamageKind::UnattributedFireball => "minecraft:unattributed_fireball",
            DamageKind::Drown => "minecraft:drown",
            DamageKind::FlyIntoWall => "minecraft:fly_into_wall",
            DamageKind::InWall => "minecraft:in_wall",
            DamageKind::Magic => "minecraft:magic",
            DamageKind::IndirectMagic => "minecraft:indirect_magic",
            DamageKind::Wither => "minecraft:wither",
            DamageKind::Thorns => "minecraft:thorns",
            DamageKind::GenericKill => "minecraft:generic_kill",
        }
    }

    pub fn is_explosion(self) -> bool {
        matches!(
            self,
            Self::Explosion | Self::SourcedExplosion | Self::BadRespawn | Self::Fireworks
        )
    }

    /// Whether ordinary armour reduces this damage.
    pub fn uses_armour(self) -> bool {
        !crate::enchantments::damage_tag(
            self.registry_name(),
            glowberry_data::tags::damage_type::BYPASSES_ARMOR,
        )
    }

    pub fn damages_helmet(self) -> bool {
        matches!(self, Self::Anvil | Self::Stalactite | Self::FallingBlock)
    }

    /// Hurts even creative and spectator players.
    pub fn bypasses_invulnerability(self) -> bool {
        matches!(self, DamageKind::OutOfWorld | DamageKind::GenericKill)
    }
}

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

    pub fn heal(&mut self, amount: f32) {
        if !self.is_dead() {
            self.health = (self.health + amount).clamp(0.0, MAX_HEALTH);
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
    pub fn tick_food(&mut self, difficulty: Difficulty, natural_regeneration: bool) -> Option<f32> {
        // The hunger timer sees the refill and any health regained this tick.
        self.peaceful_ticks = (self.peaceful_ticks + 1) % 20;
        if difficulty == Difficulty::Peaceful && natural_regeneration {
            if self.peaceful_ticks.is_multiple_of(10) && self.food < MAX_FOOD {
                self.food += 1;
            }
            if self.peaceful_ticks == 0 {
                self.heal(1.0);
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
        let can_heal = natural_regeneration && self.health > 0.0 && self.health < MAX_HEALTH;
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
                self.heal(exhaustion / HEAL_EXHAUSTION);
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
        mitigate: impl FnOnce(f32) -> f32,
    ) -> Option<f32> {
        if self.is_dead() || amount < 0.0 || (amount == 0.0 && kind != DamageKind::Thrown) {
            return None;
        }
        let dealt = if self.invulnerable_ticks > 10 {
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
        self.health = (self.health - mitigate(dealt)).max(0.0);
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
    pub floor: glowberry_data::BlockState,
}

impl Landing {
    pub fn damage(self, jump_boost: u16, crouching: bool) -> (DamageKind, f32) {
        let bonus = f64::from(jump_boost);
        if crate::block::upwards_icicle_tip(self.floor) {
            return (
                DamageKind::Stalagmite,
                fall_damage(self.distance + 2.5 - bonus, 2.0),
            );
        }
        // A bed halves the distance before the safe allowance. Hay and
        // honey reduce the damage after that allowance.
        let (distance, multiplier) = match self.floor.block().name() {
            "minecraft:hay_block" | "minecraft:honey_block" => (self.distance, 0.2),
            "minecraft:slime_block" if !crouching => (self.distance, 0.0),
            _ if glowberry_data::tags::block::BEDS.contains(self.floor.block().0) => {
                (self.distance * 0.5, 1.0)
            }
            _ => (self.distance, 1.0),
        };
        (DamageKind::Fall, fall_damage(distance - bonus, multiplier))
    }
}

fn fall_damage(distance: f64, multiplier: f32) -> f32 {
    let power = distance + 1.0e-6 - SAFE_FALL_DISTANCE;
    (power * f64::from(multiplier)).floor().max(0.0) as f32
}

/// The translation key of the message when this damage kills, given the
/// length of the fall that hurt them last.
pub fn death_message_key(kind: DamageKind, fall_distance: f64) -> &'static str {
    match kind {
        // Vanilla names the fall only when it was a long one.
        DamageKind::Fall if fall_distance > 5.0 => "death.fell.accident.generic",
        DamageKind::Fall => "death.attack.fall",
        DamageKind::OutOfWorld => "death.attack.outOfWorld",
        DamageKind::Starve => "death.attack.starve",
        DamageKind::MobAttack => "death.attack.mob",
        DamageKind::PlayerAttack => "death.attack.player",
        DamageKind::Spear => "death.attack.spear",
        DamageKind::MaceSmash => "death.attack.mace_smash",
        DamageKind::Sting => "death.attack.sting",
        DamageKind::BadRespawn => "death.attack.badRespawnPoint.message",
        DamageKind::Explosion => "death.attack.explosion",
        DamageKind::SourcedExplosion => "death.attack.explosion.player",
        DamageKind::Arrow => "death.attack.arrow",
        DamageKind::Trident => "death.attack.trident",
        DamageKind::Fireworks => "death.attack.fireworks",
        DamageKind::Thrown => "death.attack.thrown",
        DamageKind::EnderPearl => "death.attack.fall",
        DamageKind::WindCharge => "death.attack.mob",
        DamageKind::Freeze => "death.attack.freeze",
        DamageKind::Anvil => "death.attack.anvil",
        DamageKind::Stalactite => "death.attack.fallingStalactite",
        DamageKind::Stalagmite => "death.attack.stalagmite",
        DamageKind::FallingBlock => "death.attack.fallingBlock",
        #[cfg(test)]
        DamageKind::HotFloor => "death.attack.hotFloor",
        DamageKind::OnFire | DamageKind::UnattributedFireball => "death.attack.onFire",
        DamageKind::Fireball => "death.attack.fireball",
        DamageKind::Lava => "death.attack.lava",
        DamageKind::Lightning => "death.attack.lightningBolt",
        DamageKind::BerryBush => "death.attack.sweetBerryBush",
        DamageKind::GenericKill => "death.attack.genericKill",
        DamageKind::Drown => "death.attack.drown",
        DamageKind::FlyIntoWall => "death.attack.flyIntoWall",
        DamageKind::InWall => "death.attack.inWall",
        DamageKind::Magic => "death.attack.magic",
        DamageKind::IndirectMagic => "death.attack.indirectMagic",
        DamageKind::Wither => "death.attack.wither",
        DamageKind::Thorns => "death.attack.thorns",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fall_damage_matches_vanilla() {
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
        vitals.tick_food(Difficulty::Easy, true);
        assert_eq!(vitals.saturation, 4.0);
        assert_eq!(vitals.food, 20);
        vitals.saturation = 0.0;
        vitals.add_exhaustion(4.1);
        vitals.tick_food(Difficulty::Easy, true);
        assert_eq!(vitals.food, 19);
        // Peaceful never costs food.
        vitals.add_exhaustion(4.1);
        vitals.tick_food(Difficulty::Peaceful, true);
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
            vitals.tick_food(Difficulty::Peaceful, !(35..=45).contains(&tick));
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
                if let Some(damage) = vitals.tick_food(Difficulty::Peaceful, enabled) {
                    vitals.hurt(DamageKind::Starve, damage, |hit| hit);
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
            vitals.tick_food(Difficulty::Easy, true);
        }
        assert_eq!(vitals.health, 10.0);
        vitals.tick_food(Difficulty::Easy, true);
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
            vitals.tick_food(Difficulty::Easy, true);
        }
        assert_eq!(vitals.health, 10.0);
        vitals.tick_food(Difficulty::Easy, true);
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
            if let Some(damage) = vitals.tick_food(Difficulty::Easy, true) {
                vitals.health -= damage;
                hits += 1;
            }
        }
        assert_eq!((hits, vitals.health), (1, 10.0));
        assert!((0..80).any(|_| vitals.tick_food(Difficulty::Hard, false).is_some()));
    }

    #[test]
    fn protection_after_a_hit_absorbs_smaller_ones() {
        let mut vitals = Vitals::default();
        assert_eq!(
            vitals.hurt(DamageKind::OutOfWorld, 4.0, |damage| damage),
            Some(4.0)
        );
        // The void hits every tick but only lands every ten.
        for _ in 0..9 {
            vitals.tick();
            assert_eq!(
                vitals.hurt(DamageKind::OutOfWorld, 4.0, |damage| damage),
                None
            );
        }
        vitals.tick();
        assert_eq!(
            vitals.hurt(DamageKind::OutOfWorld, 4.0, |damage| damage),
            Some(4.0)
        );
        assert_eq!(vitals.health, 12.0);
        // A bigger hit during protection deals the difference.
        vitals.tick();
        assert_eq!(
            vitals.hurt(DamageKind::Fall, 6.0, |damage| damage),
            Some(2.0)
        );
        assert_eq!(vitals.health, 10.0);
    }
}
