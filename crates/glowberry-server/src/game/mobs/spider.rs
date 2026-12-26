//! Spiders: they hunt in the dark, hold a grudge and leap at their prey.

use super::{Game, Mob, Slot, distance_squared};
use crate::{
    entity::mob::{block_at, hostile::HostileState, vanilla::spider::LEAPING},
    game::spawning::sky_darken,
    rng::Rng,
    world::World,
};

/// Whether the light at a mob's eyes is too bright for a spider to go
/// looking for trouble. A raw brightness of 12 is the first to reach half
/// on the light curve, in both dimensions.
pub(super) fn too_bright(world: &World, mob: &Mob) -> bool {
    let rain = world.rain_level();
    let shade = if world.dimension().has_fixed_time() {
        world.sky_darken()
    } else {
        sky_darken(world.day_time(), rain, world.thunder_level() * rain)
    };
    let [x, y, z] = mob.pos;
    world.local_brightness(block_at([x, y + mob.dimensions()[2], z]), shade) >= 12
}

impl Game {
    /// A spider turns on whoever hurt it, whatever the light.
    pub(super) fn retaliate(&mut self, slot: Slot, player: usize) {
        let id = self.players[player].entity_id;
        let mob = self.entities.mob_mut(slot);
        if mob.goal_target == id {
            return;
        }
        mob.goal_target = id;
        mob.reset_navigation();
        mob.goals.set_hostile(HostileState {
            idle_ticks: mob.goals.hostile().idle_ticks,
            ..Default::default()
        });
    }
}

/// Leaps at a target two to four blocks away from the ground. Until it lands
/// it neither steers nor bites, and landing starts its melee afresh. Returns
/// true while the leap holds the mob.
pub(super) fn leap_at(
    mob: &mut Mob,
    state: &mut HostileState,
    target: [f64; 3],
    update: bool,
    rng: &mut Rng,
) -> bool {
    // Other mobs keep their own state in these bytes.
    let Some(upward) = mob.ty.hooks.leap else {
        return false;
    };
    if mob.state[0] & LEAPING != 0 {
        // The leap is only let go of on a full goal update.
        if !update || !mob.on_ground {
            return true;
        }
        mob.state[0] &= !LEAPING;
        state.melee_ticks = 0;
        state.attack_cooldown = 0;
        return false;
    }
    if !update || !hop(mob, target, upward, rng) {
        return false;
    }
    mob.state[0] |= LEAPING;
    mob.reset_navigation();
    mob.set_aggressive(false);
    true
}

/// Jumps at a target two to four blocks away, on some of the updates it could.
pub(super) fn hop(mob: &mut Mob, target: [f64; 3], upward: f64, rng: &mut Rng) -> bool {
    let distance = distance_squared(mob.pos, target);
    if !mob.on_ground || !(4.0..=16.0).contains(&distance) || rng.below(3) != 0 {
        return false;
    }
    let [mut x, mut z] = [target[0] - mob.pos[0], target[2] - mob.pos[2]];
    let length = x.hypot(z);
    if length * length > 1.0e-7 {
        x = x / length * 0.4 + mob.vel[0] * 0.2;
        z = z / length * 0.4 + mob.vel[2] * 0.2;
    }
    mob.vel = [x, upward, z];
    true
}

#[cfg(test)]
mod tests {
    use crate::entity::mob::{Mob, MobTick, test_type};
    use crate::entity::physics::tests::Grid;
    use crate::rng::Rng;
    use glowberry_data::block;

    /// A spider pushing into a wall goes up it at the speed vanilla's
    /// climbing gives, (0.2 - 0.08) * 0.98 a tick, and doesn't take fall
    /// damage coming down the other side.
    #[test]
    fn spider_climbs_a_wall_it_walks_into() {
        let mut terrain = Grid::floor(block::STONE, 63);
        for y in 64..68 {
            for z in -2..=2 {
                terrain.0.insert((1, y, z), block::STONE);
            }
        }
        let mut spider = Mob::new(test_type("minecraft:spider"), 1, [0.0, 64.0, 0.5]);
        spider.on_ground = true;
        let mut rng = Rng::seeded(1);
        let mut climbed = Vec::new();
        for _ in 0..16 {
            // Keep pushing east, as its move control would.
            spider.vel[0] += 0.1;
            let MobTick { .. } = spider.tick(&terrain, None, None, &mut rng);
            climbed.push(spider.pos[1]);
        }
        assert!(spider.flags.climbing());
        let rises: Vec<f64> = climbed.windows(2).map(|pair| pair[1] - pair[0]).collect();
        assert!(
            rises
                .iter()
                .any(|rise| (rise - (0.2 - 0.08) * f64::from(0.98_f32)).abs() < 1.0e-9),
            "{rises:?}"
        );
        assert!(spider.pos[1] > 65.0, "{climbed:?}");
        assert_eq!(spider.fall, 0.0);
        // Vanilla's spider flags byte at index 16, bit 1 for climbing.
        spider.id = 1;
        assert!(super::super::metadata(&spider, false).ends_with(&[16, 0, 1, 0xff]));
    }

    /// String always has its roll, a spider eye only when a player killed it,
    /// as often none as one.
    #[test]
    fn spider_eyes_need_a_player_kill() {
        let mut spider = Mob::new(test_type("minecraft:spider"), 1, [0.0; 3]);
        let mut rng = Rng::seeded(3);
        let eyes = |spider: &Mob, rng: &mut Rng| {
            crate::loot::mob_drops(spider, 0, rng)
                .filter(|stack| stack.item().name() == "minecraft:spider_eye")
                .map(|stack| stack.count())
                .sum::<i32>()
        };
        assert!((0..1000).all(|_| eyes(&spider, &mut rng) == 0));
        spider.player_damage_ticks = 100;
        let total: i32 = (0..3000).map(|_| eyes(&spider, &mut rng)).sum();
        assert!((850..=1150).contains(&total), "{total} eyes");
    }
}
