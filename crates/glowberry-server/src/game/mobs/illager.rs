use super::*;
use crate::entity::{
    Fangs,
    mob::{
        hostile::Hostile,
        navigation::Errand,
        vanilla::illager::{self, Role},
    },
};
use crate::game::{effects::Living, ray::Ray};
use glowberry_nbt::Tag;
use std::f64::consts::{PI, TAU};

pub(in crate::game) fn enchant_weapon(
    mob: &mut Mob,
    factor: f32,
    rng: &mut impl crate::container::enchanting::EnchantRandom,
) {
    if !matches!(
        mob.ty.hooks.attack,
        Some(AttackGoal::Raider(Role::Pillager | Role::Vindicator) | AttackGoal::Vex)
    ) || rng.fraction() >= 0.25 * factor
    {
        return;
    }
    let hand = mob.equipment("mainhand");
    if hand.is_empty() {
        return;
    }
    let enchanted = crate::game::lightning::enchant_gear(rng, factor, &hand);
    mob.hold(&enchanted);
}

impl Game {
    pub(crate) fn finalise_raider(&mut self, slot: Slot) {
        if !slot.is_mob() {
            return;
        }
        let mob = self.entities.mob_mut(slot);
        if !matches!(
            mob.ty.hooks.attack,
            Some(AttackGoal::Raider(_) | AttackGoal::Witch | AttackGoal::Vex)
        ) {
            return;
        }
        if tags::entity_type::ILLAGER.contains(mob.type_id.0) && self.rng.next_f32() < 0.06 {
            illager::banner(mob);
        }
        let factor = self
            .world
            .spawn_equipment_factor(crate::world::chunk::ChunkPos::containing(
                mob.pos[0], mob.pos[2],
            ));
        enchant_weapon(mob, factor, &mut self.rng);
    }

    pub(super) fn raider_goal(
        &mut self,
        slot: Slot,
        victim: Option<Living>,
        hostile: &Hostile,
        delayed: bool,
    ) -> Option<Target> {
        let attack = self.entities.mob(slot).ty.hooks.attack?;
        if attack == AttackGoal::Vex {
            return self.vex_goal(slot, victim);
        }
        if victim.is_some() {
            illager::celebrate(self.entities.mob_mut(slot), false);
        }
        if attack == AttackGoal::Raider(Role::Ravager) && self.ravager_busy(slot) {
            return Some(Target {
                feet: self.entities.mob(slot).pos,
                eyes: None,
                pursuit: Some(Pursuit::Hold),
            });
        }
        if delayed {
            self.entities.mob_mut(slot).set_aggressive(false);
            return None;
        }
        if attack == AttackGoal::Raider(Role::Illusioner)
            && let Some(goal) = self.illusion_goal(slot, victim)
        {
            return Some(goal);
        }
        let raid = victim.is_none().then(|| self.raid_of(slot)).flatten();
        let raiding = raid.is_some();
        let won = raid
            .is_some_and(|i| self.world.raids.list[i].status == crate::world::raids::Status::Loss);
        // A cast finishes before celebrating. Drinking keeps its own clock
        // and can overlap the celebration, even without another patient.
        if attack == AttackGoal::Raider(Role::Evoker)
            && won
            && self.entities.mob(slot).state[0] != 0
        {
            return self.evoker_goal(slot, None);
        }
        // An idle walk takes priority over a witch's celebration between patients.
        if won && attack == AttackGoal::Witch {
            let mob = self.entities.mob(slot);
            if mob.strolling() {
                return self.witch_goal(slot, None);
            }
            if mob.goal_update()
                && let Some(to) = self.whim_to_stroll(slot)
            {
                illager::celebrate(self.entities.mob_mut(slot), false);
                if self.sets_off(slot, to, Errand::Stroll) {
                    return self.witch_goal(slot, None);
                }
            }
        }
        let mob = self.entities.mob_mut(slot);
        if won || illager::celebrating(mob) {
            if won {
                mob.set_aggressive(false);
            }
            if mob.goal_update() || !won {
                illager::celebrate(mob, won);
            }
            if illager::celebrating(mob) {
                if attack == AttackGoal::Witch {
                    self.witch_goal(slot, None);
                }
                return Some(self.celebrate_raid(slot, attack));
            }
        }
        if attack == AttackGoal::Witch {
            let goal = self.witch_goal(slot, victim);
            return goal.or_else(|| raiding.then(|| self.raid_goal(slot))?);
        }
        if attack == AttackGoal::Raider(Role::Evoker) {
            let goal = self.evoker_goal(slot, victim);
            return goal.or_else(|| raiding.then(|| self.raid_goal(slot))?);
        }
        let mob = self.entities.mob(slot);
        let Some(victim) = victim else {
            self.entities.mob_mut(slot).set_aggressive(false);
            return if raiding {
                self.raid_goal(slot)
            } else {
                self.patrol_goal(slot)
            };
        };
        let (mut target, eyes, _) = self.melee_target(victim);
        if let Some(ranged) = &hostile.ranged
            && let Some(hand) = ranged.hand(mob)
        {
            let [x, y, z] = mob.pos;
            let visible =
                !Ray::between([x, y + mob.dimensions()[2], z], eyes).hits_collision(&self.world);
            target.pursuit = None;
            return Some(self.ranged_goal(slot, victim, ranged, hand, visible, target));
        }
        let melee = hostile.melee.as_ref()?;
        Some(self.melee_goal(slot, victim, melee, mob.goals.hostile(), None))
    }

    fn celebrate_raid(&mut self, slot: Slot, attack: AttackGoal) -> Target {
        let mob = self.entities.mob_mut(slot);
        let feet = mob.pos;
        if mob.goal_update() {
            if mob.on_ground && mob.vehicle == 0 && self.rng.below(25) == 0 {
                mob.vel[1] = 0.42_f32 as f64;
            }
            if !mob.flags.silent() && self.rng.below(50) == 0 {
                let sound = match attack {
                    AttackGoal::Raider(Role::Pillager) => "minecraft:entity.pillager.celebrate",
                    AttackGoal::Raider(Role::Vindicator) => "minecraft:entity.vindicator.celebrate",
                    AttackGoal::Raider(Role::Evoker) => "minecraft:entity.evoker.celebrate",
                    AttackGoal::Raider(Role::Ravager) => "minecraft:entity.ravager.celebrate",
                    AttackGoal::Raider(Role::Illusioner) => "minecraft:entity.illusioner.ambient",
                    AttackGoal::Witch => "minecraft:entity.witch.celebrate",
                    _ => unreachable!(),
                };
                let pitch = 1. + (self.rng.next_f32() - self.rng.next_f32()) * 0.2;
                self.entity_sound_from(sound, feet, 1., pitch, play::SoundSource::Hostile as i32);
            }
        }
        Target {
            feet,
            eyes: None,
            pursuit: Some(Pursuit::Hold),
        }
    }

    pub(super) fn tick_vex_life(&mut self, slot: Slot) {
        let mob = self.entities.mob_mut(slot);
        let ticks = illager::life(mob);
        if ticks == 0 || mob.health <= 0. {
            return;
        }
        mob.state[..4].copy_from_slice(&(if ticks == 1 { 20 } else { ticks - 1 }).to_ne_bytes());
        if ticks == 1 {
            self.damage_mob(slot, 1., "minecraft:starve", None, 0, false);
        }
    }

    fn vex_goal(&mut self, slot: Slot, victim: Option<Living>) -> Option<Target> {
        let mob = self.entities.mob(slot);
        let mut charging = mob.state[4] != 0;
        let mut hit = false;
        let mut target = None;
        if let Some(victim) = victim {
            let (mut look, eyes, bounds) = self.melee_target(victim);
            look.pursuit = None;
            target = Some(look);
            hit = charging && crate::entity::intersects(&mob.bbox(), &bounds);
            charging = !hit
                && (charging || (distance_squared(mob.pos, eyes) > 4. && self.rng.below(7) == 0));
        } else {
            charging = false;
        }
        let mob = self.entities.mob_mut(slot);
        mob.sync.dirty |= mob.state[4] != u8::from(charging);
        mob.state[4] = u8::from(charging);
        if let Some(look) = target
            && charging
        {
            let mut to = look.feet;
            to[1] = look.eyes.unwrap();
            let d = distance_squared(to, mob.pos).sqrt().max(0.1);
            for ((v, x), y) in mob.vel.iter_mut().zip(to).zip(mob.pos) {
                *v += (x - y) * 0.05 / d;
            }
        } else if self.rng.below(7) == 0 {
            let centre = mob
                .extra
                .as_ref()
                .and_then(|data| data.int_array("bound_pos"))
                .and_then(|a| <[i32; 3]>::try_from(a).ok())
                .map_or(mob.pos, |p| p.map(f64::from));
            for ((v, x), y) in mob.vel.iter_mut().zip(centre).zip(mob.pos) {
                *v += (x - y).clamp(-1., 1.) * 0.05 + (self.rng.next_f64() - 0.5) * 0.12;
            }
        }
        if hit && let Some(victim) = victim {
            self.strike_living(slot, victim, 4.);
        }
        target
    }

    fn blue_sheep(&mut self, pos: [f64; 3]) -> Option<i32> {
        if !self
            .world
            .game_rules()
            .get_bool("minecraft:mob_griefing", true)
        {
            return None;
        }
        let [x, y, z] = pos;
        let mut chosen = None;
        let mut count = 0;
        self.entities.visit_sections(
            &Aabb {
                min: [x - 16., y - 4., z - 16.],
                max: [x + 16., y + 4., z + 16.],
            },
            |s| {
                if !s.is_mob() {
                    return;
                }
                let sheep = self.entities.mob(s);
                if sheep.type_id.name() == "minecraft:sheep"
                    && sheep.health > 0.
                    && sheep.state[0] & 15 == 11
                {
                    count += 1;
                    if self.rng.below(count) == 0 {
                        chosen = Some(sheep.id);
                    }
                }
            },
        );
        chosen
    }

    fn illusion_goal(&mut self, slot: Slot, victim: Option<Living>) -> Option<Target> {
        use crate::effects::{Effect, EffectId};
        use illager::{Illusion, Spells};

        let mob = self.entities.mob(slot);
        let (id, pos, silent) = (mob.id, mob.pos, mob.flags.silent());
        let mut lock = mob.state[4];
        let mut spells = mob.data::<Spells>().copied().unwrap_or_default();
        let old = spells.pose;
        spells.mirror = spells.mirror.saturating_sub(1);
        spells.blind = spells.blind.saturating_sub(1);
        let mut sound = None;
        let mut cast = None;
        // The pose and wind-up follow goal updates. The lock in the save
        // counts every tick, including the first, and survives a reload alone.
        if mob.goal_update() {
            if lock == 0 {
                spells.pose = Illusion::None;
                if let Some(target) = victim {
                    if spells.mirror == 0 && mob.effects.level("minecraft:invisibility") == 0 {
                        spells.pose = Illusion::Mirror;
                        spells.mirror = 340;
                        sound = Some("minecraft:entity.illusioner.prepare_mirror");
                    } else if spells.blind == 0
                        && illager::last_blinded(mob) != target.id(self)
                        && self
                            .world
                            .regional_difficulty(ChunkPos::containing(pos[0], pos[2]))
                            > 2.
                    {
                        spells.pose = Illusion::Blind;
                        spells.blind = 180;
                        sound = Some("minecraft:entity.illusioner.prepare_blindness");
                        let target = target.id(self);
                        illager::remember_blindness(self.entities.mob_mut(slot), target);
                    }
                }
                if spells.pose != Illusion::None {
                    self.lower_weapon(slot);
                    let mob = self.entities.mob_mut(slot);
                    mob.set_aggressive(false);
                    mob.reset_navigation();
                    lock = 20;
                    spells.windup = 10;
                }
            }
            if victim.is_none() {
                spells.windup = 0;
            } else if spells.windup > 0 {
                spells.windup -= 1;
                if spells.windup == 0 {
                    sound = Some("minecraft:entity.illusioner.cast_spell");
                    cast = match spells.pose {
                        Illusion::Mirror => {
                            Some((Living::Mob(slot), "minecraft:invisibility", 1200))
                        }
                        Illusion::Blind => {
                            victim.map(|target| (target, "minecraft:blindness", 400))
                        }
                        Illusion::None => None,
                    };
                }
            }
        }
        let mob = self.entities.mob_mut(slot);
        mob.state[4] = lock.saturating_sub(1);
        mob.sync.dirty |= old != spells.pose;
        if spells.mirror == 0 && spells.blind == 0 {
            mob.data = None;
        } else if let Some(active) = mob.data_mut::<Spells>() {
            *active = spells;
        } else {
            mob.data = Some(Box::new(spells));
        }
        if let Some((target, name, ticks)) = cast {
            self.add_effect_from(
                target,
                Effect::new(EffectId::named(name).unwrap(), ticks, 0, true),
                Some(id),
            );
        }
        if let Some(sound) = sound
            && !silent
        {
            self.entity_sound_from(sound, pos, 1., 1., 5);
        }
        if lock == 0 && spells.pose == Illusion::None {
            return None;
        }
        let mut target = victim.map(|v| self.melee_target(v).0).unwrap_or(Target {
            feet: pos,
            eyes: None,
            pursuit: None,
        });
        target.pursuit = Some(Pursuit::Hold);
        Some(target)
    }

    // The cast locks movement for longer than the wind-up. The combat spells
    // have independent cooldowns, so fangs can follow a summon immediately.
    fn evoker_goal(&mut self, slot: Slot, victim: Option<Living>) -> Option<Target> {
        let mob = self.entities.mob(slot);
        let (pos, owner) = (mob.pos, mob.uuid.as_u128());
        let [mut lock, mut spell, a, b, mut fangs] = mob.state;
        let mut summon = u16::from_ne_bytes([a, b]);
        summon = summon.saturating_sub(1);
        fangs = fangs.saturating_sub(1);
        lock = lock.saturating_sub(1);
        let silent = mob.flags.silent();
        let mut wool_delay = mob.variant.saturating_sub(1);
        let mut flee = None;
        if lock == 0 {
            spell = 0;
            if victim.is_none()
                && wool_delay == 0
                && let Some(id) = self.blue_sheep(pos)
            {
                spell = 3;
                lock = 59;
                wool_delay = 140;
                self.entities.mob_mut(slot).data = Some(Box::new(id));
                if !silent {
                    self.entity_sound("minecraft:entity.evoker.prepare_wololo", pos, 1., 1.);
                }
            } else if victim.is_some() {
                let mut count = 0;
                if summon == 0 {
                    self.entities.visit_sections(
                        &Aabb {
                            min: pos.map(|p| p - 16.),
                            max: pos.map(|p| p + 16.),
                        },
                        |s| {
                            if s.is_mob() && self.entities.mob(s).type_id.name() == illager::VEX {
                                count += 1;
                            }
                        },
                    );
                }
                if summon == 0 && count <= self.rng.below(8) {
                    spell = 1;
                    lock = 100;
                    summon = 340;
                } else if fangs == 0 {
                    spell = 2;
                    lock = 40;
                    fangs = 100;
                }
                if spell == 0
                    && let Some(Living::Player(i)) = victim
                {
                    let from = self.players[i].position;
                    let d = distance_squared(pos, from);
                    if d < 64. {
                        flee = Some(super::companions::flee(
                            pos,
                            from,
                            if d < 49. { 1. } else { 0.6 },
                        ));
                    }
                }
                if spell != 0 && !silent {
                    self.entity_sound(
                        if spell == 2 {
                            "minecraft:entity.evoker.prepare_attack"
                        } else {
                            "minecraft:entity.evoker.prepare_summon"
                        },
                        pos,
                        1.,
                        1.,
                    );
                }
            }
        }
        let cast = matches!((spell, lock), (2, 22) | (1, 82));
        let [a, b] = summon.to_ne_bytes();
        let mob = self.entities.mob_mut(slot);
        mob.sync.dirty |= mob.state[1] != spell;
        mob.state = [lock, spell, a, b, fangs];
        mob.variant = wool_delay;
        if flee.is_some() {
            return flee;
        }
        if spell == 3
            && lock == 22
            && let Some(id) = mob.data::<i32>().copied()
        {
            mob.data = None;
            if let Some(s) = self.entities.by_id(id).filter(|s| s.is_mob()) {
                let sheep = self.entities.mob_mut(s);
                if sheep.health > 0. && sheep.state[0] & 15 == 11 {
                    sheep.state[0] = (sheep.state[0] & !15) | 14;
                    sheep.sync.dirty = true;
                    if !silent {
                        self.entity_sound("minecraft:entity.evoker.cast_spell", pos, 1., 1.);
                    }
                }
            }
        }
        if victim.is_none() && lock != 0 {
            return Some(Target {
                feet: pos,
                eyes: None,
                pursuit: Some(Pursuit::Hold),
            });
        }
        let victim = victim?;
        let (mut target, _, _) = self.melee_target(victim);
        target.pursuit = Some(Pursuit::Hold);
        if cast {
            if !self.entities.mob(slot).flags.silent() {
                self.entity_sound("minecraft:entity.evoker.cast_spell", pos, 1., 1.);
            }
            if spell == 1 {
                for _ in 0..3 {
                    let [x, y, z] = pos.map(|n| n.floor() as i32);
                    let bound = [
                        x + self.rng.below(5) as i32 - 2,
                        y + 1,
                        z + self.rng.below(5) as i32 - 2,
                    ];
                    let data = Compound::new()
                        .with("owner", Tag::int_array(saved::uuid_words(owner)))
                        .with("bound_pos", Tag::int_array(bound))
                        .with("life_ticks", 20 * (30 + self.rng.below(90) as i32));
                    let [x, y, z] = bound;
                    if let Ok(vex) = self.summon(
                        illager::VEX,
                        [x as f64 + 0.5, y as f64, z as f64 + 0.5],
                        data,
                    ) {
                        self.finalise_raider(vex);
                    }
                }
            } else if spell == 2 {
                self.cast_fangs(owner, pos, target.feet);
            }
        }
        Some(target)
    }

    fn cast_fangs(&mut self, owner: u128, pos: [f64; 3], target: [f64; 3]) {
        let angle = (target[2] - pos[2]).atan2(target[0] - pos[0]);
        let low = pos[1].min(target[1]).floor() as i32 - 1;
        let high = pos[1].max(target[1]).floor() as i32 + 1;
        let mut place = |radius: f64, yaw: f64, warmup: i32| {
            let x = pos[0] + yaw.cos() * radius;
            let z = pos[2] + yaw.sin() * radius;
            for y in (low..=high).rev() {
                let boxes = |y| {
                    self.world
                        .block(BlockPos::new(x.floor() as i32, y, z.floor() as i32))
                        .data()
                        .collision
                        .boxes()
                };
                if !boxes(y - 1).iter().any(|b| b.max[1] == 1.) {
                    continue;
                }
                let height = boxes(y).iter().map(|b| b.max[1]).fold(0., f64::max);
                self.entities.add_fangs(Fangs {
                    sync: Default::default(),
                    id: self.next_entity_id,
                    uuid: crate::host::uuid().as_u128(),
                    pos: [x, y as f64 + height, z],
                    yaw: yaw.to_degrees() as f32,
                    owner,
                    warmup,
                    on_ground: false,
                    saved: Default::default(),
                });
                self.next_entity_id += 1;
                break;
            }
        };
        if distance_squared(pos, target) < 9. {
            for i in 0..5 {
                place(1.5, angle + TAU * i as f64 / 5., 0);
            }
            for i in 0..8 {
                place(2.5, angle + TAU * i as f64 / 8. + PI * 0.4, 3);
            }
        } else {
            for i in 0..16 {
                place(1.25 * f64::from(i + 1), angle, i);
            }
        }
    }

    pub(super) fn tick_fangs(&mut self, slot: Slot) {
        let f = self.entities.fangs_mut(slot);
        f.warmup = f.warmup.saturating_sub(1);
        let id = f.id;
        if f.warmup == -1 {
            self.broadcast_entity(
                id,
                encode(&play::EntityEvent {
                    entity_id: id,
                    event: 4,
                }),
            );
        } else if f.warmup == -8 {
            let [x, y, z] = f.pos;
            let owner = f.owner;
            let source = HitSource {
                direct: Some(id),
                cause: self
                    .entities
                    .find_mob_by_uuid(owner)
                    .map(|s| (self.entities.mob(s).id, self.entities.mob(s).pos)),
                ..Default::default()
            };
            for (victim, _, _) in self.living_targets(Aabb {
                min: [x - 0.6, y, z - 0.6],
                max: [x + 0.6, y + 0.8, z + 0.6],
            }) {
                if let Living::Mob(s) = victim
                    && source.cause.is_some()
                    && self.fang_ally(owner, s)
                {
                    continue;
                }
                self.magic_damage(victim, 6., source);
            }
        }
    }

    fn fang_ally(&self, owner: u128, mut slot: Slot) -> bool {
        // Bound the walk in case a saved owner chain contains a cycle.
        for _ in 0..32 {
            let mob = self.entities.mob(slot);
            if mob.uuid.as_u128() == owner {
                return true;
            }
            if mob.ty.hooks.attack != Some(AttackGoal::Vex) {
                return tags::entity_type::ILLAGER_FRIENDS.contains(mob.type_id.0)
                    && self.entities.find_mob_by_uuid(owner).is_some_and(|s| {
                        tags::entity_type::ILLAGER_FRIENDS.contains(self.entities.mob(s).type_id.0)
                    });
            }
            let Some(parent) = mob
                .extra
                .as_ref()
                .and_then(|n| saved::read_uuid(n, "owner"))
                .and_then(|u| self.entities.find_mob_by_uuid(u))
            else {
                return false;
            };
            slot = parent;
        }
        false
    }

    pub(crate) fn ravager_collision(&mut self, slot: Slot) {
        let mob = self.entities.mob(slot);
        if mob.no_ai
            || !self
                .world
                .game_rules()
                .get_bool("minecraft:mob_griefing", true)
        {
            return;
        }
        let (bounds, on_ground) = (mob.bbox(), mob.on_ground);
        let [x0, y0, z0] = bounds.min.map(|n| (n - 0.2).floor() as i32);
        let [x1, y1, z1] = bounds.max.map(|n| (n + 0.2).floor() as i32);
        let mut level = blocks!(self);
        let mut broken = false;
        for z in z0..=z1 {
            for y in y0..=y1 {
                for x in x0..=x1 {
                    let pos = BlockPos::new(x, y, z);
                    if tags::block::LEAVES.contains(level.block(pos).block().0) {
                        level.break_unsupported(pos);
                        broken = true;
                    }
                }
            }
        }
        let effects = level.effects;
        if !broken && on_ground {
            self.entities.mob_mut(slot).vel[1] = 0.42;
        }
        self.apply_effects(effects);
    }

    pub(in crate::game) fn ravager_blocked(&mut self, id: i32, index: usize) {
        let Some(s) = self.entities.by_id(id).filter(|s| s.is_mob()) else {
            return;
        };
        let mob = self.entities.mob_mut(s);
        if mob.ty.hooks.attack != Some(AttackGoal::Raider(Role::Ravager)) || mob.state[2] > 0 {
            return;
        }
        let pos = mob.pos;
        let [x, _, z] = self.players[index].position;
        let (dx, dz) = (x - pos[0], z - pos[2]);
        let stun = self.rng.below(2) == 0;
        let push = if stun {
            let d = dx.abs().max(dz.abs()).sqrt();
            let scale = if d < 0.1 { 0. } else { 0.05 / (d * d.max(1.)) };
            [dx * scale, 0., dz * scale]
        } else {
            strong_push(dx, dz)
        };
        self.players[index].add_motion(push);
        if stun {
            mob.state[1] = 40;
            if !mob.flags.silent() {
                self.entity_sound("minecraft:entity.ravager.stunned", pos, 1., 1.);
            }
            self.broadcast_entity(
                id,
                encode(&play::EntityEvent {
                    entity_id: id,
                    event: 39,
                }),
            );
        }
    }

    fn ravager_busy(&mut self, slot: Slot) -> bool {
        let mob = self.entities.mob_mut(slot);
        let [attack, stun, roar, ..] = mob.state;
        mob.state[0] = attack.saturating_sub(1);
        mob.state[1] = stun.saturating_sub(1);
        mob.state[2] = if stun == 1 {
            20
        } else {
            roar.saturating_sub(1)
        };
        let (id, pos) = (mob.id, mob.pos);
        if stun == 1 && !mob.flags.silent() {
            self.entity_sound("minecraft:entity.ravager.roar", pos, 1., 1.);
        }
        if roar == 11 {
            self.broadcast_entity(
                id,
                encode(&play::EntityEvent {
                    entity_id: id,
                    event: 69,
                }),
            );
            let bounds = self.entities.mob(slot).bbox();
            for (victim, at, _) in self.living_targets(Aabb {
                min: bounds.min.map(|p| p - 4.),
                max: bounds.max.map(|p| p + 4.),
            }) {
                let dx = at[0] - pos[0];
                let dz = at[2] - pos[2];
                let push = strong_push(dx, dz);
                match victim {
                    Living::Player(i) if super::hostile::attackable(&self.players[i]) => {
                        self.hurt_from(i, DamageKind::MobAttack, 6., Some((id, pos)));
                    }
                    Living::Mob(s) => {
                        let other = self.entities.mob_mut(s);
                        if other.ty.hooks.attack == Some(AttackGoal::Raider(Role::Ravager)) {
                            continue;
                        }
                        for (v, d) in other.vel.iter_mut().zip(push) {
                            *v += d;
                        }
                        other.sync.mark_urgent();
                        if !matches!(other.ty.hooks.attack, Some(AttackGoal::Raider(_))) {
                            self.damage_mob(
                                s,
                                6.,
                                "minecraft:mob_attack",
                                Some((id, pos)),
                                0,
                                false,
                            );
                        }
                    }
                    _ => {}
                }
            }
            self.mob_event(slot, glowberry_data::game_event::ENTITY_ACTION, pos);
        }
        if attack > 0 {
            let mob = self.entities.mob_mut(slot);
            let mut state = mob.goals.hostile();
            state.attack_cooldown = state.attack_cooldown.saturating_sub(1);
            mob.goals.set_hostile(state);
        }
        attack > 0 || stun > 0 || roar > 0
    }
}

fn strong_push(dx: f64, dz: f64) -> [f64; 3] {
    let scale = 4. / (dx * dx + dz * dz).max(0.001);
    [dx * scale, 0.2, dz * scale]
}

pub(in crate::game) fn pair_fangs(f: &Fangs) -> Bytes {
    let shown = f.sync.shown(f.now());
    encode(&play::AddEntity {
        entity_id: f.id,
        uuid: uuid::Uuid::from_u128(f.uuid),
        kind: i32::from(EntityTypeId::from_name("minecraft:evoker_fangs").unwrap().0),
        position: shown.pos,
        yaw: shown.yaw,
        pitch: shown.pitch,
        head_yaw: shown.yaw,
        data: 0,
        velocity: f.saved.motion(),
    })
}

#[cfg(test)]
mod tests;
