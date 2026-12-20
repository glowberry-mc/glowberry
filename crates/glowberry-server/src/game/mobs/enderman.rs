//! Endermen: a stare at the head turns them, they teleport about, and they
//! move blocks around under `mob_griefing`.

use glowberry_anvil::Difficulty;
use glowberry_data::{Aabb, BlockState, TagKey, block, tags};
use glowberry_protocol::{
    encode,
    packets::{
        block::BlockPos,
        play::{self, GameMode},
    },
};

use super::{
    Game, Mob, Player, Pursuit, Slot, Target, distance_squared,
    hostile::{attackable, visible_range},
    nether::{anger_expiry, item_has_tag},
};
use crate::{
    block::{BlockWorld, flags},
    entity::{
        Entities, intersects,
        mob::{
            block_at,
            hostile::Hostile,
            vanilla::{
                enderman::{self, Mind},
                nether::{anger, clear_anger, renew_anger, set_anger},
            },
        },
        physics,
    },
    game::{effects::Living, ray::Ray},
    world::{Dimension, World, chunk::ChunkPos},
};

/// Goal updates between a stare starting and the enderman taking it up.
const AGGRO_UPDATES: u8 = 3;
/// Goal updates far from its target before it teleports closer.
const FAR_UPDATES: u8 = 15;
/// Goal updates a target it was hit by may stay out of sight.
const HURT_MEMORY: u8 = 30;
/// Level event for the trail of particles between two teleport ends.
const TELEPORT_TRAIL: i32 = 2018;

const CAN_TELEPORT_TO: TagKey = tags::block::ENTITIES_CAN_TELEPORT_TO;
const NO_TELEPORT: TagKey = tags::block::ENDERMAN_DOES_NOT_TELEPORT_TO;
const HOLDABLE: TagKey = tags::block::ENDERMAN_HOLDABLE;

fn tagged(tag: TagKey, state: BlockState) -> bool {
    tag.contains(state.block().0)
}

fn find(players: &[Player], id: i32) -> Option<usize> {
    (id != 0)
        .then(|| players.iter().position(|player| player.entity_id == id))
        .flatten()
}

fn mob_eye(mob: &Mob) -> [f64; 3] {
    [mob.pos[0], mob.pos[1] + mob.dimensions()[2], mob.pos[2]]
}

fn sees(world: &World, from: [f64; 3], to: [f64; 3]) -> bool {
    distance_squared(from, to) <= 128.0 * 128.0 && !Ray::between(from, to).hits_collision(world)
}

/// Whether `player` looks the enderman in the face, judged from their eyes
/// to its eyes: the cone narrows with distance, and a carved pumpkin or
/// anything else in `gaze_disguise_equipment` on their head hides the stare.
pub(super) fn stared_at_by(world: &World, mob: &Mob, player: &Player) -> bool {
    let head = player.inventory.slot(crate::inventory::ARMOUR.start).item();
    if item_has_tag(head, tags::item::GAZE_DISGUISE_EQUIPMENT) {
        return false;
    }
    let eye = player.actor().eye_position();
    let (yaw_sin, yaw_cos) = f64::from(player.yaw).to_radians().sin_cos();
    let (pitch_sin, pitch_cos) = f64::from(player.pitch).to_radians().sin_cos();
    let look = [-yaw_sin * pitch_cos, -pitch_sin, yaw_cos * pitch_cos];
    let gaze = mob_eye(mob);
    let towards: [f64; 3] = std::array::from_fn(|axis| gaze[axis] - eye[axis]);
    let distance = towards.iter().map(|v| v * v).sum::<f64>().sqrt();
    let dot = if distance < 1.0e-5 {
        0.0
    } else {
        (0..3).map(|axis| look[axis] * towards[axis]).sum::<f64>() / distance
    };
    dot > 1.0 - 0.025 / distance && sees(world, eye, gaze)
}

/// Vanilla's offsets for the trail between two teleport ends, packed into the
/// level event's data a byte per axis.
fn trail_data(from: BlockPos, to: BlockPos) -> i32 {
    let offset = |a: i32, b: i32| ((b - a).clamp(-127, 127) + 127) & 0xff;
    offset(from.x, to.x) << 16 | offset(from.y, to.y) << 8 | offset(from.z, to.z)
}

impl Game {
    /// The enderman's tick of goals, in place of the shared hostile ones:
    /// its grudge, the stare that picks its target, freezing under a stare,
    /// melee, the blocks it moves and the daylight that sends it away.
    pub(super) fn enderman_goal(&mut self, slot: Slot, hostile: &Hostile) -> Option<Target> {
        self.enderman_anger(slot);
        let update = self.entities.mob(slot).goal_update();
        if update {
            self.enderman_targets(slot);
        }
        let target = self.enderman_moves(slot, hostile, update);
        let mob = self.entities.mob(slot);
        if target.is_none()
            && let Some(melee) = hostile.melee.as_ref()
            && let Some(ty) = glowberry_data::EntityTypeId::from_name("minecraft:endermite")
                .and_then(|id| self.world.mob_registry().get(id))
        {
            if let Some(other) = self.entities.by_id(mob.goal_target).filter(|s| s.is_mob()) {
                let mite = self.entities.mob(other);
                if mite.type_id.name() == "minecraft:endermite"
                    && mite.health > 0.
                    && mite.death_ticks == 0
                    && distance_squared(mite.pos, mob.pos) < mob.follow_range().powi(2)
                {
                    return Some(self.melee_goal(
                        slot,
                        Living::Mob(other),
                        melee,
                        mob.goals.hostile(),
                        None,
                    ));
                }
                enderman::set_target(self.entities.mob_mut(slot), 0);
            }
            let mob = self.entities.mob(slot);
            if mob.goal_target == 0 && self.rng.below(10) == 0 {
                let mut nearest = None;
                let mut best = mob.follow_range().powi(2);
                for (other, mite) in self.entities.of_type(ty) {
                    let distance = distance_squared(mob.pos, mite.pos);
                    if distance < best
                        && mite.health > 0.
                        && mite.death_ticks == 0
                        && sees(&self.world, mob_eye(mob), mob_eye(mite))
                    {
                        nearest = Some(other);
                        best = distance;
                    }
                }
                if let Some(mite) = nearest {
                    let state = mob.goals.hostile();
                    let id = self.entities.mob(mite).id;
                    enderman::set_target(self.entities.mob_mut(slot), id);
                    return Some(self.melee_goal(
                        slot,
                        Living::Mob(mite),
                        melee,
                        state,
                        Some(true),
                    ));
                }
            }
        }
        if update {
            self.enderman_blocks(slot);
        }
        if self.enderman_daylight(slot) {
            return None;
        }
        target
    }

    /// Keeps the grudge against its target fresh, and drops a grudge that
    /// has run out or whose player has turned creative or spectator.
    fn enderman_anger(&mut self, slot: Slot) {
        let now = self.world.game_time();
        let target = find(&self.players, enderman::target(self.entities.mob(slot)));
        if let Some(index) = target {
            let uuid = self.players[index].uuid.as_u128();
            let until = anger_expiry(now, &mut self.rng);
            let mob = self.entities.mob_mut(slot);
            if anger(mob).is_some_and(|(who, _)| who == uuid) {
                renew_anger(mob, until);
            } else {
                set_anger(mob, uuid, until);
            }
        }
        let mob = self.entities.mob(slot);
        let Some((who, until)) = anger(mob) else {
            return;
        };
        let rules = self.world.game_rules();
        let universal = rules.get_bool("minecraft:universal_anger", false);
        let forgive_dead = rules.get_bool("minecraft:forgive_dead_players", true);
        let held = target.is_some_and(|index| {
            !matches!(
                self.players[index].game_mode,
                GameMode::Creative | GameMode::Spectator
            )
        });
        let forgiven = self.world.difficulty() == Difficulty::Peaceful
            || self
                .players
                .iter()
                .find(|player| player.uuid.as_u128() == who)
                .is_some_and(|player| {
                    if player.vitals.is_dead() {
                        forgive_dead
                    } else {
                        !universal
                            && matches!(player.game_mode, GameMode::Creative | GameMode::Spectator)
                    }
                });
        if (until <= now && !held) || forgiven {
            let mob = self.entities.mob_mut(slot);
            clear_anger(mob);
            if enderman::target(mob) != 0 {
                enderman::set_target(mob, 0);
            }
        }
    }

    fn angry_at(mob: &Mob, player: &Player, universal: bool) -> bool {
        attackable(player)
            && anger(mob).is_some_and(|(who, _)| universal || who == player.uuid.as_u128())
    }

    /// The target goals on a goal update: a stare or grudge outranks a blow,
    /// and a stare takes a few updates to turn into a target.
    fn enderman_targets(&mut self, slot: Slot) {
        let mob = self.entities.mob(slot);
        let mind = Mind::of(mob);
        let range = mob.follow_range();
        let universal = self
            .world
            .game_rules()
            .get_bool("minecraft:universal_anger", false);
        let current = find(&self.players, mob.goal_target);
        // Running target goals that can't go on stop and let the target go.
        let keep = if mind.aggro.is_some() {
            current.is_some_and(|index| {
                let player = &self.players[index];
                stared_at_by(&self.world, mob, player) || Self::angry_at(mob, player, universal)
            })
        } else if mind.looking {
            current.is_some_and(|index| attackable(&self.players[index]))
        } else if mob.goal_target != 0
            && !self
                .entities
                .by_id(mob.goal_target)
                .is_some_and(|s| s.is_mob())
        {
            // The blow's target goal, which needs to see its target now and
            // then.
            let mut state = mob.goals.hostile();
            let kept = current.is_some_and(|index| {
                let player = &self.players[index];
                state.unseen = if sees(&self.world, mob_eye(mob), player.actor().eye_position()) {
                    0
                } else {
                    state.unseen.saturating_add(1)
                };
                attackable(player)
                    && distance_squared(mob.pos, player.position) <= range * range
                    && state.unseen <= HURT_MEMORY
            });
            self.entities.mob_mut(slot).goals.set_hostile(state);
            kept
        } else {
            true
        };
        if !keep {
            enderman::set_target(self.entities.mob_mut(slot), 0);
        }

        let mob = self.entities.mob(slot);
        let mut mind = Mind::of(mob);
        if mind.aggro.is_none() && !mind.looking {
            let eye = mob_eye(mob);
            let mut nearest = None;
            for (index, player) in self.players.iter().enumerate() {
                let distance = distance_squared(mob.pos, player.position);
                let reach = visible_range(player, range, None).max(2.0);
                if attackable(player)
                    && distance <= reach * reach
                    && nearest.is_none_or(|(_, best)| distance < best)
                    && (Self::angry_at(mob, player, universal)
                        || stared_at_by(&self.world, mob, player))
                    && sees(&self.world, eye, player.actor().eye_position())
                {
                    nearest = Some((index, distance));
                }
            }
            if let Some((index, _)) = nearest {
                let id = self.players[index].entity_id;
                let mob = self.entities.mob_mut(slot);
                enderman::start_stare(mob, id, AGGRO_UPDATES);
                mind = Mind::of(mob);
            }
        }

        // The stare goal's own tick.
        let mob = self.entities.mob(slot);
        let Some(index) = find(&self.players, mob.goal_target) else {
            return;
        };
        if let Some(aggro) = mind.aggro {
            let mob = self.entities.mob_mut(slot);
            if aggro <= 1 {
                enderman::set_target(mob, self.players[index].entity_id);
                let mut mind = Mind::of(mob);
                mind.looking = true;
                mind.store(mob);
            } else {
                mind.aggro = Some(aggro - 1);
                mind.store(mob);
            }
        } else if mind.looking {
            let player = &self.players[index];
            let distance = distance_squared(player.position, mob.pos);
            if stared_at_by(&self.world, mob, player) {
                if distance < 16.0 {
                    self.reposition_enderman(slot, None);
                }
                mind.far_updates = 0;
            } else if distance > 256.0 {
                let waited = mind.far_updates;
                mind.far_updates = waited.saturating_add(1);
                if waited >= FAR_UPDATES && self.reposition_enderman(slot, Some(index)) {
                    mind.far_updates = 0;
                }
            }
            // Teleports leave the rest of its mind alone.
            let mob = self.entities.mob_mut(slot);
            let mut stored = Mind::of(mob);
            stored.far_updates = mind.far_updates;
            stored.store(mob);
        }
    }

    /// Freezes under its target's stare from within 16 blocks, and
    /// otherwise chases and hits its target.
    fn enderman_moves(&mut self, slot: Slot, hostile: &Hostile, update: bool) -> Option<Target> {
        let mob = self.entities.mob(slot);
        let Some(index) = find(&self.players, enderman::target(mob))
            .filter(|&index| attackable(&self.players[index]))
        else {
            let mob = self.entities.mob_mut(slot);
            mob.set_aggressive(false);
            return None;
        };
        let player = &self.players[index];
        let mut mind = Mind::of(mob);
        if update {
            let frozen = distance_squared(player.position, mob.pos) <= 256.0
                && stared_at_by(&self.world, mob, player);
            let mob = self.entities.mob_mut(slot);
            if frozen && !mind.frozen {
                // Freezing stops the melee goal, which starts afresh after.
                mob.reset_navigation();
                let mut state = mob.goals.hostile();
                state.melee_ticks = 0;
                state.attack_cooldown = 0;
                mob.goals.set_hostile(state);
            }
            mind.frozen = frozen;
            mind.store(mob);
        }
        let player = &self.players[index];
        if mind.frozen {
            let target = Target {
                feet: player.position,
                eyes: Some(player.actor().eye_position()[1]),
                pursuit: Some(Pursuit::Hold),
            };
            self.entities.mob_mut(slot).set_aggressive(false);
            return Some(target);
        }
        let melee = hostile.melee.as_ref()?;
        let state = self.entities.mob(slot).goals.hostile();
        Some(self.melee_goal(slot, Living::Player(index), melee, state, None))
    }

    /// The leave and take block goals. Each rolls to start on a goal update;
    /// one that ran on the last update gets a second roll if its first fails.
    fn enderman_blocks(&mut self, slot: Slot) {
        let griefing = self
            .world
            .game_rules()
            .get_bool("minecraft:mob_griefing", true);
        let mob = self.entities.mob(slot);
        let mut mind = Mind::of(mob);
        let carried = enderman::carried(mob);
        let roll = |running: bool, chance: u32, rng: &mut crate::rng::Rng| {
            rng.below(chance) == 0 || (running && rng.below(chance) == 0)
        };
        mind.leaving = griefing && carried.is_some() && roll(mind.leaving, 1000, &mut self.rng);
        mind.taking = griefing && carried.is_none() && roll(mind.taking, 10, &mut self.rng);
        mind.store(self.entities.mob_mut(slot));
        if mind.leaving
            && let Some(carried) = carried
        {
            self.enderman_leave_block(slot, carried);
        }
        if mind.taking {
            self.enderman_take_block(slot);
        }
    }

    fn enderman_take_block(&mut self, slot: Slot) {
        let [x, y, z] = self.entities.mob(slot).pos;
        let pos = BlockPos::new(
            (x - 2.0 + self.rng.next_f64() * 4.0).floor() as i32,
            (y + self.rng.next_f64() * 3.0).floor() as i32,
            (z - 2.0 + self.rng.next_f64() * 4.0).floor() as i32,
        );
        let state = self.world.block(pos);
        if !tagged(HOLDABLE, state) {
            return;
        }
        // It only reaches blocks it could see from the middle of its own
        // column at their height.
        let centre = |v: i32| f64::from(v) + 0.5;
        let from = [
            centre(x.floor() as i32),
            centre(pos.y),
            centre(z.floor() as i32),
        ];
        let to = [centre(pos.x), centre(pos.y), centre(pos.z)];
        let reached = Ray::between(from, to)
            .target(&self.world, false)
            .is_none_or(|(hit, _)| hit == pos);
        if !reached {
            return;
        }
        let mut level = BlockWorld::new(&mut self.world, &self.rules, &mut self.changes);
        level.clear_block(pos);
        let effects = level.effects;
        self.apply_effects(effects);
        enderman::set_carried(
            self.entities.mob_mut(slot),
            Some(state.block().default_state()),
        );
    }

    fn enderman_leave_block(&mut self, slot: Slot, carried: BlockState) {
        let mob = self.entities.mob(slot);
        let [x, y, z] = mob.pos;
        let pos = BlockPos::new(
            (x - 1.0 + self.rng.next_f64() * 2.0).floor() as i32,
            (y + self.rng.next_f64() * 2.0).floor() as i32,
            (z - 1.0 + self.rng.next_f64() * 2.0).floor() as i32,
        );
        let below = BlockPos::new(pos.x, pos.y - 1, pos.z);
        let ground = self.world.block(below);
        if !self.world.block(pos).data().is_air()
            || ground.data().is_air()
            || ground.block() == block::BEDROCK.block()
            || !physics::is_full_block(ground)
        {
            return;
        }
        let cell = Aabb {
            min: [f64::from(pos.x), f64::from(pos.y), f64::from(pos.z)],
            max: [
                f64::from(pos.x) + 1.0,
                f64::from(pos.y) + 1.0,
                f64::from(pos.z) + 1.0,
            ],
        };
        let own = u32::from(intersects(&cell, &mob.bbox()));
        let occupied = self.entities.count_in(&cell, false) > own
            || self.players.iter().any(|player| {
                player.game_mode != GameMode::Spectator && intersects(&cell, &player.hitbox())
            });
        if occupied {
            return;
        }
        let mut level = BlockWorld::new(&mut self.world, &self.rules, &mut self.changes);
        let state = level.shaped_by_neighbours(pos, carried);
        if !(level.behaviour(state).supported)(&level, pos, state) {
            return;
        }
        level.set_block(pos, state, flags::DEFAULT);
        let effects = level.effects;
        self.apply_effects(effects);
        enderman::set_carried(self.entities.mob_mut(slot), None);
    }

    /// In the overworld's daylight, once it has held its target for half a
    /// minute, an enderman under open sky may drop its target and teleport.
    fn enderman_daylight(&mut self, slot: Slot) -> bool {
        let mob = self.entities.mob(slot);
        let mut mind = Mind::of(mob);
        let settled = mind.settle == 0;
        mind.settle = mind.settle.saturating_sub(1);
        mind.store(self.entities.mob_mut(slot));
        let shade = self.world.sky_darken();
        if !settled || self.world.dimension() != Dimension::Overworld || shade >= 4 {
            return false;
        }
        let mob = self.entities.mob(slot);
        let raw = if self
            .world
            .loaded(ChunkPos::containing(mob.pos[0], mob.pos[2]))
            .is_some()
        {
            self.world.local_brightness(block_at(mob_eye(mob)), shade)
        } else {
            0
        };
        let level = f32::from(raw) / 15.0;
        let brightness = level / (4.0 - 3.0 * level);
        if brightness > 0.5
            && self.world.sees_sky(block_at(mob.pos))
            && self.rng.next_f32() * 30.0 < (brightness - 0.4) * 2.0
        {
            enderman::set_target(self.entities.mob_mut(slot), 0);
            self.reposition_enderman(slot, None);
            return true;
        }
        false
    }

    /// Samples a broad box for an escape, or a narrow box shifted towards
    /// the player the enderman is pursuing.
    fn reposition_enderman(&mut self, slot: Slot, pursuit: Option<usize>) -> bool {
        let mob = self.entities.mob(slot);
        let origin = mob.pos;
        let (width, half_height, pull) = match pursuit {
            Some(index) => {
                let player = &self.players[index];
                let [px, py, pz] = player.actor().eye_position();
                let separation = [
                    origin[0] - px,
                    origin[1] + mob.dimensions()[1] * 0.5 - py,
                    origin[2] - pz,
                ];
                let distance = separation.iter().map(|v| v * v).sum::<f64>().sqrt();
                let pull = if distance < 1.0e-5 {
                    [0.0; 3]
                } else {
                    separation.map(|v| (v / distance) * 16.0)
                };
                (8.0, 8, pull)
            }
            None if mob.health <= 0.0 => return false,
            None => (64.0, 32, [0.0; 3]),
        };
        let offset = [
            (self.rng.next_f64() - 0.5) * width,
            self.rng.between(-half_height, half_height - 1) as f64,
            (self.rng.next_f64() - 0.5) * width,
        ];
        let candidate = std::array::from_fn(|axis| origin[axis] + offset[axis] - pull[axis]);
        self.enderman_teleport_to(slot, candidate)
    }

    /// Search downwards without snapping off the fractional part of the height.
    /// Chorus fruit and endermen use different exclusions for the landing.
    pub(in crate::game) fn teleport_landing(
        &self,
        [x, mut y, z]: [f64; 3],
        width: f64,
        height: f64,
        avoid: Option<TagKey>,
    ) -> Option<[f64; 3]> {
        let mut pos = block_at([x, y, z]);
        self.world.loaded(ChunkPos::of_block(pos))?;
        let excluded = |state| avoid.is_some_and(|tag| tagged(tag, state));
        loop {
            if pos.y <= self.world.min_y() {
                return None;
            }
            pos.y -= 1;
            let ground = self.world.block(pos);
            if tagged(CAN_TELEPORT_TO, ground) {
                if excluded(ground) || (avoid.is_some() && ground.data().fluid.is_water()) {
                    return None;
                }
                break;
            }
            y -= 1.0;
        }
        let half = width * 0.5;
        let bounds = Aabb {
            min: [x - half, y, z - half],
            max: [x + half, y + height, z + half],
        };
        if physics::is_stuck(&self.world, &bounds) {
            return None;
        }
        let low = block_at(bounds.min);
        let high = block_at(bounds.max);
        for bx in low.x..=high.x {
            for by in low.y..=high.y {
                for bz in low.z..=high.z {
                    let state = self.world.block(BlockPos::new(bx, by, bz));
                    if !state.data().fluid.is_empty() || excluded(state) {
                        return None;
                    }
                }
            }
        }
        Some([x, y, z])
    }

    fn enderman_teleport_to(&mut self, slot: Slot, candidate: [f64; 3]) -> bool {
        let [width, height, _] = self.entities.mob(slot).dimensions();
        let Some(to) = self.teleport_landing(candidate, width, height, Some(NO_TELEPORT)) else {
            return false;
        };
        let feet = block_at(to);
        let mob = self.entities.mob_mut(slot);
        let from = mob.pos;
        mob.pos = to;
        mob.sync.mark_urgent();
        mob.reset_navigation();
        let (id, silent) = (mob.id, mob.flags.silent());
        self.world.game_event(
            &self.rules,
            glowberry_data::game_event::TELEPORT,
            from,
            false,
            None,
        );
        self.entities.refile(slot, from);
        self.broadcast_entity(
            id,
            encode(&play::EntityEvent {
                entity_id: id,
                event: 46,
            }),
        );
        if !silent {
            let origin = block_at(from);
            self.teleport_trail(origin, feet);
            for at in [from, to] {
                self.entity_sound_from("minecraft:entity.enderman.teleport", at, 1.0, 1.0, 5);
            }
        }
        true
    }

    pub(in crate::game) fn teleport_trail(&mut self, origin: BlockPos, feet: BlockPos) {
        let mut level = BlockWorld::new(&mut self.world, &self.rules, &mut self.changes);
        level.level_event(None, TELEPORT_TRAIL, origin, trail_data(origin, feet));
        let effects = level.effects;
        self.apply_effects(effects);
    }

    /// A player's blow turns it on them, unless a stare already holds its
    /// attention.
    pub(super) fn enderman_hurt_by(&mut self, slot: Slot, player: usize) {
        let id = self.players[player].entity_id;
        let mob = self.entities.mob_mut(slot);
        let mind = Mind::of(mob);
        if mind.aggro.is_none() && !mind.looking {
            enderman::set_target(mob, id);
        }
    }

    /// Projectiles never land: it teleports out of their way. Anything else
    /// that isn't a living attacker, such as water, fire or a fall, usually
    /// sends it off after the damage.
    pub(super) fn hurt_enderman(
        &mut self,
        slot: Slot,
        amount: f32,
        source: &'static str,
        attack: super::HitSource,
        looting: u8,
        bypass: bool,
    ) -> bool {
        if crate::enchantments::damage_tag(source, tags::damage_type::IS_PROJECTILE) {
            for _ in 0..64 {
                if self.reposition_enderman(slot, None) {
                    break;
                }
            }
            return false;
        }
        let hurt = self.hurt_mob_from(slot, amount, source, attack, looting, bypass);
        let living = attack.cause.is_some_and(|(id, _)| {
            self.players.iter().any(|player| player.entity_id == id)
                || self.entities.by_id(id).is_some_and(Entities::is_mob)
        });
        if !living && self.rng.below(10) != 0 {
            self.reposition_enderman(slot, None);
        }
        hurt
    }
}

#[cfg(test)]
mod tests {
    use glowberry_data::ItemId;
    use glowberry_nbt::Compound;
    use uuid::Uuid;

    use super::*;
    use crate::{
        entity::mob::vanilla::enderman::{creepy, stared_at},
        game::entity_chunks::tests::{TestWorld, join_probe, load, open_game},
    };
    use glowberry_protocol::item::ItemStack;

    /// Facing north, eight blocks south of an enderman: looking at its face
    /// turns it within a few goal updates and holds it still, a pumpkin on
    /// the head hides the stare, and looking away lets it come and hit for
    /// its 7 points on Normal. Standing in water hurts it and sends it off.
    #[test]
    fn a_stare_turns_an_enderman_and_water_sends_it_away() {
        let dir =
            TestWorld(std::env::temp_dir().join(format!("glowberry-enderman-{}", Uuid::new_v4())));
        let mut game = open_game(&dir.0);
        game.rng = crate::rng::Rng::seeded(42);
        game.world.set_day_time(18_000);
        game.world.set_difficulty(Difficulty::Normal);
        for x in -2..=2 {
            for z in -2..=2 {
                load(&mut game, ChunkPos { x, z });
            }
        }
        join_probe(&mut game, [0.5, -60.0, 8.5]);
        game.players[0].spawn_protection = 0;
        game.players[0].game_mode = GameMode::Adventure;
        // Eye to eye: 1.62 up for the player, 2.55 for the enderman.
        game.players[0].yaw = 180.0;
        game.players[0].pitch = -(0.93_f64 / 8.0).atan().to_degrees() as f32;
        let pumpkin = ItemStack::new(
            ItemId::from_name("minecraft:carved_pumpkin").unwrap(),
            1,
            None,
        );
        game.players[0]
            .inventory
            .set_slot(crate::inventory::ARMOUR.start, pumpkin);
        game.summon(
            "minecraft:enderman",
            [0.5, -60.0, 0.5],
            Compound::new().with("carriedBlockState", "minecraft:sand"),
        )
        .unwrap();
        let slot = game.entities.mob_slots().next().unwrap();
        assert_eq!(
            enderman::carried(game.entities.mob(slot)),
            Some(block::SAND)
        );
        for _ in 0..40 {
            game.tick_entities();
        }
        assert!(!creepy(game.entities.mob(slot)));

        game.players[0]
            .inventory
            .set_slot(crate::inventory::ARMOUR.start, ItemStack::EMPTY);
        let mut turned = None;
        for tick in 1..=12 {
            game.tick_entities();
            if creepy(game.entities.mob(slot)) {
                turned = Some(tick);
                break;
            }
        }
        assert!(turned.is_some_and(|tick| tick >= 4), "{turned:?}");
        let mob = game.entities.mob(slot);
        assert!(stared_at(mob));
        let held = mob.pos;
        for _ in 0..20 {
            game.tick_entities();
        }
        let mob = game.entities.mob(slot);
        assert_eq!([mob.pos[0], mob.pos[2]], [held[0], held[2]]);
        assert_eq!(game.players[0].vitals.health, 20.0);

        game.players[0].yaw = 0.0;
        for _ in 0..100 {
            game.tick_entities();
            if game.players[0].vitals.health < 20.0 {
                break;
            }
        }
        assert_eq!(game.players[0].vitals.health, 13.0);

        game.players[0].game_mode = GameMode::Creative;
        let pos = block_at(game.entities.mob(slot).pos);
        game.world.set_block(pos, block::WATER);
        let before = game.entities.mob(slot).pos;
        for _ in 0..20 {
            game.tick_entities();
            if game.entities.mob(slot).pos != before {
                break;
            }
        }
        let mob = game.entities.mob(slot);
        assert!(mob.health < 40.0);
        assert!(distance_squared(mob.pos, before) > 1.0, "{:?}", mob.pos);
        assert!(!physics::in_water(&game.world, mob.pos));
        game.world.shutdown();
    }

    #[test]
    fn trail_packs_a_byte_per_axis() {
        let from = BlockPos::new(10, 64, -5);
        assert_eq!(trail_data(from, from), 0x7f7f7f);
        assert_eq!(
            trail_data(from, BlockPos::new(-300, 70, -4)),
            // x clamps to -127, which packs to zero.
            (133 << 8) | 128
        );
    }
}
