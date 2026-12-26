use super::*;
use glowberry_protocol::packets::play::{ENTITY_POSE, EntityData, EntityPose};
use hostile::{Despawn, Hostile, PlayerTargeting};

pub const NAME: &str = "minecraft:breeze";

/// What the breeze is in the middle of.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Phase {
    Standing,
    /// It may only shoot after one of these two.
    Landed,
    Slid,
    Shooting,
    Inhaling,
    Jumping,
    Sliding,
    /// A slide with nobody to fight.
    Strolling,
}

const PHASES: [Phase; 8] = [
    Phase::Standing,
    Phase::Landed,
    Phase::Slid,
    Phase::Shooting,
    Phase::Inhaling,
    Phase::Jumping,
    Phase::Sliding,
    Phase::Strolling,
];
/// The ticks in a phase stop counting here.
const LONGEST: u16 = 63;

/// The first two state bytes hold the phase in three bits, the ticks spent in
/// it in six, and seven that count down to the next shot, or to the next
/// stroll while idle. The rest is where it is going, as the low byte of each
/// block coordinate.
impl Mob {
    fn breeze_clock(&self) -> u16 {
        u16::from_le_bytes([self.state[0], self.state[1]])
    }

    fn set_breeze_clock(&mut self, phase: u16, ticks: u16, wait: u16) {
        let clock = phase | ticks << 3 | wait << 9;
        self.state[..2].copy_from_slice(&clock.to_le_bytes());
    }

    pub(crate) fn breeze_phase(&self) -> Phase {
        PHASES[usize::from(self.breeze_clock() & 7)]
    }

    pub(crate) fn set_breeze_phase(&mut self, phase: Phase) {
        self.sync.dirty |= pose(self.breeze_phase()) != pose(phase);
        self.set_breeze_clock(phase as u16, 0, self.breeze_wait());
    }

    /// Advances both clocks and returns the ticks spent in this phase.
    pub(crate) fn tick_breeze(&mut self) -> u16 {
        let ticks = (self.breeze_ticks() + 1).min(LONGEST);
        let wait = self.breeze_wait().saturating_sub(1);
        self.set_breeze_clock(self.breeze_clock() & 7, ticks, wait);
        ticks
    }

    /// It looks round once a second for somebody new.
    pub(crate) fn breeze_notices(&self, id: i32) -> bool {
        self.goal_target == id || self.ticks.wrapping_add(self.id as u32) % 20 < 2
    }

    fn breeze_ticks(&self) -> u16 {
        self.breeze_clock() >> 3 & 63
    }

    pub(crate) fn breeze_wait(&self) -> u16 {
        self.breeze_clock() >> 9
    }

    pub(crate) fn set_breeze_wait(&mut self, ticks: u16) {
        self.set_breeze_clock(self.breeze_clock() & 7, self.breeze_ticks(), ticks);
    }

    pub(crate) fn breeze_destination(&self) -> BlockPos {
        let at = block_at(self.pos);
        let near = |from: i32, low: u8| from + i32::from(low.wrapping_sub(from as u8) as i8);
        BlockPos::new(
            near(at.x, self.state[2]),
            near(at.y, self.state[3]),
            near(at.z, self.state[4]),
        )
    }

    pub(crate) fn set_breeze_destination(&mut self, to: BlockPos) {
        self.state[2..].copy_from_slice(&[to.x, to.y, to.z].map(|axis| axis as u8));
    }
}

/// A slide ends on the tick that its route does, or after a while.
fn stop_sliding(mob: &mut Mob, rng: &mut Rng) -> Option<&'static MobDrop> {
    let ticks = u32::from(mob.breeze_ticks());
    let ended = match mob.breeze_phase() {
        // The search takes up to two ticks to start.
        Phase::Sliding | Phase::Strolling if ticks > 2 && !mob.has_path() => true,
        // Rolling this way makes every length up to the longest as likely.
        Phase::Sliding | Phase::Strolling => {
            ticks >= SHORTEST_LIMIT && rng.below(LONGEST_LIMIT + 1 - ticks.min(LONGEST_LIMIT)) == 0
        }
        _ => false,
    };
    if ended {
        mob.set_breeze_phase(Phase::Slid);
    }
    None
}

pub(crate) fn pose(phase: Phase) -> EntityPose {
    match phase {
        Phase::Standing | Phase::Landed | Phase::Slid => EntityPose::Standing,
        Phase::Shooting => EntityPose::Shooting,
        Phase::Inhaling => EntityPose::Inhaling,
        Phase::Jumping => EntityPose::LongJumping,
        Phase::Sliding | Phase::Strolling => EntityPose::Sliding,
    }
}

pub(super) static BREEZE: MobType = MobType {
    attributes: &[(Attribute::AttackDamage, 3.)],
    riding: &Riding::DEFAULT,
    translation: "entity.minecraft.breeze",
    max_health: 30.0,
    width: 0.6_f32 as f64,
    height: 1.77_f32 as f64,
    eye_height: 1.3452_f32 as f64,
    speed: 0.63_f32 as f64,
    navigation: &navigation::Ground {
        costs: navigation::Costs::USUAL.with(
            &[
                navigation::Surface::Burning,
                navigation::Surface::AboveTrapdoor,
            ],
            -1,
        ),
        ..navigation::HEAVY_GROUND
    },
    follow_range: 24.0,
    panic_speed: 0.0,
    tempt_speed: 0.0,
    breeding: None,
    hostile: Some(Hostile {
        targeting: PlayerTargeting {
            // `breeze_notices` spaces the searches.
            search_interval: 1,
            // Walls don't make it lose interest.
            unseen_updates: u8::MAX,
            disguise: None,
            min_range: 0.,
        },
        despawn: Despawn::MONSTER,
        melee: None,
        ranged: None,
        burns_in_daylight: false,
        baby: None,
        armour: 0.0,
        experience: 10,
    }),
    natural_spawn: Some(NaturalSpawn::AnyLightMonster),
    food: None,
    tempt_item: None,
    tracking_range: 160.0,
    fall_damage: false,
    descent_scale: None,
    appearance: None,
    voice: None,
    initial_state: [0; 5],
    sounds: &MobSounds {
        ambient: "",
        hurt: "minecraft:entity.breeze.hurt",
        death: "minecraft:entity.breeze.death",
        ..MobSounds::HUSHED
    },
    hooks: MobHooks {
        alert: true,
        attack: Some(AttackGoal::Gusts),
        spares_own_type: true,
        // Up to its eyes.
        treads: Some(|mob| mob.dimensions()[2]),
        glides: Some(|mob| mob.breeze_phase() == Phase::Jumping),
        heavy_landing: Some((3., "minecraft:entity.breeze.land", 1.)),
        metadata: Some(|mob, values| {
            values.push((ENTITY_POSE, EntityData::Pose(pose(mob.breeze_phase()))));
        }),
        tick: Some(stop_sliding),
        can_target_player: Some(crate::game::mobs::breeze::notices),
        ..MobHooks::DEFAULT
    },
};

pub const SLIDE_SPEED: f32 = 0.6;
/// It gives up on a slide after some time between these two.
const SHORTEST_LIMIT: u32 = 20;
const LONGEST_LIMIT: u32 = 40;
