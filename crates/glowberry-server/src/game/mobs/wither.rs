use super::*;
use crate::entity::mob::{block_at, vanilla::wither};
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
                    self.broadcast(&LevelEvent {
                        event: 1023,
                        pos,
                        data: 0,
                        global: true,
                    });
                }
            }
            return;
        }
        self.wither_attack(slot, tick);
    }

    fn wither_targets(&self, slot: Slot) -> [i32; 3] {
        let boss = self.entities.mob(slot);
        let range = boss.follow_range();
        let mut nearest = [(f64::INFINITY, 0); 3];
        let mut consider = |id, pos, eye, limit: f64| {
            let distance = distance_squared(boss.pos, pos);
            if distance >= limit * limit
                || distance >= nearest[2].0
                || !hostile::sees(boss, eye, &self.world)
            {
                return;
            }
            nearest[2] = (distance, id);
            nearest.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
        };
        for player in self.players.iter().filter(|p| hostile::attackable(p)) {
            consider(
                player.entity_id,
                player.position,
                player.actor().eye_position(),
                hostile::visible_range(player, range, None),
            );
        }
        self.entities.visit_sections(
            &Aabb {
                min: boss.pos.map(|v| v - range),
                max: boss.pos.map(|v| v + range),
            },
            |other| {
                if other.is_mob() {
                    let mob = self.entities.mob(other);
                    if mob.health > 0. && !tags::entity_type::WITHER_FRIENDS.contains(mob.type_id.0)
                    {
                        consider(mob.id, mob.pos, hostile::mob_eyes(mob), range);
                    }
                }
            },
        );
        let mut ids = nearest.map(|(_, id)| id);
        for side in 1..=2 {
            if nearest[side].0 > 400. {
                ids[side] = if nearest[0].0 <= 400. { ids[0] } else { 0 };
            }
        }
        ids
    }

    fn wither_attack(&mut self, slot: Slot, tick: u32) {
        use glowberry_anvil::Difficulty;
        use wither::Heads;
        if tick % 10 == 1 {
            let targets = self.wither_targets(slot);
            let boss = self.entities.mob_mut(slot);
            let heads = boss.data_mut::<Heads>().unwrap();
            if heads.targets != targets {
                for (head, &target) in targets.iter().enumerate() {
                    if target != 0 && heads.targets[head] == 0 {
                        heads.cooldown[head] = if head == 0 {
                            42
                        } else {
                            12 + self.rng.below(10) as u8
                        };
                    }
                }
                heads.targets = targets;
                boss.sync.dirty = true;
            }
        }
        let boss = self.entities.mob_mut(slot);
        let idle_shots = matches!(
            self.world.difficulty(),
            Difficulty::Normal | Difficulty::Hard
        );
        let [x, y, z] = boss.pos;
        let heads = boss.data_mut::<Heads>().unwrap();
        for ticks in &mut heads.cooldown {
            *ticks = ticks.saturating_sub(1);
        }
        for (head, id) in heads.targets.into_iter().enumerate() {
            if id == 0 {
                if head != 0
                    && idle_shots
                    && self
                        .entities
                        .mob_mut(slot)
                        .data_mut::<Heads>()
                        .unwrap()
                        .idle_shot(head, &mut self.rng)
                {
                    let aim = [
                        x + self.rng.between_f64(-10., 10.),
                        y + self.rng.between_f64(-5., 5.),
                        z + self.rng.between_f64(-10., 10.),
                    ];
                    self.fire_skull(slot, head, aim, true);
                }
                continue;
            }
            let aim = if let Some(p) = self
                .players
                .iter()
                .find(|p| p.entity_id == id && hostile::attackable(p))
            {
                p.actor().eye_position()
            } else if let Some(other) = self
                .entities
                .by_id(id)
                .filter(|s| s.is_mob() && self.entities.mob(*s).health > 0.)
            {
                hostile::mob_eyes(self.entities.mob(other))
            } else {
                continue;
            };
            let boss = self.entities.mob_mut(slot);
            let dx = aim[0] - x;
            let dz = aim[2] - z;
            let distance = dx.hypot(dz);
            if head == 0 {
                boss.yaw = (-dx).atan2(dz).to_degrees() as f32;
                boss.head_yaw = boss.yaw;
                let height = if boss.health > boss.max_health() * 0.5 {
                    3.5
                } else {
                    -1.5
                };
                if y < aim[1] + height {
                    boss.vel[1] = 0.3 + boss.vel[1].max(0.) * 0.4;
                }
                if distance > 3. {
                    boss.vel[0] += (dx / distance * 0.5 - boss.vel[0]) * 0.6;
                    boss.vel[2] += (dz / distance * 0.5 - boss.vel[2]) * 0.6;
                }
            }
            if distance > 20.
                || boss.data::<Heads>().unwrap().cooldown[head] > 0
                || !hostile::sees(boss, aim, &self.world)
            {
                continue;
            }
            boss.data_mut::<Heads>().unwrap().cooldown[head] = if head == 0 {
                40
            } else {
                40 + self.rng.below(20) as u8
            };
            let blue = head == 0 && self.rng.next_f32() < 0.001;
            if head != 0 {
                boss.data_mut::<Heads>().unwrap().idle[head - 1] = 0;
            }
            self.fire_skull(slot, head, aim, blue);
        }
    }

    fn fire_skull(&mut self, slot: Slot, head: usize, aim: [f64; 3], blue: bool) {
        use crate::entity::fireball::Blast;
        let boss = self.entities.mob(slot);
        let owner = (boss.id, boss.uuid.as_u128());
        let [x, y, z] = boss.pos;
        let (sin, cos) = f64::from(boss.yaw).to_radians().sin_cos();
        let offset = [0., 1.3, -1.3][head];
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
mod tests {
    use super::super::village::tests::{reload, setup};
    use super::*;
    use crate::block::{BlockWorld, flags};
    use glowberry_anvil::Difficulty;
    use glowberry_data::block;

    #[test]
    fn skulls_at_the_world_floor_can_complete_a_wither() {
        let (_dir, mut game) = setup();
        let floor = game.world.min_y();
        for (z, dy, dz) in [(4, 0, 1), (10, 1, 0)] {
            let at = |x, row| BlockPos::new(x, floor + row * dy, z + row * dz);
            for x in 7..=9 {
                game.world.set_block(at(x, 0), block::WITHER_SKELETON_SKULL);
                game.world.set_block(at(x, 1), block::SOUL_SAND);
                game.world
                    .set_block(at(x, 2), if x == 8 { block::SOUL_SOIL } else { block::AIR });
            }
            let before = game.entities.len();
            game.build_wither(at(9, 0));
            assert_eq!(game.entities.len(), before + 1);
        }
    }

    #[test]
    fn wither_matches_vanilla() {
        let Ok(file) = std::env::var("GLOWBERRY_WITHER_TRACE") else {
            return;
        };

        let (_dir, mut game) = setup();
        let mut boss = None;
        let mut samples = 0;
        let mut speeds = Vec::new();
        for line in std::fs::read_to_string(file).unwrap().lines() {
            let row = line.split_whitespace().collect::<Vec<_>>();
            match row.as_slice() {
                ["build", plot, count] => {
                    game.world.set_difficulty(if *plot == "peaceful" {
                        Difficulty::Peaceful
                    } else {
                        Difficulty::Normal
                    });
                    for x in 6..=10 {
                        for z in 6..=10 {
                            for y in 80..=82 {
                                game.world.set_block(BlockPos::new(x, y, z), block::AIR);
                            }
                        }
                    }
                    game.world.set_block(BlockPos::new(8, 79, 8), block::STONE);
                    let at = |side, height| match *plot {
                        "flat" => BlockPos::new(8 + side, 81, 8 + height),
                        "flat_z" => BlockPos::new(8 + height, 81, 8 + side),
                        "vertical_x" => BlockPos::new(8 + height, 81 + side, 8),
                        "vertical" => BlockPos::new(8, 81 + side, 8 + height),
                        "inverted" => BlockPos::new(8 + side, 81 - height, 8),
                        "z" => BlockPos::new(8, 81 + height, 8 + side),
                        _ => BlockPos::new(8 + side, 81 + height, 8),
                    };
                    game.world.set_block(at(0, -1), block::SOUL_SOIL);
                    if *plot == "blocked" {
                        game.world.set_block(at(-1, -1), block::STONE);
                    }
                    let before = game.entities.len();
                    for i in -1..=1 {
                        game.world.set_block(at(i, 0), block::SOUL_SAND);
                        if i == 0 && *plot == "missing" {
                            continue;
                        }
                        let mut level =
                            BlockWorld::new(&mut game.world, &game.rules, &mut game.changes);
                        let skull = if *plot == "wall" && i != 1 {
                            block::WITHER_SKELETON_WALL_SKULL
                        } else {
                            block::WITHER_SKELETON_SKULL
                        };
                        let pos = at(i, 1);
                        level.set_block(pos, skull, flags::DEFAULT);
                        if i == 1 {
                            (level.behaviour(skull).after_place)(&mut level, pos, skull);
                        }
                        let effects = level.effects;
                        game.apply_effects(effects);
                    }
                    assert_eq!(
                        game.entities.len() - before,
                        count.parse::<usize>().unwrap(),
                        "{line}"
                    );
                    boss = (*count == "1").then(|| game.entities.at(before));
                }
                ["spawn", x, y, z, yaw, hp] => {
                    let mob = game.entities.mob(boss.unwrap());
                    assert_eq!(mob.type_id.name(), wither::NAME);
                    assert_eq!(mob.pos, [x, y, z].map(|v| v.parse::<f64>().unwrap()));
                    assert_eq!(mob.yaw, yaw.parse::<f32>().unwrap());
                    assert_eq!(mob.health, hp.parse::<f32>().unwrap());
                }
                ["charge", tick, left, hp, y] => {
                    let slot = boss.unwrap();
                    let t = tick.parse::<u32>().unwrap();
                    // Restart after a healing tick. Entity age starts again on load.
                    if t == 101 {
                        reload(&mut game, slot);
                    }
                    if t > 0 {
                        game.tick_mob(slot, 0);
                    }
                    let mob = game.entities.mob(slot);
                    assert_eq!(
                        wither::remaining(mob),
                        left.parse::<i32>().unwrap(),
                        "{line}"
                    );
                    assert_eq!(mob.health, hp.parse::<f32>().unwrap(), "{line}");
                    if t < 220 {
                        assert!(
                            (mob.pos[1] - y.parse::<f64>().unwrap()).abs() < 0.00051,
                            "{line} {:?}",
                            mob.pos
                        );
                    }
                    samples += 1;
                }
                ["phase", tick, hp] => {
                    let slot = boss.unwrap();
                    if *tick == "240" {
                        game.entities.mob_mut(slot).health = 149.;
                        reload(&mut game, slot);
                        assert!(!game.damage_mob(slot, 8., "minecraft:arrow", None, 0, false));
                    } else {
                        game.tick_mob(slot, 0);
                    }
                    assert_eq!(
                        game.entities.mob(slot).health,
                        hp.parse::<f32>().unwrap(),
                        "{line}"
                    );
                }
                ["shot", _, x, _, _, speed] => {
                    speeds.push((x.parse::<f64>().unwrap(), speed.parse::<f64>().unwrap()));
                }
                ["star", count, age] => {
                    let slot = boss.unwrap();
                    assert!(game.damage_mob(slot, 1000., "minecraft:generic_kill", None, 0, true));
                    let stars = (0..game.entities.len())
                        .map(|i| game.entities.at(i))
                        .filter(|s| s.pool() == ITEMS)
                        .map(|s| game.entities.item(s))
                        .filter(|s| s.stack.item().name() == "minecraft:nether_star")
                        .map(|s| {
                            assert_eq!(s.age, age.parse::<i16>().unwrap());
                            s.stack.count()
                        })
                        .sum::<i32>();
                    assert_eq!(stars, count.parse::<i32>().unwrap());
                }
                ["idle", difficulty, black, blue] => {
                    let (_dir, mut game) = setup();
                    game.world.set_difficulty(match *difficulty {
                        "easy" => Difficulty::Easy,
                        "normal" => Difficulty::Normal,
                        "hard" => Difficulty::Hard,
                        _ => unreachable!(),
                    });
                    let slot = game
                        .summon(wither::NAME, [8.5, 200., 8.5], Compound::new())
                        .unwrap();
                    for _ in 0..4000 {
                        game.tick_mob(slot, 0);
                    }
                    let mut counts = [0usize; 2];
                    for i in 0..game.entities.len() {
                        let shot = game.entities.at(i);
                        if shot.pool() == LARGE_FIREBALLS {
                            let Some(crate::entity::fireball::Blast::Skull { blue }) =
                                game.entities.fireball(shot).blast
                            else {
                                panic!("expected skull")
                            };
                            counts[usize::from(blue)] += 1;
                        }
                    }
                    assert_eq!(counts[0], black.parse::<usize>().unwrap());
                    let expected = blue.parse::<usize>().unwrap();
                    assert!(
                        counts[1].abs_diff(expected) <= expected / 5,
                        "{line}: {counts:?}"
                    );
                }
                ["hit", difficulty, health, duration, level] => {
                    let (_dir, mut game) = setup();
                    game.world.set_difficulty(match *difficulty {
                        "easy" => Difficulty::Easy,
                        "normal" => Difficulty::Normal,
                        "hard" => Difficulty::Hard,
                        _ => unreachable!(),
                    });
                    let pig = game
                        .summon("minecraft:pig", [8.5, 100., 8.5], Compound::new())
                        .unwrap();
                    let boss = game
                        .summon(wither::NAME, [4.5, 100., 8.5], Compound::new())
                        .unwrap();
                    let owner = game.entities.mob(boss);
                    let shot = game.launch_fireball(
                        (owner.id, owner.uuid.as_u128()),
                        [7.5, 100.4, 8.5],
                        [1., 0., 0.],
                        Some(crate::entity::fireball::Blast::Skull { blue: false }),
                    );
                    game.entities.fireball_mut(shot).velocity[0] = 1.;
                    game.tick_fireball(shot);
                    let pig = game.entities.mob(pig);
                    assert_eq!(format!("{:.1}", pig.health), *health, "{line}");
                    assert_eq!(
                        pig.effects.level("minecraft:wither"),
                        level.parse::<u16>().unwrap()
                    );
                    assert_eq!(
                        pig.effects.iter().next().map_or(0, |e| e.duration),
                        duration.parse::<i32>().unwrap()
                    );
                }
                ["arrow", hp, hurt] => {
                    let slot = game
                        .summon(
                            wither::NAME,
                            [8.5, 100., 8.5],
                            Compound::new().with("Health", hp.parse::<f32>().unwrap()),
                        )
                        .unwrap();
                    assert_eq!(
                        game.damage_mob(slot, 8., "minecraft:arrow", None, 0, false),
                        *hurt == "true"
                    );
                }
                _ => panic!("{line}"),
            }
        }
        assert_eq!(samples, 221);
        // Let the heads aim at one live target. Compare launch speeds and
        // lateral offsets independently of the random side head cooldowns.
        let (_dir, mut game) = setup();
        let boss = game
            .summon(wither::NAME, [8.5, 100., 4.5], Compound::new())
            .unwrap();
        game.summon("minecraft:pig", [8.5, 100., 12.5], Compound::new())
            .unwrap();
        for _ in 0..45 {
            game.tick_mob(boss, 0);
        }
        let shots: Vec<_> = (0..game.entities.len())
            .map(|i| game.entities.at(i))
            .filter(|s| s.pool() == LARGE_FIREBALLS)
            .map(|s| game.entities.fireball(s))
            .collect();
        assert_eq!(shots.len(), 3);
        for shot in shots {
            let velocity = shot.velocity.into_iter().map(|v| v * v).sum::<f64>().sqrt();
            assert!(
                speeds
                    .iter()
                    .any(|(x, speed)| (shot.pos[0] - 8.5 - x).abs() < 0.01
                        && (velocity - speed).abs() < 0.001)
            );
        }
    }
}
