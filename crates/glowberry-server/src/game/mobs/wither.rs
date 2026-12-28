use super::*;
use crate::entity::mob::{block_at, vanilla::wither};
use crate::game::effects::Living;
use glowberry_protocol::packets::block::LevelEvent;

impl Game {
    pub(in crate::game) fn build_wither(&mut self, head: BlockPos) {
        use glowberry_nbt::Tag;
        let Some(pattern) =
            crate::block::wither::find(&self.world, head, crate::block::wither::Check::Complete)
        else {
            return;
        };
        let nbt = Compound::new()
            .with("Invul", wither::CHARGE)
            .with("Health", 100_f32)
            .with("Rotation", vec![Tag::Float(pattern.yaw), Tag::Float(0.)]);
        self.build_mob(wither::NAME, nbt, &pattern.parts, pattern.parts[5], 0.55);
    }

    pub(super) fn fly_wither(&mut self, slot: Slot) {
        let mob = self.entities.mob_mut(slot);
        if mob.health <= 0. || mob.no_ai {
            return;
        }
        mob.vel[1] *= 0.6;
        let charge = wither::remaining(mob);
        let tick = mob.ticks.wrapping_add(1);
        let (interval, amount) = if charge > 0 { (10, 10.) } else { (20, 1.) };
        if tick.is_multiple_of(interval) && mob.health < mob.max_health() {
            mob.health = (mob.health + amount).min(mob.max_health());
            mob.sync.dirty = true;
        }
        if charge > 0 {
            wither::set_charge(mob, charge - 1);
            if charge == 1 {
                let mut blast = crate::game::explosion::Explosion::mob(mob, 7.);
                blast.centre[1] += mob.ty.eye_height;
                let pos = block_at(mob.pos);
                let silent = mob.flags.silent();
                self.explode(blast);
                if !silent {
                    self.apply_effects([crate::block::Effect::Event {
                        except: None,
                        event: LevelEvent {
                            event: 1023,
                            pos,
                            data: 0,
                            global: true,
                        },
                    }]);
                }
            }
            return;
        }
        self.wither_attack(slot);
    }

    pub(crate) fn wither_rose(&mut self, pos: [f64; 3]) {
        let at = block_at(pos);
        let rose = glowberry_data::block::WITHER_ROSE;
        let planted = self
            .world
            .game_rules()
            .get_bool("minecraft:mob_griefing", true)
            && self.edit_blocks(|level| {
                level.block(at).data().is_air()
                    && (level.behaviour(rose).supported)(level, at, rose)
                    && level.set_block(at, rose, crate::block::flags::DEFAULT)
            });
        if !planted {
            self.mob_drop(pos, loot::farm_stack("wither_rose", 1));
        }
    }

    fn break_free(&mut self, at: BlockPos) {
        if !self
            .world
            .game_rules()
            .get_bool("minecraft:mob_griefing", true)
        {
            return;
        }
        for z in -1..=1 {
            for y in 0..4 {
                for x in -1..=1 {
                    let pos = at.offset([x, y, z]);
                    let state = self.world.block(pos);
                    if !state.data().is_air()
                        && !tags::block::WITHER_IMMUNE.contains(state.block().0)
                    {
                        self.demolish(pos);
                    }
                }
            }
        }
    }

    // The middle head follows the closest target. Each side draws independently,
    // so both can pick the same victim even in a crowd.
    fn pick_wither_target(&mut self, slot: Slot, side: bool) -> Option<Living> {
        let boss = self.entities.mob(slot);
        let range = if side { 20. } else { boss.follow_range() };
        let height = if side { 8. } else { range };
        let [x, y, z] = boss.pos;
        let area = Aabb {
            min: [x - range, y - height, z - range],
            max: [x + range, y + boss.ty.height + height, z + range],
        };
        let mut best = f64::INFINITY;
        let mut chosen = None;
        let mut count = 0;
        for victim in self.attackable_in(slot, &area) {
            let reach = match victim {
                Living::Player(i) => hostile::visible_range(&self.players[i], range, boss.type_id),
                Living::Mob(other)
                    if !tags::entity_type::WITHER_FRIENDS
                        .contains(self.entities.mob(other).type_id.0) =>
                {
                    range
                }
                _ => continue,
            };
            let distance = distance_squared(boss.pos, victim.position(self));
            if distance > reach * reach
                || distance >= best
                || !hostile::sees(boss, self.melee_target(victim).1, &self.world)
            {
                continue;
            }
            if side {
                count += 1;
                if self.rng.below(count) != 0 {
                    continue;
                }
            } else {
                best = distance;
            }
            chosen = Some(victim);
        }
        chosen
    }

    fn wither_attack(&mut self, slot: Slot) {
        use glowberry_anvil::Difficulty;
        use wither::Heads;

        let boss = self.entities.mob(slot);
        let mut heads = boss.data::<Heads>().unwrap().clone();
        let [x, y, z] = boss.pos;
        let range = boss.follow_range();
        let search = boss.goal_update();
        let idle_shots = matches!(
            self.world.difficulty(),
            Difficulty::Normal | Difficulty::Hard
        );
        for head in 0..3 {
            let side = head != 0;
            let delay = &mut heads.cooldown[head];
            *delay = delay.saturating_sub(1);
            if side && *delay > 0 {
                continue;
            }
            // An idle shot can coincide with acquiring a target or firing at it.
            if side && idle_shots {
                let idle = &mut heads.idle[head - 1];
                *idle += 1;
                if *idle == 17 {
                    *idle = 0;
                    let aim = [
                        x + self.rng.between_f64(-10., 10.),
                        y + self.rng.between_f64(-5., 5.),
                        z + self.rng.between_f64(-10., 10.),
                    ];
                    self.fire_skull(slot, head, aim, true);
                }
            }
            let id = &mut heads.targets[head];
            let boss = self.entities.mob(slot);
            let victim = (*id != 0)
                .then(|| self.living_by_id(*id))
                .flatten()
                .filter(|victim| {
                    let valid = match *victim {
                        Living::Player(i) => hostile::attackable(&self.players[i]),
                        Living::Mob(other) => {
                            let mob = self.entities.mob(other);
                            mob.health > 0. && !mob.flags.invulnerable()
                        }
                        Living::Stand(_) => false,
                    };
                    valid
                        && distance_squared(boss.pos, victim.position(self))
                            <= if side { 400. } else { range * range }
                });
            let Some(victim) = victim else {
                // A side head which lost its target waits for the next check to pick another.
                let look = if side { *id == 0 } else { search };
                *id = 0;
                if look && let Some(chosen) = self.pick_wither_target(slot, side) {
                    *id = chosen.id(self);
                }
                *delay = if side {
                    10 + self.rng.below(10) as u8
                } else {
                    40
                };
                continue;
            };
            let (target, eyes, _) = self.melee_target(victim);
            if !side {
                self.follow_wither_target(slot, target.feet);
            }
            if *delay != 0 {
                continue;
            }
            if !hostile::sees(self.entities.mob(slot), eyes, &self.world) {
                if side {
                    *id = 0;
                    *delay = 10 + self.rng.below(10) as u8;
                }
                continue;
            }
            *delay = if side {
                heads.idle[head - 1] = 0;
                40 + self.rng.below(20) as u8
            } else {
                40
            };
            let blue = !side && self.rng.next_f32() < 0.001;
            let mut aim = eyes;
            aim[1] = (target.feet[1] + eyes[1]) * 0.5;
            self.fire_skull(slot, head, aim, blue);
        }

        let boss = self.entities.mob_mut(slot);
        boss.sync.dirty |= heads.targets != boss.data::<Heads>().unwrap().targets;
        let breaking = heads.break_delay == 1;
        heads.break_delay = heads.break_delay.saturating_sub(1);
        *boss.data_mut::<Heads>().unwrap() = heads;
        if breaking {
            self.break_free(block_at([x, y, z]));
        }
    }

    fn follow_wither_target(&mut self, slot: Slot, feet: [f64; 3]) {
        let boss = self.entities.mob_mut(slot);
        let [x, y, z] = boss.pos;
        let dx = feet[0] - x;
        let dz = feet[2] - z;
        let distance = dx.hypot(dz);
        boss.yaw = (-dx).atan2(dz).to_degrees() as f32;
        boss.head_yaw = boss.yaw;
        let height = if boss.health > boss.max_health() * 0.5 {
            5.
        } else {
            0.
        };
        if y < feet[1] + height {
            boss.vel[1] = 0.3 + boss.vel[1].max(0.) * 0.4;
        }
        if distance > 3. {
            boss.vel[0] += (dx / distance * 0.5 - boss.vel[0]) * 0.6;
            boss.vel[2] += (dz / distance * 0.5 - boss.vel[2]) * 0.6;
        }
    }

    fn fire_skull(&mut self, slot: Slot, head: usize, aim: [f64; 3], blue: bool) {
        use crate::entity::fireball::Blast;
        let boss = self.entities.mob(slot);
        let owner = (boss.id, boss.uuid.as_u128());
        let [x, y, z] = boss.pos;
        let (sin, cos) = f64::from(boss.yaw).to_radians().sin_cos();
        let offset = [0., -1.3, 1.3][head];
        let pos = [
            x + cos * offset,
            y + if head == 0 { 3. } else { 2.2 },
            z + sin * offset,
        ];
        if !boss.flags.silent() {
            self.broadcast(&LevelEvent {
                event: 1024,
                pos: block_at([x, y, z]),
                data: 0,
                global: false,
            });
        }
        self.launch_fireball(
            owner,
            pos,
            std::array::from_fn(|i| aim[i] - pos[i]),
            Some(Blast::Skull { blue }),
        );
    }
}

#[cfg(test)]
mod tests;
