//! What a sulphur cube does with the block inside it: takes it in, gives it
//! up, rolls when hit or shoved, burns, freezes and blows up.

use glowberry_data::{archetypes::Blast, game_event, tags};
use glowberry_protocol::{
    encode,
    item::ItemStack,
    packets::{
        block::Hand,
        play::{GameMode, SetEquipment},
    },
};

use super::{
    super::{effects::Living, explosion::Explosion},
    Game, Mob, Slot, Target,
    cube::Aim,
    distance_squared,
};
use crate::{
    block::{BlockWorld, dispenser},
    entity::{
        ARROWS, FALLING_BLOCKS, FIREBALLS, LARGE_FIREBALLS,
        mob::{
            AttackGoal, Blow, block_at, heading,
            vanilla::{
                cube,
                sulfur::{body, cargo, change, empty, laden, light, primed, settle, swallow},
            },
        },
    },
    vitals::DamageKind,
};

const BODY_SLOT: u8 = 6;
/// How far off an empty cube notices a block on the ground.
const NOSE: f64 = 8.;
/// It leaves blocks alone for this long after losing one to shears.
const SATED: i32 = 100;
/// The shares of a blow and the sound for a block it hasn't settled into, or
/// that no archetype has.
const UNKNOWN: ([f64; 2], &str) = ([0.33, 0.06], "minecraft:entity.sulfur_cube.regular.hit");
/// How close a player has to walk past its middle to send it rolling.
const SHOVE: f64 = 1.3;

/// The goal hook, which also runs for a cube without AI.
pub(crate) fn goal(game: &mut Game, slot: Slot, _: Option<Target>) -> Option<Target> {
    let mob = game.entities.mob_mut(slot);
    if mob.health <= 0. {
        return None;
    }
    if primed(mob) {
        change(mob, |cargo| cargo.fuse = (cargo.fuse - 1).max(0));
        // Without a blast it waits at zero for one.
        if cargo(mob).fuse == 0
            && let Some(blast) = cargo(mob).archetype.and_then(|kind| kind.blast)
        {
            game.burst_cube(slot, blast);
            return None;
        }
    } else if let Some(fuse) = fuse(mob) {
        let pos = block_at(mob.pos);
        let level = BlockWorld::new(&mut game.world, &game.rules, &mut game.changes);
        if level.is_powered(pos) {
            game.prime_cube(slot, fuse);
        }
    }
    let mob = game.entities.mob_mut(slot);
    settle(mob);
    if mob.no_ai {
        return None;
    }
    if cargo(mob).sated > 0 || cargo(mob).hushed > 0 {
        change(mob, |cargo| {
            cargo.sated = (cargo.sated - 1).max(0);
            cargo.hushed = cargo.hushed.saturating_sub(1);
        });
    }
    if laden(mob) {
        mob.yaw = (mob.yaw / 90.).round() * 90.;
        mob.head_yaw = mob.yaw;
        return None;
    }
    let Some(AttackGoal::Hop(hop)) = mob.ty.hooks.attack else {
        return None;
    };
    let aim = game.cube_lure(slot);
    game.hop_goal(slot, aim, hop)
}

/// The hand hook. Only items it has a use for count.
pub(crate) fn use_item(game: &mut Game, index: usize, slot: Slot, hand: Hand) -> bool {
    let player = &game.players[index];
    let creative = player.game_mode == GameMode::Creative;
    let held = player
        .inventory
        .slot(super::super::bows::hand_slot(player, hand))
        .clone();
    let off = hand == Hand::Off;
    let mob = game.entities.mob_mut(slot);
    let (pos, silent) = (mob.pos, mob.flags.silent());
    if mob.health <= 0. {
        return false;
    }
    if mob.age < 0 {
        if !mob.ty.is_food(held.item()) || !mob.can_grow() {
            return false;
        }
        mob.feed_baby();
        let volume = 0.4 * cube::size(mob) as f32;
        let sound = if cube::size(mob) == 1 {
            "minecraft:entity.small_sulfur_cube.eat"
        } else {
            "minecraft:entity.sulfur_cube.eat"
        };
        if !silent {
            let pitch = (game.rng.next_f32() - game.rng.next_f32()) * 0.2 + 1.5;
            game.entity_sound(sound, pos, volume, pitch);
        }
        if !creative {
            game.players[index].inventory.consume(off, 1);
        }
    } else if primed(mob) {
        return false;
    } else if accepts(mob, &held) {
        game.fill_cube(slot, &held.with_count(1));
        // The cube's own, before the player's.
        game.mob_event(slot, game_event::ENTITY_INTERACT, pos);
        if !creative {
            game.players[index].inventory.consume(off, 1);
        }
    } else if held.item().name() == "minecraft:shears" && laden(mob) {
        game.shear_cube(slot);
        game.damage_held_item(index, off, 1);
    } else if held.item().name() == "minecraft:flint_and_steel"
        && let Some(fuse) = fuse(mob)
        && game.prime_cube(slot, fuse)
    {
        let pitch = 0.8 + game.rng.next_f32() * 0.4;
        let at = [pos[0], pos[1] + 0.5, pos[2]];
        game.entity_sound_from("minecraft:item.flintandsteel.use", at, 1., pitch, 7);
        game.damage_held_item(index, off, 1);
    } else {
        return false;
    }
    let event = game_event::ENTITY_INTERACT;
    game.world.game_event(&game.rules, event, pos, false, None);
    true
}

/// The dispenser hook.
pub(crate) fn dispensed(
    game: &mut Game,
    slot: Slot,
    target: dispenser::Target,
    stack: &ItemStack,
) -> bool {
    let mob = game.entities.mob(slot);
    match target {
        dispenser::Target::Swallow if accepts(mob, stack) => {
            game.fill_cube(slot, &stack.with_count(1));
        }
        dispenser::Target::Shear if laden(mob) && !primed(mob) => game.shear_cube(slot),
        dispenser::Target::Ignite => {
            return fuse(mob).is_some_and(|fuse| game.prime_cube(slot, fuse));
        }
        _ => return false,
    }
    true
}

/// Fire and blasts light the fuse instead of hurting it. A blast leaves only
/// a little of it.
pub(crate) fn kindled(game: &mut Game, slot: Slot, kind: DamageKind) -> bool {
    let mob = game.entities.mob(slot);
    let Some(fuse) = fuse(mob).filter(|_| !primed(mob)) else {
        return false;
    };
    let fuse = if kind.has(tags::damage_type::IS_EXPLOSION) {
        fuse / 8 + game.rng.below((fuse / 4).max(1) as u32) as i32
    } else if kind.has(tags::damage_type::IS_FIRE) && mob.ticks > 1 {
        // In its first tick vanilla burns it before it looks at its block.
        fuse
    } else {
        return false;
    };
    game.prime_cube(slot, fuse)
}

/// A block turns a blow into a roll. The angle of the attacker's view past
/// the cube's middle counts as much as where they stand, and hitting it low
/// lifts it.
pub(crate) fn launch(game: &mut Game, slot: Slot, blow: &Blow) -> bool {
    let mob = game.entities.mob(slot);
    if !laden(mob) {
        return false;
    }
    let ([flat, tall], sound) = cargo(mob)
        .archetype
        .map_or(UNKNOWN, |kind| (kind.power, kind.hit_sound.name()));
    let Some(by) = game.striker(blow) else {
        return false;
    };
    let mob = game.entities.mob(slot);
    let (pos, silent) = (mob.pos, mob.flags.silent());
    let strength = if blow.extra > 0. {
        0.1 * blow.extra
    } else {
        0.4
    } * f64::from(blow.damage.sqrt())
        * mob.knockback_scale();
    let [dx, dz] = [pos[0] - by.feet[0], pos[2] - by.feet[2]];
    let distance = dx.hypot(dz);
    let slope = |y: f64| (y - by.eye) / distance.hypot(y - by.eye).max(1e-9);
    let [low, high] = [pos[1], pos[1] + mob.dimensions()[1]].map(slope);
    let look = -f64::from(by.pitch).to_radians().sin();
    let up = ((look - low) / (high - low)).clamp(0., 1.);
    let [a, b] = [(0.5 + up) * flat, (1.5 - up) * tall];
    let (sin, cos) = (0.8 * (pos[1] - by.feet[1]).atan2(distance)).sin_cos();
    let [a, b] = [a * cos - b * sin, a * sin + b * cos];
    let over = |part: f64, most: f64| if most > 0. { part.abs() / most } else { 0. };
    let excess = over(a, flat).max(over(b, tall)).max(1.);
    let towards = heading(dx, dz);
    let base = if blow.extra > 0. {
        by.yaw
    } else {
        let [x, z] = blow.source.direction.unwrap_or([dx, dz]);
        heading(x, z)
    };
    let miss = (towards - by.yaw + 180.).rem_euclid(360.) - 180.;
    let (sin, cos) = f64::from(base + 1.6 * miss).to_radians().sin_cos();
    let sideways = if distance > 0. {
        strength * a / excess
    } else {
        0.
    };
    let mob = game.entities.mob_mut(slot);
    mob.vel[0] -= sideways * sin;
    mob.vel[1] += strength * 3. * b / excess;
    mob.vel[2] += sideways * cos;
    mob.sync.mark_urgent();
    if !silent {
        game.entity_sound(sound, pos, 1., 1.);
    }
    true
}

pub(crate) fn after_move(game: &mut Game, slot: Slot) {
    let mob = game.entities.mob(slot);
    if mob.health <= 0. || mob.death_ticks >= 20 {
        return;
    }
    let Some(kind) = cargo(mob).archetype else {
        game.swallow_from_ground(slot);
        return;
    };
    if let Some((hurt, damage)) = kind.contact {
        for victim in game.nearby(usize::MAX, mob.bbox()) {
            match victim {
                Living::Mob(other) if other != slot => {
                    let full = cargo(game.entities.mob(other)).archetype.is_some();
                    if !full {
                        game.damage_mob(other, damage, hurt.registry_name(), None, 0, false);
                    }
                }
                Living::Player(index) => {
                    game.hurt(index, hurt, damage);
                }
                _ => {}
            }
        }
    }
    let mob = game.entities.mob(slot);
    if kind.frost > 0. && mob.on_ground && mob.vehicle == 0 {
        game.frost_walk(mob.pos, kind.frost);
    }
    game.shove_cube(slot);
}

/// Whether it would take this block in, in place of any other.
fn accepts(mob: &Mob, stack: &ItemStack) -> bool {
    mob.age >= 0
        && !primed(mob)
        && tags::item::SULFUR_CUBE_SWALLOWABLE.contains(stack.item().0)
        && body(mob).item() != stack.item()
}

fn fuse(mob: &Mob) -> Option<i32> {
    let blast = cargo(mob).archetype?.blast?;
    laden(mob).then_some(blast.fuse)
}

/// Where a blow came from.
struct Striker {
    feet: [f64; 3],
    eye: f64,
    yaw: f32,
    pitch: f32,
}

impl Game {
    fn striker(&self, blow: &Blow) -> Option<Striker> {
        let cause = blow.source.cause;
        let id = cause.map(|(id, _)| id).or(blow.source.direct)?;
        if let Some(player) = self.players.iter().find(|p| p.entity_id == id) {
            return Some(Striker {
                feet: player.position,
                eye: player.actor().eye_position()[1],
                yaw: player.yaw,
                pitch: player.pitch,
            });
        }
        let slot = self.entities.by_id(id)?;
        let (_, _, pos) = self.entities.identity(slot);
        let [yaw, pitch] = match slot.pool() {
            ARROWS => self.entities.arrow(slot).rotation,
            FIREBALLS | LARGE_FIREBALLS => self.entities.fireball(slot).rotation,
            FALLING_BLOCKS => [0.; 2],
            _ if slot.is_mob() => {
                let mob = self.entities.mob(slot);
                [mob.head_yaw, mob.pitch]
            }
            // An egg nobody threw knocks it about like anything else.
            _ => return None,
        };
        let feet = cause.map_or(pos, |(_, at)| at);
        Some(Striker {
            feet,
            eye: feet[1] + self.entities.eye_height(slot),
            yaw,
            pitch,
        })
    }

    /// The nearest player holding something it wants, or else the nearest
    /// block on the ground that it could take in.
    fn cube_lure(&self, slot: Slot) -> Option<Aim> {
        let mob = self.entities.mob(slot);
        let range = mob.registered_attribute("minecraft:tempt_range")?;
        let wants = |stack: &ItemStack| {
            if mob.age < 0 {
                mob.ty.is_food(stack.item())
            } else {
                tags::item::SULFUR_CUBE_SWALLOWABLE.contains(stack.item().0)
            }
        };
        let near = |a: &[f64; 3], b: &[f64; 3]| {
            distance_squared(mob.pos, *a).total_cmp(&distance_squared(mob.pos, *b))
        };
        let holder = self
            .players
            .iter()
            .filter(|p| !p.vitals.is_dead() && p.game_mode != GameMode::Spectator)
            .filter(|p| wants(p.inventory.main_hand()) || wants(p.inventory.off_hand()))
            .map(|p| p.position)
            .filter(|&at| distance_squared(mob.pos, at) <= range * range)
            .min_by(near);
        let lure = holder.or_else(|| {
            if mob.age < 0 || cargo(mob).sated > 0 || !self.entities.has_items() {
                return None;
            }
            let mut area = mob.bbox();
            for axis in 0..3 {
                area.min[axis] -= NOSE;
                area.max[axis] += NOSE;
            }
            let mut best: Option<[f64; 3]> = None;
            self.entities.visit_items_in(&area, |other| {
                let item = self.entities.item(other);
                if item.pickup_delay == 0
                    && wants(&item.stack)
                    && best.is_none_or(|best| near(&item.pos, &best).is_lt())
                {
                    best = Some(item.pos);
                }
            });
            best
        })?;
        let stop = mob.dimensions()[0].max(1.);
        Some(Aim {
            pos: lure,
            turns: mob.goal_update(),
            eager: true,
            arrived: distance_squared(mob.pos, lure) < stop * stop,
        })
    }

    fn swallow_from_ground(&mut self, slot: Slot) {
        let mob = self.entities.mob(slot);
        if !self.entities.has_items()
            || mob.age < 0
            || laden(mob)
            || cargo(mob).sated > 0
            || !mob.picks_up_loot()
            || !self
                .world
                .game_rules()
                .get_bool("minecraft:mob_griefing", true)
        {
            return;
        }
        let mut area = mob.bbox();
        for axis in [0, 2] {
            area.min[axis] -= 1.;
            area.max[axis] += 1.;
        }
        let mut found = None;
        self.entities.visit_items_in(&area, |other| {
            let item = self.entities.item(other);
            if found.is_none() && item.pickup_delay == 0 && accepts(mob, &item.stack) {
                found = Some(other);
            }
        });
        if let Some(item) = found {
            let block = self.entities.item(item).stack.with_count(1);
            self.fill_cube(slot, &block);
            self.take_from_ground(slot, item, &block);
        }
    }

    /// Puts a block in, dropping the one it replaces.
    fn fill_cube(&mut self, slot: Slot, block: &ItemStack) {
        let old = empty(self.entities.mob_mut(slot));
        self.drop_from_cube(slot, old);
        let mob = self.entities.mob_mut(slot);
        swallow(mob, block);
        let (pos, silent, fresh) = (mob.pos, mob.flags.silent(), mob.ticks == 0);
        let event = if crate::inventory::equipment_slot(block).is_some() {
            game_event::EQUIP
        } else {
            game_event::UNEQUIP
        };
        if !fresh {
            self.mob_event(slot, event, pos);
        }
        if !silent {
            self.entity_sound("minecraft:entity.sulfur_cube.absorb", pos, 1., 1.);
        }
        self.show_cargo(slot);
    }

    fn shear_cube(&mut self, slot: Slot) {
        let mob = self.entities.mob_mut(slot);
        let block = empty(mob);
        change(mob, |cargo| cargo.sated = SATED);
        let (pos, silent, fresh) = (mob.pos, mob.flags.silent(), mob.ticks == 0);
        if !fresh {
            self.mob_event(slot, game_event::UNEQUIP, pos);
        }
        self.world
            .game_event(&self.rules, game_event::SHEAR, pos, false, None);
        if !silent {
            self.entity_sound("minecraft:entity.sulfur_cube.eject", pos, 1., 1.);
        }
        self.drop_from_cube(slot, block);
        self.show_cargo(slot);
    }

    fn drop_from_cube(&mut self, slot: Slot, block: ItemStack) {
        if !block.is_empty() {
            let mob = self.entities.mob(slot);
            let [x, y, z] = mob.pos;
            let top = [x, y + mob.dimensions()[1], z];
            self.mob_drop(top, block);
        }
    }

    pub(in crate::game) fn show_cargo(&mut self, slot: Slot) {
        let mob = self.entities.mob(slot);
        let (id, block) = (mob.id, body(mob));
        self.broadcast_entity(
            id,
            encode(&SetEquipment {
                entity_id: id,
                slots: &[(BODY_SLOT, block)],
            }),
        );
    }

    fn prime_cube(&mut self, slot: Slot, fuse: i32) -> bool {
        if primed(self.entities.mob(slot)) || !self.tnt_explodes() {
            return false;
        }
        let mob = self.entities.mob_mut(slot);
        light(mob, fuse);
        mob.flags.set_invulnerable();
        mob.sync.dirty = true;
        let (pos, silent) = (mob.pos, mob.flags.silent());
        let volume = 0.4 * cube::size(mob) as f32;
        self.mob_event(slot, game_event::PRIME_FUSE, pos);
        if !silent {
            let pitch = (self.rng.next_f32() - self.rng.next_f32()) * 0.2 + 1.;
            self.entity_sound("minecraft:entity.tnt.primed", pos, volume, pitch);
        }
        true
    }

    fn tnt_explodes(&self) -> bool {
        let rules = self.world.game_rules();
        rules.get_bool("minecraft:tnt_explodes", true)
    }

    /// The end of the fuse. Nothing is left of it, even where TNT is off.
    fn burst_cube(&mut self, slot: Slot, blast: Blast) {
        let mob = self.entities.mob_mut(slot);
        mob.death_ticks = 20;
        let mut explosion = Explosion::mob(mob, blast.power);
        explosion.centre[1] += mob.dimensions()[1] * 0.0625;
        explosion.fire = blast.fire;
        if self.tnt_explodes() {
            self.explode(explosion);
        }
    }

    /// Players rolling a full cube along as they walk into it.
    fn shove_cube(&mut self, slot: Slot) {
        for index in 0..self.players.len() {
            let mob = self.entities.mob(slot);
            let Some(kind) = cargo(mob).archetype else {
                return;
            };
            let player = &self.players[index];
            let stride = distance_squared(player.position, player.last_tick_position).sqrt();
            if stride == 0.
                || player.vitals.is_dead()
                || player.game_mode == GameMode::Spectator
                || player.controls.vehicle != 0
            {
                continue;
            }
            let away = [0, 2].map(|axis| mob.pos[axis] - player.position[axis]);
            let distance = away[0].hypot(away[1]);
            let (body, cube) = (player.hitbox(), mob.bbox());
            let level = body.min[1] < cube.max[1] && body.max[1] > cube.min[1];
            // The reach is the same for every size.
            if !level || distance == 0. || distance >= SHOVE {
                continue;
            }
            let push = (0.6 * stride).min(0.5) * mob.knockback_scale();
            let loud =
                push > kind.push_sound_threshold && cargo(mob).hushed == 0 && !mob.flags.silent();
            let mob = self.entities.mob_mut(slot);
            mob.vel[0] += push * away[0] / distance;
            mob.vel[2] += push * away[1] / distance;
            if mob.on_ground && !mob.flags.no_gravity() {
                mob.vel[1] += 0.3 * push;
            }
            mob.sync.mark_urgent();
            if loud {
                change(mob, |cargo| cargo.hushed = kind.push_sound_ticks);
                let pos = mob.pos;
                self.entity_sound(kind.push_sound.name(), pos, 1., 1.);
            }
        }
    }
}

#[cfg(test)]
mod tests;
