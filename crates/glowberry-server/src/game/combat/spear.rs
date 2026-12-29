//! A stab clips the segment between the minimum and maximum reach. Holding
//! use repeats the same sweep, with a separate contact timer per victim.
use super::super::ray::Ray;
use super::*;
enum Thrust {
    Jab(weapon::Jab, f32),
    Charge(weapon::Kinetic, u32),
}

impl Game {
    pub(in crate::game) fn jab(&mut self, index: usize) {
        let player = &mut self.players[index];
        let Some(jab) = weapon::jab(player.inventory.main_hand()) else {
            return;
        };
        player.update_attack_item(self.ticks);
        if !player.can_attack() || !player.ready_to_attack(self.ticks) {
            return;
        }
        let charge = player.charge(self.ticks);
        player.last_attack = Some(self.ticks);
        let weapon = player.inventory.main_hand().clone();
        let sound = jab.sound;
        self.spear_attack(index, &weapon, Hand::Main, Thrust::Jab(jab, charge));
        self.lunge(index, &weapon);
        if let Some(sound) = sound {
            self.combat_sound_except(index, sound);
        }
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
        let Some(kinetic) = weapon::kinetic(&draw.stack) else {
            return;
        };
        let elapsed = self.ticks.saturating_sub(draw.start);
        let Some(active) = elapsed.checked_sub(u64::from(kinetic.delay) + 1) else {
            return;
        };
        if ![&kinetic.damage, &kinetic.push, &kinetic.eject]
            .into_iter()
            .flatten()
            .any(|gate| active <= u64::from(gate.last))
        {
            draw.contacts = None;
            return;
        }
        let hand = draw.hand;
        let stack = draw.stack.clone();
        self.spear_attack(index, &stack, hand, Thrust::Charge(kinetic, active as u32));
    }

    fn spear_attack(&mut self, index: usize, weapon: &ItemStack, hand: Hand, thrust: Thrust) {
        let player = &self.players[index];
        let kind = weapon::damage_kind(weapon, DamageKind::PlayerAttack);
        let range =
            weapon::range(weapon, player.game_mode == GameMode::Creative).unwrap_or_else(|| {
                weapon::Range {
                    min: 0.,
                    max: player.entity_reach() - 3.,
                    margin: 0.3,
                    mob_factor: 1.,
                }
            });
        let origin = player.actor().eye_position();
        let [x, z] = player.forward();
        let (sin, cos) = f64::from(player.pitch).to_radians().sin_cos();
        let look = [x * cos, -sin, z * cos];
        let reach = range.max;
        let at = |distance: f64| std::array::from_fn(|i| origin[i] + look[i] * distance);
        let start = at(range.min);
        let end = at(reach);
        let ray = Ray::between(origin, end);
        let stop = ray
            .collision(&self.world)
            .map_or(reach, |(_, time)| time * reach);
        if stop < range.min {
            return;
        }
        let ray = Ray::between(start, at(stop));
        let area = inflate(
            Aabb {
                min: std::array::from_fn(|i| start[i].min(end[i])),
                max: std::array::from_fn(|i| start[i].max(end[i])),
            },
            [range.margin; 3],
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
            let bounds = inflate(target.bounds(self), [range.margin; 3]);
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
        // A charge wears the raised stack, but the hit credits the main hand.
        let main = (hand == Hand::Off).then(|| self.players[index].inventory.main_hand().clone());
        let mut contact = 0;
        for victim in hits {
            let id = victim.id(self);
            let (damage, push, eject) = match &thrust {
                Thrust::Charge(kinetic, tick) => {
                    let tick = *tick;
                    let relative = forward - speed(self.combat_velocity(victim));
                    let allows = |gate: &Option<weapon::Condition>| {
                        gate.as_ref()
                            .is_some_and(|g| g.allows(tick, forward, relative))
                    };
                    let damage = if allows(&kinetic.damage) {
                        (relative * f64::from(kinetic.multiplier)).floor() as f32 + 1.
                    } else {
                        0.
                    };
                    let push = allows(&kinetic.push);
                    let eject = allows(&kinetic.eject);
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
                    contacts.push((id, tick.saturating_add(kinetic.cooldown)));
                    if damage == 0. && !push && !eject {
                        continue;
                    }
                    (damage, push, eject)
                }
                Thrust::Jab(jab, charge) => (
                    scaled_damage(attack_damage(&self.players[index], weapon), *charge, false),
                    jab.push,
                    jab.eject,
                ),
            };
            let context = victim.melee_context(self);
            let health = victim.health(self);
            let landed = if damage > 0.0 {
                let damage =
                    enchantments::modify(weapon, MAIN, ValueKind::Damage, damage, context, None);
                self.melee_hit(
                    index,
                    victim,
                    0,
                    kind,
                    damage,
                    if push {
                        Knockback::Direct(0.4)
                    } else {
                        Knockback::None
                    },
                    main.as_ref().unwrap_or(weapon),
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
                    self.after_attack(index, victim, true, weapon, health, hand);
                } else {
                    self.damage_held_item(
                        index,
                        hand == Hand::Off,
                        u16::from(weapon.item().melee().durability),
                    );
                }
                let p = &mut self.players[index];
                let held = p.inventory.slot(super::super::bows::hand_slot(p, hand));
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
            if matches!(thrust, Thrust::Charge(..)) {
                self.broadcast_in(
                    self.dimension(),
                    &play::EntityEvent {
                        entity_id: p.entity_id,
                        event: 2,
                    },
                );
            } else if let Thrust::Jab(jab, _) = thrust
                && let Some(sound) = jab.hit_sound
            {
                self.entity_sound_from(sound, p.position, 1., 1., 7);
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
