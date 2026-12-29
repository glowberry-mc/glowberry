use super::{
    Game, GameMode, Pursuit, Slot, StaticRegistry, Target, distance_squared, encode,
    hostile::attackable, nether::item_has_tag, play,
};
use crate::{
    block::{DirectionExt, relative},
    block_entity::BlockEntityData,
    entity::{
        mob::{
            hostile::Hostile,
            vanilla::{bee, creaking},
        },
        saved::{read_uuid, uuid_words},
    },
    game::{advancements::Victim, effects::Living, ray::Ray},
    world::{World, chunk::ChunkPos},
};
use glowberry_anvil::Difficulty;
use glowberry_data::{
    block,
    property::{AXIS, CREAKING_HEART_STATE, Direction, HeartActivity, NATURAL},
    tags,
};
use glowberry_nbt::Compound;
use glowberry_protocol::packets::block::{BlockPos, DIRECTIONS_3D};

fn night(world: &World) -> bool {
    !world.dimension().has_fixed_time() && crate::block::night_active(world.day_time())
}

fn linked(world: &World, pos: BlockPos) -> Option<u128> {
    let BlockEntityData::Unmodelled(nbt) = &world.block_entity(pos)?.data else {
        return None;
    };
    read_uuid(nbt, "creaking")
}

fn centred(pos: BlockPos) -> [f64; 3] {
    [pos.x as f64 + 0.5, pos.y as f64 + 0.5, pos.z as f64 + 0.5]
}

impl Game {
    pub(in crate::game) fn tick_hearts(&mut self) {
        for i in 0..self.world.hearts.len() {
            let pos = self.world.hearts[i].pos;
            if self.world.hearts[i].wait > 0 && self.world.block_entity(pos).is_none() {
                self.world.hearts[i].wait -= 1;
                continue;
            }
            let link = linked(&self.world, pos);
            let tree = link.and_then(|uuid| self.bound_creaking(pos, uuid));
            let distance = tree.map(|slot| {
                distance_squared(
                    self.entities.mob(slot).pos,
                    [pos.x as f64 + 0.5, pos.y as f64, pos.z as f64 + 0.5],
                )
                .sqrt()
            });
            let signal = distance.map_or(0, |d| 15 - (d.min(32.) * 15. / 32.) as u8);
            let heart = &mut self.world.hearts[i];
            if heart.signal != signal {
                heart.signal = signal;
                self.world.container_changes.push(pos);
            }
            heart.missing = if link.is_some() && tree.is_none() {
                heart.missing + 1
            } else {
                0
            };
            let missing = heart.missing == 30;
            let wait = heart.wait;
            heart.wait = wait.saturating_sub(1);
            let pulse = heart.pulse;
            heart.pulse = pulse.saturating_sub(1);
            if let Some(slot) = tree
                && pulse > 0
            {
                let mut at = self.entities.mob(slot).pos;
                if pulse > 50 {
                    self.heart_trails(pos, at, false);
                }
                if pulse.is_multiple_of(10) {
                    let fraction = f64::from(pulse) / 100.;
                    at[1] += 1.35;
                    let origin = centred(pos);
                    let point =
                        std::array::from_fn(|a| origin[a] + 0.8 * fraction * (at[a] - origin[a]));
                    self.entity_sound(
                        "minecraft:block.creaking_heart.hurt",
                        point,
                        0.5 + 0.5 * fraction as f32,
                        1.,
                    );
                }
            }
            if missing {
                self.world.remove_block_entity(pos);
                self.world.hearts[i].missing = 0;
                continue;
            }
            if wait != 0 {
                continue;
            }
            self.world.hearts[i].wait = self.rng.between(21, 25) as u8;
            if let (Some(slot), Some(distance)) = (tree, distance)
                && (!night(&self.world)
                    || self.world.difficulty() == Difficulty::Peaceful
                    || distance > 34.
                    || self.entities.mob(slot).health <= 0.)
            {
                self.crumble(slot);
                self.world.remove_block_entity(pos);
                self.world.hearts[i].signal = 0;
                self.world.hearts[i].pulse = 0;
                self.world.container_changes.push(pos);
                if distance > 34. && night(&self.world) {
                    continue;
                }
            }
            self.tick_heart(pos);
        }
    }

    fn bound_creaking(&self, pos: BlockPos, uuid: u128) -> Option<Slot> {
        let ty = self
            .world
            .mob_registry()
            .get(glowberry_data::EntityTypeId::from_name(creaking::NAME)?)?;
        self.entities.of_type(ty).find_map(|(slot, mob)| {
            (mob.uuid.as_u128() == uuid && creaking::home(mob) == Some(pos) && mob.death_ticks < 20)
                .then_some(slot)
        })
    }

    pub(super) fn tick_heart(&mut self, pos: BlockPos) {
        let state = self.world.block(pos);
        let rooted = DIRECTIONS_3D
            .into_iter()
            .filter(|d| Some(d.axis()) == state.get(AXIS))
            .all(|d| {
                let log = self.world.block(relative(pos, d));
                tags::block::PALE_OAK_LOGS.contains(log.block().0)
                    && log.get(AXIS) == state.get(AXIS)
            });
        let link = linked(&self.world, pos);
        let activity = if !rooted && link.is_none() {
            HeartActivity::Uprooted
        } else if night(&self.world) {
            HeartActivity::Awake
        } else {
            HeartActivity::Dormant
        };
        if state.get(CREAKING_HEART_STATE) != Some(activity) {
            self.encounter_block(pos, state.with(CREAKING_HEART_STATE, activity).unwrap());
        }
        if link.is_some()
            || activity != HeartActivity::Awake
            || self.world.difficulty() == Difficulty::Peaceful
            || !self
                .world
                .game_rules()
                .get_bool("minecraft:spawn_mobs", true)
            || !self
                .world
                .game_rules()
                .get_bool("minecraft:spawn_monsters", true)
            || !self.players.iter().any(|p| {
                p.game_mode != GameMode::Spectator
                    && distance_squared(p.position, centred(pos)) < 32. * 32.
            })
        {
            return;
        }
        for _ in 0..5 {
            let x = pos.x + self.rng.between(-16, 16) as i32;
            let z = pos.z + self.rng.between(-16, 16) as i32;
            if !self.world.has_entity_chunk(ChunkPos {
                x: x >> 4,
                z: z >> 4,
            }) {
                continue;
            }
            for y in (pos.y - 8..=pos.y + 8).rev() {
                let at = BlockPos::new(x, y, z);
                if !crate::block::is_full_block(
                    self.world
                        .block(BlockPos::new(x, y - 1, z))
                        .data()
                        .collision
                        .boxes(),
                ) || !(0..3).all(|dy| {
                    self.world
                        .block(BlockPos::new(x, y + dy, z))
                        .data()
                        .is_air()
                }) {
                    continue;
                }
                let mut feet = centred(at);
                feet[1] = y as f64;
                if let Ok(slot) = self.summon(
                    creaking::NAME,
                    feet,
                    Compound::new().with("home_pos", bee::coordinates(pos)),
                ) {
                    self.entities.mob_mut(slot).state[4] = 1;
                    let uuid = self.entities.mob(slot).uuid.as_u128();
                    let data = Compound::new()
                        .with("id", "minecraft:creaking_heart")
                        .with("x", pos.x)
                        .with("y", pos.y)
                        .with("z", pos.z)
                        .with("creaking", uuid_words(uuid));
                    self.world
                        .set_block_entity(pos, BlockEntityData::Unmodelled(Box::new(data)));
                    self.entity_sound("minecraft:block.creaking_heart.spawn", centred(pos), 1., 1.);
                }
                return;
            }
        }
    }

    pub(in crate::game) fn break_heart(
        &mut self,
        index: Option<usize>,
        pos: BlockPos,
        state: glowberry_data::BlockState,
        data: Option<&BlockEntityData>,
        blast: Option<i32>,
    ) {
        if state.get(NATURAL) == Some(true)
            && index.is_some_and(|i| {
                !matches!(
                    self.players[i].game_mode,
                    GameMode::Creative | GameMode::Spectator
                )
            })
        {
            let points = self.rng.between(20, 24) as i32;
            self.spawn_experience(centred(pos), points);
        }
        let Some(BlockEntityData::Unmodelled(data)) = data else {
            return;
        };
        let Some(slot) =
            read_uuid(data, "creaking").and_then(|uuid| self.bound_creaking(pos, uuid))
        else {
            return;
        };
        let mob = self.entities.mob_mut(slot);
        if mob.health <= 0. {
            return;
        }
        let at = mob.pos;
        mob.health = 0.;
        mob.state[3] = 45;
        mob.sync.dirty = true;
        self.entity_sound_from("minecraft:entity.creaking.twitch", at, 1., 1., 5);
        if let Some(index) = index {
            let source = if blast.is_some() {
                "minecraft:player_explosion"
            } else {
                "minecraft:player_attack"
            };
            if !self.world.board().teams.is_empty() {
                self.team_kill(
                    index,
                    uuid::Uuid::from_u128(self.entities.identity(slot).1)
                        .hyphenated()
                        .encode_lower(&mut [0; 36]),
                );
            }
            self.attack_criteria(index, Victim::Entity(slot), source, blast, 1., true);
        }
    }

    fn crumble(&mut self, slot: Slot) {
        let mob = self.entities.mob_mut(slot);
        mob.death_ticks = 20;
        let mut at = mob.pos;
        self.entity_sound_from("minecraft:entity.creaking.death", at, 1., 1., 5);
        at[1] += 1.35;
        let awake = block::CREAKING_HEART
            .with(CREAKING_HEART_STATE, HeartActivity::Awake)
            .unwrap();
        for (state, count) in [(block::PALE_OAK_WOOD, 100), (awake, 10)] {
            self.heart_particles(
                "minecraft:block_crumble",
                at,
                [0.3, 0.8, 0.3],
                count,
                play::ParticleEffect::Block(state.0.into()),
            );
        }
    }

    pub(super) fn unlink_creaking(&mut self, slot: Slot) -> bool {
        let mob = self.entities.mob_mut(slot);
        let Some(pos) = creaking::home(mob) else {
            return false;
        };
        if mob.state[3] > 0 {
            mob.state[3] -= 1;
            if mob.state[3] == 0 {
                self.crumble(slot);
            }
            return true;
        }
        mob.state[2] = mob.state[2].saturating_sub(1);
        if self.world.loaded(ChunkPos::of_block(pos)).is_some()
            && linked(&self.world, pos) != Some(mob.uuid.as_u128())
        {
            self.crumble(slot);
            return true;
        }
        false
    }

    pub(super) fn creaking_goal(&mut self, slot: Slot, hostile: &Hostile) -> Option<Target> {
        let mob = self.entities.mob(slot);
        let [x, y, z] = mob.pos;
        let mut nearest = None;
        let mut best = 32. * 32.;
        let mut watched = false;
        for (i, p) in self.players.iter().enumerate() {
            if !attackable(p) {
                continue;
            }
            let distance = distance_squared(p.position, mob.pos);
            if distance > 32. * 32. {
                continue;
            }
            if distance < best {
                nearest = Some(i);
                best = distance;
            }
            if mob.state[1] == 0 && distance > 12. * 12.
                || mob.state[1] != 0
                    && item_has_tag(
                        p.inventory.slot(crate::inventory::ARMOUR.start).item(),
                        tags::item::GAZE_DISGUISE_EQUIPMENT,
                    )
            {
                continue;
            }
            let eye = p.actor().eye_position();
            let (sy, cy) = f64::from(p.yaw).to_radians().sin_cos();
            let (sp, cp) = f64::from(p.pitch).to_radians().sin_cos();
            let look = [-sy * cp, -sp, cy * cp];
            watched |= [y + 2.3, y + 0.5, y + 1.15].into_iter().any(|height| {
                let point = [x, height, z];
                let dot = (0..3).map(|a| look[a] * (point[a] - eye[a])).sum::<f64>();
                dot > 0.5 * distance_squared(eye, point).sqrt()
                    && !Ray::between(eye, point).obscured(&self.world)
            });
        }
        let active = watched || (mob.state[1] != 0 && nearest.is_some());
        let flags = [u8::from(watched), u8::from(active)];
        let sound = match (mob.state[1] != 0, active, mob.state[0] != 0, watched) {
            (false, true, _, _) => Some("minecraft:entity.creaking.activate"),
            (true, false, _, _) => Some("minecraft:entity.creaking.deactivate"),
            (_, _, false, true) => Some("minecraft:entity.creaking.freeze"),
            (_, _, true, false) => Some("minecraft:entity.creaking.unfreeze"),
            _ => None,
        };
        if let Some(sound) = sound
            && !mob.flags.silent()
        {
            self.entity_sound_from(sound, [x, y, z], 1., 1., 5);
        }
        // Waking and freezing at once are heard apart.
        let mob = self.entities.mob(slot);
        let changes = (0..2).filter(|&i| mob.state[i] != flags[i]).count();
        for _ in 0..changes {
            self.mob_event(slot, glowberry_data::game_event::ENTITY_ACTION, [x, y, z]);
        }
        let mob = self.entities.mob_mut(slot);
        let was_active = mob.state[1] != 0;
        mob.sync.dirty |= mob.state[..2] != flags;
        mob.state[..2].copy_from_slice(&flags);
        mob.goal_target = nearest
            .filter(|_| active)
            .map_or(0, |i| self.players[i].entity_id);
        if !active {
            creaking::idle(mob, &mut self.rng, was_active);
            return None;
        }
        if watched {
            mob.reset_navigation();
            mob.vel[0] = 0.;
            mob.vel[2] = 0.;
            return Some(Target {
                feet: mob.pos,
                eyes: None,
                pursuit: Some(Pursuit::Hold),
            });
        }
        let state = mob.goals.hostile();
        Some(self.melee_goal(
            slot,
            Living::Player(nearest?),
            hostile.melee.as_ref()?,
            state,
            None,
        ))
    }

    pub(super) fn hurt_creaking(&mut self, slot: Slot, pos: BlockPos, caused: bool) -> bool {
        let mob = self.entities.mob_mut(slot);
        if !caused || mob.state[2] != 0 || linked(&self.world, pos) != Some(mob.uuid.as_u128()) {
            return false;
        }
        mob.state[2] = 8;
        let at = mob.pos;
        let id = mob.id;
        self.broadcast_entity(
            id,
            encode(&play::EntityEvent {
                entity_id: id,
                event: 66,
            }),
        );
        self.entity_sound_from("minecraft:entity.creaking.sway", at, 1., 1., 5);
        let Some(heart) = self.world.hearts.iter_mut().find(|heart| heart.pos == pos) else {
            return true;
        };
        if heart.pulse != 0 {
            return true;
        }
        heart.pulse = 100;
        self.heart_trails(pos, at, true);
        if self.world.block(pos).get(CREAKING_HEART_STATE) != Some(HeartActivity::Awake) {
            return true;
        }
        self.grow_resin(pos);
        true
    }

    fn heart_particles(
        &self,
        name: &str,
        position: [f64; 3],
        delta: [f32; 3],
        count: i32,
        effect: play::ParticleEffect,
    ) {
        let particle_id = StaticRegistry::get("minecraft:particle_type")
            .unwrap()
            .id_of(name)
            .unwrap() as i32;
        let override_limiter = matches!(effect, play::ParticleEffect::Trail { .. });
        let range = if override_limiter { 512. } else { 32. };
        let packet = encode(&play::EffectParticles {
            override_limiter,
            particle_id,
            position,
            delta,
            count,
            effect,
        });
        for p in &self.players {
            if distance_squared(position, p.position) < range * range {
                p.send_bytes(packet.clone());
            }
        }
    }

    fn heart_trails(&self, pos: BlockPos, mut at: [f64; 3], burst: bool) {
        let centre = centred(pos);
        at[1] += 1.35;
        for (from, target, colour) in [(at, centre, 0x5f5f5f), (centre, at, 0xfc7812)] {
            self.heart_particles(
                "minecraft:trail",
                from,
                [0.3; 3],
                if burst { 20 } else { 1 },
                play::ParticleEffect::Trail {
                    target,
                    colour,
                    duration: 20,
                },
            );
            if burst {
                break;
            }
        }
    }

    fn grow_resin(&mut self, pos: BlockPos) {
        let mut logs = smallvec::SmallVec::<[(BlockPos, u8); 16]>::new();
        logs.push((pos, 0));
        for i in 0..64 {
            let Some(&(log, depth)) = logs.get(i) else {
                break;
            };
            if depth == 2 {
                break;
            }
            for face in DIRECTIONS_3D {
                let next = relative(log, face);
                if logs.len() < 64
                    && tags::block::PALE_OAK_LOGS.contains(self.world.block(next).block().0)
                    && !logs.iter().any(|&(at, _)| at == next)
                {
                    logs.push((next, depth + 1));
                }
            }
        }
        for _ in 0..self.rng.between(2, 3) {
            let start = self.rng.below(logs.len() as u32) as usize;
            let offset = self.rng.below(6) as usize;
            'search: for &(log, _) in logs.iter().cycle().skip(start).take(logs.len()) {
                if log == pos {
                    continue;
                }
                for &face in DIRECTIONS_3D.iter().cycle().skip(offset).take(6) {
                    let dst = relative(log, face);
                    let old = self.world.block(dst);
                    let resin = if old.data().is_air() {
                        block::RESIN_CLUMP
                    } else if old == block::WATER {
                        block::RESIN_CLUMP
                            .with(glowberry_data::property::WATERLOGGED, true)
                            .unwrap()
                    } else if old.block() == block::RESIN_CLUMP.block() {
                        old
                    } else {
                        continue;
                    };
                    let name = match face.opposite() {
                        Direction::North => "north",
                        Direction::South => "south",
                        Direction::East => "east",
                        Direction::West => "west",
                        Direction::Down => "down",
                        Direction::Up => "up",
                    };
                    if resin.get_str(name) == Some("false") {
                        self.encounter_block(dst, resin.with_str(name, "true").unwrap());
                        break 'search;
                    }
                }
            }
        }
    }
}
