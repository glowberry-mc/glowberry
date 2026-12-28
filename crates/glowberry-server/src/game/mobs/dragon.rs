//! The ender dragon's turn: it follows `Dragon`'s mind, bites and shoves
//! whoever is close, flies through blocks, feeds on its crystals and dies.

use super::*;
use crate::entity::{
    fireball::Blast,
    intersects,
    mob::{
        block_at,
        vanilla::dragon::{self, Act, Dragon, HEAD, Phase, Quarry, Scene, WINGS},
    },
};
use crate::{block::Effect, game::effects::Living};
use glowberry_protocol::packets::block::LevelEvent;

/// How far its box reaches for a crystal to feed on.
const CRYSTAL_REACH: f64 = 32.;
const ITS_DEATH: i32 = 1028;
/// Ticks its death takes.
const FADE: i32 = 200;

impl Game {
    pub(crate) fn dragon(&self, slot: Slot) -> &Dragon {
        self.entities.mob(slot).data().unwrap()
    }

    pub(crate) fn dragon_mut(&mut self, slot: Slot) -> &mut Dragon {
        self.entities.mob_mut(slot).data_mut().unwrap()
    }

    pub(crate) fn dragon_turn(&mut self, slot: Slot) {
        let mob = self.entities.mob_mut(slot);
        let before = mob.pos;
        let loud = mob.tick_clocks(&mut self.rng);
        let (id, hurting) = (mob.id, mob.hurt_ticks > 0);
        if self.entities.mob(slot).health <= 0. {
            self.fade_dragon(slot);
        } else {
            self.feed_dragon(slot);
            if !self.entities.mob(slot).no_ai {
                let velocity = self.entities.mob(slot).vel;
                if self.dragon_mut(slot).wingbeat(velocity) {
                    self.mob_event(slot, glowberry_data::game_event::FLAP, before);
                }
                // It bites where its head and neck were a tick ago.
                let jaws = [HEAD, dragon::NECK].map(|part| self.dragon(slot).boxes()[part]);
                if let Some(act) = self.fly_dragon(slot) {
                    self.dragon_acts(slot, act);
                }
                if !hurting {
                    self.dragon_batters(slot, jaws);
                }
                let blocked = self.dragon_breaks(slot);
                self.dragon_mut(slot).blocked = blocked;
            }
            if loud {
                self.mob_sound(slot, MobSound::Ambient, 1.);
            }
        }
        if let Some(slot) = self.entities.by_id(id) {
            self.entities.refile(slot, before);
            self.show_dragon(slot);
        }
    }

    /// Thinks and flies for a tick.
    fn fly_dragon(&mut self, slot: Slot) -> Option<Act> {
        let world = &self.world;
        let top = |x, z| {
            let chunk = world.loaded(ChunkPos::containing(f64::from(x), f64::from(z)));
            chunk.map_or(0, |chunk| chunk.height(3, x as usize & 15, z as usize & 15))
        };
        let perch = [0.5, f64::from(top(0, 0)), 0.5];
        let players: SmallVec<[Quarry; 4]> = self
            .players
            .iter()
            .filter(|player| hostile::attackable(player))
            .map(|player| Quarry {
                id: player.entity_id,
                pos: player.position,
            })
            .collect();
        let crystals = self.spike_crystals();
        let mob = self.entities.mob(slot);
        let prey = mob.data::<Dragon>().unwrap().prey;
        let sight = prey != 0
            && self
                .players
                .iter()
                .find(|player| player.entity_id == prey)
                .is_some_and(|it| hostile::sees(mob, it.actor().eye_position(), world));
        let mob = self.entities.mob_mut(slot);
        let mut pose = dragon::pose(mob);
        let rng = &mut self.rng;
        let dragon = mob.data_mut::<Dragon>().unwrap();
        dragon.wake(|| rng.next_u64() as i64);
        let points = dragon.waypoints(top);
        let scene = Scene {
            crystals,
            points: &points,
            perch,
            players: &players,
            sight,
        };
        let before = dragon.phase;
        let (act, steering) = dragon.think(&mut pose, &scene);
        dragon.fly(&mut pose, steering);
        dragon.arrange(&pose);
        let cloud = match dragon.phase {
            Phase::Breathing => 0,
            _ => std::mem::take(&mut dragon.cloud),
        };
        let changed = dragon.phase != before;
        let dying = dragon.phase == Phase::Dying;
        (mob.pos, mob.vel) = (pose.pos, pose.vel);
        (mob.yaw, mob.head_yaw) = (pose.yaw, pose.head_yaw);
        mob.sync.dirty |= changed;
        if dying {
            // Its crystals can't save it now.
            mob.health = 1.;
        }
        self.clear_breath(cloud);
        act
    }

    fn clear_breath(&mut self, cloud: i32) {
        if let Some(slot) = self.entities.by_id(cloud)
            && slot.pool() == crate::entity::CLOUDS
        {
            self.entities.cloud_mut(slot).removed = true;
        }
    }

    fn dragon_acts(&mut self, slot: Slot, act: Act) {
        let mob = self.entities.mob(slot);
        let (id, uuid, pos) = (mob.id, mob.uuid.as_u128(), mob.pos);
        let head = self.dragon(slot).head();
        match act {
            Act::Expire => {
                let mob = self.entities.mob_mut(slot);
                mob.health = 0.;
                mob.sync.dirty = true;
            }
            Act::Spit(prey) => {
                let Some(prey) = self.players.iter().find(|p| p.entity_id == prey) else {
                    return;
                };
                let [x, z] = dragon::facing(mob.head_yaw);
                let from = [head[0] + x, head[1] + 1., head[2] + z];
                let body = prey.hitbox();
                let middle = (body.min[1] + body.max[1]) / 2.;
                let to = [prey.position[0], middle, prey.position[2]];
                if !mob.flags.silent() {
                    self.dragon_event(1017, block_at(pos), 0);
                }
                let way = std::array::from_fn(|i| to[i] - from[i]);
                self.launch_fireball((id, uuid), from, way, Some(Blast::Breath));
            }
            Act::Breathe => {
                let away = [head[0] - pos[0], head[2] - pos[2]];
                let far = away[0].hypot(away[1]);
                let [x, z] = [0, 1].map(|i| [head[0], head[2]][i] + away[i] / far * 2.5);
                let mut at = block_at([x, head[1], z]);
                while at.y > self.world.min_y() && self.world.block(at).data().is_air() {
                    at = at.offset([0, -1, 0]);
                }
                let mut cloud = breath(uuid, [x, f64::from(at.y + 1), z], 0);
                cloud.radius = 5.;
                cloud.duration = 200;
                let cloud = self.spawn_cloud(cloud);
                self.dragon_mut(slot).cloud = cloud;
            }
        }
    }

    pub(in crate::game) fn dragon_event(&mut self, event: i32, pos: BlockPos, data: i32) {
        self.apply_effects([Effect::Event {
            except: None,
            event: LevelEvent {
                event,
                pos,
                data,
                // Everybody hears it die.
                global: event == ITS_DEATH,
            },
        }]);
    }

    /// Its fireball spreads out at the feet of somebody nearby.
    pub(in crate::game) fn burst_breath(&mut self, slot: Slot) {
        let ball = self.entities.fireball_mut(slot);
        ball.removed = true;
        let (pos, owner, body) = (ball.pos, ball.owner, ball.hitbox());
        let area = grown(body, [4., 2., 4.]);
        let near = self
            .bystanders(area)
            .into_iter()
            .map(|(_, at, _)| at)
            .filter(|&at| distance_squared(at, pos) < 16.)
            .min_by_key(|&at| crate::entity::Entities::section_rank(at));
        let mut cloud = breath(owner, near.unwrap_or(pos), 1);
        cloud.shrink = (7. - cloud.radius) / cloud.duration as f32;
        self.dragon_event(2006, block_at(pos), 1);
        self.spawn_cloud(cloud);
    }

    /// Every living thing in an area, stands included.
    fn bystanders(&self, area: Aabb) -> SmallVec<[(Living, [f64; 3], Aabb); 4]> {
        let mut found = self.living_targets(area);
        self.entities.visit_sections(&area, |slot| {
            if slot.pool() == crate::entity::STANDS && !self.entities.intangible(slot) {
                let stand = self.entities.stand(slot);
                if intersects(&area, &stand.bounds()) {
                    found.push((Living::Stand(slot), stand.pos, stand.bounds()));
                }
            }
        });
        found
    }

    fn dragon_batters(&mut self, slot: Slot, jaws: [Aabb; 2]) {
        let mob = self.entities.mob(slot);
        let (id, from) = (mob.id, Some((mob.id, mob.pos)));
        let dragon = self.dragon(slot);
        let (sitting, parts) = (dragon.phase.sitting(), *dragon.boxes());
        let body = parts[dragon::BODY];
        let middle = [0, 2].map(|i| (body.min[i] + body.max[i]) / 2.);
        for mut wing in WINGS.map(|wing| grown(parts[wing], [4., 2., 4.])) {
            wing.min[1] -= 2.;
            wing.max[1] -= 2.;
            for (victim, at, _) in self.bystanders(wing) {
                if victim.id(self) == id || self.unmoved(victim) {
                    continue;
                }
                let away = [at[0] - middle[0], at[2] - middle[1]];
                let scale = 4. / (away[0] * away[0] + away[1] * away[1]).max(0.1);
                let push = [away[0] * scale, 0.2, away[1] * scale];
                self.shove(victim, push);
                if !sitting && !self.struck_lately(victim) {
                    self.dragon_hurts(victim, 5., from);
                }
            }
        }
        for part in jaws {
            for (victim, ..) in self.living_targets(grown(part, [1.; 3])) {
                if victim.id(self) != id && !self.unmoved(victim) {
                    self.dragon_hurts(victim, 10., from);
                }
            }
        }
    }

    fn unmoved(&self, victim: Living) -> bool {
        matches!(victim, Living::Player(i) if self.players[i].game_mode == GameMode::Creative)
    }

    /// Whether another mob hit this one within the last two ticks.
    fn struck_lately(&self, victim: Living) -> bool {
        let Living::Mob(slot) = victim else {
            return false;
        };
        let mob = self.entities.mob(slot);
        let last = self.entities.attackers.get(&mob.id).map_or(0, |it| it.1);
        last + 2 >= mob.ticks
    }

    fn shove(&mut self, victim: Living, push: [f64; 3]) {
        let add = |velocity: &mut [f64; 3]| {
            for (axis, push) in velocity.iter_mut().zip(push) {
                *axis += push;
            }
        };
        match victim {
            // Nobody is told of this until a blow lands on top of it.
            Living::Player(index) => self.players[index].nudge(push),
            Living::Mob(slot) => {
                let mob = self.entities.mob_mut(slot);
                add(&mut mob.vel);
                mob.sync.mark_urgent();
                mob.wake();
            }
            Living::Stand(slot) => {
                let stand = self.entities.stand_mut(slot);
                add(&mut stand.vel);
                stand.set(crate::entity::stand::Flags::URGENT, true);
                stand.wake();
            }
        }
    }

    fn dragon_hurts(&mut self, victim: Living, amount: f32, from: Option<(i32, [f64; 3])>) {
        let kind = DamageKind::MobAttack;
        match victim {
            Living::Player(index) => {
                let player = &self.players[index];
                let [x, y, z] = player.motion.velocity();
                let y = if player.on_ground {
                    (y / 2.).min(0.)
                } else {
                    y
                };
                let push = match player.vitals.invulnerable_ticks {
                    ..=10 => [x / 2., y, z / 2.],
                    _ => [0.; 3],
                };
                let source = HitSource {
                    push,
                    ..HitSource::melee(from)
                };
                self.hurt_with_source(index, kind, amount, source);
            }
            Living::Mob(slot) => {
                self.damage_mob(slot, amount, kind.registry_name(), from, 0, false);
            }
            Living::Stand(slot) => {
                self.damage_stand(slot, amount, kind, HitSource::melee(from));
            }
        }
    }

    /// Flies its front through blocks. True if one of them stops it.
    fn dragon_breaks(&mut self, slot: Slot) -> bool {
        let parts = *self.dragon(slot).boxes();
        let mut blocked = false;
        let mut breaks = None;
        let mut doomed = SmallVec::<[BlockPos; 16]>::new();
        for bounds in &parts[HEAD..=dragon::BODY] {
            let min = block_at(bounds.min);
            let max = block_at(bounds.max);
            for x in min.x..=max.x {
                for y in min.y..=max.y {
                    for z in min.z..=max.z {
                        let at = BlockPos::new(x, y, z);
                        let state = self.world.block(at);
                        let kind = state.block().0;
                        if state.data().is_air() || tags::block::DRAGON_TRANSPARENT.contains(kind) {
                            continue;
                        }
                        let breaks = *breaks.get_or_insert_with(|| {
                            let rules = self.world.game_rules();
                            rules.get_bool("minecraft:mob_griefing", true)
                        });
                        if !breaks || tags::block::DRAGON_IMMUNE.contains(kind) {
                            blocked = true;
                            continue;
                        }
                        doomed.push(at);
                    }
                }
            }
            let broken = !doomed.is_empty()
                && self.edit_blocks(|level| {
                    // Any fluid is left behind.
                    let cleared = doomed.drain(..).map(|at| level.clear_block(at));
                    cleared.fold(false, |broken, cleared| broken | cleared)
                });
            if broken {
                let spot = [0, 1, 2].map(|i| {
                    let [min, max] = [min, max].map(|it| [it.x, it.y, it.z][i]);
                    min + self.rng.below((max - min + 1) as u32) as i32
                });
                let spot = BlockPos::new(spot[0], spot[1], spot[2]);
                self.dragon_event(2008, spot, 0);
            }
        }
        blocked
    }

    fn feed_dragon(&mut self, slot: Slot) {
        let crystal = self.dragon(slot).crystal;
        let feeding = self.live_crystal(crystal);
        let mob = self.entities.mob_mut(slot);
        if feeding && mob.ticks.is_multiple_of(10) && mob.health < mob.max_health() {
            mob.health = (mob.health + 1.).min(mob.max_health());
            mob.sync.dirty = true;
        }
        if !feeding && crystal != 0 {
            self.dragon_mut(slot).crystal = 0;
        }
        if self.rng.below(10) != 0 {
            return;
        }
        let mob = self.entities.mob(slot);
        let (pos, area) = (mob.pos, grown(mob.bbox(), [CRYSTAL_REACH; 3]));
        let mut nearest: Option<(f64, i32)> = None;
        self.entities.visit_sections(&area, |other| {
            if other.pool() != crate::entity::CRYSTALS {
                return;
            }
            let crystal = self.entities.crystal(other);
            let bounds = self.entities.bounds(other);
            if crystal.removed || !bounds.is_some_and(|it| intersects(&area, &it)) {
                return;
            }
            let far = distance_squared(crystal.pos, pos);
            if nearest.is_none_or(|(best, _)| far < best) {
                nearest = Some((far, crystal.id));
            }
        });
        self.dragon_mut(slot).crystal = nearest.map_or(0, |(_, id)| id);
    }

    fn live_crystal(&self, id: i32) -> bool {
        self.entities.by_id(id).is_some_and(|slot| {
            slot.pool() == crate::entity::CRYSTALS && !self.entities.crystal(slot).removed
        })
    }

    /// Hears that a crystal has gone, and who saw to it.
    pub(in crate::game) fn dragon_loses(
        &mut self,
        slot: Slot,
        crystal: i32,
        pos: [f64; 3],
        cause: Option<i32>,
    ) {
        if self.entities.mob(slot).health <= 0. {
            return;
        }
        let blamed = self.players.iter().filter(|it| hostile::attackable(it));
        let blamed = blamed.map(|it| (it.entity_id, it.position)).min_by(|a, b| {
            let far = |&(id, at): &(i32, _)| match Some(id) == cause {
                true => -1.,
                false => distance_squared(at, pos),
            };
            far(a).total_cmp(&far(b))
        });
        if self.dragon(slot).crystal == crystal {
            self.dragon_mut(slot).crystal = 0;
            let by = cause.and_then(|id| {
                let player = self.players.iter().find(|it| it.entity_id == id)?;
                Some((id, player.position))
            });
            let source = HitSource {
                part: HEAD as u8 + 1,
                ..HitSource::melee(by)
            };
            let kind = if by.is_some() {
                DamageKind::PlayerExplosion
            } else {
                DamageKind::Explosion
            };
            self.damage_mob_from(slot, 10., kind.registry_name(), source, 0, false);
        }
        if self.dragon(slot).phase == Phase::Circling
            && let Some((id, at)) = blamed
        {
            self.dragon_strafes(slot, Quarry { id, pos: at });
        }
    }

    fn dragon_strafes(&mut self, slot: Slot, prey: Quarry) {
        let crystals = self.spike_crystals();
        let world = &self.world;
        let mob = self.entities.mob_mut(slot);
        let pose = dragon::pose(mob);
        mob.sync.dirty = true;
        let rng = &mut self.rng;
        let dragon = mob.data_mut::<Dragon>().unwrap();
        dragon.wake(|| rng.next_u64() as i64);
        let points = dragon.waypoints(|x, z| {
            let chunk = world.loaded(ChunkPos::containing(f64::from(x), f64::from(z)));
            chunk.map_or(0, |chunk| chunk.height(3, x as usize & 15, z as usize & 15))
        });
        dragon.strafe(prey, pose.pos, &points, crystals);
    }

    /// Takes a blow for the dragon. The head feels it in full.
    pub(crate) fn hurt_dragon(
        &mut self,
        slot: Slot,
        amount: f32,
        source: &'static str,
        attack: HitSource,
        looting: u8,
        bypass: bool,
    ) -> bool {
        let kind = DamageKind::named(source).expect("registered damage type");
        let phase = self.dragon(slot).phase;
        if bypass && kind == DamageKind::GenericKill {
            // Nobody sees it go, but its fight is over all the same.
            let mob = self.entities.mob_mut(slot);
            mob.health = 0.;
            mob.death_ticks = 20;
            self.dragon_fell(slot);
            return true;
        }
        if self.entities.mob(slot).health <= 0. || phase == Phase::Dying {
            return false;
        }
        if phase.perched() && kind.has(tags::damage_type::CANNOT_HURT_PERCHING_ENDER_DRAGON) {
            self.singe(attack.direct);
            return false;
        }
        let amount = if attack.part == HEAD as u8 + 1 {
            amount
        } else {
            amount / 4. + amount.min(1.)
        };
        if amount < 0.01 {
            return false;
        }
        let by_player = attack
            .cause
            .is_some_and(|(id, _)| self.players.iter().any(|it| it.entity_id == id));
        if !by_player && !kind.has(tags::damage_type::ALWAYS_HURTS_ENDER_DRAGONS) {
            return true;
        }
        let before = self.entities.mob(slot).health;
        self.hurt_mob_from(slot, amount, source, attack, looting, bypass);
        let mob = self.entities.mob_mut(slot);
        let (now, most) = (mob.health, mob.max_health());
        if now >= before {
            return true;
        }
        if !phase.sitting() && now <= 0. {
            mob.health = 1.;
            mob.sync.dirty = true;
            self.dragon_mut(slot).enter(Phase::Dying);
        } else if phase.sitting() {
            let dragon = self.dragon_mut(slot);
            dragon.grievance += before - now;
            if dragon.grievance > most * 0.25 {
                dragon.grievance = 0.;
                dragon.enter(Phase::Leaving);
            }
        }
        true
    }

    /// Sets whatever bounced off it alight.
    fn singe(&mut self, id: Option<i32>) {
        let Some(slot) = id.and_then(|id| self.entities.by_id(id)) else {
            return;
        };
        if slot.pool() == crate::entity::ARROWS {
            let arrow = self.entities.arrow_mut(slot);
            arrow.fire = arrow.fire.max(20);
        }
    }

    fn fade_dragon(&mut self, slot: Slot) {
        let dragon = self.dragon_mut(slot);
        // Commands and files can hold any number.
        dragon.fading = dragon.fading.saturating_add(1);
        let fading = dragon.fading;
        let mob = self.entities.mob(slot);
        let at = block_at(mob.pos);
        if fading == 1 && !mob.flags.silent() {
            self.dragon_event(ITS_DEATH, at, 0);
        }
        if fading >= 155 && fading % 5 == 0 {
            self.dragon_pays(slot, 0.08);
        }
        let mob = self.entities.mob_mut(slot);
        mob.pos[1] += f64::from(0.1_f32);
        let pose = dragon::pose(mob);
        let dragon = mob.data_mut::<Dragon>().unwrap();
        dragon.arrange(&pose);
        let cloud = std::mem::take(&mut dragon.cloud);
        self.clear_breath(cloud);
        if fading >= FADE {
            self.dragon_pays(slot, 0.2);
            self.dragon_fell(slot);
            self.entities.mob_mut(slot).death_ticks = 20;
        }
    }

    /// Drops a share of its experience.
    fn dragon_pays(&mut self, slot: Slot, share: f32) {
        if self
            .world
            .game_rules()
            .get_bool("minecraft:mob_drops", true)
        {
            let mob = self.entities.mob(slot);
            let first = self.world.fight.as_ref().is_some_and(|fight| {
                !fight.record.killed_before && fight.record.dragon == mob.uuid.as_u128()
            });
            let total = if first { 12_000. } else { 500. };
            self.spawn_experience(mob.pos, (total * share) as i32);
        }
    }
}

fn grown(bounds: Aabb, by: [f64; 3]) -> Aabb {
    Aabb {
        min: std::array::from_fn(|i| bounds.min[i] - by[i]),
        max: std::array::from_fn(|i| bounds.max[i] + by[i]),
    }
}

/// A cloud of dragon's breath, as a fireball leaves it.
fn breath(owner: u128, pos: [f64; 3], strength: i32) -> crate::entity::cloud::Cloud {
    let harm = Compound::new()
        .with("id", "minecraft:instant_damage")
        .with("amplifier", strength as i8)
        .with("duration", 1);
    let contents = Compound::new().with("custom_effects", vec![glowberry_nbt::Tag::from(harm)]);
    let contents = crate::potion::cloud_contents(contents, 0.25).unwrap();
    let mut cloud =
        crate::entity::cloud::Cloud::new(crate::host::uuid().as_u128(), pos, owner, contents);
    cloud.breath = true;
    cloud.wait = 20;
    cloud.shrink = 0.;
    cloud.radius_on_use = 0.;
    cloud
}

#[cfg(test)]
mod tests;
