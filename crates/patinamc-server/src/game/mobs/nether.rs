use patinamc_data::Aabb;

use super::{Game, Mob, Player, Slot, hostile::attackable};
use crate::{
    entity::mob::nether::{ZOMBIFIED, anger, clear_anger, renew_anger, set_anger},
    game::ray::Ray,
    rng::Rng,
};

pub(super) fn may_target(mob: &Mob, player: &Player, now: i64) -> bool {
    mob.type_id.name() != ZOMBIFIED
        || anger(mob).is_some_and(|(who, until)| who == player.uuid.as_u128() && until > now)
}

impl Game {
    pub(super) fn anger_from_hit(&mut self, slot: Slot, player: usize) {
        if self.entities.mob(slot).type_id.name() != ZOMBIFIED || !attackable(&self.players[player])
        {
            return;
        }

        self.start_zombified_anger(slot, player);
        self.alert_zombified_neighbours(slot, player);
    }

    pub(super) fn tick_neutral_anger(&mut self, slot: Slot) {
        let mob = self.entities.mob(slot);
        if mob.type_id.name() != ZOMBIFIED {
            return;
        }
        let Some((who, until)) = anger(mob) else {
            return;
        };
        let now = self.world.game_time();
        let player = self
            .players
            .iter()
            .position(|player| player.uuid.as_u128() == who);
        if until <= now
            || player.is_some_and(|index| {
                let player = &self.players[index];
                !attackable(player)
                    && (!player.vitals.is_dead()
                        || self
                            .world
                            .game_rules()
                            .get_bool("minecraft:forgive_dead_players", true))
            })
        {
            clear_anger(self.entities.mob_mut(slot));
            return;
        }
        let Some(index) = player.filter(|&index| self.players[index].entity_id == mob.goal_target)
        else {
            return;
        };
        let [x, y, z] = mob.pos;
        let origin = [x, y + mob.dimensions()[2], z];
        let mob = self.entities.mob_mut(slot);
        // While a player remains the target, vanilla pushes the expiry back.
        renew_anger(mob, anger_expiry(now, &mut self.rng));
        if mob.state[1] != 0 {
            mob.state[1] -= 1;
            if mob.state[1] == 0 && !mob.flags.silent() {
                self.entity_sound(
                    "minecraft:entity.zombified_piglin.angry",
                    [x, y, z],
                    0.6,
                    1.8,
                );
            }
        }
        let mob = self.entities.mob_mut(slot);
        mob.state[0] = mob.state[0].saturating_sub(1);
        if mob.state[0] == 0 {
            mob.state[0] = alert_delay(&mut self.rng);
            if !Ray::between(origin, self.players[index].actor().eye_position())
                .hits_collision(&self.world)
            {
                self.alert_zombified_neighbours(slot, index);
            }
        }
    }

    fn start_zombified_anger(&mut self, slot: Slot, index: usize) {
        let mob = self.entities.mob_mut(slot);
        let player = &self.players[index];
        let until = anger_expiry(self.world.game_time(), &mut self.rng);
        if mob.goal_target != player.entity_id {
            mob.goal_target = player.entity_id;
            mob.reset_navigation();
            mob.goals
                .set_hostile(crate::entity::mob::hostile::HostileState {
                    idle_ticks: mob.goals.hostile().idle_ticks,
                    ..Default::default()
                });
            mob.state[0] = alert_delay(&mut self.rng);
            mob.state[1] = self.rng.below(21) as u8;
        }
        set_anger(mob, player.uuid.as_u128(), until);
    }

    fn alert_zombified_neighbours(&mut self, source: Slot, player: usize) {
        let mob = self.entities.mob(source);
        let [x, y, z] = mob.pos;
        let radius = mob.follow_range();
        let bounds = Aabb {
            min: [x - radius, y - 10.0, z - radius],
            max: [x + 1.0 + radius, y + 11.0, z + 1.0 + radius],
        };
        for index in 0..self.entities.len() {
            let slot = self.entities.at(index);
            if slot != source && slot.is_mob() {
                let neighbour = self.entities.mob(slot);
                if neighbour.type_id.name() == ZOMBIFIED
                    && !neighbour.no_ai
                    && neighbour.health > 0.0
                    && neighbour.goal_target == 0
                    && crate::entity::intersects(&bounds, &neighbour.bbox())
                {
                    self.start_zombified_anger(slot, player);
                }
            }
        }
    }
}

fn anger_expiry(now: i64, rng: &mut Rng) -> i64 {
    now.saturating_add(rng.between(400, 780))
}

fn alert_delay(rng: &mut Rng) -> u8 {
    rng.between(80, 120) as u8
}
