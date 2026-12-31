//! Shared living simulation and the registry of mob definitions.

pub mod hostile;
pub mod navigation;
mod rest;
pub(crate) mod vanilla;
pub mod villager;
pub use vanilla::aquatic::Swimmer;
pub(crate) use vanilla::{company, nether};

use glowberry_data::spawns::{Spot, pick_variant};
use std::{any::Any, sync::Arc};

use glowberry_data::{
    Aabb, BlockState, EntityTypeId, ItemId, StaticRegistry, SyncedRegistry, TagKey, block,
};
use glowberry_features::random::FeatureRandom;
use glowberry_nbt::{Compound, Tag};
use glowberry_protocol::{
    item::ItemStack,
    packets::{
        block::{BlockPos, Hand},
        play::EntityData,
    },
};
use smallvec::SmallVec;
use uuid::Uuid;

use super::{
    FIRST_MOB,
    current::Immersion,
    physics::{self, BubbleSurfaces, Floor, Terrain},
    saved,
};
use crate::{rng::Rng, vitals::DamageKind};

pub const BABY_AGE: i32 = -24_000;
pub const BREEDING_COOLDOWN: i32 = 6000;

/// The static definitions are shared by the game and chunk IO threads.
/// Pools are numbered in registration order, independently of wire ids.
pub struct MobRegistry {
    by_id: Vec<Option<u8>>,
    types: Vec<RegisteredMob>,
    buckets: Vec<(ItemId, u8)>,
}

#[derive(Clone, Copy)]
pub struct RegisteredMob {
    id: EntityTypeId,
    pub(super) pool: u8,
    definition: &'static MobType,
}

impl RegisteredMob {
    pub fn id(self) -> EntityTypeId {
        self.id
    }

    pub fn translation(self) -> &'static str {
        self.definition.translation
    }

    pub fn appearance_id(self, name: &str) -> Option<u8> {
        self.definition.variant_id(name, false)
    }

    pub(super) fn tidy_variants(self, nbt: &mut glowberry_nbt::Compound) {
        for (key, sound) in [("variant", false), ("sound_variant", true)] {
            let Some(value) = nbt.get(key) else { continue };
            let invalid = match value.as_str() {
                Some(name) => self.definition.variant_id(name, sound).is_none(),
                None => self.definition.variant(sound).is_some(),
            };
            if invalid {
                nbt.remove(key);
            }
        }
    }

    pub fn hooks(self) -> &'static MobHooks {
        &self.definition.hooks
    }

    pub fn natural_spawn(self) -> Option<NaturalSpawn> {
        self.definition.natural_spawn
    }

    pub fn hatching(self) -> Option<&'static Hatching> {
        self.definition.hooks.hatching
    }

    /// The box a spawn has to fit in.
    pub fn dimensions(self) -> (f32, f32) {
        let scale = self.definition.hooks.spawn_scale;
        (
            self.definition.width as f32 * scale,
            self.definition.height as f32 * scale,
        )
    }

    pub fn initial_box(self, at: [f64; 3]) -> glowberry_data::Aabb {
        let radius = self.definition.width * 0.5;
        glowberry_data::Aabb {
            min: [at[0] - radius, at[1], at[2] - radius],
            max: [
                at[0] + radius,
                at[1] + self.definition.height,
                at[2] + radius,
            ],
        }
    }

    pub fn comfort(self) -> Comfort {
        self.definition.hooks.comfort.unwrap_or({
            if self.definition.hostile.is_some() {
                Comfort::Shade
            } else if self.definition.breeding.is_some() {
                Comfort::Home(block::GRASS_BLOCK)
            } else {
                Comfort::Anywhere
            }
        })
    }

    pub fn cluster_limit(self) -> u8 {
        self.definition.hooks.cluster_limit
    }

    pub fn can_hatch(self, difficulty: glowberry_anvil::Difficulty) -> bool {
        difficulty != glowberry_anvil::Difficulty::Peaceful || !self.despawns_on_peaceful()
    }

    pub fn despawns_on_peaceful(self) -> bool {
        self.definition
            .hostile
            .as_ref()
            .is_some_and(|hostile| hostile.despawn.in_peaceful)
    }

    /// The baked ground check uses zombies, which cannot spawn on magma.
    pub fn has_spawn_ground(self, below: BlockState) -> bool {
        below.is_spawn_ground()
            || (below == block::MAGMA_BLOCK && self.definition.hooks.fire_immune)
    }
}

impl MobRegistry {
    pub fn vanilla() -> Self {
        let mut registry = Self::empty();
        vanilla::register(&mut registry);
        registry
    }

    pub fn empty() -> Self {
        Self {
            by_id: vec![
                None;
                StaticRegistry::get("minecraft:entity_type")
                    .unwrap()
                    .entries
                    .len()
            ],
            types: Vec::new(),
            buckets: Vec::new(),
        }
    }

    pub fn register(&mut self, name: &str, definition: &'static MobType) {
        // Stride distance occupies the first four bytes of goal memory.
        debug_assert!(
            !matches!(definition.hooks.wingbeat, Some(Wingbeat::Strides(_)))
                || (definition.hostile.is_none() && definition.hooks.swimmer.is_none()),
            "{name} shares its wingbeat with hostile or swimming goals"
        );
        let id = EntityTypeId::from_name(name).expect("registered mob needs a baked entity type");
        assert!(!matches!(id.name(), saved::ITEM | saved::ORB));
        let index = &mut self.by_id[usize::from(id.0)];
        assert!(index.is_none(), "mob type {name} already registered");
        let dense = self.types.len();
        let pool = u8::try_from(dense + FIRST_MOB).expect("entity slot has eight pool bits");
        *index = Some(dense as u8);
        if let Some(bucket) = definition.hooks.bucket() {
            let item =
                ItemId::from_name(bucket.item).expect("registered bucket needs a baked item");
            let at = self
                .buckets
                .binary_search_by_key(&item, |&(id, _)| id)
                .expect_err("bucket item already registered");
            self.buckets.insert(at, (item, dense as u8));
        }
        self.types.push(RegisteredMob {
            id,
            pool,
            definition,
        });
    }

    pub fn get(&self, id: EntityTypeId) -> Option<RegisteredMob> {
        let index = (*self.by_id.get(usize::from(id.0))?)?;
        Some(self.types[usize::from(index)])
    }

    pub fn bucket(
        &self,
        item: ItemId,
    ) -> Option<(RegisteredMob, &'static vanilla::aquatic::Bucket)> {
        let at = self
            .buckets
            .binary_search_by_key(&item, |&(id, _)| id)
            .ok()?;
        let ty = self.types[usize::from(self.buckets[at].1)];
        Some((ty, ty.definition.hooks.bucket()?))
    }

    pub fn len(&self) -> usize {
        self.types.len()
    }

    pub(crate) fn supplies_component(&self, name: &str) -> bool {
        self.types.iter().any(|ty| {
            ty.hooks()
                .item_components
                .iter()
                .any(|component| component.0 == name)
                || [&ty.definition.appearance, &ty.definition.voice]
                    .into_iter()
                    .flatten()
                    .any(|v| v.component == name)
        })
    }

    pub fn names(&self) -> impl Iterator<Item = &'static str> + '_ {
        self.types.iter().map(|ty| ty.id.name())
    }
}

/// Where a mob is content to appear, on top of its own spawn rule.
#[derive(Clone, Copy, PartialEq)]
pub enum Comfort {
    Anywhere,
    /// Out of bright light.
    Shade,
    /// In bright light.
    Light,
    /// On its home ground, or in bright light.
    Home(BlockState),
    /// As at home on grass, but nowhere below the sea or off grass and leaves.
    Canopy,
    /// On something it can stand on.
    Footing,
}

/// Bases that vary independently of the mob's movement and combat settings.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Attribute {
    AttackDamage,
    AttackKnockback,
    CameraDistance,
    FlyingSpeed,
    SpawnReinforcements,
    StepHeight,
    TemptRange,
    SafeFallDistance,
}

pub struct MobType {
    pub attributes: &'static [(Attribute, f64)],
    pub translation: &'static str,
    pub max_health: f32,
    pub width: f64,
    pub height: f64,
    pub eye_height: f64,
    pub speed: f64,
    pub navigation: &'static dyn navigation::Navigation,
    pub follow_range: f64,
    pub panic_speed: f64,
    pub tempt_speed: f64,
    pub breeding: Option<Breeding>,
    pub hostile: Option<hostile::Hostile>,
    pub natural_spawn: Option<NaturalSpawn>,
    pub food: Option<TagKey>,
    pub tempt_item: Option<&'static str>,
    pub tracking_range: f64,
    pub riding: &'static super::riding::Riding,
    pub descent_scale: Option<f64>,
    pub appearance: Option<Variant>,
    pub voice: Option<Variant>,
    pub initial_state: [u8; 5],

    pub sounds: &'static MobSounds,
    pub hooks: MobHooks,
}

#[derive(Clone, Copy)]
pub enum NaturalSpawn {
    Bat,
    Ocelot,
    Animal {
        ground_tag: TagKey,
    },
    Monster {
        baby_chance: f32,
        sky_above_powder_snow: bool,
    },
    Exposed {
        baby_chance: f32,
    },
    Submerged {
        baby_chance: f32,
    },
    /// A monster that spawns in any light, such as a blaze.
    AnyLightMonster,
    Outpost,
    /// Slime chunks underground or moonlit swamps.
    Slime,
    /// Ghasts attempt one ground spawn per cluster and ignore light.
    Ghast,
    Guardian,
    /// A creature that starts inside an open lava column.
    LavaCreature,
    Water(&'static Swimmer),
    /// Piglins and hoglins ignore light and avoid spawning on nether wart blocks.
    NetherMonster {
        baby_group_chance: f32,
    },
}

impl NaturalSpawn {
    const MONSTER: Self = Self::Monster {
        baby_chance: 0.0,
        sky_above_powder_snow: false,
    };
}

pub struct Breeding {
    pub baby_width: f64,
    pub baby_height: f64,
    pub baby_eye_height: f64,
    pub follow_speed: f64,
    pub offspring: fn(&mut Mob, &Mob, &Mob, u16, &mut Rng),
    pub eating_sound: Option<fn(&Mob) -> &'static str>,
}

/// How a pair settles who carries the eggs, in place of an instant child.
pub struct Clutch {
    /// Asked once per goal update after the shared minimum courtship.
    pub ready: fn(u8, &mut Rng) -> bool,
    pub eggs: Eggs,
}

/// What comes of a courtship without a child.
pub enum Eggs {
    /// One of the pair carries them until it finds somewhere to lay.
    Carried {
        conceive: fn(&mut Mob),
        /// Turns down its food until it has laid.
        laden: fn(&Mob) -> bool,
    },
    /// An item, there and then.
    Dropped {
        item: &'static str,
        sound: &'static str,
    },
}

/// How young come out of an egg block.
pub struct Hatching {
    /// Where each of them goes from the block's corner, and its yaw.
    pub place: fn(u8, &mut Rng) -> ([f64; 3], f32),
    /// Runs on each with the egg's block.
    pub settle: fn(&mut Mob, BlockPos),
    /// Its first sound, heard as the block's.
    pub cry: Option<&'static str>,
}

/// Item component, saved field that takes precedence, and how to read and update the mob.
pub struct MobComponent(
    pub &'static str,
    pub &'static str,
    pub fn(&Mob) -> i32,
    pub fn(&mut Mob, i32),
);

impl Mob {
    /// Apply after spawn or inheritance so a partial choice keeps the other rolls.
    pub(crate) fn apply_components(&mut self, stack: &ItemStack, overrides: Option<&Compound>) {
        use glowberry_protocol::item::{Component, ComponentValue};
        let Some(patch) = stack.patch() else { return };
        let overridden = |field| overrides.is_some_and(|data| data.contains(field));
        for (ty, component) in patch.added() {
            let Component::Other(ComponentValue::VarInt(value)) = component else {
                continue;
            };
            let key = ty.name();
            for (variant, field, target) in [
                (&self.ty.appearance, "variant", &mut self.variant),
                (&self.ty.voice, "sound_variant", &mut self.voice),
            ] {
                if let Some(variant) = variant
                    && variant.component == key
                    && overrides
                        .and_then(|data| data.str(field))
                        .and_then(|name| variant.id_of(name))
                        .is_none()
                    && let Ok(id) = u8::try_from(*value)
                    && SyncedRegistry::get(variant.registry)
                        .is_some_and(|r| usize::from(id) < r.entries.len())
                {
                    *target = id;
                }
            }
            for &MobComponent(name, field, _, set) in self.ty.hooks.item_components {
                if name == key && !overridden(field) {
                    set(self, *value);
                }
            }
        }
    }
}

pub struct Variant {
    pub component: &'static str,
    pub registry: &'static str,
    pub default: &'static str,
}

impl Variant {
    fn id_of(&self, name: &str) -> Option<u8> {
        let registry = SyncedRegistry::get(self.registry)?;
        let id = if name.contains(':') {
            registry.id_of(name)
        } else {
            registry.id_of(&format!("minecraft:{name}"))
        }?;
        u8::try_from(id).ok()
    }
}

#[derive(Clone, Copy)]
pub enum MobSound {
    Ambient,
    Hurt,
    Death,
    Step,
}

impl MobSound {
    /// The field of a sound variant that holds it.
    pub fn key(self) -> &'static str {
        match self {
            Self::Ambient => "ambient_sound",
            Self::Hurt => "hurt_sound",
            Self::Death => "death_sound",
            Self::Step => "step_sound",
        }
    }
}

/// A sound by its id. A data pack can name one that only a client's resource
/// pack has, and say how far it carries.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Noise<'a> {
    pub name: &'a str,
    /// How many blocks it carries. Left out, that depends on its volume.
    pub range: Option<f32>,
}

impl<'a> From<&'a str> for Noise<'a> {
    fn from(name: &'a str) -> Self {
        Self { name, range: None }
    }
}

/// What is heard as a mob's foot comes down. The `step` game event goes out
/// whichever it is.
#[derive(Clone, Copy)]
pub enum Footstep {
    /// Nothing.
    Silent,
    /// The sound of the block underfoot.
    Block,
    /// The type's own `step` sound at this volume.
    Own(f32),
    /// A name and volume the type picks each time, knowing what is on its
    /// back. It learns what is underfoot only if there is somebody to hear.
    Varied(fn(&mut Mob, Load, Option<Underfoot>) -> Option<StepSound>),
}

/// A name and a volume.
pub type StepSound = (&'static str, f32);

/// What a mount has on its back.
#[derive(Clone, Copy, PartialEq)]
pub enum Load {
    Nothing,
    Rider,
    /// A player who isn't urging it on.
    Idler,
}

/// What a foot comes down on.
pub struct Underfoot {
    /// The block that bears it, which is the one below a carpet.
    pub floor: BlockState,
    /// The block the feet are in.
    pub feet: BlockState,
}

/// What water and hard landings sound like on a body. An empty name is silent.
pub struct Noises {
    pub swim: &'static str,
    pub splash: &'static str,
    /// How loud a stroke of a given volume comes out.
    pub stroke: fn(f32) -> f32,
    /// A fall that does up to four damage.
    pub small_fall: &'static str,
    pub big_fall: &'static str,
}

impl Noises {
    pub const NEUTRAL: Self = Self {
        swim: "minecraft:entity.generic.swim",
        splash: "minecraft:entity.generic.splash",
        stroke: |volume| volume,
        small_fall: "minecraft:entity.generic.small_fall",
        big_fall: "minecraft:entity.generic.big_fall",
    };
    pub const HOSTILE: Self = Self {
        swim: "minecraft:entity.hostile.swim",
        splash: "minecraft:entity.hostile.splash",
        stroke: |volume| volume,
        small_fall: "minecraft:entity.hostile.small_fall",
        big_fall: "minecraft:entity.hostile.big_fall",
    };
}

pub struct MobSounds {
    pub ambient: &'static str,
    pub hurt: &'static str,
    pub death: &'static str,
    pub step: &'static str,
    pub footstep: Footstep,
    /// Heard among the friendly creatures, although it is a hostile one.
    pub gentle: bool,
    pub noises: fn(&Mob) -> &'static Noises,
}

impl MobSounds {
    /// Steps with a sound of its own.
    pub const OWN: Self = Self {
        ambient: "",
        hurt: "",
        death: "",
        step: "",
        footstep: Footstep::Own(0.15),
        gentle: false,
        noises: |mob| match mob.ty.hostile {
            Some(_) => &Noises::HOSTILE,
            None => &Noises::NEUTRAL,
        },
    };
    /// Steps with the sound of the block underfoot.
    pub const BLOCK: Self = Self {
        footstep: Footstep::Block,
        ..Self::OWN
    };
    /// Steps without a sound.
    pub const SILENT: Self = Self {
        footstep: Footstep::Silent,
        ..Self::OWN
    };
    /// The same, and it swims without one as well.
    pub const HUSHED: Self = Self {
        noises: |mob| match mob.ty.hostile {
            Some(_) => &Noises {
                swim: "",
                ..Noises::HOSTILE
            },
            None => &Noises {
                swim: "",
                ..Noises::NEUTRAL
            },
        },
        ..Self::SILENT
    };

    pub fn get(&self, action: MobSound) -> &'static str {
        match action {
            MobSound::Ambient => self.ambient,
            MobSound::Hurt => self.hurt,
            MobSound::Death => self.death,
            MobSound::Step => self.step,
        }
    }
}

pub type Metadata<'a> = SmallVec<[(u8, EntityData<'a>); 16]>;
type MetadataHook = for<'a> fn(&'a Mob, &mut Metadata<'a>);
type TidyHook = fn(&mut Compound, Option<&Compound>);
type SnowConversion = fn(&mut Mob, bool) -> Option<(&'static str, i32)>;
type InteractHook =
    fn(&mut Mob, ItemId, &mut dyn crate::loot::InteractionRandom) -> Option<MobInteraction>;
type PendingDrop = &'static MobDrop;
type HostilePursuitHook = fn(&mut Mob, bool, Option<f64>, &dyn Fn(&Mob) -> bool) -> bool;
type TickHook = fn(&mut Mob, &mut Rng) -> Option<PendingDrop>;
/// An effect's registry name and ticks.
type HitEffect = fn(&Mob, glowberry_anvil::Difficulty, f32) -> Option<(&'static str, i32)>;

type ScaledAttribute = (&'static str, fn(&Mob) -> f64);

#[derive(Clone, Copy)]
pub(crate) enum ItemUse {
    /// Runs on the game thread and returns true if the item had any effect.
    Game(fn(&mut crate::game::Game, usize, super::Slot, Hand) -> bool),
    Companion(vanilla::companions::Companion),
    Farm(fn(&mut Mob, &ItemStack) -> Option<vanilla::farm::Action>),
}

type DeathDropHook = fn(&Mob) -> (ItemStack, i16);
type EditedHook = fn(&mut Mob, Option<Box<dyn MobData>>);
type BelongingsHook = fn(&mut Mob) -> SmallVec<[ItemStack; 2]>;
type GoalHook = fn(&mut crate::game::Game, super::Slot, Option<Target>) -> Option<Target>;
type EntityHook = fn(&mut crate::game::Game, super::Slot);
type SufferHook = fn(
    &mut crate::game::Game,
    super::Slot,
    f32,
    &'static str,
    crate::game::HitSource,
    u8,
    bool,
) -> bool;
type RiddenHook = fn(&mut crate::game::Game, super::Slot, bool);
type TouchHook = fn(&mut crate::game::Game, super::Slot, crate::game::effects::Living);
type StepHook =
    fn(&mut crate::game::Game, super::Slot, Option<navigation::Step>) -> Option<navigation::Step>;
type StungHook = fn(&mut crate::game::Game, super::Slot, DamageKind);
type Threat = fn(&Mob) -> bool;
type LitterHook<R> = fn(&mut Mob, u16, &mut Option<u8>, &mut R);

pub struct BossBar {
    pub colour: i32,
    pub overlay: i32,
    pub flags: u8,
    pub progress: fn(&Mob) -> f32,
    pub last_progress: fn(&mut Mob) -> &mut Option<f32>,
}

/// Persistent anger state on a neutral mob (`anger_end_time` and optional `angry_at`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Anger {
    /// Specific target UUID, or `None` when universally angry at any player.
    pub target: Option<u128>,
    /// Game tick when anger expires.
    pub until: i64,
}

pub fn anger(mob: &Mob) -> Option<Anger> {
    let extra = mob.extra.as_ref()?;
    let until = extra.long("anger_end_time")?;
    if until < 0 {
        return None;
    }
    Some(Anger {
        target: saved::read_uuid(extra, "angry_at"),
        until,
    })
}

pub fn set_anger(mob: &mut Mob, target: Option<u128>, until: i64) {
    let data = Arc::make_mut(mob.extra.get_or_insert_with(Default::default));
    match target {
        Some(uuid) => {
            data.insert("angry_at", saved::uuid_words(uuid));
        }
        None => {
            data.remove("angry_at");
        }
    }
    data.insert("anger_end_time", until);
}

pub fn clear_anger(mob: &mut Mob) {
    if let Some(extra) = &mut mob.extra {
        let data = Arc::make_mut(extra);
        data.remove("angry_at");
        data.remove("anger_end_time");
        if data.is_empty() {
            mob.extra = None;
        }
    }
}

pub fn renew_anger(mob: &mut Mob, until: i64) {
    if let Some(extra) = &mut mob.extra
        && let Some(Tag::Long(end)) = Arc::make_mut(extra).get_mut("anger_end_time")
    {
        *end = until;
    }
}

pub(crate) type NeutralHitHook = fn(&mut crate::game::Game, super::Slot, usize);

/// Short-lived provocation and scan-delay state for a neutral mob, keyed by
/// entity id in [`super::Entities::neutral_pending`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PendingAnger {
    /// Hurt by the player with this UUID; persistent anger activates on the
    /// mob's next goal update rather than at the hit.
    Hit(u128),
    /// Alerted by a pack mate against the player with this UUID; its target is
    /// set at the alert and persistent anger activates on its own next tick,
    /// regardless of goal-update parity.
    Alert(u128),
    /// A pack alert can take effect before the mob reacts to its own hit.
    Both { hit: u128, alert: u128 },
    /// Universal anger activated on this game tick; target scans skip the
    /// activation goal update and start one goal update later.
    Activated(i64),
}

/// Active door-breaking state for a mob attacking a wooden or copper door,
/// stored sparsely in [`super::Entities::door_breaks`] by entity id.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct DoorBreak {
    pub pos: BlockPos,
    pub ticks: u16,
    pub last_progress: i8,
}

/// Turtle eggs a zombie is after, and how long it has stood on them.
#[derive(Clone, Copy)]
pub(crate) struct EggRaid {
    pub pos: BlockPos,
    pub stamps: u8,
}

/// How a mob picks up ground items when `CanPickUpLoot` is enabled.
#[derive(Clone, Copy, Debug)]
pub enum EquipmentPickup {
    /// Standard living mob gear comparison, replacement and mainhand fallback.
    Standard,
    /// Piglin gear rules: prefers gold over non-gold and leaves `#piglin_loved`
    /// items to the admiration path.
    Piglin,
    /// Decides for itself about each thing within reach.
    By(fn(&mut crate::game::Game, super::Slot, super::Slot)),
    /// Uses a dedicated pickup path or ignores dropped equipment.
    None,
}

/// Neutral-mob anger and forgiveness rules, configured per type on [`MobHooks::neutral`].
///
/// This hook manages the anger state machine (deferred hit activation, expiry,
/// forgiveness and `universal_anger`). Acting on anger to chase and attack a
/// target still requires either [`MobType::hostile`] or a custom goal.
#[derive(Clone, Copy, Debug)]
pub struct NeutralAnger {
    /// Optional gate for whether this mob may hold anger at all (e.g. a
    /// non-player-created iron golem).
    pub can_anger: Option<fn(&Mob) -> bool>,
    /// Optional filter on which players may be targeted under anger (e.g. a
    /// tamed wolf never turns on its owner).
    pub may_anger_at: Option<fn(&Mob, uuid::Uuid) -> bool>,
    /// Extra cleanup when anger clears (e.g. clearing a bee's rolling flag
    /// or an enderman's stared/creepy target state).
    pub on_clear: Option<fn(&mut Mob)>,
    /// Optional provocation handler when a player hurts this mob. When `None`,
    /// the shared neutral hit path queues anger activation for the mob's next
    /// goal update.
    pub(crate) on_hit: Option<NeutralHitHook>,
    /// Optional callback run right after persistent anger is applied on a mob.
    pub(crate) on_activate: Option<NeutralHitHook>,
    /// Optional pack-alert handler run when a queued hit provocation activates
    /// on the victim's goal update. Mates alerted through it take the target at
    /// once and activate anger on their own next tick without re-running
    /// `alert_pack`.
    pub(crate) alert_pack: Option<NeutralHitHook>,
    /// Whether changing anger marks entity metadata dirty.
    pub sync_metadata: bool,
    /// Whether Peaceful difficulty stops the mob from targeting players.
    pub peaceful_passive: bool,
    /// Whether taking a player target keeps the route the mob is already
    /// following, as a bee does until its attack starts.
    pub keeps_route: bool,
}

impl NeutralAnger {
    pub const DEFAULT: Self = Self {
        can_anger: None,
        may_anger_at: None,
        on_clear: None,
        on_hit: None,
        on_activate: None,
        alert_pack: None,
        sync_metadata: false,
        peaceful_passive: true,
        keeps_route: false,
    };
}

/// A body made of parts, each with an id of its own to be hit by. Their ids
/// follow the mob's.
pub struct Parts {
    pub sizes: &'static [(f64, f64)],
    /// Where they are, in the order of their ids.
    pub boxes: fn(&Mob) -> &[Aabb],
}

impl Parts {
    pub fn count(&self) -> u8 {
        u8::try_from(self.sizes.len()).expect("too many body parts")
    }
}

pub struct Anchor {
    pub read_attributes: fn(&mut Mob, &mut Tag),
    pub write_attributes: fn(&Mob, &mut Compound),
    pub bounds: fn(&Mob) -> Aabb,
    pub snap: fn([f64; 3]) -> [f64; 3],
}

/// How a free mob picks an ordinary walk. Dedicated goals can still supply
/// a destination while its ordinary walks are idle.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum LandStroll {
    /// The navigation type supplies its own rules.
    Other,
    /// A supported guess can rise out of solid ground.
    Climb,
    /// Only a guess already at the surface works.
    Level,
    /// Like Climb, but keeps walking without a nearby player.
    Roam,
    /// Keeps roaming but needs a guess already on the surface.
    RoamLevel,
    Never,
}

impl LandStroll {
    pub fn checks_idle(self) -> bool {
        matches!(self, Self::Climb | Self::Level)
    }
}

/// Some hostiles share combat and despawn logic but neither gain the
/// daylight bonus nor count as monsters for sleep and avoidance.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum MonsterRules {
    Standard,
    AlwaysBright,
    Exempt,
}

/// Which golems pick this type as a target without provocation.
#[derive(Clone, Copy)]
pub enum GolemTarget {
    IfHostile,
    SnowOnly,
    Never,
}

pub struct MobHooks {
    /// Living, but with no will of its own: nothing to steer, lead, age or
    /// despawn, and none of the data only a mob has.
    pub lifeless: bool,
    /// Width, height and eye height, when they depend on more than its age.
    pub dimensions: Option<fn(&Mob) -> [f64; 3]>,
    /// Fixed to a surface, with a box that can grow away from it.
    pub anchored: Option<&'static Anchor>,
    pub item_components: &'static [MobComponent],
    /// Ticks between the movement packets of one that changes nothing else.
    pub sync_every: u32,
    /// State byte cleared when a movement update sends a changed speed.
    pub(crate) speed_change_flag: Option<usize>,
    /// Runs in place of the usual turn.
    pub(crate) turn: Option<EntityHook>,
    pub parts: Option<&'static Parts>,
    /// Takes a blow over from `damage_mob_from`, to pass it on or not.
    pub(crate) suffer: Option<SufferHook>,
    /// Status effects never take, though an instant one still works.
    pub shakes_off_effects: bool,
    /// Item and sound when a bottle collects a cloud owned by this mob.
    pub bottled_cloud: Option<(&'static str, &'static str)>,
    /// Something it carries that needs looking at every tick.
    pub restless: Option<fn(&Mob) -> bool>,
    /// Runs as a blow kills it.
    pub died: Option<fn(&mut Mob)>,
    /// Extra loot from a kill attributed to this attacker.
    pub(crate) kill_drop: Option<fn(&mut crate::game::Game, super::Slot, super::Slot, DamageKind)>,
    /// What the killer leaves at a victim's feet, independently of mob drops.
    pub(crate) on_kill: Option<fn(&mut crate::game::Game, [f64; 3])>,
    /// Takes what vanilla would not keep out of data a command wrote. Fields
    /// still as they were in the second argument came with the save and stay.
    pub tidy: Option<TidyHook>,
    pub boss_bar: Option<&'static BossBar>,
    pub immune: Option<fn(&Mob, DamageKind, bool) -> bool>,
    /// Nothing its own type does hurts it.
    pub spares_own_type: bool,
    /// Nothing the player with this UUID does hurts it.
    pub trusts: Option<fn(&Mob, u128) -> bool>,
    /// Its hits can qualify the victim for player loot and experience.
    pub credit_owner: Option<fn(&Mob) -> Option<Uuid>>,
    /// What it hands over as it dies, whatever `mob_drops` says. The slots it
    /// empties are shown empty to its viewers.
    pub belongings: Option<BelongingsHook>,
    /// An extra drop with its own starting age.
    pub death_drop: Option<DeathDropHook>,
    pub mount: Option<vanilla::mounts::Kind>,
    /// How many stacks it carries besides what it wears.
    pub pockets: usize,
    pub(crate) item_use: Option<ItemUse>,
    /// Who it runs from, and from how far away.
    pub avoids: Option<(f64, Threat)>,
    /// Whom a wild one hunts.
    pub prey: Option<fn(&Mob, &crate::world::World) -> bool>,
    /// Whom a tame one hunts independently of its owner.
    pub tame_prey: Option<Threat>,
    /// Attribute bases derived from inline state unless explicitly overridden.
    pub scaled_attributes: &'static [ScaledAttribute],
    /// Some types only save these bases after a change of age.
    pub save_scaled: fn(&Mob) -> bool,

    /// State the type keeps beyond the shared fields, made with each mob.
    pub data: Option<fn() -> Box<dyn MobData>>,
    /// Width, height and eye height of a baby, when it isn't half the adult.
    pub baby_dimensions: Option<[f64; 3]>,
    pub land_stroll: LandStroll,
    /// One chance per this many goal updates, unless a goal forces the walk.
    pub stroll_interval: u32,
    /// Acquiring a target prevents new walks but leaves the current one alone.
    pub stroll_requires_no_target: bool,
    /// Checks for a new walk independently of the alternating goal turns.
    pub stroll_every_tick: bool,
    pub monster_rules: MonsterRules,
    pub golem_target: GolemTarget,
    /// The speed modifier for an idle stroll, 1 unless the type says.
    pub stroll_speed: Option<f64>,
    /// Continue a visit beyond the follow range in several short paths.
    pub partial_visits: bool,
    /// The least a route may span, whatever the follow range.
    pub route_range: f32,
    pub initial_metadata: Option<MetadataHook>,
    pub metadata: Option<MetadataHook>,
    /// Returns true for a field the type owns. Other fields are retained as NBT.
    pub read_field: Option<fn(&mut Mob, &str, &Tag) -> bool>,
    pub write_fields: Option<fn(&Mob, &mut Compound)>,
    /// Merges live memories into the brain once unmodelled fields are back.
    pub write_memories: Option<fn(&Mob, &mut Compound)>,
    /// Roll handedness and the follow range bonus on spawn.
    pub spawn_traits: bool,
    /// Equipment supplied only when the spawn includes initial setup.
    pub spawn_gear: Option<fn(&mut Mob, &mut Rng)>,
    /// The final flag means the command supplied a literal tag, even an empty one.
    pub summoned: Option<fn(&mut Mob, &Compound, &mut Rng, bool)>,
    pub generated: Option<fn(&mut Mob, u16, glowberry_anvil::Difficulty, &mut FeatureRandom)>,
    /// Runs after age advances. Any drop is applied after movement and damage.
    pub tick: Option<TickHook>,
    /// Runs before targeting and movement, even for a living mob with NoAI.
    pub before_tick: Option<fn(&mut Mob) -> Option<MobAction>>,
    /// Chooses whether to pursue the target after its distance and sight are known.
    pub hostile_pursuit: Option<HostilePursuitHook>,
    pub landed: Option<fn(&mut Mob, f64)>,
    /// It comes down without a landing, however fast.
    pub alights: bool,
    /// The least drop, the name and the volume of the sound it lands with.
    pub heavy_landing: Option<(f64, &'static str, f32)>,
    /// While this holds, only gravity changes its speed.
    pub glides: Option<fn(&Mob) -> bool>,
    pub interact: Option<InteractHook>,
    pub shearing_table: Option<&'static str>,
    pub grazes: bool,
    /// Lays eggs after courtship instead of bearing a child.
    pub clutch: Option<&'static Clutch>,
    /// Never counts as young, whatever its age, so its egg does nothing for
    /// an adult.
    pub no_young: bool,
    /// Outlasts Peaceful, but a monster spawner still needs the dark for it.
    pub dark_spawner: bool,
    /// Shows when it goes for somebody, though it isn't hostile.
    pub snarls: bool,
    /// Won't take its food from anyone while this holds.
    pub refuses_food: Option<fn(&Mob) -> bool>,
    /// Whether it can go through with it once it has found a partner. Asked
    /// of a pair that isn't courting yet.
    pub(crate) ready_to_breed: Option<fn(&mut crate::game::Game, super::Slot) -> bool>,
    /// Won't follow its food about.
    pub untempted: bool,
    /// Also makes a non-hostile mob sun-sensitive. Hostiles that burn
    /// in daylight use their head slot unless overridden.
    pub sunshade: Option<&'static str>,
    /// Falls hurt this much less.
    pub fall_cushion: f32,
    pub eating_volume: f32,
    /// Some sterile adults still accept food and show hearts.
    pub sterile_feeding: Option<fn(&Mob) -> &'static str>,
    /// Adjust the target after the shared animal goals and before navigation.
    pub(crate) goal: Option<GoalHook>,
    /// Steer by yaw and prepare the next step, including the take-off impulse.
    /// Clear small velocities before applying the impulse.
    pub(crate) prepare_step: Option<StepHook>,
    /// Runs on a horizontal collision, before landing and contact effects.
    pub(crate) on_horizontal_collision: Option<EntityHook>,
    /// Runs once it has moved.
    pub(crate) after_move: Option<EntityHook>,
    /// Runs when it gets its first rider and when it loses its last.
    pub(crate) ridden: Option<RiddenHook>,
    /// Runs when a rider steps off onto it.
    pub(crate) stepped_on: Option<fn(&mut Mob)>,
    /// Consumes a request for a stepped position update during tracking.
    pub(crate) take_position_sync: Option<fn(&mut Mob) -> bool>,
    /// Pulls big things along by four ropes instead of one. Runs at each pull.
    pub tows_by_four: Option<fn(&mut Mob)>,
    /// Something it pushes, or that pushes it.
    pub(crate) touched: Option<TouchHook>,
    /// Runs after damage from the entity with this id, dealt in person or not.
    pub(crate) struck: Option<fn(&mut crate::game::Game, super::Slot, i32, bool)>,
    /// Fights, flees and hunts together with others of its kind.
    pub social: bool,
    /// Wardens take no notice of it.
    pub hushed: bool,
    /// Has no natural spawns, and a monster spawner makes it in any light
    /// where others of its sort want the dark.
    pub lit_spawner: bool,
    /// A spawner makes it even where another mob is in the way.
    pub elbows_in: bool,
    /// Its blows put a raised shield away for this many ticks.
    pub shield_break: u16,
    /// How far it goes between steps, when they don't come at every whole
    /// stride of its travels.
    pub stride: Option<f32>,
    /// A body that travels with air beneath it can also beat its wings.
    pub wingbeat: Option<Wingbeat>,
    /// Initialise a litter member on the chunk population stream, or one
    /// summoned without any data.
    pub generated_litter: Option<LitterHook<FeatureRandom>>,
    /// Initialise a litter member on the natural spawn stream.
    pub natural_litter: Option<LitterHook<glowberry_features::random::CarverRandom>>,
    /// Roll a natural spawn's first waits on the level stream.
    pub first_waits: Option<fn(&mut Mob, &mut glowberry_features::random::CarverRandom)>,
    /// Pathfinding may finish one block from the requested visit.
    pub adjacent_visits: bool,
    /// Decide whether an airborne mob has cleared a path node.
    pub airborne_waypoint: Option<fn(&Mob, BlockPos) -> bool>,
    pub voice_volume: f32,
    /// Takes over from its ambient sound now and then. Returns whether it did.
    pub(crate) cry: Option<fn(&mut crate::game::Game, super::Slot) -> bool>,
    /// The volume and base pitch of its young, when they aren't just higher.
    pub young_voice: Option<(f32, f32)>,
    pub sound: Option<fn(&Mob, MobSound) -> &'static str>,
    pub knockback_resistance: f64,
    pub speed_bonus: Option<fn(&Mob) -> f64>,
    pub preferred_weapons: Option<TagKey>,
    pub disliked_weapons: Option<TagKey>,
    /// Fresh mobs start with pickup, but reading entity data resets the flag.
    pub pickup_on_spawn: bool,
    pub picks_up_loot: bool,
    pub equipment_pickup: EquipmentPickup,
    /// Extra items commands may put in the body slot alongside ordinary armour.
    pub body_items: Option<TagKey>,
    /// Runs once its saved equipment has been read or changed.
    pub dressed: Option<fn(&mut Mob)>,
    /// Runs once a command has replaced its `data`, with what was there, to
    /// keep whatever isn't saved.
    pub edited: Option<EditedHook>,
    /// What it carries inside, if that changes how it moves.
    pub ballast: Option<fn(&Mob) -> Option<Ballast>>,
    /// Radius to freeze around the start of the step, after applying friction.
    pub frost: Option<fn(&mut Mob, [f64; 3]) -> f32>,
    /// Damage that lands without harming it. It still sees who dealt it.
    pub shrugs_off: Option<fn(&Mob, DamageKind) -> bool>,
    /// Softens damage on its way in, before armour. Returns what is left of it.
    pub braced: Option<fn(&Mob, f32) -> f32>,
    /// Runs once a hit has counted and it has lived through it, before anybody
    /// hears of it.
    pub(crate) stung: Option<StungHook>,
    /// Takes a blow's push over from the ordinary knockback. Returns whether it did.
    pub(crate) launch: Option<LaunchHook>,
    /// A bucket that picks it up, for a mob that isn't a swimmer.
    pub scoop: Option<&'static Scoop>,
    /// Runs as a baby is born to a parent.
    pub born: Option<fn(&mut Mob)>,
    /// Runs on a baby out of the spawn egg of the player with this UUID.
    pub raised: Option<fn(&mut Mob, u128)>,
    /// Runs as a baby grows up.
    pub grown: Option<fn(&mut Mob)>,
    /// Whether it can stay under water for as long as it likes, for one that
    /// isn't in the `can_breathe_under_water` tag.
    pub holds_breath: Option<fn(&Mob) -> bool>,
    /// Damage that sets it off in place of harming it. Returns whether it did.
    pub(crate) kindled: Option<fn(&mut crate::game::Game, super::Slot, DamageKind) -> bool>,
    /// Its own use for something a dispenser offers it.
    pub(crate) dispensed: Option<DispensedHook>,
    /// Whether this mob type supports `CanBreakDoors` and breaking doors on Hard.
    pub breaks_doors: bool,
    /// Wait between attempts to start melee, including attempts without prey.
    pub melee_check_interval: u8,
    /// When its paths go through closed wooden doors, which it opens.
    pub opens_doors: Option<fn(&Mob) -> bool>,
    /// Immune to everything in the `is_fire` damage tag, and never alight.
    pub fire_immune: bool,
    /// What water leaves of its sideways speed each tick.
    pub water_drag: f32,
    /// Currents don't move it.
    pub holds_station: bool,
    /// Hurt by 1 each tick spent in water or rain.
    pub water_sensitive: bool,
    /// Airborne steering replaces ground navigation.
    pub flight: Option<FlightGoal>,
    /// Aquatic breathing, movement and interaction rules for this type.
    pub swimmer: Option<&'static Swimmer>,
    /// Uses water paths and only hunts submerged players by day.
    pub aquatic_hunter: bool,
    pub seeks_shore: bool,
    /// Replacement type and level event after sustained immersion.
    pub water_conversion: Option<(&'static str, i32)>,
    /// Advances powder snow exposure and returns the replacement and level event.
    pub snow_conversion: Option<SnowConversion>,
    pub lava_walker: bool,
    /// How fast each stroke throws it up in lava, instead of the usual paddling.
    pub lava_leap: Option<fn(&Mob) -> f64>,
    /// Paddles in fluid deeper than this, even if it walks along the bottom.
    /// The rest go by their height.
    pub treads: Option<fn(&Mob) -> f64>,
    /// How deep water has to be before it paddles, if not deep enough to lift
    /// it off its feet.
    pub paddles_from: Option<f64>,
    /// Told each tick in a fluid whether it wants to paddle, and says whether
    /// it does.
    pub stroke: Option<fn(&mut Mob, bool) -> bool>,
    /// How hard it jumps in fluid too shallow to lift it, if its jump strength
    /// doesn't say.
    pub spring: Option<f64>,
    /// Decides whether to paddle on every tick, not on every other one.
    pub alert: bool,
    /// How long a hit keeps it running.
    pub panic_ticks: u8,
    /// The only damage it runs from. Otherwise walkers run from any and
    /// fliers from none.
    pub flees_from: Option<TagKey>,
    /// Its young come out of an egg block.
    pub hatching: Option<&'static Hatching>,
    /// The age its young start from.
    pub baby_age: i32,
    /// It takes two bites of its food, heard from the mob itself.
    pub double_bite: bool,
    /// Never breaks turtle eggs underfoot.
    pub spares_eggs: bool,
    /// Seeks out turtle eggs to stamp on, so a chance landing spares them.
    pub raids_eggs: bool,
    /// Spawns no more than three blocks above the sea.
    pub beach: bool,
    /// A new chunk's leaves are as good as its ground.
    pub treetops: bool,
    /// Where it is content to appear, if not where most of its sort are.
    pub comfort: Option<Comfort>,
    /// What it spawns on in place of its usual ground, in the biomes of the
    /// second tag.
    pub other_ground: Option<(TagKey, TagKey)>,
    /// Whether it is in the middle of something that not even a fright gets it
    /// out of.
    pub holds_still: Option<fn(&Mob) -> bool>,
    /// Blocks it can spawn inside where others can't.
    pub spawns_in: Option<TagKey>,
    /// The odds that each later member of a spawned group is a baby.
    pub young_chance: f32,
    /// Draw for age even without the usual animal placement rule.
    pub group_age_roll: bool,
    /// Damage dealt back to a direct melee attacker as thorns, or zero.
    pub retaliation: Option<fn(&Mob, &str, bool) -> f32>,
    /// Runs after the mob survives damage.
    pub on_hurt: Option<fn(&mut Mob, &mut Rng)>,
    /// Consumes a pending forced idle stroll on the next route search attempt.
    pub forced_stroll: Option<fn(&mut Mob) -> bool>,
    /// Replaces the ordinary melee or ranged goal.
    pub attack: Option<AttackGoal>,

    pub loot_table: Option<&'static str>,
    /// Experience for a kill by a player, in place of the hostile base value.
    pub experience: Option<fn(&Mob, &mut Rng) -> i32>,
    /// Damage type of a successful melee hit.
    pub melee_kind: DamageKind,
    /// An effect (registry name, ticks) a melee hit that lands adds to its
    /// victim on a difficulty, if any.
    pub hit_effect: Option<HitEffect>,
    /// Multiplies its dimensions, as a cube's size does.
    pub scale: Option<fn(&Mob) -> f32>,
    /// Multiplies the box a spawn has to fit in, before it knows its size.
    pub spawn_scale: f32,
    pub cluster_limit: u8,
    /// What it leaves behind when it dies, as smaller mobs of its own type.
    pub split: Option<Split>,
    /// Climbs whatever it walks into, as a spider does.
    pub climbs_walls: bool,
    pub ignores_webs: bool,
    /// Only its kind of floor and the light matter where it spawns, whatever
    /// else is there as long as it fits.
    pub spawns_anywhere: bool,
    /// Berry bushes neither slow nor scratch it.
    pub ignores_bushes: bool,
    /// Only looks for a target in the dark, sometimes gives one up in bright
    /// light and turns on a player who hurts it, as spiders do.
    pub shy_in_light: bool,
    /// Leaps at a target two to four blocks away with this upward speed.
    pub leap: Option<f64>,
    /// Neither despawns nor counts towards the spawn caps while this holds,
    /// as an enderman carrying a block doesn't.
    pub persistent: Option<fn(&Mob) -> bool>,
    /// Neutral-mob anger, forgiveness and `universal_anger` rules.
    pub neutral: Option<NeutralAnger>,
    /// Extra player-targeting filter for hostile targeting (e.g. piglins
    /// ignoring players in gold armour unless angered).
    pub(crate) can_target_player: Option<fn(&Mob, &crate::game::Player) -> bool>,
    /// Whether other entities can push this mob and count it towards cramming.
    pub pushable: bool,
    /// Whether this mob pushes overlapping entities on its turn.
    pub pushes: bool,
    /// Whether this mob is currently sleeping in a bed.
    pub is_sleeping: Option<fn(&Mob) -> bool>,
}

/// How many mobs a death makes, and how each of them is set up. `child` is
/// given the parent, the new mob (already at the parent's position) and its
/// index.
pub struct Split {
    pub count: fn(&Mob, &mut Rng) -> u8,
    pub child: fn(&Mob, &mut Mob, u8, &mut Rng),
}

/// A load that changes its carrier's attributes and leaves it to roll about.
#[derive(Clone, Copy)]
pub struct Ballast {
    pub modifiers: &'static [glowberry_data::archetypes::AttributeModifier],
    /// Rides up to the surface of water and lava.
    pub buoyant: bool,
}

/// How a mob that lives on land goes into a bucket and back out.
pub struct Scoop {
    pub bucket: vanilla::aquatic::Bucket,
    pub ready: fn(&Mob) -> bool,
    pub pack: fn(&Mob, &mut Compound, &mut vanilla::aquatic::Contents),
    pub unpack: fn(&mut Mob, &glowberry_protocol::item::ItemStack, &Compound),
}

/// A blow on its way to a mob that answers with its own push.
pub(crate) struct Blow<'a> {
    pub source: crate::game::HitSource<'a>,
    pub damage: f32,
    /// The second push of a sprinting hit or Knockback, or zero.
    pub extra: f64,
}

pub(crate) type DispensedHook = fn(
    &mut crate::game::Game,
    super::Slot,
    crate::block::dispenser::Target,
    &glowberry_protocol::item::ItemStack,
) -> bool;
pub(crate) type LaunchHook = fn(&mut crate::game::Game, super::Slot, &Blow) -> bool;

/// Flight goals supply their own steering before the shared movement tick.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum FlightGoal {
    Wither,
    Roost,
    Charge,
    Drift,
    Swoop,
    Pollinate,
    Perch,
    Fetch,
    /// Its young find their way as an allay does, and it drifts as a ghast
    /// does.
    Balloon,
}

impl FlightGoal {
    /// Bats and allays have no young, so they neither save an age nor send one.
    pub fn ageless(self) -> bool {
        matches!(self, Self::Roost | Self::Fetch)
    }
}

/// Attack goals that need the game thread: they fire projectiles or jump.
#[derive(Clone, Copy, PartialEq)]
pub enum AttackGoal {
    /// Picks the nearest visible foe, player or otherwise.
    TuskedHunt,
    Beam {
        elder: bool,
    },
    Raider(vanilla::illager::Role),
    Witch,
    Vex,
    /// Throws a held ice ball at range and strikes in reach.
    IceBalls,
    /// Charge up, then three small fireballs, as a blaze does.
    Fireballs,
    /// Leap around the target and shoot wind charges, as a breeze does.
    Gusts,
    /// Charge and launch a large, redirectable fireball.
    LargeFireball,
    /// Hop towards the target a jump at a time, as a cube does.
    Hop(&'static Hop),
    /// Turn on whoever stares at it, as an enderman does.
    Gaze,
}

/// Hopping and contact attacks. Sound pairs are small first, then large.
#[derive(PartialEq)]
pub struct Hop {
    pub delay_factor: u8,
    pub jump_per_size: f64,
    pub smallest_attacker: i32,
    pub damage_bonus: f32,
    pub jump: [&'static str; 2],
    pub land: [&'static str; 2],
    /// What landing sounds like with a load inside, unless it is tiny.
    pub laden_land: &'static str,
    /// Rolls its size on a summon that doesn't give one.
    pub random_size: bool,
}

impl MobHooks {
    /// The bucket that holds this type, whichever way it moves.
    pub fn bucket(&self) -> Option<&'static vanilla::aquatic::Bucket> {
        let swimmer = self.swimmer.and_then(|kind| kind.bucket.as_ref());
        swimmer.or(self.scoop.map(|scoop| &scoop.bucket))
    }

    pub fn companion(&self) -> Option<vanilla::companions::Companion> {
        match self.item_use {
            Some(ItemUse::Companion(kind)) => Some(kind),
            _ => None,
        }
    }

    pub const DEFAULT: Self = Self {
        lifeless: false,
        dimensions: None,
        anchored: None,
        item_components: &[],
        turn: None,
        parts: None,
        suffer: None,
        shakes_off_effects: false,
        bottled_cloud: None,
        sync_every: 3,
        speed_change_flag: None,
        restless: None,
        died: None,
        kill_drop: None,
        on_kill: None,
        tidy: None,
        scaled_attributes: &[],
        save_scaled: |_| true,
        item_use: None,
        mount: None,
        pockets: 0,
        avoids: None,
        prey: None,
        tame_prey: None,

        boss_bar: None,
        immune: None,
        spares_own_type: false,
        trusts: None,
        credit_owner: None,
        belongings: None,
        death_drop: None,
        data: None,
        baby_dimensions: None,
        land_stroll: LandStroll::Other,
        stroll_interval: 60,
        stroll_requires_no_target: false,
        stroll_every_tick: false,
        monster_rules: MonsterRules::Standard,
        golem_target: GolemTarget::IfHostile,
        stroll_speed: None,
        partial_visits: false,
        // Animal navigation requires at least 16 blocks of path length even
        // when the individual's spawn attribute modifier is negative.
        route_range: 16.,
        initial_metadata: None,
        metadata: None,
        read_field: None,
        write_fields: None,
        write_memories: None,
        spawn_traits: true,
        spawn_gear: None,
        summoned: None,
        generated: None,
        tick: None,
        before_tick: None,
        hostile_pursuit: None,
        landed: None,
        alights: false,
        heavy_landing: None,
        glides: None,
        interact: None,
        shearing_table: None,
        grazes: false,
        clutch: None,
        no_young: false,
        dark_spawner: false,
        snarls: false,
        refuses_food: None,
        ready_to_breed: None,
        untempted: false,
        sunshade: None,
        fall_cushion: 0.,
        eating_volume: 1.,
        sterile_feeding: None,
        goal: None,
        prepare_step: None,
        generated_litter: None,
        natural_litter: None,
        first_waits: None,
        adjacent_visits: false,
        airborne_waypoint: None,
        voice_volume: 1.0,
        cry: None,
        young_voice: None,
        on_horizontal_collision: None,
        after_move: None,
        ridden: None,
        stepped_on: None,
        take_position_sync: None,
        tows_by_four: None,
        touched: None,
        struck: None,
        social: false,
        hushed: false,
        lit_spawner: false,
        elbows_in: false,
        shield_break: 0,
        stride: None,
        wingbeat: None,
        sound: None,
        knockback_resistance: 0.,
        speed_bonus: None,
        preferred_weapons: None,
        disliked_weapons: None,
        pickup_on_spawn: false,
        picks_up_loot: false,
        equipment_pickup: EquipmentPickup::Standard,
        body_items: None,
        dressed: None,
        edited: None,
        ballast: None,
        frost: None,
        shrugs_off: None,
        braced: None,
        stung: None,
        launch: None,
        kindled: None,
        dispensed: None,
        scoop: None,
        born: None,
        raised: None,
        grown: None,
        holds_breath: None,
        breaks_doors: false,
        melee_check_interval: 0,
        opens_doors: None,
        fire_immune: false,
        water_drag: 0.8,
        holds_station: false,
        water_sensitive: false,
        flight: None,
        swimmer: None,
        aquatic_hunter: false,
        seeks_shore: false,
        water_conversion: None,
        snow_conversion: None,
        lava_walker: false,
        lava_leap: None,
        treads: None,
        paddles_from: None,
        stroke: None,
        spring: None,
        alert: false,
        panic_ticks: 100,
        flees_from: None,
        hatching: None,
        baby_age: BABY_AGE,
        double_bite: false,
        spares_eggs: false,
        raids_eggs: false,
        beach: false,
        treetops: false,
        comfort: None,
        other_ground: None,
        holds_still: None,
        spawns_in: None,
        young_chance: 0.05,
        group_age_roll: false,
        retaliation: None,
        on_hurt: None,
        forced_stroll: None,
        attack: None,

        loot_table: None,
        experience: None,
        melee_kind: DamageKind::MobAttack,
        hit_effect: None,
        scale: None,
        spawn_scale: 1.0,
        cluster_limit: 4,
        split: None,
        climbs_walls: false,
        ignores_webs: false,
        spawns_anywhere: false,
        ignores_bushes: false,
        shy_in_light: false,
        leap: None,
        persistent: None,
        neutral: None,
        can_target_player: None,
        pushable: true,
        pushes: true,
        is_sleeping: None,
    };
}

impl MobType {
    pub(crate) fn is_monster(&self) -> bool {
        self.hostile.is_some() && self.hooks.monster_rules != MonsterRules::Exempt
    }

    fn attribute_base(&self, key: Attribute) -> Option<f64> {
        self.attributes
            .iter()
            .find(|(attr, _)| *attr == key)
            .map(|&(_, base)| base)
    }

    fn variant(&self, sound: bool) -> Option<&Variant> {
        if sound {
            self.voice.as_ref()
        } else {
            self.appearance.as_ref()
        }
    }

    pub fn variant_id(&self, name: &str, sound: bool) -> Option<u8> {
        self.variant(sound)?.id_of(name)
    }

    pub fn variant_name(&self, id: u8, sound: bool) -> Option<&'static str> {
        SyncedRegistry::get(self.variant(sound)?.registry)?
            .entries
            .get(usize::from(id))
            .copied()
    }

    pub fn tempts(&self, item: ItemId) -> bool {
        match self.hooks.mount {
            Some(
                vanilla::mounts::Kind::Horse
                | vanilla::mounts::Kind::Donkey
                | vanilla::mounts::Kind::Mule,
            ) => glowberry_data::tags::item::HORSE_TEMPT_ITEMS.contains(item.0),
            Some(k) if k.llama() => glowberry_data::tags::item::LLAMA_TEMPT_ITEMS.contains(item.0),
            _ if self.hooks.untempted => false,
            _ => self.tempt_item.is_some_and(|name| item.name() == name) || self.is_food(item),
        }
    }

    pub fn is_food(&self, item: ItemId) -> bool {
        self.food.is_some_and(|food| food.contains(item.0))
    }

    pub fn can_love(&self) -> bool {
        self.breeding.is_some() || self.hooks.sterile_feeding.is_some()
    }
}

pub struct MobDrop {
    pub table: &'static str,
    pub sound: Option<&'static str>,
    /// The `mob_drops` rule stops it.
    pub ruled: bool,
}

pub struct Shearing {
    pub drop_height: f64,
    pub convert_to: Option<&'static str>,
}

pub struct MobInteraction {
    pub shearing: Option<Shearing>,
    pub drops: SmallVec<[ItemStack; 5]>,
    pub sound: &'static str,
    pub pitch: f32,
    pub tool_damage: u16,
    pub consume: bool,
}

pub enum MobAction {
    Discard,
    PrimeFuse,
    Explode { power: f32, just_primed: bool },
}

/// A type's own state, boxed so that types without any pay one pointer.
/// Mods register theirs the same way vanilla's villagers do.
pub trait MobData: Any + Send + Sync {
    fn clone_data(&self) -> Box<dyn MobData>;
}

impl<T: Any + Clone + Send + Sync> MobData for T {
    fn clone_data(&self) -> Box<dyn MobData> {
        Box::new(self.clone())
    }
}

impl Clone for Box<dyn MobData> {
    fn clone(&self) -> Self {
        (**self).clone_data()
    }
}

#[derive(Clone)]
pub struct Mob {
    pub uuid: Uuid,
    pub pos: [f64; 3],
    pub vel: [f64; 3],
    pub yaw: f32,
    pub pitch: f32,
    pub head_yaw: f32,
    pub id: i32,
    pub health: f32,
    pub effects: crate::effects::Effects,
    pub fall: f64,
    last_damage: f32,
    pub spawn_protection: u8,
    pub hurt_ticks: u8,
    pub death_ticks: u8,
    pub air: i16,
    pub ty: &'static MobType,
    pub type_id: EntityTypeId,
    pub on_ground: bool,
    pub no_ai: bool,
    /// Zero for a free mob. Players and mobs share one network id space.
    pub vehicle: i32,
    pub flags: MobFlags,
    pub fire: i16,
    pub frozen_ticks: u8,
    pub age: i32,
    /// Runtime network id of the mate, adult or player this mob follows.
    pub goal_target: i32,
    pub goals: GoalMemory,
    portal_low: u8,
    /// Inline bytes owned by the registered type.
    pub state: [u8; 5],
    pub variant: u8,
    pub voice: u8,
    /// NaN means the spawn bonus was absent from the saved attributes.
    pub follow_bonus: f64,
    pub extra: Option<Arc<Compound>>,
    pub data: Option<Box<dyn MobData>>,
    pub sync: MobSync,
    pub ticks: u32,
    /// Counts towards zero. Negative means the owner was offline at the
    /// last hit, so only experience and equipment qualify, not player loot.
    pub player_damage_ticks: i8,
    path: Option<Box<navigation::Path>>,
    nav_replan_at: i64,
    /// The queued replan's destination, or a rabbit's current visit.
    nav_target: i64,
    nav_state: navigation::NavState,
    nav_delay: u8,
    tempt_ticks: u8,
    panic_ticks: u8,
    pub(crate) sound_ticks: u8,
    /// How far it has to go to its next step, in strides.
    pub(crate) to_step: f32,
}

/// Hoglins can fight and breed, so love and courtship outlive changes to combat goals.
#[derive(Clone, Copy, Default)]
pub struct GoalMemory([u8; 5], [u8; 3]);

impl GoalMemory {
    pub fn in_love(self) -> i32 {
        let [low, high, _] = self.1;
        i32::from(u16::from_ne_bytes([low, high]))
    }

    pub fn set_in_love(&mut self, ticks: i32) {
        self.1[..2].copy_from_slice(&(ticks.clamp(0, i32::from(u16::MAX)) as u16).to_ne_bytes());
    }

    pub fn courtship_ticks(self) -> u8 {
        self.1[2] & 63
    }

    pub fn set_courtship_ticks(&mut self, ticks: u8) {
        debug_assert!(ticks < 64);
        self.1[2] = (self.1[2] & !63) | ticks;
    }
}

/// Persistent and simulation flags. Tracking changes have their own byte in MobSync.
#[derive(Clone, Copy, Default)]
pub struct MobFlags(u16);

impl MobFlags {
    const INVULNERABLE: u16 = 1;
    const SILENT: u16 = 2;
    const AGGRESSIVE: u16 = 4;
    const CLIMBING: u16 = 8;
    const IN_BUSH: u16 = 16;
    const NO_GRAVITY: u16 = 32;
    const AGE_LOCKED: u16 = 64;
    const LEASHED: u16 = 128;

    const LEFT: u16 = 256;
    const PICKUP: u16 = 512;
    const BREAK_DOORS: u16 = 1024;
    // Damage immunity lasts at most 20 ticks. The upper five bits hold
    // its countdown so the new spawn flags fit in the same two bytes.
    const DAMAGE_TICK: u16 = 1 << 11;

    pub fn clear_damage_cooldown(&mut self) {
        self.0 &= Self::DAMAGE_TICK - 1;
    }

    pub fn set_left_handed(&mut self, left: bool) {
        self.0 = (self.0 & !Self::LEFT) | (u16::from(left) * Self::LEFT);
    }

    pub fn left_handed(self) -> bool {
        self.0 & Self::LEFT != 0
    }

    pub fn set_pickup(&mut self, enabled: bool) {
        self.0 = (self.0 & !Self::PICKUP) | (u16::from(enabled) * Self::PICKUP);
    }

    pub fn pickup(self) -> bool {
        self.0 & Self::PICKUP != 0
    }

    pub fn set_breaks_doors(&mut self, enabled: bool) {
        self.0 = (self.0 & !Self::BREAK_DOORS) | (u16::from(enabled) * Self::BREAK_DOORS);
    }

    pub fn breaks_doors(self) -> bool {
        self.0 & Self::BREAK_DOORS != 0
    }

    pub fn set_leashed(&mut self, attached: bool) {
        self.0 = (self.0 & !Self::LEASHED) | (u16::from(attached) * Self::LEASHED);
    }

    pub fn leashed(self) -> bool {
        self.0 & Self::LEASHED != 0
    }

    /// Takes the flags an edit changed between two readings of a mob.
    pub fn take(&mut self, old: Self, new: Self) {
        self.0 ^= old.0 ^ new.0;
    }

    pub fn load(&mut self, nbt: &Compound) {
        if nbt.bool("NoGravity") == Some(true) {
            self.0 |= Self::NO_GRAVITY;
        }
        if nbt.bool("AgeLocked") == Some(true) {
            self.0 |= Self::AGE_LOCKED;
        }
    }

    pub fn set_invulnerable(&mut self) {
        self.0 |= Self::INVULNERABLE;
    }

    pub fn set_no_gravity(&mut self) {
        self.0 |= Self::NO_GRAVITY;
    }

    pub fn no_gravity(self) -> bool {
        self.0 & Self::NO_GRAVITY != 0
    }

    pub fn age_locked(self) -> bool {
        self.0 & Self::AGE_LOCKED != 0
    }

    pub fn new(invulnerable: bool, silent: bool) -> Self {
        Self((u16::from(invulnerable) * Self::INVULNERABLE) | (u16::from(silent) * Self::SILENT))
    }

    pub fn invulnerable(self) -> bool {
        self.0 & Self::INVULNERABLE != 0
    }

    pub fn aggressive(self) -> bool {
        self.0 & Self::AGGRESSIVE != 0
    }

    pub fn silent(self) -> bool {
        self.0 & Self::SILENT != 0
    }

    /// Set while a wall climber pushes against a wall.
    pub fn climbing(self) -> bool {
        self.0 & Self::CLIMBING != 0
    }
}

#[derive(Clone, Copy)]
pub struct MobSync {
    pub base: [f64; 3],
    pub velocity: [f64; 3],
    pub angles: [u8; 3],
    pub dirty: bool,
    flags: u8,
    pub arrows_stuck: u8,
    // Growth particles last at most 40 ticks, arrow decay at most 580.
    // Both counters fit in the same word without sharing a tick phase.
    visual_timers: u16,
}

impl MobSync {
    const ON_GROUND: u8 = 1;
    const URGENT: u8 = 2;
    const ARROWS_CHANGED: u8 = 4;
    const EFFECTS_CHANGED: u8 = 8;
    const BOOST_CHANGED: u8 = 16;
    const BOOTS_CHANGED: u8 = 32;
    const PORTAL_HIGH: u8 = 64;
    const LONG_PORTAL: u8 = 128;
    const ARROW_TICK: u16 = 1 << 6;

    fn growth_particles(&self) -> u16 {
        self.visual_timers % Self::ARROW_TICK
    }

    fn tick_arrows(&mut self) {
        if self.arrows_stuck == 0 {
            return;
        }
        if self.visual_timers < Self::ARROW_TICK {
            let ticks = 20 * u16::from(30_u8.saturating_sub(self.arrows_stuck).max(1));
            self.visual_timers += ticks * Self::ARROW_TICK;
        }
        self.visual_timers -= Self::ARROW_TICK;
        if self.visual_timers < Self::ARROW_TICK {
            self.arrows_stuck -= 1;
            self.mark_arrows_changed();
        }
    }

    pub fn take_boots_changed(&mut self) -> bool {
        let changed = self.flags & Self::BOOTS_CHANGED != 0;
        self.flags &= !Self::BOOTS_CHANGED;
        changed
    }

    pub fn boost_changed(self) -> bool {
        self.flags & Self::BOOST_CHANGED != 0
    }

    pub fn mark_boost_changed(&mut self) {
        self.dirty = true;
        self.flags |= Self::BOOST_CHANGED;
    }

    pub fn clear_boost_changed(&mut self) {
        self.flags &= !Self::BOOST_CHANGED;
    }

    pub fn on_ground(self) -> bool {
        self.flags & Self::ON_GROUND != 0
    }

    pub fn set_on_ground(&mut self, on_ground: bool) {
        self.flags = (self.flags & !Self::ON_GROUND) | u8::from(on_ground);
    }

    pub fn urgent(self) -> bool {
        self.flags & Self::URGENT != 0
    }

    pub fn mark_urgent(&mut self) {
        self.flags |= Self::URGENT;
    }

    pub fn clear_urgent(&mut self) {
        self.flags &= !Self::URGENT;
    }

    pub fn arrows_changed(self) -> bool {
        self.flags & Self::ARROWS_CHANGED != 0
    }

    pub fn clear_arrows_changed(&mut self) {
        self.flags &= !Self::ARROWS_CHANGED;
    }

    pub fn effects_changed(self) -> bool {
        self.flags & Self::EFFECTS_CHANGED != 0
    }

    pub fn mark_effects_changed(&mut self) {
        self.flags |= Self::EFFECTS_CHANGED;
        self.dirty = true;
    }

    pub fn clear_effects_changed(&mut self) {
        self.flags &= !Self::EFFECTS_CHANGED;
    }

    fn mark_arrows_changed(&mut self) {
        self.flags |= Self::ARROWS_CHANGED;
        self.dirty = true;
    }
}

#[derive(Clone, Copy)]
pub struct Target {
    pub feet: [f64; 3],
    pub eyes: Option<f64>,
    pub pursuit: Option<Pursuit>,
}

#[derive(Clone, Copy)]
pub enum Pursuit {
    /// Walks to a place at `speed` until within `close` blocks of it.
    Visit {
        speed: f32,
        close: f32,
    },
    /// Stands where it is.
    Hold,
    Tempt,
    Breed,
    Parent,
    Walk {
        speed: f64,
    },
    Melee,
    /// The same, at a pace of its own.
    Chase {
        speed: f64,
    },
    Ranged,
    Strafe {
        backwards: bool,
        clockwise: bool,
    },
    /// Walk straight at the target, with no route search.
    Direct,
    /// The same, at a multiple of its speed.
    Swim {
        speed: f64,
    },
    /// Push along a heading at a speed, as a hopping cube does. No speed
    /// holds it still while it waits to jump.
    Hop {
        yaw: f32,
        speed: f64,
    },
}

#[derive(Clone, Copy)]
pub enum Hazard {
    Fall,
    Stalagmite,
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum TravelFluid {
    Water,
    Lava { shallow: bool },
}

/// Shares of its speed a mob keeps, from its attributes.
struct Handling {
    grip: f64,
    sideways: f64,
    upwards: f64,
    bounce: f64,
}

/// When wings beat.
pub enum Wingbeat {
    /// By the clock, even for a body that hangs still.
    Timed(fn(&Mob) -> bool),
    /// After a full stride in any direction, then every half a stride, with
    /// this sound. These birds have no hostile goal, so its bytes hold the
    /// distance flown.
    Strides(Option<&'static str>),
}

/// How a mob covered its last stride.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Tread {
    Flap(Option<&'static str>),
    Step,
    /// Swimming, at this speed.
    Swim(f32),
}

/// How fast a body moves through water as far as its splashes go, which make
/// more of a drop than of a drift.
pub fn stroke(vel: [f64; 3]) -> f32 {
    let [x, y, z] = vel;
    (x * x * f64::from(0.2_f32) + y * y + z * z * f64::from(0.2_f32)).sqrt() as f32
}

#[derive(Default)]
pub struct MobTick {
    pub horizontal_collision: bool,
    pub damage: Option<(Hazard, f32)>,
    pub drop: Option<PendingDrop>,
    pub ambient: bool,
    pub tread: Option<Tread>,
    /// Lava contact precedes and can coincide with a landing.
    pub lava: bool,
    pub below_void: bool,
    pub flop: bool,
    pub bounced: bool,
    pub landing: Option<crate::vitals::Landing>,
    pub growth_particle: bool,
    pub rise_in_lava: bool,
    pub lock_particle: bool,
    pub bubble_surfaces: BubbleSurfaces,
}

pub struct Hurt {
    /// A stronger blow inside the cooldown only applies the difference.
    pub animate: bool,
    pub killed: bool,
}

impl Mob {
    pub fn picks_up_loot(&self) -> bool {
        self.extra
            .as_deref()
            .and_then(|n| n.bool("CanPickUpLoot"))
            .unwrap_or(self.flags.pickup() || self.ty.hooks.picks_up_loot)
    }

    // Nine bits cover every portal exit. Only longer, custom NBT timers
    // need saved extras. Move them inline as soon as they fit.
    pub fn portal_cooldown(&self) -> u16 {
        if self.sync.flags & MobSync::LONG_PORTAL != 0 {
            return self
                .extra
                .as_ref()
                .and_then(|nbt| nbt.int("PortalCooldown"))
                .unwrap_or(0) as u16;
        }
        u16::from(self.portal_low) | (u16::from(self.sync.flags & MobSync::PORTAL_HIGH) << 2)
    }

    pub fn set_portal_cooldown(&mut self, ticks: u16) {
        if ticks >= 512 {
            self.sync.flags |= MobSync::LONG_PORTAL;
            let extra = Arc::make_mut(self.extra.get_or_insert_with(Default::default));
            if let Some(value) = extra.get_mut("PortalCooldown") {
                *value = i32::from(ticks).into();
            } else {
                extra.insert("PortalCooldown", i32::from(ticks));
            }
            return;
        }
        if self.sync.flags & MobSync::LONG_PORTAL != 0
            && let Some(extra) = &mut self.extra
        {
            Arc::make_mut(extra).remove("PortalCooldown");
            if extra.is_empty() {
                self.extra = None;
            }
        }
        self.sync.flags &= !(MobSync::LONG_PORTAL | MobSync::PORTAL_HIGH);
        if ticks > 255 {
            self.sync.flags |= MobSync::PORTAL_HIGH;
        }
        self.portal_low = ticks as u8;
    }

    pub fn new(ty: RegisteredMob, uuid: u128, pos: [f64; 3]) -> Self {
        let mut flags = MobFlags::default();
        flags.set_pickup(ty.definition.hooks.pickup_on_spawn);
        Self {
            uuid: Uuid::from_u128(uuid),
            pos,
            ty: ty.definition,
            type_id: ty.id,
            health: ty.definition.max_health,
            effects: crate::effects::Effects::default(),
            id: 0,
            vel: [0.0; 3],
            yaw: 0.0,
            pitch: 0.0,
            head_yaw: 0.0,
            fall: 0.0,
            last_damage: 0.0,
            spawn_protection: 0,
            hurt_ticks: 0,
            death_ticks: 0,
            air: ty.definition.hooks.swimmer.map_or(300, |s| s.air),
            on_ground: false,
            no_ai: false,
            vehicle: 0,
            flags,
            fire: 0,
            frozen_ticks: 0,
            age: 0,
            goal_target: 0,
            goals: GoalMemory::default(),
            portal_low: 0,
            state: ty.definition.initial_state,
            variant: ty
                .definition
                .appearance
                .as_ref()
                .and_then(|variant| variant.id_of(variant.default))
                .unwrap_or(0),
            voice: ty
                .definition
                .voice
                .as_ref()
                .and_then(|variant| variant.id_of(variant.default))
                .unwrap_or(0),
            follow_bonus: f64::NAN,
            extra: None,
            data: ty.definition.hooks.data.map(|make| make()),
            sync: MobSync {
                base: pos,
                velocity: [0.0; 3],
                angles: [0; 3],
                dirty: false,
                flags: MobSync::BOOTS_CHANGED,
                arrows_stuck: 0,
                visual_timers: 0,
            },
            ticks: 0,
            player_damage_ticks: 0,
            path: None,
            nav_replan_at: 0,
            nav_target: 0,
            nav_state: navigation::NavState::EMPTY,
            nav_delay: 0,
            tempt_ticks: 0,
            panic_ticks: 0,
            sound_ticks: 0,
            to_step: 1.0,
        }
    }

    /// Navigation only belongs to the live mob, including during autosave.
    pub fn save_snapshot(&self) -> Self {
        let mut snapshot = self.clone();
        snapshot.path = None;
        snapshot
    }

    /// Gives it the look that suits where it turns up. `roll` picks between
    /// looks that suit the spot equally well.
    pub(crate) fn settle_look(&mut self, spot: &Spot<'_>, roll: impl FnOnce(u32) -> u32) {
        if let Some(appearance) = &self.ty.appearance
            && let Some(look) = pick_variant(appearance.registry, spot, roll)
        {
            self.variant = look;
        }
    }

    /// Its sound of this kind if it has the voice of a data pack's variant.
    pub(crate) fn pack_voice(&self, key: &str) -> Option<Noise<'static>> {
        let registry = self.ty.voice.as_ref()?.registry;
        let (name, range) = SyncedRegistry::voice(registry, self.voice, self.age < 0, key)?;
        Some(Noise { name, range })
    }

    pub fn set_generated(
        &mut self,
        spot: &Spot<'_>,
        group_index: u8,
        difficulty: glowberry_anvil::Difficulty,
        random: &mut FeatureRandom,
    ) {
        self.settle_look(spot, |count| random.below(count as i32) as u32);
        if let Some(voice) = &self.ty.voice
            && let Some(registry) = SyncedRegistry::get(voice.registry)
            && !registry.entries.is_empty()
        {
            self.voice = random.below(registry.entries.len() as i32) as u8;
        }
        let young = self.ty.hooks.young_chance;
        if group_index > 0 && random.next_f32() <= young && young > 0. {
            self.set_age(self.ty.hooks.baby_age);
        }
        self.follow_bonus = random.next_gaussian() * 0.05;
        if let Some(initialise) = self.ty.hooks.generated {
            initialise(self, spot.biome, difficulty, random);
        }
        self.sync.angles = [self.yaw, self.pitch, self.head_yaw]
            .map(glowberry_protocol::packets::play::pack_angle);
    }

    pub(crate) fn roll_spawn_traits<B: glowberry_features::random::Bits>(
        &mut self,
        rng: &mut glowberry_features::random::Random<B>,
    ) {
        if !self.ty.hooks.spawn_traits {
            return;
        }
        self.follow_bonus = (rng.next_f64() - rng.next_f64()) * 0.11485;
        self.flags.set_left_handed(rng.next_f32() < 0.05);
    }

    /// The type's own state, if it keeps a `T`.
    /// Puts off its next ambient sound, as speaking does in vanilla.
    pub fn hush(&mut self) {
        self.sound_ticks = self.sound_ticks.max(80);
    }

    pub fn data<T: Any>(&self) -> Option<&T> {
        let data: &dyn Any = self.data.as_deref()?;
        data.downcast_ref()
    }

    pub fn data_mut<T: Any>(&mut self) -> Option<&mut T> {
        let data: &mut dyn Any = self.data.as_deref_mut()?;
        data.downcast_mut()
    }

    pub fn excluded_from_spawn_caps(&self) -> bool {
        self.flags.leashed()
            || self
                .extra
                .as_deref()
                .is_some_and(saved::excluded_from_spawn_caps)
            || self.ty.hooks.persistent.is_some_and(|holds| holds(self))
    }

    pub fn bbox(&self) -> Aabb {
        if let Some(anchor) = self.ty.hooks.anchored {
            return (anchor.bounds)(self);
        }
        let [width, height, _] = self.dimensions();
        let half = width * 0.5;
        let [x, y, z] = self.pos;
        Aabb {
            min: [x - half, y, z - half],
            max: [x + half, y + height, z + half],
        }
    }

    pub fn dimensions(&self) -> [f64; 3] {
        let ty = self.ty;
        let base = if let Some(dimensions) = ty.hooks.dimensions {
            dimensions(self)
        } else if vanilla::mounts::sitting(self) {
            let scale = if self.age < 0 { 0.5 } else { 1. };
            [
                ty.width,
                ty.height - 1.43_f32 as f64,
                ty.eye_height - 1.43_f32 as f64,
            ]
            .map(|v| v * scale)
        } else if self.age >= 0 {
            [ty.width, ty.height, ty.eye_height]
        } else if let Some(baby) = ty.hooks.baby_dimensions {
            baby
        } else if let Some(breeding) = &ty.breeding {
            [
                breeding.baby_width,
                breeding.baby_height,
                breeding.baby_eye_height,
            ]
        } else if let Some(baby) = ty.hostile.as_ref().and_then(|hostile| hostile.baby) {
            baby.dimensions
        } else {
            [ty.width * 0.5, ty.height * 0.5, ty.eye_height * 0.5]
        };
        let scale = ty.hooks.scale.map_or(1., |size| size(self)) * self.effects.body_scale();
        if scale == 1. {
            base
        } else {
            base.map(|axis| f64::from(axis as f32 * scale))
        }
    }

    pub(crate) fn saved_scales(&self) -> &'static [ScaledAttribute] {
        let hooks = &self.ty.hooks;
        if hooks.scaled_attributes.is_empty() || (hooks.save_scaled)(self) {
            hooks.scaled_attributes
        } else {
            &[]
        }
    }

    pub fn max_health(&self) -> f32 {
        self.attribute("minecraft:max_health", f64::from(self.ty.max_health))
            .clamp(1., 1024.) as f32
    }

    pub fn max_absorption(&self) -> f32 {
        let base = self.attribute("minecraft:max_absorption", 0.);
        self.effects.absorption_cap(base)
    }

    pub fn speed(&self) -> f64 {
        let adjustment = crate::effects::freezing_slowdown(self.frozen_ticks)
            + f64::from(self.effects.location_speed());
        let Some(hostile) = &self.ty.hostile else {
            let base = self.attribute("minecraft:movement_speed", self.ty.speed);
            return (base
                + self.ty.hooks.speed_bonus.map_or(0.0, |bonus| bonus(self))
                + adjustment)
                * self.effects.move_multiplier();
        };
        let speed = (self.attribute("minecraft:movement_speed", self.ty.speed)
            + self.ty.hooks.speed_bonus.map_or(0.0, |bonus| bonus(self))
            + adjustment)
            * self.effects.move_multiplier();
        // Vanilla also saves the baby modifier in the attribute list.
        let has_baby_modifier = self
            .extra
            .as_ref()
            .and_then(|nbt| nbt.list("attributes"))
            .into_iter()
            .flatten()
            .filter_map(Tag::as_compound)
            .find(|entry| entry.str("id") == Some("minecraft:movement_speed"))
            .and_then(|entry| entry.list("modifiers"))
            .into_iter()
            .flatten()
            .filter_map(Tag::as_compound)
            .any(|entry| entry.str("id") == Some("minecraft:baby"));
        if self.age < 0 && !has_baby_modifier {
            speed * hostile.baby.map_or(1.0, |baby| baby.speed_multiplier)
        } else {
            speed
        }
    }

    pub fn reset_navigation(&mut self) {
        self.path = None;
        self.nav_state.set_pending_goal(None);
        self.nav_delay = 0;
    }

    pub fn horizontal_collision(&self) -> bool {
        self.nav_state.horizontal_collision()
    }

    #[cfg(test)]
    pub(crate) fn set_horizontal_collision(&mut self, value: bool) {
        self.nav_state.set_horizontal_collision(value);
    }

    pub fn set_age(&mut self, age: i32) {
        self.sync.dirty |= (self.age < 0) != (age < 0);
        let grew = self.age < 0 && age >= 0;
        self.age = age;
        if grew && let Some(grown) = self.ty.hooks.grown {
            grown(self);
        }
    }

    /// To call after changing `equipment` in the saved fields.
    pub fn dressed(&mut self) {
        if let Some(dressed) = self.ty.hooks.dressed {
            dressed(self);
        }
    }

    /// A glider already needs saved equipment, so keep its flag there too.
    pub(crate) fn gliding(&self) -> bool {
        self.extra
            .as_ref()
            .is_some_and(|nbt| nbt.bool("FallFlying") == Some(true))
    }

    pub(crate) fn stop_gliding(&mut self) {
        if let Some(extra) = &mut self.extra {
            Arc::make_mut(extra).remove("FallFlying");
            if extra.is_empty() {
                self.extra = None;
            }
        }
        self.sync.dirty = true;
    }

    /// Looking down trades height for speed, and looking up does the reverse.
    fn glide(&mut self, gravity: f64) {
        let pitch = self.pitch.to_radians();
        let [x, z] = physics::heading(self.yaw).map(f64::from);
        let level = f64::from(pitch.cos());
        let ahead = [x * level, z * level];
        let lift = level * level;
        let speed = self.vel[0].hypot(self.vel[2]);
        let [vx, vy, vz] = &mut self.vel;
        *vy += gravity * (lift * 0.75 - 1.);
        if *vy < 0. && level > 0. {
            let gain = *vy * -0.1 * lift;
            *vx += ahead[0] * gain / level;
            *vy += gain;
            *vz += ahead[1] * gain / level;
        }
        if pitch < 0. && level > 0. {
            let climb = speed * f64::from(-pitch.sin()) * 0.04;
            *vx -= ahead[0] * climb / level;
            *vy += climb * 3.2;
            *vz -= ahead[1] * climb / level;
        }
        if level > 0. {
            *vx += (ahead[0] / level * speed - *vx) * 0.1;
            *vz += (ahead[1] / level * speed - *vz) * 0.1;
        }
        *vx *= f64::from(0.99_f32);
        *vy *= f64::from(0.98_f32);
        *vz *= f64::from(0.99_f32);
    }

    pub fn ballast(&self) -> Option<Ballast> {
        self.ty.hooks.ballast?(self)
    }

    /// How the ground, the air and a wall treat it, or `None` where nothing
    /// strays from the defaults.
    fn handling(&self, ballast: bool) -> Option<Handling> {
        let saved = |nbt: &Arc<Compound>| nbt.contains("attributes");
        if !ballast && !self.extra.as_ref().is_some_and(saved) {
            return None;
        }
        let of = |name| self.registered_attribute(name).unwrap_or(0.);
        let drag = of("minecraft:air_drag_modifier");
        let sideways = 1. - f64::from(1. - 0.91_f32) * drag;
        Some(Handling {
            grip: of("minecraft:friction_modifier"),
            sideways,
            // A load is dragged alike every way. Others fall more freely.
            upwards: if ballast {
                sideways
            } else {
                1. - f64::from(1. - 0.98_f32) * drag
            },
            bounce: of("minecraft:bounciness"),
        })
    }

    /// Too young to drop loot or what it wears. Mobs that never grow up, such
    /// as small zombies and piglins, drop both.
    pub fn leaves_nothing(&self) -> bool {
        self.age < 0
            && !self.ty.hooks.no_young
            && (self.ty.hostile.is_none() || self.ty.breeding.is_some())
    }

    pub fn can_grow(&self) -> bool {
        self.age < 0 && !self.flags.age_locked()
    }

    pub fn toggle_growth(&mut self) -> bool {
        let larva = self
            .ty
            .hooks
            .swimmer
            .is_some_and(|s| s.growth == vanilla::aquatic::Growth::Larva);
        if self.health <= 0.
            || self.effects.flower_ticks() != 0
            || !(larva || self.leaves_nothing())
            || glowberry_data::tags::entity_type::CANNOT_BE_AGE_LOCKED.contains(self.type_id.0)
        {
            return false;
        }
        self.flags.0 ^= MobFlags::AGE_LOCKED;
        if self.flags.age_locked() {
            Arc::make_mut(self.extra.get_or_insert_default()).insert("PersistenceRequired", true);
        }
        self.set_age(if larva { 0 } else { self.ty.hooks.baby_age });
        self.effects.set_flower_ticks(40);
        true
    }

    pub fn feed_baby(&mut self) {
        // Vanilla rounds the remaining time to whole seconds before taking 10%.
        let seconds = (self.age.unsigned_abs() / 20) as f32;
        let gained = (seconds * 0.1) as i32 * 20;
        let forced = saved::add_forced_age(self, gained);
        let age = self.age + gained;
        self.set_age(if age == 0 { forced } else { age });
        if self.sync.growth_particles() == 0 {
            self.sync.visual_timers += 40;
        }
    }

    pub fn panicking(&self) -> bool {
        self.panic_ticks > 0
    }

    /// Counts a turn of panic for a mob that steers itself.
    pub(crate) fn calm(&mut self) {
        self.panic_ticks = self.panic_ticks.saturating_sub(1);
    }

    /// Sets a fright aside, for one that sees something through first.
    pub(crate) fn take_fright(&mut self) -> u8 {
        std::mem::take(&mut self.panic_ticks)
    }

    pub(crate) fn frighten(&mut self, ticks: u8) {
        self.panic_ticks = self.panic_ticks.max(ticks);
    }

    #[cfg(test)]
    pub fn hurt(&mut self, damage: f32, bypass: bool) -> Option<Hurt> {
        if damage <= 0.0 {
            return None;
        }
        self.hurt_mitigated(damage, bypass, |damage| damage)
    }

    pub fn hurt_mitigated(
        &mut self,
        damage: f32,
        bypass: bool,
        mitigate: impl FnOnce(f32) -> f32,
    ) -> Option<Hurt> {
        if self.health <= 0.0
            || damage < 0.0
            || (!bypass && (self.flags.invulnerable() || self.spawn_protection > 0))
        {
            return None;
        }
        if self.has_idle_clock() {
            self.set_idle_ticks(0);
        }
        // Even the void has to wait between hits.
        let animate = self.flags.0 / MobFlags::DAMAGE_TICK <= 10;
        let taken = if animate {
            self.flags.clear_damage_cooldown();
            self.flags.0 |= 20 * MobFlags::DAMAGE_TICK;
            self.hurt_ticks = 10;
            damage
        } else {
            if damage <= self.last_damage {
                return None;
            }
            damage - self.last_damage
        };
        self.last_damage = damage;
        if self.ty.hooks.flight == Some(FlightGoal::Roost) {
            vanilla::bat::set_roosting(self, false);
        }
        if self.ty.can_love() {
            self.goals.set_in_love(0);
        }
        let most = self.max_absorption();
        let lost = self.effects.absorb(mitigate(taken), most);
        self.health = crate::vitals::after_hit(self.health, lost, self.max_health());
        self.sync.dirty = true;
        Some(Hurt {
            animate,
            killed: self.health == 0.0,
        })
    }

    pub fn knockback_scale(&self) -> f64 {
        let resistance = "minecraft:knockback_resistance";
        let own = self.registered_attribute(resistance);
        let worn = self.attribute_gear().filter_map(|(_, slot, stack)| {
            let group = ["feet", "legs", "chest", "head"]
                .iter()
                .position(|name| *name == slot)?;
            Some(crate::game::mobs::armour_steadiness(
                &stack,
                4 + group as i32,
            ))
        });
        1. - (own.unwrap_or_default() + worn.sum::<f64>()).min(1.)
    }

    /// `away` points away from the source of the blow.
    pub fn knockback(&mut self, mut away: [f64; 2], strength: f64, rng: &mut Rng) {
        while away[0] * away[0] + away[1] * away[1] < 1.0e-5 {
            away = std::array::from_fn(|_| (rng.next_f64() - rng.next_f64()) * 0.01);
        }
        let magnitude = strength / away[0].hypot(away[1]);
        self.vel[0] = self.vel[0] * 0.5 + away[0] * magnitude;
        self.vel[2] = self.vel[2] * 0.5 + away[1] * magnitude;
        if self.on_ground {
            self.vel[1] = (self.vel[1] * 0.5 + strength).min(0.4);
        }
        self.sync.mark_urgent();
    }

    pub fn stick_arrow(&mut self) {
        self.sync.arrows_stuck = self.sync.arrows_stuck.saturating_add(1);
        self.sync.mark_arrows_changed();
    }

    pub fn flee(&mut self) {
        if self.ty.panic_speed <= 0.0 {
            return;
        }
        if !self.panicking() {
            self.reset_navigation();
        }
        self.frighten(self.ty.hooks.panic_ticks);
    }

    /// Despawning normally uses the first two goal bytes. Birds that
    /// measure wingbeats in strides already use those for distance.
    fn hostile_clock(&self) -> bool {
        self.ty.hostile.is_some()
            || self.ty.hooks.swimmer.is_some()
            || (self.ty.riding.despawn_when_far.is_some()
                && !matches!(self.ty.hooks.wingbeat, Some(Wingbeat::Strides(_))))
    }

    pub(crate) fn has_idle_clock(&self) -> bool {
        self.ty.hooks.land_stroll.checks_idle()
            || self.ty.hostile.is_some()
            || self.ty.hooks.swimmer.is_some()
            || self.ty.riding.despawn_when_far.is_some()
    }

    /// Passive walkers keep the first four bytes for goals such as wingbeats.
    /// Courtship lasts at most 60 updates, leaving two high bits to extend
    /// their last byte past the 600 ticks needed by jockey mounts.
    pub(crate) fn idle_ticks(&self) -> u16 {
        if self.hostile_clock() {
            self.goals.hostile().idle_ticks
        } else {
            u16::from(self.goals.0[4]) | (u16::from(self.goals.1[2] >> 6) << 8)
        }
    }

    pub(crate) fn set_idle_ticks(&mut self, ticks: u16) {
        if self.hostile_clock() {
            self.goals.0[..2].copy_from_slice(&ticks.to_ne_bytes());
        } else {
            let [low, high] = ticks.min(1023).to_le_bytes();
            self.goals.0[4] = low;
            self.goals.1[2] = self.goals.courtship_ticks() | (high << 6);
        }
    }

    pub fn goal_update(&self) -> bool {
        self.ticks == 0
            || (self.ticks.wrapping_add(1).wrapping_add(self.id as u32)).is_multiple_of(2)
    }

    pub fn touch_bush(&mut self) {
        // One with no will has had its fall broken as it moved.
        if !self.ty.hooks.lifeless {
            self.fall = 0.0;
        }
        self.flags.0 |= MobFlags::IN_BUSH;
    }

    /// What the mob moves through. Goals and movement share this answer.
    pub(crate) fn travel_fluid(&self, terrain: &dyn Terrain) -> Option<TravelFluid> {
        self.medium(&Immersion::still(terrain, self.bbox()))
    }

    /// Water slows a body that is also in lava. Striders have their own rules
    /// for lava.
    fn medium(&self, around: &Immersion) -> Option<TravelFluid> {
        if around.water().is_some() {
            return Some(TravelFluid::Water);
        }
        let depth = around.lava().filter(|_| !self.ty.hooks.lava_walker)?;
        Some(TravelFluid::Lava {
            shallow: !self.afloat(depth),
        })
    }

    /// Whether fluid this deep lifts the mob off its feet. It takes nothing to
    /// float the smallest ones.
    fn afloat(&self, depth: f64) -> bool {
        match self.ty.hooks.treads {
            Some(least) => depth > least(self),
            None => depth > FLOAT_DEPTH || self.dimensions()[2] < FLOAT_DEPTH,
        }
    }

    #[cfg(test)]
    pub fn tick(
        &mut self,
        terrain: &dyn Terrain,
        target: Option<&Target>,
        step: Option<navigation::Step>,
        rng: &mut Rng,
    ) -> MobTick {
        let tick = self.tick_motion(terrain, target, step, None, rng);
        if tick.rise_in_lava {
            self.rise_in_lava();
        }
        tick
    }

    /// A controlling client supplies the displacement in place of a physics
    /// step. Keep its fall on the mount through changes of driver.
    pub fn reported_fall(&mut self, terrain: &dyn Terrain, dy: f64) -> MobTick {
        let mut result = MobTick::default();
        if self.travel_fluid(terrain).is_some()
            || self.effects.level("minecraft:slow_falling") > 0 && dy <= 0.
            || self.effects.level("minecraft:levitation") > 0
            || self.ty.hooks.lava_walker && physics::is_lava(terrain.block(block_at(self.pos)))
        {
            self.fall = 0.;
        } else if self.on_ground {
            let bounds = self.bbox();
            let mut floor = Floor::new(terrain, &bounds, [0., dy, 0.], true);
            self.land(terrain, &mut floor, dy, false, &mut result);
        } else if dy < 0. {
            self.fall -= dy;
        }
        result
    }

    /// The sound category its noises play in.
    pub fn sound_source(&self) -> i32 {
        if self.ty.hostile.is_some() && !self.ty.sounds.gentle {
            5 // Hostile creatures.
        } else {
            6 // Friendly creatures.
        }
    }

    /// How fast it was going if it has just gone into water.
    pub(crate) fn wade_in(&mut self, soaked: bool) -> Option<f32> {
        let enters = soaked && !self.nav_state.wet();
        self.nav_state.set_wet(soaked);
        // An anchored body can enter water when displaced, but has no
        // swimming velocity. It still emits the splash vibration.
        (enters && self.ticks > 0).then(|| {
            if self.ty.hooks.anchored.is_some() {
                0.
            } else {
                stroke(self.vel)
            }
        })
    }

    fn flown(&self) -> f32 {
        f32::from_ne_bytes(*self.goals.0.first_chunk().unwrap())
    }

    fn set_flown(&mut self, flown: f32) {
        self.goals.0[..4].copy_from_slice(&flown.to_ne_bytes());
    }

    /// Counts a move towards the next step and says how it was taken. Strides
    /// add up in the air too, for a single step on landing.
    pub(crate) fn tread(
        &mut self,
        terrain: &dyn Terrain,
        [x, y, z]: [f64; 3],
        around: &Immersion,
    ) -> Option<Tread> {
        let flat = x * x + z * z;
        let climbs = y != 0. && physics::has_footholds(terrain, self.pos);
        let distance = if climbs { flat + y * y } else { flat }.sqrt();
        self.to_step -= distance as f32 * 0.6;
        if let Some(wingbeat) = &self.ty.hooks.wingbeat
            && !self.on_ground
            && !climbs
            && (flat + y * y > 0. || !self.no_ai && self.vehicle == 0)
        {
            let (due, sound) = match wingbeat {
                Wingbeat::Timed(due) => (due(self), None),
                Wingbeat::Strides(sound) => {
                    let flown = self.flown() + (flat + y * y).sqrt() as f32 * 0.6;
                    self.set_flown(flown);
                    (flown > 1., *sound)
                }
            };
            // Between beats the block only matters to a body in water.
            if (due || around.water().is_some())
                && terrain.block(block_at(self.pos)).data().is_air()
            {
                if due && matches!(wingbeat, Wingbeat::Strides(_)) {
                    self.set_flown(0.5);
                }
                return due.then_some(Tread::Flap(sound));
            }
        }
        if self.to_step >= 0. {
            return None;
        }
        let tread = if self.on_ground || climbs {
            // Nothing wades through lava with a sound.
            if around.lava().is_some() && !self.ty.hooks.lava_walker {
                return None;
            }
            Tread::Step
        } else if around.water().is_some() {
            Tread::Swim(stroke(self.vel))
        } else {
            return None;
        };
        self.to_step = self
            .ty
            .hooks
            .stride
            .unwrap_or_else(|| 1. - (-self.to_step).fract());
        Some(tread)
    }

    pub(crate) fn fall_damage_immune(&self) -> bool {
        glowberry_data::tags::entity_type::FALL_DAMAGE_IMMUNE.contains(self.type_id.0)
    }

    /// Whether it does without air under water.
    fn breathes_water(&self) -> bool {
        glowberry_data::tags::entity_type::CAN_BREATHE_UNDER_WATER.contains(self.type_id.0)
            || self.ty.hooks.holds_breath.is_some_and(|holds| holds(self))
    }

    /// `dy` is the descent since it last touched water.
    fn land(
        &mut self,
        terrain: &dyn Terrain,
        floor: &mut Floor<'_>,
        dy: f64,
        in_lava: bool,
        result: &mut MobTick,
    ) {
        // Entering a bush and landing can be the same move. Only that
        // move still counts towards damage and trampling.
        if self.fall > 0.0 && !self.ty.hooks.ignores_bushes && terrain.in_berry_bush(self.bbox()) {
            self.fall = 0.0;
        }
        let distance = self.fall + (-dy).max(0.0);
        if distance <= 0.0 {
            return;
        }
        if self.ty.hooks.alights {
            self.fall = 0.0;
            return;
        }
        if self.health > 0.0
            && let Some(landed) = self.ty.hooks.landed
        {
            landed(self, distance);
        }
        self.fall = 0.0;
        let landing = crate::vitals::Landing {
            distance,
            rule: terrain.landing_rule(floor.at(physics::CONTACT)),
        };
        result.landing = Some(landing);
        if !in_lava && !self.fall_damage_immune() {
            let (kind, damage) = landing.damage(self.fall_care(), false);
            let damage = damage - self.ty.hooks.fall_cushion;
            if damage > 0.0 {
                let hazard = if kind == crate::vitals::DamageKind::Stalagmite {
                    Hazard::Stalagmite
                } else {
                    Hazard::Fall
                };
                result.damage = Some((hazard, damage));
            }
        }
    }

    /// Counts a tick on the clocks every mob has. True if it is time for a
    /// sound.
    pub fn tick_clocks(&mut self, rng: &mut Rng) -> bool {
        self.ticks = self.ticks.wrapping_add(1);
        self.hurt_ticks = self.hurt_ticks.saturating_sub(1);
        self.spawn_protection = self.spawn_protection.saturating_sub(1);
        if self.flags.0 >= MobFlags::DAMAGE_TICK {
            self.flags.0 -= MobFlags::DAMAGE_TICK;
        }
        self.player_damage_ticks -= self.player_damage_ticks.signum();
        self.sync.tick_arrows();
        if self.health <= 0.0 {
            return false;
        }
        // Start the ambient clock at a random offset so a batch of mobs
        // arriving on the same tick does not all vocalise together.
        if self.ticks == 1 {
            self.sound_ticks = 40 + rng.below(160) as u8;
        }
        self.sound_ticks = self.sound_ticks.saturating_sub(1);
        if self.sound_ticks == 0 {
            self.sound_ticks = 80 + rng.below(160) as u8;
            return true;
        }
        false
    }

    /// Air is sampled before travel. A drowning hit happens at the old
    /// position, before the ordinary damage cooldown counts down.
    pub fn breathe(&mut self, terrain: &dyn Terrain, around: &Immersion) -> Option<DamageKind> {
        if self.health <= 0. {
            return None;
        }
        let [x, y, z] = self.pos;
        let eye_height = self.dimensions()[2];
        let wet = self.medium(around) == Some(TravelFluid::Water);
        let mut damage = None;
        let before_air = self.air;
        let eye = [x, y + eye_height, z];
        let swimmer = self.ty.hooks.swimmer;
        if let Some(kind) = swimmer {
            use vanilla::aquatic::Breath;
            let breathes = match kind.breath {
                Breath::WaterWithAi if self.no_ai => {
                    self.air = self.air.saturating_add(4).min(kind.air);
                    self.sync.dirty |= self.air != before_air;
                    return None;
                }
                Breath::WaterWithAi => wet,
                Breath::Air => !physics::eyes_in_water(terrain, eye) || self.breathes_water(),
                Breath::Water => wet || (kind.amphibious && terrain.rains_at(block_at(self.pos))),
            };
            if breathes {
                self.air = kind.air;
            } else if !(kind.amphibious && self.no_ai) {
                self.air = self.air.saturating_sub(1);
                if self.air <= -20 {
                    self.air = 0;
                    let hazard = if kind.amphibious {
                        DamageKind::DryOut
                    } else {
                        DamageKind::Drown
                    };
                    damage = Some(hazard);
                }
            }
        } else if wet
            && !self.effects.breathes_underwater()
            && physics::eyes_in_water(terrain, eye)
            && crate::block::bubble::drag(terrain.block(block_at(eye))).is_none()
            && !self.breathes_water()
        {
            if self.effects.level("minecraft:breath_of_the_nautilus") == 0 {
                self.air = self.air.saturating_sub(1);
            }
            if self.air <= -20 {
                self.air = 0;
                damage = Some(DamageKind::Drown);
            }
        } else {
            self.air = self.air.saturating_add(4).min(300);
        }
        self.sync.dirty |= self.air != before_air;

        damage
    }

    #[cfg(test)]
    pub fn tick_motion(
        &mut self,
        terrain: &dyn Terrain,
        target: Option<&Target>,
        step: Option<navigation::Step>,
        drive: Option<super::riding::Drive>,
        rng: &mut Rng,
    ) -> MobTick {
        let around = Immersion::of(terrain, self.bbox());
        self.wade_in(around.water().is_some());
        self.breathe(terrain, &around);
        self.travel(terrain, around, target, step, drive, rng)
    }

    pub fn travel(
        &mut self,
        terrain: &dyn Terrain,
        around: Immersion,
        target: Option<&Target>,
        step: Option<navigation::Step>,
        drive: Option<super::riding::Drive>,
        rng: &mut Rng,
    ) -> MobTick {
        let reined = drive.is_some() && self.ty.riding.swims();
        self.nav_state.set_horizontal_collision(false);
        let mut result = MobTick {
            ambient: self.tick_clocks(rng),
            ..MobTick::default()
        };
        if self.health <= 0.0 {
            self.death_ticks = self.death_ticks.saturating_add(1);
        }

        let [x, y, z] = self.pos;
        let eye_height = self.dimensions()[2];
        let fluid = self.medium(&around);
        let wet = fluid == Some(TravelFluid::Water);
        if around.lava().is_some() && self.health > 0.0 && !self.ty.hooks.fire_immune {
            self.ignite(15 * 20);
            result.lava = true;
        }
        let swimmer = self.ty.hooks.swimmer;
        // Without AI a mob keeps its velocity but skips travel and gravity,
        // unless somebody drives it. A mounted bat still steers before
        // returning to its seat.
        let idle = self.no_ai && drive.is_none();
        // A lifeless rider still falls for a moment before it is seated again.
        let dangles = self.ty.hooks.lifeless && self.vehicle != 0;
        if dangles && !idle {
            self.vel = [0.; 3];
        }
        let roosts = self.ty.hooks.flight == Some(FlightGoal::Roost);
        let skip_travel =
            idle || self.ty.hooks.anchored.is_some() || self.vehicle != 0 && !roosts && !dangles;
        if idle && self.vehicle == 0 {
            if !self.ty.hooks.holds_station {
                around.carry(&mut self.vel);
            }
            self.clear_small_motion();
            if self.health > 0.0 {
                if let Some(kind) = swimmer.filter(|kind| kind.jet) {
                    if wet {
                        kind.drift(terrain, self, rng, [x, y, z], target);
                    } else {
                        self.vel = [0., (self.vel[1] - 0.08) * f64::from(0.98_f32), 0.];
                    }
                }
                let in_lava = self.ty.hooks.lava_walker && around.lava().is_some();
                result.rise_in_lava = in_lava && !self.treads_lava(terrain);
                self.flutter();
            }
        }
        let reported = matches!(drive, Some(super::riding::Drive::Reported));
        if reported {
            // The client carries the momentum. Any kept here, from a jump or a
            // shove, would move the mount again once somebody else steers it.
            self.vel = [0.; 3];
        }
        result.below_void = self.pos[1] < terrain.void();
        if skip_travel || reported {
            // Riders still age and take environmental damage. A mob rider is
            // seated after its own tick (so it pushes from its previous
            // position); a player rider is seated on the vehicle's turn or
            // moved by the controlling client.
            if !result.lava && !result.below_void && result.damage.is_none() {
                self.advance_life(rng, &mut result);
            }
            return result;
        }
        if !self.no_ai && !self.ty.hooks.holds_station {
            around.carry(&mut self.vel);
        }
        let ballast = self.ballast();
        let handling = self.handling(ballast.is_some());
        let on_ground = self.on_ground;
        // Allays and ghastlings skim the ground as freely as the air.
        let grips = !matches!(
            self.ty.hooks.flight,
            Some(FlightGoal::Fetch | FlightGoal::Balloon)
        );
        // Far enough back to reach whatever it slid off in the last tick.
        let slide = self.vel.map(|v| v * 2.);
        let ground_friction = (grips && fluid.is_none() && on_ground).then(|| {
            physics::footing(terrain, &self.bbox(), Some(slide), 0.01)
                .block()
                .data()
                .friction
        });
        // Allays, bees and bats clear drift before steering. Keep their small corrections.
        let taking_off = self.ty.hooks.prepare_step.is_some() && on_ground && self.vel[1] > 0.;
        if !taking_off
            && !matches!(
                self.ty.hooks.flight,
                Some(
                    FlightGoal::Fetch
                        | FlightGoal::Pollinate
                        | FlightGoal::Roost
                        | FlightGoal::Balloon
                )
            )
        {
            self.clear_small_motion();
        }
        // Wings carry it the way it faces, whatever it or its rider wants.
        let soars = fluid.is_none() && self.gliding();
        let glided = [self.vel[0], self.vel[2]];
        let mut stroke = false;
        if let Some(super::riding::Drive::Input {
            forward,
            sideways,
            speed,
        }) = drive
        {
            let angle = f64::from(self.yaw).to_radians();
            let (sin, cos) = angle.sin_cos();
            let scale =
                ground_friction.map_or(speed * 0.1, |f| speed * (0.216_000_02 / (f * f * f)));
            self.vel[0] += f64::from(scale) * (sideways * cos - forward * sin);
            self.vel[2] += f64::from(scale) * (sideways * sin + forward * cos);
        } else if self.ty.hooks.flight.is_none()
            && !self.no_ai
            && !self.ty.hooks.lifeless
            && self.health > 0.0
            && ballast.is_none()
        {
            if self.ty.hooks.aquatic_hunter {
                // Only pursuit in water builds up swimming speed. Use the
                // strafe byte, unused by the trident goal.
                self.state[1] = if wet
                    && step.is_some()
                    && target.is_some_and(|t| physics::in_water(terrain, t.feet))
                {
                    self.state[1].saturating_add(1).min(30)
                } else {
                    0
                };
            }
            stroke = if swimmer.is_some_and(|s| s.amphibious) && !wet {
                self.steer(target, step, eye_height, None, ground_friction, rng)
            } else if let Some(kind) = swimmer {
                result.flop = kind.steer(self, step, wet, rng);
                false
            } else {
                self.steer(
                    target,
                    step,
                    eye_height,
                    Some(&around),
                    ground_friction,
                    rng,
                )
            };
        }
        if soars {
            [self.vel[0], self.vel[2]] = glided;
        }
        let gravity = match handling.is_some() {
            true => self.attribute("minecraft:gravity", 0.08),
            false => 0.08,
        };
        let levitation = self.effects.level("minecraft:levitation");
        let has_slow_falling = self.effects.level("minecraft:slow_falling") > 0;
        let slow_falling = has_slow_falling && self.vel[1] <= 0.0;
        let clings = self.ty.hooks.climbs_walls && self.flags.climbing();
        // Whether it hangs on a ladder there. Nothing with a will does so yet.
        let ladder = |mob: &Self| mob.ty.hooks.lifeless && physics::is_climbable(terrain, mob.pos);
        let climbing = clings || fluid.is_none() && ladder(self);
        if wet || slow_falling || levitation > 0 || climbing {
            self.fall = 0.0;
        }
        if climbing && !wet {
            // Clinging to a wall or a ladder caps the speed along it and the fall.
            for axis in [0, 2] {
                self.vel[axis] = self.vel[axis].clamp(-0.15, 0.15);
            }
            self.vel[1] = self.vel[1].max(-0.15);
        }
        if soars {
            self.glide(if self.flags.no_gravity() { 0. } else { gravity });
        }
        let b = self.bbox();
        let snow_walker =
            glowberry_data::tags::entity_type::POWDER_SNOW_WALKABLE_MOBS.contains(self.type_id.0);
        let collide = if self.ty.hooks.lava_walker {
            physics::collide_with_support::<true, false>
        } else if snow_walker {
            physics::collide_with_support::<false, true>
        } else {
            physics::collide
        };
        // Bush contact affects the next move, including fresh steering,
        // then cancels the momentum carried into the following tick.
        let caught = self.flags.0 & MobFlags::IN_BUSH != 0;
        if caught {
            self.flags.0 &= !MobFlags::IN_BUSH;
            self.vel[0] *= f64::from(0.8_f32);
            self.vel[1] *= 0.75;
            self.vel[2] *= f64::from(0.8_f32);
        }
        // Nothing holds on to a dead body, but what held it as it died still
        // slows its next move.
        let alive = self.health > 0. || self.death_ticks <= 1;
        let web = alive
            && !self.ty.hooks.ignores_webs
            && physics::touches_block(terrain, self.bbox(), block::COBWEB);
        if web {
            self.vel = self.effects.web_motion(self.vel);
            self.fall = 0.;
        }
        // A living mob has to step into the snow. For an armour stand
        // contact with any part of the body is enough.
        let sinks = |mob: &Self| {
            alive
                && if mob.ty.hooks.lifeless {
                    physics::touches_block(terrain, mob.bbox(), block::POWDER_SNOW)
                } else {
                    let [x, y, z] = mob.pos;
                    !snow_walker
                        && terrain.block(block_at([x, y + physics::INSET, z])) == block::POWDER_SNOW
                }
        };
        let [vx, vy, vz] = self.vel;
        let resting = on_ground && vx == 0. && vz == 0. && vy <= 0.;
        let sunk = !web && !caught && !resting && sinks(self);
        if sunk {
            let [across, down] = [f64::from(0.9_f32), 1.5];
            self.vel = [
                self.vel[0] * across,
                self.vel[1] * down,
                self.vel[2] * across,
            ];
        }
        let mut stuck = caught || web || sunk;
        let mut moved = if self.ty.hooks.flight == Some(FlightGoal::Charge) {
            physics::Moved {
                delta: self.vel,
                collided: [false; 3],
            }
        } else {
            collide(terrain, &b, self.vel)
        };
        // At rest, skip the snow lookup unless the floor just gave way.
        // Only the vertical speed can change on that first drop.
        if resting && moved.delta[1] < 0. && !stuck && sinks(self) {
            self.vel[1] *= 1.5;
            moved = collide(terrain, &b, self.vel);
            stuck = true;
        }
        let blocked = moved.collided[0] || moved.collided[2];
        let leaving_water = wet
            && (self.ty.hooks.seeks_shore || swimmer.is_some_and(|s| s.ashore && s.steps_ashore))
            && step.is_some_and(|next| {
                next.point[1] > self.pos[1]
                    && !terrain.block(block_at(next.point)).data().fluid.is_water()
            });
        // A body that lands can already step onto the higher block beside it
        // on the same tick. Only a hop can turn into another one.
        let landing = moved.landed(self.vel[1]);
        let springs = on_ground || leaving_water || self.ty.hooks.prepare_step.is_some();
        if blocked && (on_ground || leaving_water || landing) && self.health > 0.0 && !self.no_ai {
            let height = self.step_height();
            if let Some(stepped) = physics::step_up(terrain, &b, self.vel, height, moved) {
                moved = stepped;
            } else if springs
                && !around.water().is_some_and(|depth| self.afloat(depth))
                && step.is_some_and(|step| self.must_climb(&step))
            {
                let jump = self
                    .registered_attribute("minecraft:jump_strength")
                    .unwrap_or(0.) as f32;
                self.vel[1] =
                    f64::from(jump + 0.1 * f32::from(self.effects.level("minecraft:jump_boost")));
                moved = collide(terrain, &b, self.vel);
            }
        }
        let wanted = self.vel;
        let down = wanted[1];
        self.on_ground = moved.landed(down);
        moved.apply_to(&mut self.pos, self.vel);
        // Lava burns on contact, even before it slows the next step.
        if self.health > 0.
            && !self.ty.hooks.fire_immune
            && around.lava().is_none()
            && around.enters_lava(terrain, b, moved.delta, wanted)
        {
            self.ignite(15 * 20);
            result.lava = true;
        }
        // Water breaks a fall as soon as the mob reaches it.
        let mut descent = moved.delta[1];
        let webbed = |mob: &Self| {
            alive
                && !mob.ty.hooks.ignores_webs
                && physics::touches_block(terrain, mob.bbox(), block::COBWEB)
        };
        if ladder(self)
            || self.fall > 0. && (webbed(self) || sinks(self))
            || self.fall > 0.
                && self.ty.hooks.lifeless
                && !self.on_ground
                && terrain.in_berry_bush(self.bbox())
        {
            self.fall = 0.;
        }
        if (descent < 0. || self.fall > 0.)
            && Immersion::splashes(terrain, b, moved.delta, self.vel)
        {
            self.fall = 0.;
            descent = 0.;
        }
        for axis in 0..3 {
            if stuck || moved.collided[axis] {
                let bounce = match &handling {
                    Some(handling) if axis != 1 && !stuck => handling.bounce,
                    _ => 0.,
                };
                result.bounced |= bounce > 0. && self.vel[axis] != 0.;
                self.vel[axis] *= -bounce;
            }
        }
        // It treads lava it has just reached, but only rises through lava it
        // was in before it moved.
        let was_in_lava = self.ty.hooks.lava_walker && around.lava().is_some();
        let in_lava = was_in_lava
            || self.ty.hooks.lava_walker && physics::fluid_over(terrain, self.pos) == Some(false);
        let mut on_lava = false;
        if in_lava {
            on_lava = self.treads_lava(terrain);
            self.on_ground |= on_lava;
            self.fall = 0.0;
        }
        let pushing = moved.collided[0] || moved.collided[2];
        result.horizontal_collision = pushing;
        self.nav_state.set_horizontal_collision(pushing);
        if clings && pushing {
            self.vel[1] = 0.2;
        }
        if self.ty.hooks.climbs_walls && self.flags.climbing() != pushing {
            // The flag set now is the one the next tick climbs with.
            self.flags.0 ^= MobFlags::CLIMBING;
            self.sync.dirty = true;
        }
        if alive || self.ty.hooks.lifeless {
            result.tread = self.tread(terrain, moved.delta, &around);
        }
        let bounds = self.bbox();
        let mut floor = Floor::new(terrain, &bounds, moved.delta, self.on_ground);
        if self.on_ground {
            self.land(terrain, &mut floor, descent, in_lava, &mut result);
            let gravity = if has_slow_falling { 0.01 } else { gravity };
            if moved.landed(down) && !stuck && down < -gravity {
                // Slow Falling can rebound again without leaving the surface.
                let rule = result.landing.map_or_else(
                    || terrain.landing_rule(floor.at(physics::CONTACT)),
                    |landing| landing.rule,
                );
                let [bounce, keeps] = handling
                    .as_ref()
                    .map_or([0., f64::from(0.98_f32)], |h| [h.bounce, h.upwards]);
                let rise = rule.spring(down, moved.delta[1], gravity, bounce, keeps);
                self.vel[1] = self.vel[1].max(rise);
                result.bounced |= rise > 0.;
            }
        } else if descent < 0.0 {
            self.fall -= descent;
        }
        if around.lava().is_some() {
            self.fall *= 0.5;
        }
        let airborne = !matches!(
            self.ty.hooks.flight,
            None | Some(FlightGoal::Roost | FlightGoal::Wither)
        );
        let glides = fluid.is_none() && self.ty.hooks.glides.is_some_and(|glides| glides(self));
        let falling = self.vel[1] <= 0.;
        // How far gravity pulls a body down in a tick, before any fluid's share.
        // A pollinator has flight drag from birth, but gravity until
        // its first steering input. Hive exits can already have NoGravity.
        let floats = airborne && self.ty.hooks.flight != Some(FlightGoal::Pollinate);
        let weight = if self.flags.no_gravity() || floats {
            0.
        } else if has_slow_falling && falling {
            gravity.min(0.01)
        } else {
            gravity
        };
        let friction = if soars {
            1.
        } else if glides {
            self.vel[1] -= if self.flags.no_gravity() { 0. } else { 0.08 };
            1.0
        } else if wet && reined {
            self.vel = self.vel.map(|v| v * 0.9);
            1.0
        } else if wet
            && !self.no_ai
            && let Some(kind) = swimmer
        {
            kind.drift(terrain, self, rng, [x, y, z], target);
            1.0
        } else if let Some(TravelFluid::Lava { shallow }) = fluid {
            // Near the surface a mob retains more of its vertical speed.
            if shallow {
                self.vel[1] = sink(self.vel[1] * f64::from(0.8_f32), weight, falling);
            } else {
                self.vel[1] *= 0.5;
            }
            self.vel[1] -= weight / 4.;
            0.5
        } else {
            let friction = if wet && self.effects.level("minecraft:dolphins_grace") > 0 {
                f64::from(0.96_f32)
            } else if wet {
                f64::from(self.water_motion(self.ty.hooks.water_drag, 0.546_000_06, on_ground))
            } else if result.flop {
                0.91
            } else if let Some(handling) = &handling {
                let grip = ground_friction.map_or(1., |f| 1. - f64::from(1. - f) * handling.grip);
                // In single precision, as for a mob with the defaults.
                f64::from(grip as f32 * handling.sideways as f32)
            } else {
                f64::from(ground_friction.unwrap_or(1.0) * 0.91_f32)
            };
            if levitation > 0 {
                self.vel[1] += (0.05 * f64::from(levitation) - self.vel[1]) * 0.2;
            } else if !wet {
                self.vel[1] -= weight;
            }
            self.vel[1] *= if wet {
                f64::from(0.8_f32)
            } else if airborne && weight != 0. {
                // Before take-off, touching the floor only slows horizontal motion.
                f64::from(0.91_f32)
            } else if airborne {
                friction
            } else {
                handling.map_or(f64::from(0.98_f32), |h| h.upwards)
            };
            if wet && levitation == 0 {
                self.vel[1] = sink(self.vel[1], weight, falling);
            }
            friction
        };
        if ballast.is_some_and(|load| load.buoyant)
            && let Some(depth) = around.water().or(around.lava())
        {
            // It settles with a fifth of itself under and bobs there.
            let sway = (f64::from(self.ticks) * 0.4).sin();
            let lift = depth + 0.2 * (sway - self.dimensions()[1]);
            self.vel[1] += (0.04 * lift).clamp(0., 0.04);
        }
        let factor = physics::grip(terrain, self.pos, || floor.at(physics::REACH));
        if factor != 1. && !soars {
            let efficiency = self.effects.location_efficiency().clamp(0., 1.);
            let scale = f64::from(factor + (1. - factor) * efficiency);
            self.vel[0] *= scale;
            self.vel[2] *= scale;
        }
        self.vel[0] *= friction;
        self.vel[2] *= friction;
        // Paddling against a bank lifts a mob out once there is room above it.
        if stroke && pushing {
            let rise = self.vel[1] + 0.6 - moved.delta[1];
            let b = self.bbox();
            let by = [self.vel[0], rise, self.vel[2]];
            if physics::is_open(
                terrain,
                &Aabb {
                    min: std::array::from_fn(|i| b.min[i] + by[i]),
                    max: std::array::from_fn(|i| b.max[i] + by[i]),
                },
            ) {
                self.vel[1] = f64::from(0.3_f32);
            }
        }
        if self.health > 0.0 {
            let contact = floor.contact::<false>(wanted, &mut self.vel);
            if contact.submerged {
                self.fall = 0.0;
            } else if contact.slid {
                self.fall = -moved.delta[1];
            }
            result.bubble_surfaces = contact.surfaces;
        }
        result.rise_in_lava = was_in_lava && !on_lava;
        self.flutter();
        if !result.lava && !result.below_void && result.damage.is_none() {
            self.advance_life(rng, &mut result);
        }
        result
    }

    /// Whether a mob that walks on lava stands on top of it.
    fn treads_lava(&self, terrain: &dyn Terrain) -> bool {
        let feet = block_at(self.pos);
        let above = BlockPos::new(feet.x, feet.y + 1, feet.z);
        self.pos[1].rem_euclid(1.0) >= physics::LAVA_FLOOR
            && physics::is_lava(terrain.block(feet))
            && !physics::is_lava(terrain.block(above))
    }

    /// Lava damps even the impulse from this mob's own push, with or without AI.
    pub fn rise_in_lava(&mut self) {
        self.vel = self.vel.map(|v| v * 0.5);
        self.vel[1] += 0.05;
    }

    fn flutter(&mut self) {
        if let Some(scale) = self.ty.descent_scale
            && !self.on_ground
            && self.vel[1] < 0.0
        {
            self.vel[1] *= scale;
        }
    }

    pub fn clear_small_motion(&mut self) {
        for speed in &mut self.vel {
            if speed.abs() < 0.003 {
                *speed = 0.0;
            }
        }
    }

    /// Clear horizontal drift before adding this tick's steering.
    pub fn clear_drift(&mut self) {
        for axis in [0, 2] {
            if self.vel[axis].abs() < 0.003 {
                self.vel[axis] = 0.0;
            }
        }
    }

    /// Returns true on the ticks that deal fire damage.
    pub fn tick_fire(&mut self, wet: bool) -> bool {
        if self.fire <= 0 {
            return false;
        }
        // A burn already due lands before water puts it out, even on first contact.
        let damage = self.fire % 20 == 0;
        self.fire = if wet { 0 } else { self.fire - 1 };
        self.sync.dirty |= self.fire == 0;
        damage
    }

    pub(crate) fn enchanted_attribute(&self, name: &str, base: f64) -> f64 {
        let bonus = self
            .attribute_gear()
            .map(|(slot, _, stack)| {
                crate::enchantments::attribute_value(&stack, 1 << slot, name, base) - base
            })
            .sum::<f64>();
        self.attribute(name, base) + bonus
    }

    pub fn ignite(&mut self, ticks: i16) {
        if self.ty.hooks.fire_immune {
            return;
        }
        let scale = self.enchanted_attribute("minecraft:burning_time", 1.);
        let duration = (f64::from(ticks) * scale.max(0.)).ceil() as i16;
        self.sync.dirty |= self.fire <= 0 && duration > 0;
        self.fire = self.fire.max(duration);
    }

    /// Age and type-specific effects advance after movement and its damage.
    pub fn advance_life(&mut self, rng: &mut Rng, result: &mut MobTick) {
        if self.health > 0.0 {
            let larva = self
                .ty
                .hooks
                .swimmer
                .is_some_and(|s| s.growth == vanilla::aquatic::Growth::Larva);
            if (self.ty.hostile.is_none() || self.ty.breeding.is_some())
                && !larva
                && (self.can_grow() || self.age > 0)
            {
                self.set_age(self.age - self.age.signum());
            }
            // A larva counts up to the age at which it changes species.
            if larva && !self.flags.age_locked() {
                self.age = self.age.saturating_add(1);
            }
            let ticks = self.goals.in_love();
            if ticks > 0 && self.ty.can_love() {
                self.goals
                    .set_in_love(if self.age == 0 { ticks - 1 } else { 0 });
            }
            let flower = self.effects.flower_ticks();
            if flower != 0 {
                result.lock_particle = flower.is_multiple_of(2);
                self.effects.set_flower_ticks(flower - 1);
            }
            if self.sync.growth_particles() != 0 {
                result.growth_particle = self.sync.growth_particles().is_multiple_of(4);
                self.sync.visual_timers -= 1;
            }
            if let Some(tick) = self.ty.hooks.tick {
                result.drop = tick(self, rng);
            }
        }
    }

    /// Paddles on the next tick without thinking about it, as a recorded mob
    /// told to jump does.
    #[cfg(test)]
    pub(crate) fn keep_paddling(&mut self) {
        self.ticks = 2 + (self.id as u32 & 1);
        // The probe explicitly orders a jump every tick, even for a sinker.
        self.nav_state.jump(false);
        self.nav_state.paddle(true, true);
    }

    /// Whether the next point is too high to step onto and close enough to try.
    fn must_climb(&self, next: &navigation::Step) -> bool {
        let [dx, dz] = [0, 2].map(|i| next.point[i] - self.pos[i]);
        next.point[1] > self.pos[1] + self.step_height()
            && dx * dx + dz * dz < self.dimensions()[0].max(1.)
    }

    // In water, both acceleration and drag approach their land values.
    // Use the footing at the start of the move, before any collision.
    fn water_motion(&self, water: f32, land: f32, grounded: bool) -> f32 {
        if self.extra.is_none() {
            return water;
        }
        let efficiency = self.attribute("minecraft:water_movement_efficiency", 0.) as f32;
        water
            + (land - water)
                * if grounded {
                    efficiency
                } else {
                    efficiency * 0.5
                }
    }

    /// Returns whether the mob paddled upwards.
    fn steer(
        &mut self,
        target: Option<&Target>,
        step: Option<navigation::Step>,
        eye: f64,
        around: Option<&Immersion>,
        ground_friction: Option<f32>,
        rng: &mut Rng,
    ) -> bool {
        let mut stroke = false;
        let water = around.and_then(Immersion::water);
        let wet = water.is_some();
        let panicking = self.panicking();
        self.panic_ticks = self.panic_ticks.saturating_sub(1);
        // This tick has already been counted.
        let thinks = self.ty.hooks.alert
            || self.ticks == 1
            || (self.ticks ^ self.id as u32).is_multiple_of(2);
        if self.ty.hooks.aquatic_hunter {
            if self.state[1] > 0
                && let Some(next) = step.as_ref()
            {
                let lift = (next.point[1] - self.pos[1] - 0.25).clamp(-1.0, 1.0);
                self.vel[1] += 0.00625 + lift * 0.025;
            } else {
                // Settle on the first tick, but leave the normal resting
                // velocity alone so a springy floor cannot launch it again.
                if !self.on_ground {
                    self.vel[1] -= 0.008;
                }
                let climb = wet && step.as_ref().is_some_and(|next| self.must_climb(next));
                if self.nav_state.jump(climb) {
                    self.vel[1] += 0.3;
                    stroke = true;
                }
            }
        } else if let Some(depth) = water.or_else(|| around?.lava()) {
            let floats = self.ty.navigation.floats();
            let hop = match self.ty.hooks.attack {
                Some(AttackGoal::Hop(hop)) => Some(hop),
                _ => None,
            };
            let afloat = self.afloat(depth);
            let lifted = afloat || !self.on_ground;
            let climbs = lifted && step.as_ref().is_some_and(|next| self.must_climb(next));
            // Nothing stands still in lava, however shallow.
            let deep = self
                .ty
                .hooks
                .paddles_from
                .map_or(afloat, |least| depth > least);
            let paddles = (floats || self.ty.hooks.treads.is_some())
                && self.nav_state.paddle(thinks, deep || !wet || hop.is_some())
                && rng.below(5) != 0;
            let paddles = match self.ty.hooks.stroke {
                Some(stroke) => stroke(self, paddles),
                None => paddles,
            };
            stroke = self.nav_state.jump(climbs) || paddles;
            if stroke && !lifted {
                let boost = 0.1 * f64::from(self.effects.level("minecraft:jump_boost"));
                let spring = self.ty.hooks.spring.unwrap_or_else(|| {
                    const NAME: &str = "minecraft:jump_strength";
                    self.attribute(NAME, self.default_attribute(NAME).unwrap_or(0.))
                });
                let size = hop.map_or(0., |hop| {
                    hop.jump_per_size * f64::from(vanilla::cube::size(self))
                });
                self.vel[1] = spring + size + boost;
            } else if stroke {
                match self.ty.hooks.lava_leap.filter(|_| !wet) {
                    Some(leap) => self.vel[1] = leap(self),
                    // Those that sink push off hard.
                    None => self.vel[1] += if floats { 0.04 } else { 0.3 },
                }
            }
        } else {
            self.nav_state.jump(false);
            if thinks {
                self.nav_state.paddle(true, false);
            }
        }
        let strafing =
            target.is_some_and(|target| matches!(target.pursuit, Some(Pursuit::Strafe { .. })));
        if let Some(step) = step {
            let [dx, dz] = [step.point[0] - self.pos[0], step.point[2] - self.pos[2]];
            let distance = dx.hypot(dz);
            if distance > 0.001 {
                let steered = self.ty.hooks.prepare_step.is_some() && !wet;
                let [x, z] = if strafing {
                    [dx / distance, dz / distance]
                } else {
                    if !steered {
                        // It walks the way it faces, even while it turns.
                        self.yaw = approach_angle(self.yaw, bearing(dx, dz), 90.0);
                    }
                    physics::hop_heading(self.yaw).map(f64::from)
                };
                let speed = step.speed as f32;
                // Walking uses the goal speed for ground acceleration and up to full
                // forward input. Strafing supplies half input on each axis.
                let input = if strafing {
                    std::f64::consts::FRAC_1_SQRT_2
                } else {
                    f64::from(speed.clamp(0.0, 1.0))
                };
                let acceleration = if wet && self.ty.hooks.aquatic_hunter && self.state[1] > 0 {
                    step.speed * 0.042 * f64::from(self.state[1]) / 30.0
                } else {
                    let scale = if wet {
                        self.water_motion(0.02, speed, self.on_ground)
                    } else {
                        ground_friction.map_or(0.02, |friction| {
                            speed * (0.216_000_02 / (friction * friction * friction))
                        })
                    };
                    input * f64::from(scale)
                };
                self.vel[0] += x * acceleration;
                self.vel[2] += z * acceleration;
            }
        }
        if let Some((target, eyes)) = target
            .filter(|_| !panicking)
            .and_then(|target| target.eyes.map(|y| (target, y)))
        {
            let [dx, dz] = [target.feet[0] - self.pos[0], target.feet[2] - self.pos[2]];
            if strafing {
                self.yaw = approach_angle(self.yaw, heading(dx, dz), 30.0);
            }
            let turn = if strafing { 30.0 } else { 10.0 };
            self.head_yaw = approach_angle(self.head_yaw, heading(dx, dz), turn);
            let pitch = -(eyes - self.pos[1] - eye).atan2(dx.hypot(dz)).to_degrees() as f32;
            self.pitch += (pitch - self.pitch).clamp(-turn, turn);
        } else {
            self.head_yaw = approach_angle(self.head_yaw, self.yaw, 10.0);
            // A glide follows the pitch, so it has to be level at once.
            self.pitch *= if self.gliding() { 0. } else { 0.8 };
        }
        stroke
    }
}

/// Deeper fluid than this lifts a mob's feet off the ground.
pub(super) const FLOAT_DEPTH: f64 = 0.4;

/// The fluid's share of gravity. A light body that has nearly stopped settles at
/// a steady crawl instead.
pub(super) fn sink(speed: f64, weight: f64, falling: bool) -> f64 {
    let sunk = speed - weight / 16.;
    if weight != 0. && falling && (speed - 0.005).abs() >= 0.003 && sunk.abs() < 0.003 {
        -0.003
    } else {
        sunk
    }
}

pub(crate) fn block_at([x, y, z]: [f64; 3]) -> BlockPos {
    BlockPos::new(physics::cell(x), physics::cell(y), physics::cell(z))
}

pub(crate) fn heading(x: f64, z: f64) -> f32 {
    (-x).atan2(z).to_degrees() as f32
}

/// The way to turn for somewhere, as vanilla works it out. The recorded turn has
/// a small periodic error relative to atan2. It follows the length error of a
/// fast inverse square root on a 1/256 sine grid. Even a fraction of a degree
/// can select a different 16-bit direction or turn right round the other way.
pub(crate) fn polar_angle(dx: f64, dz: f64) -> f64 {
    use std::f64::consts::{FRAC_PI_2, PI};
    let square = dx * dx + dz * dz;
    if square == 0. {
        return 0.;
    }
    let guess = f64::from_bits(0x5fe6_eb50_c7b5_37a9 - (square.to_bits() >> 1));
    let scale = guess * (1.5 - 0.5 * square * guess * guess);
    let short = dx.abs().min(dz.abs());
    let pivot = (short * scale * 256.).round() / 256.;
    let angle = dz.atan2(dx);
    // Folded into the first eighth of a turn.
    let quarter = angle.abs().min(PI - angle.abs());
    let rest = quarter.min(FRAC_PI_2 - quarter) - pivot.asin();
    let bias = (square.sqrt() * scale - 1.) * rest;
    let sign = (dx.abs() < dz.abs()) ^ (dx * dz < 0.);
    angle + if sign { -bias } else { bias }
}

pub(crate) fn bearing(dx: f64, dz: f64) -> f32 {
    if dx == 0. && dz == 0. {
        return 0.;
    }
    (polar_angle(dx, dz) * f64::from(180_f32 / std::f32::consts::PI)) as f32 - 90.
}

pub(crate) fn approach_angle(from: f32, to: f32, limit: f32) -> f32 {
    wrap(from + wrap(to - from).clamp(-limit, limit))
}

/// Brings an angle into -180 to 180. A shade under 180 stays there: it decides which way
/// round an about-turn goes.
fn wrap(angle: f32) -> f32 {
    let angle = angle % 360.;
    if angle >= 180. {
        angle - 360.
    } else if angle < -180. {
        angle + 360.
    } else {
        angle
    }
}

#[cfg(test)]
pub fn test_type(name: &str) -> RegisteredMob {
    MobRegistry::vanilla()
        .get(EntityTypeId::from_name(name).unwrap())
        .unwrap()
}

#[cfg(test)]
mod tests {
    use glowberry_data::block;

    use super::*;
    use crate::entity::physics::tests::Grid;

    #[test]
    fn feeding_rounds_before_accelerating_growth_and_natural_growth_clears_baby_metadata() {
        let mut calf = Mob::new(test_type("cow"), 0, [0.0; 3]);
        calf.age = -23_999;
        calf.no_ai = true;
        calf.feed_baby();
        assert_eq!(calf.age, -21_619);
        let nbt = saved::StoredEntity::Mob(calf.clone()).into_nbt().unwrap();
        assert_eq!(nbt.int("ForcedAge"), Some(2380));

        calf.age = -1;
        let mut update = MobTick::default();
        calf.advance_life(&mut Rng::seeded(1), &mut update);
        assert_eq!(calf.age, 0);
        assert!(calf.sync.dirty && update.growth_particle);
    }

    #[test]
    fn chick_uses_vanilla_baby_dimensions() {
        let mut chick = Mob::new(test_type("chicken"), 0, [0.0; 3]);
        chick.age = BABY_AGE;
        assert_eq!(
            chick.dimensions(),
            [0.3_f32 as f64, 0.4_f32 as f64, 0.28125],
        );
    }

    #[test]
    fn pig_hurt_cooldown_and_grounded_knockback_match_vanilla() {
        let mut pig = Mob::new(test_type("pig"), 1, [0.5, 64.0, 0.5]);
        pig.on_ground = true;
        pig.vel = [0.2, 0.2, 0.2];

        let hit = pig.hurt(6.0, false).unwrap();
        assert!(hit.animate);
        assert_eq!(pig.health, 4.0);
        assert!(pig.hurt(6.0, false).is_none());
        let harder = pig.hurt(8.0, false).unwrap();
        assert!(!harder.animate);
        assert_eq!(pig.health, 2.0);

        pig.knockback([3.0, 4.0], f64::from(0.4_f32), &mut Rng::seeded(1));
        for (actual, expected) in pig.vel.into_iter().zip([0.34, 0.4, 0.42]) {
            assert!((actual - expected).abs() < 1.0e-7, "{actual} vs {expected}");
        }

        let terrain = Grid::floor(block::STONE, 63);
        let mut rng = Rng::seeded(1);
        pig.no_ai = true;
        for _ in 0..10 {
            pig.tick(&terrain, None, None, &mut rng);
        }
        assert!(pig.hurt(6.0, false).unwrap().killed);
        for _ in 0..19 {
            pig.tick(&terrain, None, None, &mut rng);
        }
        assert_eq!(pig.death_ticks, 19);
        pig.tick(&terrain, None, None, &mut rng);
        assert_eq!(pig.death_ticks, 20);
    }

    #[test]
    fn six_block_fall_hurts_the_pig_and_spares_the_chicken() {
        let floor = Grid::floor(block::STONE, 63);
        let mut rng = Rng::seeded(2);
        for (kind, expected) in [(test_type("pig"), 3.0), (test_type("chicken"), 0.0)] {
            let mut mob = Mob::new(kind, 1, [0.5, 70.0, 0.5]);
            let mut damage = 0.0;
            for _ in 0..100 {
                if let Some((Hazard::Fall, amount)) = mob.tick(&floor, None, None, &mut rng).damage
                {
                    damage += amount;
                }
                if mob.on_ground {
                    break;
                }
            }
            assert_eq!(mob.pos[1], 64.0);
            assert_eq!(damage, expected);
        }
    }
}
