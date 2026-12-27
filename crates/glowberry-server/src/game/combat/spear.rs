//! A stab clips the segment between the minimum and maximum reach. Holding
//! use repeats the same sweep, with a separate contact timer per victim.
use super::super::ray::Ray;
use super::*;
use glowberry_data::Spear;

impl Game {
    pub(in crate::game) fn jab(&mut self, index: usize) {
        let player = &mut self.players[index];
        let Some(spear) = player.inventory.main_hand().item().spear() else {
            return;
        };
        player.update_attack_item(self.ticks);
        if !player.can_attack() || player.charge(self.ticks) < 1.0 {
            return;
        }
        player.last_attack = Some(self.ticks);
        let weapon = player.inventory.main_hand().clone();
        self.spear_attack(index, spear, None);
        self.lunge(index, &weapon);
        self.combat_sound_except(index, spear.jab_sound);
        self.swing(index, Hand::Main);
    }

    fn lunge(&mut self, index: usize, weapon: &ItemStack) {
        for (level, effect) in enchantments::effects(weapon, MAIN) {
            let Action::Lunge {
                amounts,
                sounds,
                playback,
            } = effect.action
            else {
                continue;
            };
            let [wear, exhaustion, impulse] = *amounts;
            let context = Living::Player(index).enchantment_context(self);
            if !context.matches(effect.condition, level, &mut Some(&mut self.rng)) {
                continue;
            }
            let player = &mut self.players[index];
            let [x, z] = player.forward();
            let force = f64::from(impulse.value(level).clamp(-256., 256.))
                * f64::from(player.pitch).to_radians().cos();
            player.add_exhaustion(exhaustion.value(level));
            player.add_motion([x * force, 0., z * force]);
            let pos = player.position;
            self.damage_held_item(index, false, wear.value(level) as u16);
            let [volume, pitch] = playback.map(|p| p.sample(|| self.rng.next_f32()));
            self.entity_sound_from(
                enchantments::level_sound(sounds, level),
                pos,
                volume,
                pitch,
                7,
            );
        }
    }

    pub(in crate::game) fn tick_spear(&mut self, index: usize) {
        let player = &mut self.players[index];
        if !player.can_attack() {
            return;
        }
        let Some(draw) = &mut player.draw else { return };
        if draw.action != super::super::bows::UseAction::Spear {
            return;
        }
        let Some(spear) = draw.stack.item().spear() else {
            return;
        };
        let elapsed = self.ticks.saturating_sub(draw.start);
        if elapsed > u64::from(spear.delay) {
            let active = elapsed - u64::from(spear.delay) - 1;
            if active <= u64::from(spear.damage.0.max(spear.knockback.0).max(spear.dismount.0)) {
                self.spear_attack(index, spear, Some(active as u16));
            } else {
                // The player can keep holding use long after the charge ends.
                draw.contacts = None;
            }
        }
    }

    pub(super) fn spear_attack(&mut self, index: usize, spear: &Spear, active: Option<u16>) {
        let player = &self.players[index];
        let weapon = player.inventory.main_hand().clone();
        let base = attack_damage(player, &weapon);
        let origin = player.actor().eye_position();
        let [x, z] = player.forward();
        let (sin, cos) = f64::from(player.pitch).to_radians().sin_cos();
        let look = [x * cos, -sin, z * cos];
        let reach = if player.game_mode == GameMode::Creative {
            spear.creative
        } else {
            spear.max
        };
        let at = |distance: f64| std::array::from_fn(|i| origin[i] + look[i] * distance);
        let start = at(spear.min);
        let end = at(reach);
        let ray = Ray::between(origin, end);
        let stop = ray
            .collision(&self.world)
            .map_or(reach, |(_, time)| time * reach);
        if stop < spear.min {
            return;
        }
        let ray = Ray::between(start, at(stop));
        let area = inflate(
            Aabb {
                min: std::array::from_fn(|i| start[i].min(end[i])),
                max: std::array::from_fn(|i| start[i].max(end[i])),
            },
            [spear.margin; 3],
        );
        let mut hits = self.nearby(index, area);
        let vehicle = player.controls.vehicle;
        hits.retain(|target| {
            if vehicle == target.id(self) {
                return false;
            }
            if let Living::Mob(slot) = *target
                && player.game_mode != GameMode::Creative
                && self.entities.mob(slot).flags.invulnerable()
            {
                return false;
            }
            let bounds = inflate(target.bounds(self), [spear.margin; 3]);
            if !ray.intersects(&bounds) {
                return false;
            }
            if let Living::Player(i) = *target
                && !self.pvp_allowed(player, &self.players[i])
            {
                return false;
            }
            true
        });
        hits.sort_by(|a, b| {
            distance_squared(origin, a.position(self))
                .total_cmp(&distance_squared(origin, b.position(self)))
        });
        let speed =
            |velocity: [f64; 3]| look.iter().zip(velocity).map(|(d, v)| d * v).sum::<f64>() * 20.0;
        let forward = speed(self.combat_velocity(Living::Player(index)));
        let mut contact = 0;
        for victim in hits {
            let id = victim.id(self);
            let (damage, push, eject) = if let Some(tick) = active {
                let relative = forward - speed(self.combat_velocity(victim));
                let allows = |(limit, min): (u16, f64), value: f64| tick <= limit && value >= min;
                let damage = if allows(spear.damage, relative) {
                    (relative as f32 * spear.multiplier).ceil()
                } else {
                    0.0
                };
                let push = allows(spear.knockback, forward);
                let eject = allows(spear.dismount, forward);
                // Contact starts the timer even if the attacker is still
                // too slow to inflict damage or knock the target back.
                let Some(draw) = &mut self.players[index].draw else {
                    break;
                };
                let contacts = draw.contacts.get_or_insert_with(Default::default);
                contacts.retain(|(_, ready)| *ready > tick);
                if contacts.iter().any(|&(previous, _)| previous == id) {
                    continue;
                }
                contacts.push((id, tick.saturating_add(spear.contact_cooldown)));
                if damage == 0. && !push && !eject {
                    continue;
                }
                (damage, push, eject)
            } else {
                (base, true, false)
            };
            let context = victim.melee_context(self);
            let health = victim.health(self);
            let landed = if damage > 0.0 {
                let damage =
                    enchantments::modify(&weapon, MAIN, ValueKind::Damage, damage, context, None);
                self.melee_hit(
                    index,
                    victim,
                    0,
                    DamageKind::Spear,
                    damage,
                    if push { 0.4 } else { 0. },
                    &weapon,
                )
            } else {
                false
            };
            // Only a damaging hit requests a player velocity update.
            // Mobs simulate the impulse on the server even for a glancing hit.
            if !landed
                && push
                && let Living::Mob(slot) = victim
            {
                let player = &self.players[index];
                let blow = Blow {
                    source: HitSource {
                        direction: Some([x, z]),
                        ..HitSource::melee(Some((player.entity_id, player.position)))
                    },
                    damage,
                    extra: 0.,
                };
                let strength = 0.4 * victim.resistance_scale(self);
                if strength > 0. && !self.launch_mob(slot, &blow) {
                    self.entities
                        .mob_mut(slot)
                        .knockback([x, z], strength, &mut self.rng);
                }
            }
            if eject {
                match victim {
                    Living::Player(i) => self.dismount(i),
                    Living::Mob(_) | Living::Stand(_) => self.unseat(id),
                }
            }
            if landed || push || eject {
                contact += 1;
                if landed {
                    self.after_attack(index, victim, true, &weapon, health);
                } else {
                    self.damage_held_item(
                        index,
                        false,
                        u16::from(weapon.item().melee().durability),
                    );
                }
                let p = &mut self.players[index];
                let held = p.inventory.main_hand();
                if held.is_empty() {
                    self.cancel_bow(index);
                    break;
                }
                if let Some(draw) = &mut p.draw
                    && draw.stack.item() == held.item()
                {
                    draw.stack = held.clone();
                }
            }
        }
        if contact > 0 {
            self.trigger(
                index,
                "minecraft:spear_mobs",
                crate::game::advancements::Event {
                    count: Some(contact),
                    ..Default::default()
                },
            );
            let p = &self.players[index];
            if active.is_some() {
                self.broadcast_in(
                    self.dimension(),
                    &play::EntityEvent {
                        entity_id: p.entity_id,
                        event: 2,
                    },
                );
            } else {
                self.entity_sound_from(spear.hit_sound, p.position, 1., 1., 7);
            }
        }
    }

    fn combat_velocity(&self, target: Living) -> [f64; 3] {
        // A rolling cube or a pig moving either way takes the same
        // charge. A player contributes their reported motion.
        match target {
            Living::Player(index) => self.players[index].known_movement,
            Living::Mob(_) => [0.; 3],
            Living::Stand(slot) => self.entities.stand(slot).vel,
        }
    }
}
