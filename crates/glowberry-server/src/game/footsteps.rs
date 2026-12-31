//! What a body sounds like as it walks, swims, falls and goes into water,
//! built to the step scripts of `tools/mob-probe`.

use glowberry_data::{BlockState, SoundEventId, block, game_event, tags};
use glowberry_protocol::{
    encode,
    packets::{block::Sound, play},
};

use super::{Game, GameMode, mobs::distance_squared, riding::controls};
use crate::{
    block::LandingRule,
    entity::Slot,
    entity::current::Immersion,
    entity::mob::{Footstep, Load, Mob, MobSound, Noise, Tread, Underfoot, block_at, stroke},
    entity::physics::{has_footholds, in_water},
    game::mobs::earshot,
    vitals::Landing,
};

pub(super) const PLAYER: i32 = 7;
/// How loud a step on a block is, for a sound group of volume 1.
const STEP: f32 = 0.15;

impl Game {
    pub(super) fn overheard(&self, pos: [f64; 3], volume: f32) -> bool {
        let range = earshot(volume);
        self.players
            .iter()
            .any(|player| distance_squared(pos, player.position) < range * range)
    }

    /// A mob has come to the end of a stride. `before` is where its last move
    /// started, which can still be what holds it up.
    pub(super) fn mob_tread(&mut self, slot: Slot, tread: Tread, before: [f64; 3]) {
        let mob = self.entities.mob(slot);
        let (pos, reach, silent) = (mob.pos, mob.dimensions()[0] * 0.5, mob.flags.silent());
        let from = mob.sound_source();
        if let Tread::Flap(sound) = tread {
            if let Some(name) = sound
                && !silent
                && self.overheard(pos, STEP)
            {
                self.entity_sound_from(name, pos, STEP, 1., from);
            }
            return self.mob_event(slot, game_event::FLAP, pos);
        }
        if let Tread::Swim(speed) = tread {
            let noises = (mob.ty.sounds.noises)(mob);
            let volume = (noises.stroke)(match self.rein_speed(mob) {
                Some(speed) => speed * 0.4,
                None => speed * 0.35,
            });
            if !silent && !noises.swim.is_empty() && self.overheard(pos, volume) {
                let name = noises.swim;
                let pitch = self.wet_pitch();
                self.entity_sound_from(name, pos, volume, pitch, from);
            }
            return self.mob_event(slot, game_event::SWIM, pos);
        }
        match mob.ty.sounds.footstep {
            Footstep::Silent => {}
            Footstep::Own(volume) => self.mob_sound(slot, MobSound::Step, volume),
            Footstep::Block if silent => {}
            Footstep::Block => self.step_on_floor(pos, before, reach, from),
            Footstep::Varied(pick) => {
                let load = match self.entities.links.riders(mob.id).next() {
                    None => Load::Nothing,
                    Some(id) => match self.players.iter().find(|p| p.entity_id == id) {
                        Some(player) if !player.controls.input.onwards() => Load::Idler,
                        _ => Load::Rider,
                    },
                };
                let under = (!silent && self.overheard(pos, 1.)).then(|| Underfoot {
                    floor: self.world.tread_floor(pos, before, reach),
                    feet: self.world.block(block_at(pos)),
                });
                let heard = under.is_some();
                if let Some((name, volume)) = pick(self.entities.mob_mut(slot), load, under)
                    && heard
                {
                    self.entity_sound_from(name, pos, volume, 1., from);
                }
            }
        }
        self.world
            .foot_event(&self.rules, game_event::STEP, pos, before, reach, false);
    }

    /// The step of a body with no sound of its own.
    pub(super) fn step_on_floor(
        &mut self,
        pos: [f64; 3],
        before: [f64; 3],
        reach: f64,
        source: i32,
    ) {
        if self.overheard(pos, 1.) {
            let floor = self.world.tread_floor(pos, before, reach);
            self.floor_step(floor, pos, STEP, 1., source, None);
        }
    }

    /// The sound of a step on `floor`, for everybody near but `except`.
    pub(super) fn floor_step(
        &mut self,
        floor: BlockState,
        pos: [f64; 3],
        volume: f32,
        pitch: f32,
        source: i32,
        except: Option<usize>,
    ) {
        let group = floor.block().data().sound_group();
        if floor != block::AIR
            && let Some(sound) = group.step_sound
        {
            let (volume, pitch) = (group.volume * volume, group.pitch * pitch);
            self.body_sound(sound.name(), pos, volume, pitch, source, except);
        }
    }

    /// As `entity_sound_from`, for everybody but `except`.
    pub(super) fn body_sound<'a>(
        &mut self,
        noise: impl Into<Noise<'a>>,
        position: [f64; 3],
        volume: f32,
        pitch: f32,
        source: i32,
        except: Option<usize>,
    ) {
        let Noise { name, range } = noise.into();
        if name.is_empty() {
            return;
        }
        let known = SoundEventId::from_name(name).filter(|_| range.is_none());
        // The redstone probe hears sounds at their source, even with nobody nearby.
        #[cfg(test)]
        if let (Some(trace), Some(sound)) = (&mut self.world.trace, known) {
            trace.push(crate::world::Traced::Sound(Sound {
                sound,
                source,
                position,
                volume,
                pitch,
                seed: 0,
            }));
        }
        let reach = range.map_or_else(|| earshot(volume), f64::from);
        self.broadcast_entity_sound(position, reach, except, |seed| {
            let Some(sound) = known else {
                return encode(&play::Sound {
                    id: name,
                    fixed_range: range,
                    source,
                    position,
                    volume,
                    pitch,
                    seed,
                });
            };
            encode(&Sound {
                sound,
                source,
                position,
                volume,
                pitch,
                seed,
            })
        });
    }

    fn wet_pitch(&mut self) -> f32 {
        1. + (self.rng.next_f32() - self.rng.next_f32()) * 0.4
    }

    /// Whoever holds the reins strikes the water for their mount, at a speed
    /// of their own. That is what they pick up as they sink into the saddle,
    /// before the mount's turn seats them again.
    fn rein_speed(&self, mob: &Mob) -> Option<f32> {
        let driver = self.entities.links.riders(mob.id).next()?;
        let driver = self.players.iter().find(|p| p.entity_id == driver)?;
        if !controls(driver, mob) {
            return None;
        }
        Some(Self::driver_speed(
            driver.controls.reported,
            in_water(&self.world, driver.last_tick_position),
        ))
    }

    fn driver_speed(reported: bool, wet: bool) -> f32 {
        let sinks = if wet {
            |speed: f32| speed * 0.8 + 0.005
        } else {
            |speed: f32| (speed + 0.08) * 0.98
        };
        // A client moves its mount after the driver's own turn.
        if reported {
            sinks(sinks(0.))
        } else {
            sinks(0.)
        }
    }

    pub(super) fn mob_splash(&mut self, slot: Slot, pos: [f64; 3], speed: f32) {
        let mob = self.entities.mob(slot);
        let volume = match self.rein_speed(mob) {
            Some(speed) => speed * 0.9,
            None => speed * 0.2,
        }
        .min(1.);
        if !mob.flags.silent() && self.overheard(pos, volume) {
            let name = (mob.ty.sounds.noises)(mob).splash;
            let from = mob.sound_source();
            let pitch = self.wet_pitch();
            self.entity_sound_from(name, pos, volume, pitch, from);
        }
        self.mob_event(slot, game_event::SPLASH, pos);
    }

    pub(super) fn landing_dust(&self, pos: [f64; 3], floor: BlockState, excess: f32) {
        self.send_block_particles(play::BlockParticles {
            state: floor.0.into(),
            position: pos,
            delta: [0.0; 3],
            speed: 0.15,
            count: (30. + excess * 10.).min(375.) as i32,
        });
    }

    /// A mob takes `damage` from a fall.
    pub(super) fn mob_crash(&mut self, slot: Slot, damage: f32) {
        let mob = self.entities.mob(slot);
        let (pos, silent) = (mob.pos, mob.flags.silent());
        if !mob.ty.hooks.lifeless && (silent || !self.overheard(pos, 1.)) {
            return;
        }
        let from = mob.sound_source();
        let noises = (mob.ty.sounds.noises)(mob);
        let name = if damage > 4. {
            noises.big_fall
        } else {
            noises.small_fall
        };
        let lifeless = mob.ty.hooks.lifeless;
        if !silent {
            self.entity_sound_from(name, pos, 1., 1., from);
        }
        if lifeless {
            self.thud(pos, damage, silent);
        } else if !silent {
            self.floor_fall(pos, from, None);
        }
    }

    pub(super) fn floor_fall(&mut self, pos: [f64; 3], source: i32, except: Option<usize>) {
        let [x, y, z] = pos;
        let floor = self.world.block(block_at([x, y - 0.2, z]));
        let group = floor.block().data().sound_group();
        if !floor.data().is_air()
            && let Some(sound) = group.fall_sound
        {
            let (volume, pitch) = (group.volume * 0.5, group.pitch * 0.75);
            self.body_sound(sound.name(), pos, volume, pitch, source, except);
            // Honey says it twice.
            if self.world.block_rules.landing(floor) == LandingRule::Sticky {
                self.body_sound(sound.name(), pos, volume, pitch, source, except);
            }
        }
    }

    /// What powder snow and honey say to a landing, whether or not it hurts.
    /// `falls` are the body's own thuds, a small one and a big one.
    pub(super) fn cushion(
        &mut self,
        landing: Landing,
        pos: [f64; 3],
        [small, big]: [&str; 2],
        source: i32,
        except: Option<usize>,
    ) {
        let name = match landing.rule {
            LandingRule::Powder if landing.distance >= 7. => big,
            LandingRule::Powder if landing.distance >= 4. => small,
            LandingRule::Sticky => "minecraft:block.honey_block.slide",
            _ => return,
        };
        self.body_sound(name, pos, 1., 1., source, except);
    }
}

/// How a player's step on two blocks at once sounds.
enum Layers {
    /// The block their feet are in and, fainter, the one below.
    Both,
    /// Only the block their feet are in.
    Upper,
    Floor,
}

fn layers(feet: BlockState) -> Layers {
    let feet = feet.block().0;
    if tags::block::COMBINATION_STEP_SOUND_BLOCKS.contains(feet) {
        Layers::Both
    } else if tags::block::INSIDE_STEP_SOUND_BLOCKS.contains(feet) {
        Layers::Upper
    } else {
        Layers::Floor
    }
}

/// Others hear a player's own noises from the server. Their own client has
/// already played them.
impl Game {
    /// A current can move the feet without a change in reported position.
    pub(super) fn player_tread(
        &mut self,
        index: usize,
        before: [f64; 3],
        was_on_ground: bool,
        in_water: bool,
        drift: Option<[f64; 3]>,
    ) {
        let player = &mut self.players[index];
        if player.flying || player.game_mode == GameMode::Spectator {
            return;
        }
        let (pos, sneaking, on_ground) = (player.position, player.sneaking, player.on_ground);
        let [x, y, z] = drift.unwrap_or_else(|| std::array::from_fn(|i| pos[i] - before[i]));
        let climbs = y != 0. && has_footholds(&self.world, pos);
        // Strides add up in the air too, for a single step on landing. Careful
        // feet make no steps at all.
        if climbs || !(sneaking && on_ground) {
            let flat = x * x + z * z;
            let distance = if climbs { flat + y * y } else { flat }.sqrt();
            player.step_distance += distance as f32 * 0.6;
        }
        let landing = !was_on_ground && on_ground && player.vitals.fall_distance > 0.;
        let treads = player.step_distance > 1. && (on_ground || climbs || in_water);
        if treads {
            player.step_distance = player.step_distance.fract();
        }
        let entering = in_water
            && drift.is_none()
            && !crate::entity::physics::in_water(
                &self.world,
                [before[0], before[1] + 0.001, before[2]],
            );
        if entering {
            player.motion.splashed();
            // A reported fall goes on for a tick before the water stops it.
            let mut speed = player.motion.velocity();
            if speed[1] < 0. {
                speed[1] = (speed[1] - 0.08) * 0.98;
            }
            self.player_splash(index, speed);
        }
        if landing && !in_water {
            self.world.foot_event(
                &self.rules,
                game_event::HIT_GROUND,
                pos,
                before,
                0.3,
                sneaking,
            );
        }
        if !treads {
            return;
        }
        if in_water {
            let speed = drift.unwrap_or_else(|| self.players[index].motion.velocity());
            self.player_noise(index, "minecraft:entity.player.swim", stroke(speed) * 0.35);
        }
        // Water can take a stride owed from the air before the first grounded step.
        if climbs || on_ground && (!in_water || entering || was_on_ground) {
            self.player_step(index, before, in_water);
        } else if !sneaking {
            return self
                .world
                .game_event(&self.rules, game_event::SWIM, pos, false, None);
        }
        self.world
            .foot_event(&self.rules, game_event::STEP, pos, before, 0.3, sneaking);
    }

    fn player_step(&mut self, index: usize, before: [f64; 3], wading: bool) {
        let pos = self.players[index].position;
        let except = Some(index);
        if !self.others_near(index, 1.) {
            return;
        }
        let floor = self.world.tread_floor(pos, before, 0.3);
        if wading {
            return self.floor_step(floor, pos, STEP / 3., 0.8, PLAYER, except);
        }
        let feet = self.world.block(block_at(pos));
        match layers(feet) {
            Layers::Both => {
                self.floor_step(feet, pos, STEP, 1., PLAYER, except);
                if feet != floor {
                    self.floor_step(floor, pos, STEP / 3., 0.8, PLAYER, except);
                }
            }
            Layers::Upper => self.floor_step(feet, pos, STEP, 1., PLAYER, except),
            Layers::Floor => self.floor_step(floor, pos, STEP, 1., PLAYER, except),
        }
    }

    pub(super) fn vehicle_splash(
        &mut self,
        slot: Slot,
        pos: [f64; 3],
        velocity: [f64; 3],
        driver: Option<bool>,
    ) {
        self.world
            .game_event(&self.rules, game_event::SPLASH, pos, false, None);
        if self
            .entities
            .saved_fields(slot)
            .1
            .and_then(|nbt| nbt.bool("Silent"))
            == Some(true)
        {
            return;
        }
        let volume = match driver {
            Some(reported) => Self::driver_speed(reported, false) * 0.9,
            None => (stroke(velocity) * 0.2).min(1.),
        };
        if self.overheard(pos, volume) {
            let pitch = self.wet_pitch();
            self.entity_sound_from("minecraft:entity.generic.splash", pos, volume, pitch, 6);
        }
    }

    /// Anything but a living body goes into water.
    pub(super) fn body_splashes(&mut self, slot: Slot) {
        if self.world.listening() {
            let pos = self.entities.identity(slot).2;
            self.world
                .game_event(&self.rules, game_event::SPLASH, pos, false, None);
        }
    }

    /// Anything but a living body comes to rest on the ground.
    pub(super) fn body_lands(&mut self, slot: Slot, before: [f64; 3]) {
        if self.world.listening()
            && let Some(bounds) = self.entities.bounds(slot)
        {
            let pos = self.entities.identity(slot).2;
            let half = (bounds.max[0] - bounds.min[0]) * 0.5;
            self.world.foot_event(
                &self.rules,
                game_event::HIT_GROUND,
                pos,
                before,
                half,
                false,
            );
        }
    }

    /// The same, for one whose fall is over once it is on the ground. Water
    /// takes the fall away first.
    pub(super) fn body_came_down(&mut self, slot: Slot, before: [f64; 3], on_ground: bool) {
        if on_ground
            && self.entities.identity(slot).2[1] < before[1]
            && self.world.listening()
            && self
                .entities
                .bounds(slot)
                .is_some_and(|bounds| !Immersion::touches_water(&self.world, bounds))
        {
            self.body_lands(slot, before);
        }
    }

    pub(super) fn player_splash(&mut self, index: usize, speed: [f64; 3]) {
        let pos = self.players[index].position;
        self.world
            .game_event(&self.rules, game_event::SPLASH, pos, false, None);
        let volume = (stroke(speed) * 0.2).min(1.);
        let name = if volume < 0.25 {
            "minecraft:entity.player.splash"
        } else {
            "minecraft:entity.player.splash.high_speed"
        };
        self.player_noise(index, name, volume);
    }

    fn player_noise(&mut self, index: usize, name: &str, volume: f32) {
        if self.others_near(index, volume) {
            let pos = self.players[index].position;
            let pitch = self.wet_pitch();
            self.body_sound(name, pos, volume, pitch, PLAYER, Some(index));
        }
    }

    /// A player takes `damage` from a fall.
    pub(super) fn player_crash(&mut self, index: usize, damage: f32) {
        if !self.others_near(index, 1.) {
            return;
        }
        let pos = self.players[index].position;
        let name = if damage > 4. {
            "minecraft:entity.player.big_fall"
        } else {
            "minecraft:entity.player.small_fall"
        };
        self.body_sound(name, pos, 1., 1., PLAYER, Some(index));
        self.floor_fall(pos, PLAYER, Some(index));
    }

    fn others_near(&self, index: usize, volume: f32) -> bool {
        let range = earshot(volume);
        let pos = self.players[index].position;
        self.players
            .iter()
            .enumerate()
            .any(|(i, other)| i != index && distance_squared(pos, other.position) < range * range)
    }
}
