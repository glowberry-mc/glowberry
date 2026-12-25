//! Sculk shriekers warn whoever set them off, four times at most. The last
//! warning brings a warden.

use glowberry_anvil::Difficulty;
use glowberry_data::{
    Aabb, BlockState, EntityTypeId, SoundEventId, StaticRegistry,
    property::{CAN_SUMMON, Direction, SHRIEKING},
};
use glowberry_nbt::Compound;
use glowberry_protocol::{
    encode,
    packets::{
        block::{BlockPos, Sound},
        play::{self, SoundSource},
    },
};

use super::{
    Game, GameMode, Player,
    effects::Living,
    mobs::{distance_squared, earshot},
};
use crate::{
    block::{Support, relative, shape},
    effects::{Effect, EffectId},
    entity::{
        Entities, Slot, intersects,
        mob::{RegisteredMob, vanilla::warden},
        physics, projectile,
    },
    world::vibrations::{Cause, centre},
};

/// Everyone this close to a shrieker shares the warning.
const SHARED: f64 = 16.;
/// A warden within this box of a shrieker keeps it quiet.
const TAKEN: f64 = 24.;
const DARKNESS_RANGE: f64 = 40.;
const DARKNESS: i32 = 260;
/// It is topped up once less than this is left.
const DARK_ENOUGH: u32 = 200;
const COOLDOWN: i32 = 200;
/// A warning is forgotten after ten minutes.
const FORGET: i32 = 12_000;
const LAST_WARNING: u8 = 4;
const WARNINGS: [&str; 4] = [
    "minecraft:entity.warden.nearby_close",
    "minecraft:entity.warden.nearby_closer",
    "minecraft:entity.warden.nearby_closest",
    "minecraft:entity.warden.listening_angry",
];

const ATTEMPTS: u32 = 20;
/// Draws a warden that turned out not to fit still takes, so that the next attempt looks where
/// vanilla's does.
const DISCARDED: u32 = 6;
const SPREAD: i32 = 5;
const CLIMB: i32 = 6;

/// How many shrieks a player has answered for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Warnings {
    pub level: u8,
    pub since: i32,
    pub cooldown: i32,
}

impl Warnings {
    pub fn load(data: &Compound) -> Self {
        let Some(saved) = data.compound("warden_spawn_tracker") else {
            return Self::default();
        };
        let count = |key| saved.int(key).unwrap_or_default().max(0);
        Self {
            level: count("warning_level").min(LAST_WARNING.into()) as u8,
            since: count("ticks_since_last_warning"),
            cooldown: count("cooldown_ticks"),
        }
    }

    pub fn save(self, data: &mut Compound) {
        data.insert(
            "warden_spawn_tracker",
            Compound::new()
                .with("warning_level", i32::from(self.level))
                .with("ticks_since_last_warning", self.since)
                .with("cooldown_ticks", self.cooldown),
        );
    }

    pub fn tick(&mut self) {
        if self.since >= FORGET {
            self.level = self.level.saturating_sub(1);
            self.since = 0;
        } else {
            self.since += 1;
        }
        self.cooldown = (self.cooldown - 1).max(0);
    }
}

impl Player {
    pub(super) fn cause(&self) -> Cause {
        Cause {
            entity: self.uuid.as_u128(),
            player: true,
            hushed: matches!(self.game_mode, GameMode::Creative | GameMode::Spectator)
                || self.vitals.is_dead(),
            ..Cause::default()
        }
    }
}

/// Who the events of this entity's turn come back to.
pub(super) fn cause(entities: &Entities, players: &[Player], slot: Slot) -> Cause {
    use crate::entity::{
        ARROWS, BOBBERS, FIREBALLS, ICE_BALLS, ITEMS, LARGE_FIREBALLS, WIND_CHARGES,
    };
    let entity = entities.identity(slot).1;
    let owned = |owner: u128, projectile| Cause {
        entity,
        owner,
        projectile,
        player: players.iter().any(|p| p.uuid.as_u128() == owner),
        hushed: false,
    };
    match slot.pool() {
        ITEMS => owned(entities.item(slot).thrower.unwrap_or_default(), false),
        ARROWS => owned(entities.arrow(slot).owner, true),
        FIREBALLS | LARGE_FIREBALLS | ICE_BALLS..=WIND_CHARGES => {
            owned(entities.fireball(slot).owner, true)
        }
        BOBBERS => {
            let angler = entities.bobber(slot).owner;
            let angler = players.iter().find(|p| p.entity_id == angler);
            owned(angler.map_or(0, |p| p.uuid.as_u128()), true)
        }
        _ if slot.is_mob() => {
            let mob = entities.mob(slot);
            let driver = entities
                .links
                .riders(mob.id)
                .next()
                .and_then(|id| players.iter().find(|p| p.entity_id == id));
            Cause {
                hushed: mob.ty.hooks.hushed || mob.health <= 0.,
                ..owned(driver.map_or(0, |p| p.uuid.as_u128()), false)
            }
        }
        _ => owned(0, false),
    }
}

impl Game {
    pub(super) fn entity_cause(&self, slot: Slot) -> Cause {
        cause(&self.entities, &self.players, slot)
    }

    /// An event that an entity answers for whoever's turn it is.
    pub(crate) fn mob_event(&mut self, slot: Slot, event: u16, at: [f64; 3]) {
        // With nobody listening, a replay still wants to know.
        #[cfg(test)]
        if !self.world.listening()
            && let Some(trace) = &mut self.world.trace
        {
            trace.push(crate::world::Traced::Heard(event, at));
        }
        if self.world.listening() {
            let cause = self.entity_cause(slot);
            self.world
                .caused_event(&self.rules, event, at, false, cause);
        }
    }

    /// For whoever has just sneaked past something that listens.
    pub(super) fn praise_sneaks(&mut self) {
        for uuid in self.world.take_slipped() {
            let found = |p: &Player| {
                p.uuid.as_u128() == uuid && p.game_mode != crate::game::GameMode::Spectator
            };
            if let Some(index) = self.players.iter().position(found) {
                self.trigger(index, "minecraft:avoid_vibration", Default::default());
            }
        }
    }

    /// The player who answers for a click that reached a shrieker.
    fn culprit(&self, cause: Cause) -> Option<usize> {
        let find = |uuid: u128| {
            (uuid != 0)
                .then(|| self.players.iter().position(|p| p.uuid.as_u128() == uuid))
                .flatten()
        };
        find(cause.entity)
            .or_else(|| find(cause.owner))
            // After a reload only the entity itself knows its owner.
            .or_else(|| {
                let slot = self
                    .entities
                    .all_slots()
                    .find(|&slot| self.entities.identity(slot).1 == cause.entity)?;
                find(self.entity_cause(slot).owner)
            })
    }

    pub(super) fn hear_shrieker(&mut self, pos: BlockPos, cause: Cause) {
        if let Some(index) = self.culprit(cause) {
            self.set_off_shrieker(pos, index);
        }
    }

    pub(super) fn set_off_shrieker(&mut self, pos: BlockPos, culprit: usize) {
        let state = self.world.block(pos);
        if state.get(SHRIEKING) != Some(false) {
            return;
        }
        // Its last warning stands until somebody tries it again.
        self.world.set_shrieker_warning(pos, 0);
        let warning = if self.shrieker_summons(state) {
            let Some(level) = self.warn_players(pos, culprit) else {
                return;
            };
            level
        } else {
            0
        };
        self.world.set_shrieker_warning(pos, warning);
        let before = self.world.blame(self.players[culprit].cause());
        let mut level = blocks!(self);
        level.shriek(pos, state);
        let effects = level.effects;
        self.world.blame(before);
        self.apply_effects(effects);
    }

    fn shrieker_summons(&self, state: BlockState) -> bool {
        state.get(CAN_SUMMON) == Some(true)
            && self.world.difficulty() != Difficulty::Peaceful
            && self
                .world
                .game_rules()
                .get_bool("minecraft:spawn_wardens", true)
    }

    /// Everybody near, and whoever caused it, moves on to the same warning.
    fn warn_players(&mut self, pos: BlockPos, culprit: usize) -> Option<u8> {
        let ty = self.warden();
        let centre = centre(pos);
        let area = Aabb {
            min: centre.map(|v| v - TAKEN),
            max: centre.map(|v| v + TAKEN),
        };
        if self
            .entities
            .of_type(ty)
            .any(|(_, mob)| intersects(&mob.bbox(), &area))
        {
            return None;
        }
        let mut level = 0;
        let shares = |index: usize, player: &Player| {
            index == culprit
                || player.game_mode != GameMode::Spectator
                    && distance_squared(player.position, centre) < SHARED * SHARED
        };
        for (index, player) in self.players.iter().enumerate() {
            if shares(index, player) {
                if player.warnings.cooldown > 0 {
                    return None;
                }
                level = level.max(player.warnings.level);
            }
        }
        let level = (level + 1).min(LAST_WARNING);
        for (index, player) in self.players.iter_mut().enumerate() {
            if shares(index, player) {
                player.warnings = Warnings {
                    level,
                    since: 0,
                    cooldown: COOLDOWN,
                };
            }
        }
        Some(level)
    }

    /// The answer to a shriek, once it dies away.
    pub(super) fn answer_shriek(&mut self, pos: BlockPos) {
        let warning = self.world.shrieker_warning(pos);
        if warning == 0 {
            return;
        }
        if !self.shrieker_summons(self.world.block(pos)) {
            return;
        }
        if warning < LAST_WARNING || !self.summon_warden(pos) {
            let random = &mut self.spawning.random;
            let at = [pos.x, pos.y, pos.z].map(|v| f64::from(v + random.below(21) - 10));
            self.warden_sound(WARNINGS[usize::from(warning) - 1], at, 5., 1.);
        }
        self.darken(centre(pos), DARKNESS_RANGE);
    }

    pub(super) fn darken(&mut self, centre: [f64; 3], range: f64) {
        let darkness = EffectId::named("minecraft:darkness").unwrap();
        for index in 0..self.players.len() {
            let player = &self.players[index];
            // Read as unsigned, an endless one is the longest.
            let lasts =
                |effect: &Effect| effect.id == darkness && effect.duration as u32 >= DARK_ENOUGH;
            if matches!(player.game_mode, GameMode::Survival | GameMode::Adventure)
                && distance_squared(player.position, centre) < range * range
                && !player.effects.iter().any(lasts)
            {
                self.add_effect(
                    Living::Player(index),
                    Effect::new(darkness, DARKNESS, 0, false),
                );
            }
        }
    }

    fn warden(&self) -> RegisteredMob {
        self.world
            .mob_registry()
            .get(EntityTypeId::from_name(warden::NAME).unwrap())
            .unwrap()
    }

    /// Each attempt takes the highest landing in one column. The warden is heard there even when
    /// its body turns out not to fit, and the next attempt goes elsewhere.
    fn summon_warden(&mut self, pos: BlockPos) -> bool {
        let ty = self.warden();
        for _ in 0..ATTEMPTS {
            let [x, z] =
                [pos.x, pos.z].map(|v| v + self.spawning.random.below(2 * SPREAD + 1) - SPREAD);
            let landing = (-CLIMB..=CLIMB)
                .rev()
                .map(|dy| BlockPos::new(x, pos.y + dy, z))
                .find(|&at| self.is_landing(at));
            let Some(at) = landing else { continue };
            if self.fits_warden(ty.initial_box(feet(at))) {
                let slot = self.spawn_from_id(ty, feet(at), 0.);
                warden::emerge(self.entities.mob_mut(slot));
                self.warden_voice(slot, "minecraft:entity.warden.agitated", 5., 1.);
                return true;
            }
            self.warden_sound("minecraft:entity.warden.agitated", feet(at), 5., 1.);
            for _ in 0..DISCARDED {
                self.spawning.random.next_i32();
            }
        }
        false
    }

    /// Nothing solid in the way and a whole flat top to stand on.
    fn is_landing(&self, at: BlockPos) -> bool {
        let floor = self.world.block(relative(at, Direction::Down));
        shape::face_supports(floor.data().collision.boxes(), Direction::Up, Support::Full)
            && self.world.block(at).data().collision.boxes().is_empty()
    }

    fn fits_warden(&self, bounds: Aabb) -> bool {
        !physics::is_stuck(&self.world, &bounds)
            && !projectile::touches_fluid(&self.world, bounds, false)
    }

    pub(super) fn warden_voice(&mut self, slot: Slot, name: &str, volume: f32, pitch: f32) {
        let mob = self.entities.mob(slot);
        if !mob.flags.silent() {
            self.warden_sound(name, mob.pos, volume, pitch);
        }
    }

    fn warden_sound(&mut self, name: &str, position: [f64; 3], volume: f32, pitch: f32) {
        let sound = SoundEventId::from_name(name).unwrap();
        self.broadcast_entity_sound(position, earshot(volume), None, |seed| {
            encode(&Sound {
                sound,
                source: SoundSource::Hostile as i32,
                position,
                volume,
                pitch,
                seed,
            })
        });
    }

    /// Draws a vibration on its way to a block or into somebody's ears.
    pub(super) fn show_vibration(
        &mut self,
        from: [f64; 3],
        ticks: i32,
        target: play::VibrationTarget,
    ) {
        let particle = StaticRegistry::get("minecraft:particle_type")
            .unwrap()
            .id_of("minecraft:vibration")
            .unwrap();
        let body = encode(&play::EffectParticles {
            override_limiter: false,
            particle_id: particle as i32,
            effect: play::ParticleEffect::Vibration { target, ticks },
            position: from,
            delta: [0.; 3],
            count: 1,
        });
        for player in &self.players {
            if distance_squared(player.position, from) < 1024. {
                player.send_bytes(body.clone());
            }
        }
    }
}

fn feet(at: BlockPos) -> [f64; 3] {
    [
        f64::from(at.x) + 0.5,
        f64::from(at.y),
        f64::from(at.z) + 0.5,
    ]
}
