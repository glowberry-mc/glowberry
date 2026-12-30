//! Tests of an entity.

use std::{borrow::Cow, cell::RefCell, sync::Weak};

use glowberry_data::{Aabb, StaticRegistry};
use glowberry_nbt::{Compound, Tag};
use glowberry_protocol::{
    item::{Component, ComponentType, ComponentValue, ItemStack},
    packets::block::BlockPos,
};
use uuid::Uuid;

use super::{
    Cast, Point, Ran, Roll, Scene, Who, all, any,
    conditions::{LocationTest, contains},
    decode::{
        Bounds, Decoded, Decoder, Map, Names, Needs, choice, entry, flag, identifier, integer,
        list, plain, shown, text, unknown_type,
    },
    item::{ComponentTest, ItemTest, custom_data},
};
use crate::{
    effects::Effects,
    entity::{
        BOBBERS, STANDS,
        mob::{Mob, MobComponent, MobRegistry, anger, vanilla},
        physics,
        saved::{EntityTree, StoredEntity},
        stand,
    },
    game::{Game, commands::slots},
    player_data::Statistics,
};

/// Which of a scene's cast something is about.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Person {
    This,
    Attacker,
    Direct,
    Hunter,
    Target,
    User,
}

impl Person {
    pub fn read(decoder: &mut Decoder, tag: &Tag) -> Decoded<Self> {
        let (person, needs) = choice(
            tag,
            &[
                ("this", (Self::This, Needs::THIS)),
                ("attacker", (Self::Attacker, Needs::ATTACKER)),
                ("direct_attacker", (Self::Direct, Needs::DIRECT)),
                ("attacking_player", (Self::Hunter, Needs::HUNTER)),
                ("target_entity", (Self::Target, Needs::TARGET)),
                ("interacting_entity", (Self::User, Needs::USER)),
            ],
        )?;
        decoder.need(needs);
        Ok(person)
    }

    pub fn of<'a>(self, cast: &Cast<'a>) -> Option<Who<'a>> {
        match self {
            Self::This => cast.this,
            Self::Attacker => cast.attacker,
            Self::Direct => cast.direct,
            Self::Hunter => cast.hunter,
            Self::Target => cast.target,
            Self::User => cast.user,
        }
    }
}

impl<'a> Who<'a> {
    fn id(self) -> i32 {
        match self {
            Self::Player(player) => player.entity_id,
            Self::Slot(pool, slot) => pool.identity(slot).0,
            Self::Mob(mob) => mob.id,
        }
    }

    pub fn kind(self) -> &'static str {
        match self {
            Self::Player(_) => "minecraft:player",
            Self::Slot(pool, slot) => pool.description(slot).0,
            Self::Mob(mob) => mob.type_id.name(),
        }
    }

    pub fn position(self) -> Point {
        match self {
            Self::Player(player) => player.position,
            Self::Slot(pool, slot) => pool.identity(slot).2,
            Self::Mob(mob) => mob.pos,
        }
    }

    pub fn mob(self) -> Option<&'a Mob> {
        match self {
            Self::Slot(pool, slot) if slot.is_mob() => Some(pool.mob(slot)),
            Self::Mob(mob) => Some(mob),
            _ => None,
        }
    }

    pub fn player(self) -> Option<&'a super::Player> {
        match self {
            Self::Player(player) => Some(player),
            _ => None,
        }
    }

    fn stand(self) -> Option<&'a stand::Stand> {
        match self {
            Self::Slot(pool, slot) if slot.pool() == STANDS => Some(pool.stand(slot)),
            _ => None,
        }
    }

    /// The name it goes by on a scoreboard or in a team.
    pub fn holder(self) -> Cow<'a, str> {
        let uuid = match self {
            Self::Player(player) => return Cow::Borrowed(&player.name),
            Self::Slot(pool, slot) => Uuid::from_u128(pool.identity(slot).1),
            Self::Mob(mob) => mob.uuid,
        };
        uuid.to_string().into()
    }

    /// The fields it keeps but doesn't live by, `Tags` and `data` among them.
    fn extra(self) -> Option<&'a Compound> {
        match self {
            Self::Player(player) => player.data.as_ref().map(|data| &data.data),
            Self::Slot(pool, slot) => pool.saved_fields(slot).1,
            Self::Mob(mob) => mob.extra.as_deref(),
        }
    }

    pub fn custom_name(self) -> Option<&'a Tag> {
        match self {
            Self::Player(_) => None,
            _ => self.extra()?.get("CustomName"),
        }
    }

    /// One of the components it has, as far as Glowberry gives it any.
    pub fn component(self, id: &str) -> Option<Tag> {
        match id {
            "minecraft:custom_name" => self.custom_name().cloned(),
            "minecraft:custom_data" => self.extra()?.get("data").cloned(),
            _ => {
                let mob = self.mob()?;
                for &MobComponent(name, _, get, _) in mob.ty.hooks.item_components {
                    if name == id {
                        let value = Component::Other(ComponentValue::VarInt(get(mob)));
                        return ComponentType::from_name(name)?.encode_nbt(&value);
                    }
                }
                let (kind, field) = id.rsplit_once('/')?;
                let sound = field == "sound_variant";
                if mob.type_id.name() != kind {
                    return None;
                }
                let own = mob.extra.as_ref().and_then(|data| data.get(field));
                let known = mob
                    .ty
                    .variant_name(if sound { mob.voice } else { mob.variant }, sound);
                known.map(Tag::string).or_else(|| own.cloned())
            }
        }
    }

    /// All of it as it would be saved. This takes a while.
    pub fn nbt(self, scene: &Scene<'_>) -> Option<Compound> {
        match self {
            Self::Player(player) => {
                Some(Game::player_fields(scene.world.dimension(), player, scene.cast.entities).data)
            }
            Self::Slot(pool, slot) => pool.snapshot_data(slot),
            Self::Mob(mob) => {
                let tree = EntityTree {
                    entity: StoredEntity::Mob(mob.save_snapshot()),
                    passengers: Vec::new(),
                };
                tree.into_nbt().ok()
            }
        }
    }

    fn effects(self) -> Option<&'a Effects> {
        match self {
            Self::Player(player) => Some(&player.effects),
            _ => match self.mob() {
                Some(mob) => Some(&mob.effects),
                None => self.stand().map(|stand| &stand.effects),
            },
        }
    }

    /// Whether it is alive, as a mob is and a boat isn't.
    fn living(self) -> bool {
        self.effects().is_some()
    }

    fn bounds(self) -> Option<Aabb> {
        match self {
            Self::Player(player) => Some(player.hitbox()),
            Self::Slot(pool, slot) => pool.bounds(slot),
            Self::Mob(mob) => Some(mob.bbox()),
        }
    }

    fn on_ground(self) -> bool {
        match self {
            Self::Player(player) => player.on_ground,
            Self::Slot(pool, slot) => pool.on_ground(slot),
            Self::Mob(mob) => mob.on_ground,
        }
    }

    /// What it has in those of `slots` that it has.
    pub fn stacks(self, wanted: &[usize]) -> Vec<(usize, ItemStack)> {
        match self {
            Self::Player(player) => slots::of_player(player, wanted),
            Self::Slot(pool, slot) => slots::of_entity(pool, slot, wanted),
            Self::Mob(mob) => slots::of_mob(mob, wanted),
        }
    }

    /// `None` for whatever wears nothing at all.
    fn worn(self, part: &str) -> Option<ItemStack> {
        if !self.living() {
            return None;
        }
        let name = match part {
            "mainhand" => "weapon.mainhand".into(),
            "offhand" => "weapon.offhand".into(),
            "saddle" => "saddle".into(),
            _ => format!("armor.{part}"),
        };
        let mut stacks = self.stacks(&slots::numbers(&name)?);
        Some(stacks.pop().map(|(_, stack)| stack).unwrap_or_default())
    }

    /// How long it has been around, in ticks.
    fn age(self, scene: &Scene<'_>) -> i64 {
        match self {
            Self::Player(player) => player.age.into(),
            // Parts never take a turn, even while carrying a passenger.
            Self::Slot(pool, slot)
                if slot.pool() == crate::entity::PROPS && pool.prop(slot).is_part() =>
            {
                0
            }
            _ => match self.mob() {
                Some(mob) => mob.ticks as i64,
                // The rest don't all count their own ticks.
                None => scene.world.game_time().wrapping_sub(self.id().into()),
            },
        }
    }
}

/// One thing to ask, given what to measure from.
type Ask = Box<dyn Fn(Who<'_>, &mut Roll<'_>) -> Ran<bool>>;

pub(super) struct EntityTest(Vec<Ask>);

impl EntityTest {
    pub fn read(decoder: &mut Decoder, tag: &Tag) -> Decoded<Self> {
        let map = Map::of(tag)?;
        decoder.nest(|decoder| {
            let mut asks = Vec::new();
            for (key, value) in map.fields.iter() {
                let id = identifier(key)?;
                asks.push(ask(decoder, plain(&id), value)?);
            }
            Ok(Self(asks))
        })
    }

    pub fn passes(&self, who: Who<'_>, roll: &mut Roll<'_>) -> Ran<bool> {
        roll.spend(1 + self.0.len() as u32)?;
        all(&self.0, |ask| ask(who, roll))
    }
}

fn boxed(ask: impl Fn(Who<'_>, &mut Roll<'_>) -> Ran<bool> + 'static) -> Decoded<Ask> {
    Ok(Box::new(ask))
}

/// One that takes no more steps than it is counted for.
fn plainly(ask: impl Fn(Who<'_>, &Roll<'_>) -> bool + 'static) -> Decoded<Ask> {
    boxed(move |who, roll| Ok(ask(who, roll)))
}

fn ask(decoder: &mut Decoder, key: &str, tag: &Tag) -> Decoded<Ask> {
    match key {
        "entity_type" => {
            let kinds = Names::read("minecraft:entity_type", tag)?;
            let registry = StaticRegistry::get("minecraft:entity_type").expect("entity types");
            plainly(move |who, _| registry.id_of(who.kind()).is_some_and(|id| kinds.has(id)))
        }
        "distance" => {
            let distance = Distance::read(tag)?;
            plainly(move |who, roll| distance.passes(roll.scene.origin, who.position()))
        }
        "movement" => movement(tag),
        "location" => {
            let place = LocationTest::read(tag)?;
            boxed(move |who, roll| place.passes(roll, who.position()))
        }
        "stepping_on" => {
            let place = LocationTest::read(tag)?;
            boxed(move |who, roll| Ok(who.on_ground() && place.passes(roll, below(who, 0.000_01))?))
        }
        "movement_affected_by" => {
            let place = LocationTest::read(tag)?;
            boxed(move |who, roll| place.passes(roll, below(who, physics::REACH)))
        }
        "effects" => effects(tag),
        "nbt" => {
            let wanted = custom_data(tag)?;
            boxed(move |who, roll| match read(who, roll)? {
                Some(saved) => contains(&Tag::compound(saved), &wanted),
                None => Ok(false),
            })
        }
        "flags" => flags(tag),
        "equipment" => {
            let mut worn = Vec::new();
            for (part, test) in Map::of(tag)?.fields.iter() {
                // Vanilla passes over parts it doesn't know.
                if PARTS.contains(&part) {
                    worn.push((Box::from(part), ItemTest::read(test)?));
                }
            }
            boxed(move |who, roll| {
                if !who.living() {
                    return Ok(false);
                }
                all(&worn, |(part, test): &(Box<str>, ItemTest)| {
                    roll.spend(20)?;
                    test.passes(&who.worn(part).unwrap_or_default())
                })
            })
        }
        "periodic_tick" => {
            let period = integer(tag)?;
            if period < 1 {
                return Err(format!("Value must be positive: {period}"));
            }
            plainly(move |who, roll| who.age(roll.scene) % i64::from(period) == 0)
        }
        "vehicle" => {
            let test = EntityTest::read(decoder, tag)?;
            boxed(move |who, roll| {
                let cast = roll.scene.cast;
                let mount = match who {
                    Who::Player(player) => Some(player.controls.vehicle).filter(|&id| id != 0),
                    Who::Slot(pool, slot) => pool.parent(slot),
                    Who::Mob(mob) => Some(mob.vehicle).filter(|&id| id != 0),
                };
                match mount.and_then(|id| {
                    if id >= 0 {
                        return cast.find(id);
                    }
                    let pool = cast.entities?;
                    Some(Who::Slot(pool, pool.seat_slot(id)?))
                }) {
                    Some(mount) => test.passes(mount, roll),
                    None => Ok(false),
                }
            })
        }
        "passenger" => {
            let test = EntityTest::read(decoder, tag)?;
            boxed(move |who, roll| {
                let cast = roll.scene.cast;
                let riders = cast.entities.map(|pool| pool.links.riders(who.id()));
                let riders = riders.into_iter().flatten();
                any(riders.filter_map(|id| cast.find(id)), |rider| {
                    test.passes(rider, roll)
                })
            })
        }
        "targeted_entity" => {
            let test = EntityTest::read(decoder, tag)?;
            boxed(move |who, roll| {
                let cast = roll.scene.cast;
                match targeted(who, &cast) {
                    Some(target) => test.passes(target, roll),
                    None => Ok(false),
                }
            })
        }
        "team" => {
            let name = text(tag)?.to_owned();
            plainly(move |who, roll| {
                let team = roll.scene.level.board().team(&who.holder());
                team.is_some_and(|team| team.data.str("Name") == Some(&name))
            })
        }
        "slots" => {
            let mut held = Vec::new();
            for (range, test) in Map::of(tag)?.fields.iter() {
                let slots = slots::numbers(range)
                    .ok_or_else(|| format!("Unknown element name: {range}"))?;
                held.push((slots, ItemTest::read(test)?));
            }
            boxed(move |who, roll| {
                all(&held, |(slots, test): &(Vec<usize>, ItemTest)| {
                    roll.spend(20 * slots.len() as u32)?;
                    any(who.stacks(slots), |(_, stack)| test.passes(&stack))
                })
            })
        }
        "components" => components(&Tag::compound(
            Compound::new().with("components", tag.clone()),
        )),
        "predicates" => components(&Tag::compound(
            Compound::new().with("predicates", tag.clone()),
        )),
        "entity_tags" => tags(tag),
        "type_specific/player" => player(decoder, tag),
        "type_specific/cube_mob" => {
            let size = Map::of(tag)?.maybe("size", Bounds::whole)?;
            plainly(move |who, _| {
                let kinds = [
                    "minecraft:slime",
                    "minecraft:magma_cube",
                    "minecraft:sulfur_cube",
                ];
                let cube = who.mob().filter(|mob| kinds.contains(&mob.type_id.name()));
                cube.is_some_and(|mob| {
                    let real = vanilla::cube::size(mob);
                    size.is_none_or(|size| size.hold(real.into()))
                })
            })
        }
        "type_specific/fishing_hook" => {
            let open = Map::of(tag)?.maybe("in_open_water", flag)?;
            plainly(move |who, roll| match (open, who) {
                (None, _) => true,
                (Some(open), Who::Slot(pool, slot)) if slot.pool() == BOBBERS => {
                    let real = roll.scene.open.unwrap_or(pool.bobber(slot).open);
                    real == open
                }
                _ => false,
            })
        }
        "type_specific/lightning" => {
            // Strike history lives on the game, outside the entity snapshot.
            let map = Map::of(tag)?;
            map.maybe("blocks_set_on_fire", Bounds::whole)?;
            map.maybe("entity_struck", |tag| EntityTest::read(decoder, tag))?;
            plainly(|_, _| false)
        }
        "type_specific/raider" => {
            let map = Map::of(tag)?;
            let raid = map.maybe("has_raid", flag)?;
            let captain = map.maybe("is_captain", flag)?;
            plainly(move |who, _| {
                let raider = who.mob().filter(|mob| {
                    let kind = StaticRegistry::get("minecraft:entity_type")
                        .and_then(|types| types.id_of(mob.type_id.name()));
                    kind.is_some_and(|id| glowberry_data::tags::entity_type::RAIDERS.contains(id))
                });
                raider.is_some_and(|mob| {
                    let in_raid = mob
                        .extra
                        .as_ref()
                        .is_some_and(|data| data.contains("RaidId"));
                    // One that leads without the banner isn't one yet.
                    let leads = vanilla::illager::is_captain(mob)
                        && who
                            .worn("head")
                            .is_some_and(|worn| vanilla::illager::is_ominous(&worn));
                    raid.unwrap_or(false) == in_raid && captain.unwrap_or(false) == leads
                })
            })
        }
        "type_specific/sheep" => {
            let sheared = Map::of(tag)?.maybe("sheared", flag)?;
            plainly(move |who, _| {
                let sheep = who.mob().filter(|m| m.type_id.name() == "minecraft:sheep");
                sheep
                    .is_some_and(|mob| sheared.is_none_or(|wanted| vanilla::sheared(mob) == wanted))
            })
        }
        _ => Err(unknown_type("minecraft:entity_sub_predicate_type", key)),
    }
}

const PARTS: [&str; 8] = [
    "mainhand", "offhand", "head", "chest", "legs", "feet", "body", "saddle",
];

fn below(who: Who<'_>, reach: f64) -> Point {
    let [x, y, z] = who.position();
    [x, y - reach, z]
}

fn targeted<'a>(who: Who<'a>, cast: &Cast<'a>) -> Option<Who<'a>> {
    let mob = who.mob()?;
    if mob.ty.hostile.is_some() && mob.goal_target != 0 {
        return cast.find(mob.goal_target);
    }
    let uuid = anger(mob)?.target?;
    let player = cast.players.iter().find(|p| p.uuid.as_u128() == uuid);
    if let Some(player) = player {
        return Some(Who::Player(player));
    }
    let pool = cast.entities?;
    let slot = pool
        .all_slots()
        .find(|&slot| !pool.removed(slot) && pool.identity(slot).1 == uuid)?;
    Some(Who::Slot(pool, slot))
}

pub(super) struct Distance([Option<Bounds>; 5]);

impl Distance {
    pub fn read(tag: &Tag) -> Decoded<Self> {
        let map = Map::of(tag)?;
        let mut axes = [None; 5];
        for (axis, key) in axes
            .iter_mut()
            .zip(["x", "y", "z", "horizontal", "absolute"])
        {
            *axis = map.maybe(key, Bounds::read)?;
        }
        Ok(Self(axes))
    }

    fn passes(&self, a: Point, b: Point) -> bool {
        let [x, y, z] = std::array::from_fn(|i| (a[i] - b[i]).abs());
        let horizontal = x.hypot(z);
        let far = [x, y, z, horizontal, horizontal.hypot(y)];
        let mut asked = self.0.iter().zip(far);
        asked.all(|(bounds, far)| bounds.is_none_or(|bounds| bounds.hold(far)))
    }
}

/// Speeds are in blocks a second.
fn movement(tag: &Tag) -> Decoded<Ask> {
    let map = Map::of(tag)?;
    let mut wanted = Vec::new();
    for (i, key) in [
        "x",
        "y",
        "z",
        "speed",
        "horizontal_speed",
        "vertical_speed",
        "fall_distance",
    ]
    .into_iter()
    .enumerate()
    {
        if let Some(bounds) = map.maybe(key, Bounds::read)? {
            wanted.push((i, bounds));
        }
    }
    boxed(move |who, roll| {
        if wanted.is_empty() {
            return Ok(true);
        }
        let (velocity, fall) = match (who, who.mob()) {
            (Who::Player(player), _) => (player.known_movement, player.vitals.fall_distance),
            (_, Some(mob)) => (mob.vel, mob.fall),
            // The others keep these each in its own way, but save them alike.
            _ => {
                roll.spend(200)?;
                let saved = who.nbt(roll.scene).unwrap_or_default();
                let motion = saved.double_list("Motion");
                let mut velocity = [0.0; 3];
                for (axis, speed) in velocity.iter_mut().zip(motion.into_iter().flatten()) {
                    *axis = speed;
                }
                (velocity, saved.double("fall_distance").unwrap_or(0.0))
            }
        };
        let [x, y, z] = velocity.map(|speed| speed * 20.0);
        let flat = x.hypot(z);
        let real = [x, y, z, flat.hypot(y), flat, y.abs(), fall];
        Ok(wanted.iter().all(|&(i, bounds)| bounds.hold(real[i])))
    })
}

struct EffectTest {
    id: u32,
    amplifier: Option<Bounds>,
    duration: Option<Bounds>,
    ambient: Option<bool>,
    visible: Option<bool>,
}

fn effects(tag: &Tag) -> Decoded<Ask> {
    let mut wanted = Vec::new();
    for (name, test) in Map::of(tag)?.fields.iter() {
        let map = Map::of(test)?;
        wanted.push(EffectTest {
            id: entry("minecraft:mob_effect", &Tag::string(name))?,
            amplifier: map.maybe("amplifier", Bounds::whole)?,
            duration: map.maybe("duration", Bounds::whole)?,
            ambient: map.maybe("ambient", flag)?,
            visible: map.maybe("visible", flag)?,
        });
    }
    let registry = crate::effects::EffectId::registry();
    plainly(move |who, _| {
        let Some(effects) = who.effects() else {
            return false;
        };
        wanted.iter().all(|test: &EffectTest| {
            effects
                .iter()
                .find(|effect| registry.id_of(effect.id.name()) == Some(test.id))
                .is_some_and(|effect| {
                    test.amplifier
                        .is_none_or(|n| n.hold(effect.amplifier.into()))
                        && test.duration.is_none_or(|n| n.hold(effect.duration.into()))
                        && test.ambient.is_none_or(|on| effect.ambient() == on)
                        && test.visible.is_none_or(|on| effect.visible() == on)
                })
        })
    })
}

const FLAGS: [&str; 8] = [
    "is_on_ground",
    "is_on_fire",
    "is_sneaking",
    "is_sprinting",
    "is_swimming",
    "is_baby",
    "is_in_water",
    "is_fall_flying",
];

fn flags(tag: &Tag) -> Decoded<Ask> {
    let map = Map::of(tag)?;
    let mut wanted = Vec::new();
    for (i, key) in FLAGS.into_iter().chain(["is_flying"]).enumerate() {
        if let Some(on) = map.maybe(key, flag)? {
            wanted.push((i, on));
        }
    }
    boxed(move |who, roll| {
        all(&wanted, |&(i, on)| {
            let player = who.player();
            let real = match i {
                0 => who.on_ground(),
                1 => on_fire(who, roll)?,
                2 => player.is_some_and(|p| p.sneaking),
                3 => player.is_some_and(|p| p.sprinting),
                4 => player.is_some_and(|p| p.motion.swimming()),
                5 => match (who.mob(), who.stand()) {
                    (Some(mob), _) => mob.age < 0,
                    (_, Some(stand)) => stand.is(stand::Flags::SMALL),
                    // Only what lives can be told apart by age.
                    _ if !who.living() => return Ok(true),
                    _ => false,
                },
                6 => who
                    .bounds()
                    .is_some_and(|bounds| in_water(roll.scene, &bounds)),
                7 => player.is_some_and(|p| p.gliding()),
                _ => player.is_some_and(|p| p.flying),
            };
            Ok(real == on)
        })
    })
}

/// All that somebody saves, for the steps that takes.
fn read(who: Who<'_>, roll: &Roll<'_>) -> Ran<Option<Compound>> {
    roll.spend(200)?;
    let saved = who.nbt(roll.scene);
    saved.as_ref().map_or(Ok(()), super::spend_data)?;
    Ok(saved)
}

fn on_fire(who: Who<'_>, roll: &Roll<'_>) -> Ran<bool> {
    Ok(match (who, who.mob()) {
        (Who::Player(player), _) => player.projectile_fire > 0,
        (_, Some(mob)) => mob.fire > 0,
        _ => read(who, roll)?.is_some_and(|saved| {
            saved.int("Fire").is_some_and(|ticks| ticks > 0)
                || saved.bool("HasVisualFire") == Some(true)
        }),
    })
}

fn in_water(scene: &Scene<'_>, bounds: &Aabb) -> bool {
    let low = bounds.min.map(|n| physics::cell(n + 0.001));
    let high = bounds.max.map(|n| physics::cell(n - 0.001));
    let size = |i: usize| i64::from(high[i]) - i64::from(low[i]) + 1;
    // Nothing alive is this big. A display can be made to be.
    if (0..3).any(|i| size(i) > 16) {
        return false;
    }
    (low[0]..=high[0]).any(|x| {
        (low[1]..=high[1]).any(|y| {
            (low[2]..=high[2]).any(|z| {
                let fluid = physics::fluid_at(scene.world, BlockPos::new(x, y, z));
                fluid.is_some_and(|(top, water)| water && top >= bounds.min[1] + 0.001)
            })
        })
    })
}

// Definitions are decoded on the game thread and the pack worker. Neither
// should keep a world alive just to check the registered component names.
thread_local! {
    static MOBS: RefCell<Weak<MobRegistry>> = const { RefCell::new(Weak::new()) };
}

pub(crate) fn bind_mobs(mobs: Weak<MobRegistry>) -> Weak<MobRegistry> {
    MOBS.replace(mobs)
}

/// The components an entity has, or the one of a variant it could have.
fn components(tag: &Tag) -> Decoded<Ask> {
    let mut test = ComponentTest::read(Map::of(tag)?)?;
    test.name_variants();
    let mobs = MOBS.with_borrow(Weak::upgrade);
    let known = |name: &str| {
        matches!(
            name,
            "minecraft:custom_name" | "minecraft:custom_data" | "minecraft:painting/variant"
        ) || mobs
            .as_ref()
            .is_some_and(|types| types.supplies_component(name))
    };
    if let Some(name) = test.names().find(|name| !known(name)) {
        return Err(super::decode::unsupported(&format!(
            "asking an entity about its {name} component"
        )));
    }
    boxed(move |who, _| test.passes(|id| who.component(id), None))
}

fn tags(tag: &Tag) -> Decoded<Ask> {
    let map = Map::of(tag)?;
    let read = |key| {
        map.maybe(key, |tag| {
            list(tag)?
                .iter()
                .map(|tag| text(tag).map(Box::<str>::from))
                .collect::<Decoded<Vec<_>>>()
        })
    };
    let (all, any, none) = (read("all_of")?, read("any_of")?, read("none_of")?);
    plainly(move |who, _| {
        let own = who.extra().and_then(|data| data.list("Tags"));
        let own = own.unwrap_or_default();
        let has = |wanted: &str| own.iter().any(|tag| tag.as_str() == Some(wanted));
        all.as_ref()
            .is_none_or(|names| names.iter().all(|name| has(name)))
            && any
                .as_ref()
                .is_none_or(|names| names.iter().any(|name| has(name)))
            && !none
                .as_ref()
                .is_some_and(|names| names.iter().any(|name| has(name)))
    })
}

enum Done {
    Whole(bool),
    Parts(Vec<(Box<str>, bool)>),
}

fn player(decoder: &mut Decoder, tag: &Tag) -> Decoded<Ask> {
    let map = Map::of(tag)?;
    let modes = map.maybe("gamemode", |tag| {
        let names = list(tag)?.iter().map(|tag| {
            let name = text(tag)?;
            glowberry_protocol::packets::play::GameMode::from_name(name)
                .ok_or_else(|| format!("Unknown game mode: {name}"))
        });
        names.collect::<Decoded<Vec<_>>>()
    })?;
    let level = map.maybe("level", Bounds::whole)?;
    let food = map.maybe("food", |tag| {
        let food = Map::of(tag)?;
        Ok((
            food.maybe("level", Bounds::whole)?,
            food.maybe("saturation", Bounds::read)?,
        ))
    })?;
    let recipes = map.maybe("recipes", |tag| {
        let recipes = Map::of(tag)?.fields.iter();
        recipes
            .map(|(name, known)| Ok((identifier(name)?.into_owned(), flag(known)?)))
            .collect::<Decoded<Vec<_>>>()
    })?;
    let advancements = map.maybe("advancements", |tag| {
        let wanted = Map::of(tag)?.fields.iter();
        wanted
            .map(|(name, done)| {
                let done = match done.as_compound() {
                    Some(parts) => Done::Parts(
                        parts
                            .iter()
                            .map(|(part, done)| Ok((part.into(), flag(done)?)))
                            .collect::<Decoded<_>>()?,
                    ),
                    None => Done::Whole(flag(done)?),
                };
                Ok((identifier(name)?.into_owned(), done))
            })
            .collect::<Decoded<Vec<_>>>()
    })?;
    let stats = map.maybe("stats", |tag| {
        let stats = list(tag)?.iter().map(|tag| {
            let stat = Map::of(tag)?;
            let kind = entry("minecraft:stat_type", stat.need("type")?)? as u8;
            let registry = crate::player_data::statistics::registry(kind)
                .ok_or_else(|| format!("Unknown statistic: {}", shown(tag)))?;
            let name = identifier(text(stat.need("stat")?)?)?;
            let id = registry
                .id_of(&name)
                .ok_or_else(|| format!("Unknown statistic: {name}"))?;
            Ok((kind, id as u16, stat.maybe("value", Bounds::whole)?))
        });
        stats.collect::<Decoded<Vec<_>>>()
    })?;
    let input = map.maybe("input", |tag| {
        let keys = Map::of(tag)?;
        let mut wanted = (0u8, 0u8);
        for (bit, key) in [
            "forward", "backward", "left", "right", "jump", "sneak", "sprint",
        ]
        .into_iter()
        .enumerate()
        {
            if let Some(on) = keys.maybe(key, flag)? {
                wanted.0 |= 1 << bit;
                wanted.1 |= u8::from(on) << bit;
            }
        }
        Ok(wanted)
    })?;
    let looking = map.maybe("looking_at", |tag| EntityTest::read(decoder, tag))?;
    boxed(move |who, roll| {
        let Who::Player(player) = who else {
            return Ok(false);
        };
        let passes = modes
            .as_ref()
            .is_none_or(|modes| modes.contains(&player.game_mode))
            && level.is_none_or(|level| level.hold(player.experience.level.into()))
            && food.is_none_or(|(level, saturation)| {
                level.is_none_or(|n| n.hold(player.vitals.food.into()))
                    && saturation.is_none_or(|n| n.hold(player.vitals.saturation.into()))
            })
            && stats.iter().flatten().all(|&(family, id, bounds)| {
                let value = Statistics::get(&player.statistics, family, id);
                bounds.is_none_or(|bounds| bounds.hold(value.into()))
            })
            && recipes.iter().flatten().all(|(name, known)| {
                let book = player.inventory.recipe_book();
                let real = glowberry_data::recipe_book::book_recipe(name)
                    .is_some_and(|recipe| book.knows(recipe));
                real == *known
            })
            && advancements
                .iter()
                .flatten()
                .all(|(name, wanted)| done(player, name, wanted))
            && input.is_none_or(|(asked, on)| player.controls.input.0 & asked == on);
        let Some(test) = looking.as_ref().filter(|_| passes) else {
            return Ok(passes);
        };
        roll.spend(200)?;
        match seen(player, roll.scene) {
            Some(seen) => test.passes(seen, roll),
            None => Ok(false),
        }
    })
}

fn done(player: &super::Player, name: &str, wanted: &Done) -> bool {
    use glowberry_data::advancements as tree;
    // One there isn't is neither done nor not done.
    let Some(index) = tree::find(name) else {
        return false;
    };
    match wanted {
        Done::Whole(done) => player.progress.done(index) == *done,
        Done::Parts(parts) => parts.iter().all(|(part, done)| {
            let mut criteria = tree::get(index).criteria();
            let criterion = criteria.find(|&at| tree::criterion_name(at) == &**part);
            criterion.is_some_and(|at| player.progress.saved.has(at) == *done)
        }),
    }
}

/// The nearest thing in the player's view that nothing solid hides.
fn seen<'a>(player: &'a super::Player, scene: &Scene<'a>) -> Option<Who<'a>> {
    let pool = scene.cast.entities?;
    let slot = crate::game::advancements::in_sight(player, scene.world, pool)?;
    Some(Who::Slot(pool, slot))
}

impl super::Player {
    /// Their profile as a player head keeps it.
    pub(super) fn saved_profile(&self) -> Compound {
        let mut profile = Compound::new()
            .with("name", self.name.clone())
            .with("id", crate::entity::saved::uuid_words(self.uuid.as_u128()));
        if !self.properties.is_empty() {
            let properties = self.properties.iter().map(|property| {
                let mut saved = Compound::new()
                    .with("name", property.name.clone())
                    .with("value", property.value.clone());
                if let Some(signature) = &property.signature {
                    saved.insert("signature", signature.clone());
                }
                saved.into()
            });
            profile.insert("properties", properties.collect::<Vec<Tag>>());
        }
        profile
    }
}
