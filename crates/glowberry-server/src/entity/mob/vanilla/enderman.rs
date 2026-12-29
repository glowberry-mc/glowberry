use super::*;
use hostile::{Despawn, Hostile, Melee, PlayerTargeting};

pub const NAME: &str = "minecraft:enderman";

/// The `variant` byte holds its two synced flags, as a creeper's does.
const CREEPY: u8 = 1;
const STARED_AT: u8 = 2;

/// Ticks after a change of target before daylight can send it away.
pub const SETTLE_TICKS: u16 = 600;

pub(super) static ENDERMAN: MobType = MobType {
    attributes: &[],
    riding: &Riding {
        height: |_| 2.80625,
        ..Riding::DEFAULT
    },
    translation: "entity.minecraft.enderman",
    max_health: 40.0,
    width: 0.6_f32 as f64,
    height: 2.9_f32 as f64,
    eye_height: 2.55_f32 as f64,
    speed: 0.3_f32 as f64,
    navigation: &navigation::Ground {
        costs: navigation::Costs::USUAL.with(&[navigation::Surface::Water], -1),
        step_height: 1.0,
        ..navigation::WILD_GROUND
    },
    follow_range: 64.0,
    panic_speed: 0.0,
    tempt_speed: 0.0,
    breeding: None,
    hostile: Some(Hostile {
        // Its own goal picks targets: see `game/mobs/enderman.rs`.
        targeting: PlayerTargeting {
            search_interval: 1,
            unseen_updates: 0,
            min_range: 0.,
        },
        despawn: Despawn::MONSTER,
        melee: Some(Melee {
            damage: 7.0,
            speed: 1.0,
            interval: 20,
            reach: 0.828_285_648_512_600_4,
            raise_arms_after: 5,
        }),
        ranged: None,
        burns_in_daylight: false,
        baby: None,
        armour: 0.0,
        experience: 5,
    }),
    natural_spawn: Some(NaturalSpawn::MONSTER),
    food: None,
    tempt_item: None,
    tracking_range: 128.0,
    descent_scale: None,
    appearance: None,
    voice: None,
    initial_state: Mind::NEW.packed(),
    sounds: &MobSounds {
        ambient: "minecraft:entity.enderman.ambient",
        hurt: "minecraft:entity.enderman.hurt",
        death: "minecraft:entity.enderman.death",
        noises: MobSounds::HUSHED.noises,
        ..MobSounds::BLOCK
    },
    hooks: MobHooks {
        melee_check_interval: 20,
        // The dimension's monster light rule suffices, even under open End sky.
        comfort: Some(Comfort::Anywhere),
        suffer: Some(crate::game::Game::hurt_enderman),
        neutral: Some(NeutralAnger {
            on_clear: Some(|mob| {
                if target(mob) != 0 {
                    set_target(mob, 0);
                }
            }),
            on_activate: Some(crate::game::Game::enderman_anger_activated),
            ..NeutralAnger::DEFAULT
        }),
        metadata: Some(|mob, values| {
            values.extend([
                (
                    16,
                    EntityData::OptionalBlockState(carried(mob).map(|state| u32::from(state.0))),
                ),
                (17, EntityData::Bool(creepy(mob))),
                (18, EntityData::Bool(stared_at(mob))),
            ]);
        }),
        read_field: Some(|mob, key, value| match key {
            "carriedBlockState" => {
                let state = glowberry_anvil::BlockStateEntry::from_tag(value.clone())
                    .ok()
                    .and_then(|entry| crate::world::block_state(&entry).ok());
                match state {
                    Some(state) => {
                        set_carried(mob, (state != block::AIR).then_some(state));
                        true
                    }
                    // A block Glowberry can't name is kept as it was saved.
                    None => false,
                }
            }
            "anger_end_time" => *value == Tag::Long(-1),
            _ => false,
        }),
        write_fields: Some(|mob, nbt| {
            if let Some(state) = carried(mob) {
                nbt.insert(
                    "carriedBlockState",
                    crate::world::block_entry(state).into_tag(),
                );
            }
            nbt.insert("anger_end_time", -1_i64);
        }),
        sound: Some(|mob, action| match action {
            MobSound::Ambient if creepy(mob) => "minecraft:entity.enderman.scream",
            _ => mob.ty.sounds.get(action),
        }),
        speed_bonus: Some(|mob| if creepy(mob) { 0.15 } else { 0.0 }),
        land_stroll: LandStroll::Climb,
        water_sensitive: true,
        attack: Some(AttackGoal::Gaze),
        persistent: Some(|mob| carried(mob).is_some()),

        ..MobHooks::DEFAULT
    },
};

pub fn creepy(mob: &Mob) -> bool {
    mob.variant & CREEPY != 0
}

pub fn stared_at(mob: &Mob) -> bool {
    mob.variant & STARED_AT != 0
}

fn set_flag(mob: &mut Mob, flag: u8, value: bool) {
    if (mob.variant & flag != 0) != value {
        mob.variant ^= flag;
        mob.sync.dirty = true;
    }
}

/// Taking a target makes it creepy and resets the daylight wait. Losing one
/// clears both flags, and daylight then waits on its age alone, since
/// vanilla's change time goes back to zero.
pub fn set_target(mob: &mut Mob, target: i32) {
    let mut mind = Mind::of(mob);
    if mob.goal_target == target && mind.aggro.is_none() {
        return;
    }
    mob.goal_target = target;
    mob.reset_navigation();
    mind.aggro = None;
    mind.frozen = false;
    if target == 0 {
        mind.looking = false;
        set_flag(mob, CREEPY | STARED_AT, false);
        mind.settle = SETTLE_TICKS.saturating_sub(mob.ticks.min(u32::from(SETTLE_TICKS)) as u16);
    } else {
        set_flag(mob, CREEPY, true);
        mind.settle = SETTLE_TICKS;
    }
    mind.store(mob);
    let old = mob.goals.hostile();
    mob.goals.set_hostile(hostile::HostileState {
        idle_ticks: old.idle_ticks,
        attack_cooldown: if old.melee_ticks == 0 {
            old.attack_cooldown
        } else {
            0
        },
        ..Default::default()
    });
}

/// Someone's stare has caught its eye: it turns on them once `aggro` goal
/// updates have passed, if they keep it up. Whatever it was after before is
/// let go of first.
pub fn start_stare(mob: &mut Mob, player: i32, aggro: u8) {
    if mob.goal_target != 0 {
        set_target(mob, 0);
    }
    mob.goal_target = player;
    let mut mind = Mind::of(mob);
    mind.aggro = Some(aggro);
    mind.far_updates = 0;
    mind.store(mob);
    set_flag(mob, STARED_AT, true);
}

/// The target it has settled on, if a stare is not still pending.
pub fn target(mob: &Mob) -> i32 {
    if Mind::of(mob).aggro.is_some() {
        0
    } else {
        mob.goal_target
    }
}

pub fn carried(mob: &Mob) -> Option<BlockState> {
    let state = Mind::of(mob).carried;
    (state != 0).then_some(BlockState(state))
}

pub fn set_carried(mob: &mut Mob, state: Option<BlockState>) {
    let mut mind = Mind::of(mob);
    mind.carried = state.map_or(0, |state| state.0);
    mind.store(mob);
    mob.sync.dirty = true;
}

/// Everything an enderman's goals remember, packed into its five state
/// bytes: the block it carries, the daylight wait and the stare's timers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Mind {
    /// A block state id, zero for nothing.
    pub carried: u16,
    /// Ticks before daylight may send it off, up to 600.
    pub settle: u16,
    /// Goal updates it has gone without a stare while far from its target.
    pub far_updates: u8,
    /// Ticks left before a stare or universal anger lookup turns into a target,
    /// while one is pending.
    pub aggro: Option<u8>,
    /// Whether the take and leave block goals ran on the last update, which
    /// gives them a second roll to start again.
    pub taking: bool,
    pub leaving: bool,
    /// The target came from a stare or a grudge rather than a blow, so the
    /// stare goal keeps it and teleports after it.
    pub looking: bool,
    /// Its target stares at it from close by, which holds it still.
    pub frozen: bool,
}

impl Mind {
    pub const NEW: Self = Self {
        carried: 0,
        settle: SETTLE_TICKS,
        far_updates: 0,
        aggro: None,
        taking: false,
        leaving: false,
        looking: false,
        frozen: false,
    };

    // Bits 0-9 of the second u16 are the wait, 10-15 the far updates. The
    // last byte holds the goal bits in 0-3 and the aggro countdown (0 = None,
    // 1..=15 = Some) in bits 4-7.
    const TAKING: u8 = 1;
    const LEAVING: u8 = 2;
    const LOOKING: u8 = 4;
    const FROZEN: u8 = 8;

    pub const fn packed(self) -> [u8; 5] {
        let [a, b] = self.carried.to_ne_bytes();
        let far = if self.far_updates > 63 {
            63
        } else {
            self.far_updates
        };
        let [c, d] = ((self.settle & 0x3ff) | ((far as u16) << 10)).to_ne_bytes();
        let mut bits = 0;
        if self.taking {
            bits |= Self::TAKING;
        }
        if self.leaving {
            bits |= Self::LEAVING;
        }
        if self.looking {
            bits |= Self::LOOKING;
        }
        if self.frozen {
            bits |= Self::FROZEN;
        }
        if let Some(aggro) = self.aggro {
            bits |= (aggro & 0x0f) << 4;
        }
        [a, b, c, d, bits]
    }

    pub fn of(mob: &Mob) -> Self {
        let [a, b, c, d, bits] = mob.state;
        let wait = u16::from_ne_bytes([c, d]);
        let aggro = bits >> 4;
        Self {
            carried: u16::from_ne_bytes([a, b]),
            settle: wait & 0x3ff,
            far_updates: (wait >> 10) as u8,
            aggro: (aggro != 0).then_some(aggro),
            taking: bits & Self::TAKING != 0,
            leaving: bits & Self::LEAVING != 0,
            looking: bits & Self::LOOKING != 0,
            frozen: bits & Self::FROZEN != 0,
        }
    }

    pub fn store(self, mob: &mut Mob) {
        mob.state = self.packed();
    }
}

#[cfg(test)]
mod tests {
    use bytes::BytesMut;
    use glowberry_protocol::{Clientbound, packets::play::SetEntityData};

    use super::*;
    use crate::entity::saved::{self, StoredEntity};

    #[test]
    fn mind_survives_packing() {
        let mind = Mind {
            carried: 12_345,
            settle: 600,
            far_updates: 17,
            aggro: Some(3),
            taking: true,
            leaving: false,
            looking: false,
            frozen: true,
        };
        let mut mob = Mob::new(crate::entity::mob::test_type(NAME), 1, [0.0; 3]);
        mind.store(&mut mob);
        assert_eq!(Mind::of(&mob), mind);
        assert_eq!(
            Mind::of(&Mob::new(crate::entity::mob::test_type(NAME), 2, [0.0; 3])),
            Mind::NEW
        );
    }

    /// A carried grass block in vanilla's NBT is the block's synced state
    /// at index 16, then the creepy and stared at flags.
    #[test]
    fn carried_block_round_trips_and_syncs() {
        let registry = MobRegistry::vanilla();
        let mut nbt = Compound::new()
            .with(
                "carriedBlockState",
                Compound::new()
                    .with("id", "minecraft:grass_block")
                    .with("properties", Compound::new().with("snowy", "false")),
            )
            .with("anger_end_time", -1_i64);
        let Some(StoredEntity::Mob(mob)) =
            saved::summoned(NAME, [0.5, -60.0, 0.5], 42, &mut nbt, &registry)
        else {
            panic!("expected a registered enderman")
        };
        assert_eq!(carried(&mob), Some(block::GRASS_BLOCK));
        assert!(mob.excluded_from_spawn_caps());
        let mut values = Metadata::new();
        (mob.ty.hooks.metadata.unwrap())(&mob, &mut values);
        let mut output = BytesMut::new();
        SetEntityData {
            entity_id: 7,
            values: &values,
        }
        .write(&mut output);
        let mut expected = vec![7, 16, 15];
        let mut id = u32::from(block::GRASS_BLOCK.0);
        while id >= 0x80 {
            expected.push((id as u8 & 0x7f) | 0x80);
            id >>= 7;
        }
        expected.extend([id as u8, 17, 8, 0, 18, 8, 0, 0xff]);
        assert_eq!(output.as_ref(), expected);
        let saved = StoredEntity::Mob(mob.clone()).into_nbt().unwrap();
        // Vanilla writes the default state by its bare name.
        assert_eq!(
            saved.get("carriedBlockState"),
            Some(&Tag::String("minecraft:grass_block".into()))
        );
        assert_eq!(saved.long("anger_end_time"), Some(-1));
    }
}
