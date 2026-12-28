//! Predicates: the conditions of tables and modifiers, and what `execute if
//! predicate` and selectors ask.

use glowberry_data::definitions::Kind;
use glowberry_nbt::Tag;
use glowberry_protocol::packets::block::BlockPos;
use smallvec::SmallVec;

use super::{
    Definition, Point, Ran, Roll, Scene, Who, all, any,
    decode::{
        Bounds, Decoded, Decoder, Map, Names, double, entry, flag, identifier, integer, list, many,
        plain, shown, text, unknown, unknown_type,
    },
    entity::{EntityTest, Person},
    item::{ComponentTest, ItemTest, custom_data},
    numbers::{Limits, Number, optional_flag, score_of},
};
use crate::{
    container::enchanting::EnchantRandom,
    entity::physics,
    game::{advancements, storage::lock},
    loot,
    world::{Dimension, chunk::ChunkPos},
};

type Ask = dyn Fn(&mut Roll<'_>) -> Ran<bool>;

pub(crate) struct Test {
    /// The steps it takes, besides those of the tests in it.
    steps: u32,
    ask: Box<Ask>,
}

pub(super) type Tests = Box<[Test]>;

impl Definition for Test {
    const KIND: Kind = Kind::Predicate;

    fn read(decoder: &mut Decoder, tag: &Tag) -> Decoded<Self> {
        if let Some(name) = tag.as_str() {
            let named = decoder.refer::<Self>(name)?;
            return on(move |roll| match named.get() {
                Some(test) => test.passes(roll),
                None => Ok(false),
            });
        }
        let map = Map::of(tag)?;
        let id = map.kind()?;
        let (mut test, steps) = decoder.weigh(tag, |decoder| {
            decoder.nest(|decoder| decoder.asking(|decoder| read(decoder, &id, map)))
        })?;
        test.steps = steps;
        Ok(test)
    }
}

impl Test {
    pub fn passes(&self, roll: &mut Roll<'_>) -> Ran<bool> {
        roll.spend(self.steps)?;
        (self.ask)(roll)
    }

    /// The `condition` of a pool, an entry or a modifier.
    pub(super) fn of(decoder: &mut Decoder, map: Map<'_>) -> Decoded<Option<Self>> {
        map.maybe("condition", |tag| Self::read(decoder, tag))
    }
}

/// Whether what may have a condition gets past it.
pub(super) fn clear(test: &Option<Test>, roll: &mut Roll<'_>) -> Ran<bool> {
    test.as_ref().map_or(Ok(true), |test| test.passes(roll))
}

fn on(test: impl Fn(&mut Roll<'_>) -> Ran<bool> + 'static) -> Decoded<Test> {
    Ok(Test {
        steps: 1,
        ask: Box::new(test),
    })
}

fn terms(decoder: &mut Decoder, map: Map<'_>) -> Decoded<Tests> {
    let terms = many(map.need("terms")?).iter();
    terms.map(|tag| Test::read(decoder, tag)).collect()
}

fn read(decoder: &mut Decoder, id: &str, map: Map<'_>) -> Decoded<Test> {
    match plain(id) {
        "all_of" => {
            let terms = terms(decoder, map)?;
            on(move |roll| all(&terms, |test| test.passes(roll)))
        }
        "any_of" => {
            let terms = terms(decoder, map)?;
            on(move |roll| any(&terms, |test| test.passes(roll)))
        }
        "inverted" => {
            let term = Test::read(decoder, map.need("term")?)?;
            on(move |roll| Ok(!term.passes(roll)?))
        }
        "random_chance" => {
            let chance = Number::<f32>::read(decoder, map.need("chance")?)?;
            on(move |roll| {
                let chance = chance.or_zero(roll)?;
                Ok(roll.fraction() < chance)
            })
        }
        "random_chance_with_enchanted_bonus" => enchanted_chance(map),
        "table_bonus" => {
            let enchantment = entry("minecraft:enchantment", map.need("enchantment")?)?;
            let chances = list(map.need("chances")?)?.iter();
            let chances = chances.map(|tag| Ok(double(tag)? as f32));
            let chances = chances.collect::<Decoded<Vec<_>>>()?;
            let Some(last) = chances.len().checked_sub(1) else {
                return Err("List must have contents".into());
            };
            on(move |roll| {
                let level = roll.scene.tool.map_or(0, |tool| level(tool, enchantment));
                Ok(roll.fraction() < chances[usize::from(level).min(last)])
            })
        }
        "survives_explosion" => on(|roll| {
            let radius = roll.scene.explosion;
            Ok(radius.is_none_or(|radius| roll.fraction() <= radius.recip()))
        }),
        "killed_by_player" => on(|roll| {
            let cast = &roll.scene.cast;
            let victim = cast.this.and_then(Who::mob);
            Ok(cast.hunter.is_some() || victim.is_some_and(|mob| mob.player_damage_ticks > 0))
        }),
        "match_tool" => {
            let test = map.maybe("predicate", ItemTest::read)?;
            on(move |roll| {
                let Some(tool) = roll.scene.tool else {
                    return Ok(false);
                };
                test.as_ref().map_or(Ok(true), |test| test.passes(tool))
            })
        }
        "match_block" => {
            let test = BlockTest::read(map)?;
            on(move |roll| Ok(roll.scene.state.is_some_and(|state| test.fits(state))))
        }
        "location_check" => {
            let place = map.maybe("predicate", LocationTest::read)?;
            let mut offset = [0.0; 3];
            for (by, key) in offset.iter_mut().zip(["offsetX", "offsetY", "offsetZ"]) {
                *by = f64::from(map.maybe(key, integer)?.unwrap_or(0));
            }
            on(move |roll| {
                let origin = roll.scene.origin;
                let at = std::array::from_fn(|i| origin[i] + offset[i]);
                place
                    .as_ref()
                    .map_or(Ok(true), |place| place.passes(roll, at))
            })
        }
        "weather_check" => {
            let raining = optional_flag(map, "raining")?;
            let thundering = optional_flag(map, "thundering")?;
            on(move |roll| {
                let world = roll.scene.world;
                Ok(raining.is_none_or(|on| world.is_raining() == on)
                    && thundering.is_none_or(|on| world.is_thundering() == on))
            })
        }
        "time_check" => time(decoder, map),
        "entity_properties" => {
            let who = Person::read(decoder, map.need("entity")?)?;
            let test = map.maybe("predicate", |tag| EntityTest::read(decoder, tag))?;
            on(move |roll| {
                let Some(who) = who.of(&roll.scene.cast) else {
                    return Ok(false);
                };
                test.as_ref()
                    .map_or(Ok(true), |test| test.passes(who, roll))
            })
        }
        "entity_scores" => scores(decoder, map),
        "damage_source_properties" => damage(decoder, map),
        "int_value_check" => {
            let value = Number::<i32>::read(decoder, map.need("value")?)?;
            let limits = Limits::read(decoder, map.need("test")?)?;
            on(move |roll| {
                let value = value.or_zero(roll)?;
                limits.hold(value, roll)
            })
        }
        "float_value_check" => {
            let value = Number::<f32>::read(decoder, map.need("value")?)?;
            let limits = Limits::read(decoder, map.need("test")?)?;
            on(move |roll| {
                let value = value.or_zero(roll)?;
                limits.hold(value, roll)
            })
        }
        "enchantment_active_check" => {
            flag(map.need("active")?)?;
            // Only an enchantment's own effects know.
            on(|_| Ok(false))
        }
        "environment_attribute_check" => {
            let check = super::environment::check(map)?;
            on(move |roll| Ok(check.matches(roll.scene)))
        }
        _ => Err(unknown_type("minecraft:loot_condition_type", id)),
    }
}

pub(super) fn level(stack: &glowberry_protocol::item::ItemStack, enchantment: u32) -> u8 {
    crate::enchantments::list(stack, false)
        .iter()
        .find(|e| e.id == enchantment as i32)
        .map_or(0, |e| e.level)
}

/// The level somebody's gear gives them, where the enchantment works.
pub(super) fn wielded(who: Who<'_>, enchantment: u32) -> u8 {
    const GEAR: [&str; 8] = [
        "weapon.mainhand",
        "weapon.offhand",
        "armor.feet",
        "armor.legs",
        "armor.chest",
        "armor.head",
        "armor.body",
        "saddle",
    ];
    let Some(entry) = glowberry_data::enchantments::definition(enchantment as i32) else {
        return 0;
    };
    let slots: SmallVec<[usize; 8]> = GEAR
        .iter()
        .enumerate()
        .filter(|(i, _)| entry.slots & (1 << i) != 0)
        .filter_map(|(_, name)| crate::game::commands::slots::number(name))
        .collect();
    let worn = who.stacks(&slots);
    let levels = worn.iter().map(|(_, stack)| level(stack, enchantment));
    levels.max().unwrap_or(0)
}

fn enchanted_chance(map: Map<'_>) -> Decoded<Test> {
    let enchantment = entry("minecraft:enchantment", map.need("enchantment")?)?;
    let without = double(map.need("unenchanted_chance")?)? as f32;
    let with = levelled(map.need("enchanted_chance")?)?;
    on(move |roll| {
        let attacker = roll.scene.cast.attacker;
        let level = attacker.map_or(0, |who| wielded(who, enchantment));
        let chance = if level > 0 {
            with(level.into())
        } else {
            without
        };
        Ok(roll.fraction() < chance)
    })
}

type Levelled = Box<dyn Fn(i32) -> f32>;

/// A value that goes by an enchantment's level.
pub(super) fn levelled(tag: &Tag) -> Decoded<Levelled> {
    fn read(tag: &Tag, depth: u8) -> Decoded<Levelled> {
        if let Some(value) = tag.as_double() {
            return Ok(Box::new(move |_| value as f32));
        }
        if depth == 0 {
            return Err("Nested too deep".into());
        }
        let map = Map::of(tag)?;
        let id = map.kind()?;
        let number = |key| Ok::<_, String>(double(map.need(key)?)? as f32);
        let part = |key| read(map.need(key)?, depth - 1);
        Ok(match plain(&id) {
            "linear" => {
                let (base, step) = (number("base")?, number("per_level_above_first")?);
                Box::new(move |level| base + step * (level - 1) as f32)
            }
            "clamped" => {
                let (value, min, max) = (part("value")?, number("min")?, number("max")?);
                if min >= max {
                    return Err(format!(
                        "Max must be larger than min, min: {min}, max: {max}"
                    ));
                }
                Box::new(move |level| value(level).clamp(min, max))
            }
            "fraction" => {
                let (above, under) = (part("numerator")?, part("denominator")?);
                Box::new(move |level| match under(level) {
                    0.0 => 0.0,
                    under => above(level) / under,
                })
            }
            "exponent" => {
                let (base, power) = (part("base")?, part("power")?);
                Box::new(move |level| f64::from(base(level)).powf(f64::from(power(level))) as f32)
            }
            "levels_squared" => {
                let added = number("added")?;
                Box::new(move |level| level.wrapping_mul(level) as f32 + added)
            }
            "lookup" => {
                let values = list(map.need("values")?)?.iter();
                let values = values.map(|tag| Ok(double(tag)? as f32));
                let values = values.collect::<Decoded<Vec<_>>>()?;
                let fallback = part("fallback")?;
                Box::new(move |level| {
                    let known = usize::try_from(level - 1).ok().and_then(|i| values.get(i));
                    known.copied().unwrap_or_else(|| fallback(level))
                })
            }
            _ => {
                return Err(unknown_type(
                    "minecraft:enchantment_level_based_value_type",
                    &id,
                ));
            }
        })
    }
    read(tag, 32)
}

fn time(decoder: &mut Decoder, map: Map<'_>) -> Decoded<Test> {
    let name = identifier(text(map.need("clock")?)?)?;
    let clock = glowberry_data::world_clock_id(&name)
        .ok_or_else(|| unknown("minecraft:world_clock", &name))?;
    let limits = Limits::<i32>::read(decoder, map.need("value")?)?;
    let period = map.maybe("period", |tag| {
        tag.as_long().map_or_else(|| Err("Not a number".into()), Ok)
    })?;
    on(move |roll| {
        let mut ticks = roll.scene.level.clock(clock).total_ticks;
        match period {
            // Vanilla divides by it, which takes the command down.
            Some(0) => {
                roll.scene.failed.set(true);
                return Ok(false);
            }
            Some(period) => ticks = ticks.wrapping_rem(period),
            None => {}
        }
        limits.hold(ticks as i32, roll)
    })
}

fn scores(decoder: &mut Decoder, map: Map<'_>) -> Decoded<Test> {
    let who = Person::read(decoder, map.need("entity")?)?;
    let mut wanted = Vec::new();
    for (objective, limits) in Map::of(map.need("scores")?)?.fields.iter() {
        wanted.push((
            Box::<str>::from(objective),
            Limits::<i32>::read(decoder, limits)?,
        ));
    }
    on(move |roll| {
        let scene = roll.scene;
        let Some(who) = who.of(&scene.cast) else {
            return Ok(false);
        };
        let holder = who.holder();
        all(&wanted, |(objective, limits)| {
            match score_of(scene, &holder, objective) {
                Some(score) => limits.hold(score, roll),
                None => Ok(false),
            }
        })
    })
}

fn damage(decoder: &mut Decoder, map: Map<'_>) -> Decoded<Test> {
    let mut tags = Vec::new();
    let (mut source, mut direct_test, mut near) = (None, None, None);
    if let Some(test) = map.get("predicate") {
        let test = Map::of(test)?;
        for tag in test.maybe("tags", list)?.unwrap_or_default() {
            let tag = Map::of(tag)?;
            let kinds = Names::read("minecraft:damage_type", tag.need("id")?)?;
            tags.push((kinds, flag(tag.need("expected")?)?));
        }
        source = test.maybe("source_entity", |tag| EntityTest::read(decoder, tag))?;
        direct_test = test.maybe("direct_entity", |tag| EntityTest::read(decoder, tag))?;
        near = optional_flag(test, "is_direct")?;
    }
    on(move |roll| {
        let cast = roll.scene.cast;
        let Some(kind) = cast.damage else {
            return Ok(false);
        };
        let (attacker, direct) = match cast.unsourced {
            true => (None, None),
            false => (cast.attacker, cast.direct),
        };
        let same = match (attacker, direct) {
            (Some(a), Some(b)) => a.holder() == b.holder(),
            (None, None) => true,
            _ => false,
        };
        let mut asks = |test: &Option<EntityTest>, who: Option<Who<'_>>| match (test, who) {
            (Some(test), Some(who)) => test.passes(who, roll),
            (test, _) => Ok(test.is_none()),
        };
        Ok(tags
            .iter()
            .all(|(kinds, expected)| kinds.has(kind.id() as u32) == *expected)
            && asks(&source, attacker)?
            && asks(&direct_test, direct)?
            && near.is_none_or(|near| near == same))
    })
}

pub(super) struct BlockTest {
    blocks: Option<Names>,
    state: Option<Tag>,
}

impl BlockTest {
    fn read(map: Map<'_>) -> Decoded<Self> {
        let state = map.maybe("state", |tag| {
            for (_, value) in Map::of(tag)?.fields.iter() {
                if value.as_str().is_none() {
                    let range = Map::of(value)?;
                    range.maybe("min", text)?;
                    range.maybe("max", text)?;
                }
            }
            Ok(tag.clone())
        })?;
        Ok(Self {
            blocks: map.maybe("blocks", |tag| Names::read("minecraft:block", tag))?,
            state,
        })
    }

    fn fits(&self, state: glowberry_data::BlockState) -> bool {
        self.blocks
            .as_ref()
            .is_none_or(|blocks| blocks.has(u32::from(state.block().0)))
            && self
                .state
                .as_ref()
                .is_none_or(|wanted| advancements::properties(wanted, state))
    }
}

struct FluidTest {
    fluids: Option<Names>,
    levels: [u16; 2],
}

/// One level mask each for flowing fluid and sources. Bit zero is empty
/// fluid, which has no properties even for an open range.
fn fluid_levels(tag: &Tag) -> Decoded<[u16; 2]> {
    let mut levels = [u16::MAX; 2];
    for (key, value) in Map::of(tag)?.fields.iter() {
        let (min, max) = if let Some(exact) = value.as_str() {
            (Some(exact), Some(exact))
        } else {
            let range = Map::of(value)?;
            (range.maybe("min", text)?, range.maybe("max", text)?)
        };
        let allows = |n: u8, parse: fn(&str) -> Option<u8>| {
            min.is_none_or(|s| parse(s).is_some_and(|v| v <= n))
                && max.is_none_or(|s| parse(s).is_some_and(|v| v >= n))
        };
        let level = |s: &str| s.parse::<u8>().ok().filter(|n| (1..=8).contains(n));
        let source = |s: &str| s.parse::<bool>().ok().map(u8::from);
        match key {
            "level" => {
                let mask = (1..=8)
                    .filter(|&n| allows(n, level))
                    .fold(0, |bits, n| bits | (1 << n));
                levels = levels.map(|bits| bits & mask);
            }
            "source" => {
                for (i, bits) in levels.iter_mut().enumerate() {
                    *bits &= if allows(i as u8, source) { !1 } else { 0 };
                }
            }
            _ => levels = [0; 2],
        }
    }
    Ok(levels)
}

pub(super) struct LocationTest {
    position: [Option<Bounds>; 3],
    biomes: Option<Names>,
    structures: Option<Vec<&'static str>>,
    dimension: Option<Option<Dimension>>,
    smokey: Option<bool>,
    light: [Option<Bounds>; 2],
    block: Option<(BlockTest, Option<Tag>, ComponentTest)>,
    fluid: Option<FluidTest>,
    sky: Option<bool>,
}

impl LocationTest {
    pub fn read(tag: &Tag) -> Decoded<Self> {
        let map = Map::of(tag)?;
        let mut position = [None; 3];
        if let Some(axes) = map.get("position") {
            let axes = Map::of(axes)?;
            for (axis, key) in position.iter_mut().zip(["x", "y", "z"]) {
                *axis = axes.maybe(key, Bounds::read)?;
            }
        }
        let mut light = [None; 2];
        if let Some(levels) = map.get("light") {
            let levels = Map::of(levels)?;
            for (level, key) in light.iter_mut().zip(["light", "sky"]) {
                *level = levels.maybe(key, Bounds::whole)?;
            }
        }
        Ok(Self {
            position,
            light,
            biomes: map.maybe("biomes", |tag| Names::read("minecraft:worldgen/biome", tag))?,
            structures: map.maybe("structures", structures)?,
            dimension: map.maybe("dimension", |tag| {
                let name = identifier(text(tag)?)?;
                Ok(Dimension::from_id(&name))
            })?,
            smokey: optional_flag(map, "smokey")?,
            block: map.maybe("block", |tag| {
                let map = Map::of(tag)?;
                Ok((
                    BlockTest::read(map)?,
                    map.maybe("nbt", custom_data)?,
                    ComponentTest::read(map)?,
                ))
            })?,
            fluid: map.maybe("fluid", |tag| {
                let map = Map::of(tag)?;
                Ok(FluidTest {
                    fluids: map.maybe("fluids", |tag| Names::read("minecraft:fluid", tag))?,
                    levels: map.maybe("state", fluid_levels)?.unwrap_or([u16::MAX; 2]),
                })
            })?,
            sky: optional_flag(map, "can_see_sky")?,
        })
    }

    pub fn passes(&self, roll: &mut Roll<'_>, at: Point) -> Ran<bool> {
        let scene = roll.scene;
        let mut axes = self.position.iter().zip(at);
        if !axes.all(|(bounds, at)| bounds.is_none_or(|bounds| bounds.hold(at))) {
            return Ok(false);
        }
        let world = scene.world;
        if let Some(dimension) = self.dimension
            && dimension != Some(world.dimension())
        {
            return Ok(false);
        }
        let [x, y, z] = at.map(physics::cell);
        let pos = BlockPos::new(x, y, z);
        let loaded = world.loaded(ChunkPos::of_block(pos)).is_some()
            && (world.min_y()..=world.max_y()).contains(&y);
        // These all need the block to be there to look at.
        Ok(self
            .biomes
            .as_ref()
            .is_none_or(|biomes| loaded && biomes.has(u32::from(world.biome([x, y, z]))))
            && self.structures.as_ref().is_none_or(|names| {
                loaded && names.iter().any(|name| world.inside_structure(pos, name))
            })
            && self.smokey.is_none_or(|smokey| {
                loaded && smokey == crate::block::hive::smoke_from(pos, |pos| world.block(pos))
            })
            && self.light[0].is_none_or(|level| {
                loaded && level.hold(world.sky_light(pos).max(world.block_light(pos)).into())
            })
            && self.light[1].is_none_or(|level| loaded && level.hold(world.sky_light(pos).into()))
            && match &self.block {
                Some(test) => loaded && block(test, scene, pos)?,
                None => true,
            }
            && self.fluid.as_ref().is_none_or(|test| {
                if !loaded {
                    return false;
                }
                let fluid = world.block(pos).data().fluid;
                test.fluids
                    .as_ref()
                    .is_none_or(|fluids| fluids.has(fluid.kind().0.into()))
                    && test.levels[usize::from(fluid.is_source())] & (1 << fluid.amount()) != 0
            })
            && self
                .sky
                .is_none_or(|sky| loaded && world.sees_sky(pos) == sky))
    }
}

fn block(
    (test, nbt, components): &(BlockTest, Option<Tag>, ComponentTest),
    scene: &Scene<'_>,
    pos: BlockPos,
) -> Ran<bool> {
    let state = scene.state_at(pos);
    if !test.fits(state) {
        return Ok(false);
    }
    if nbt.is_none() && components.is_empty() {
        return Ok(true);
    }
    let Some(entity) = scene.world.block_entity(pos) else {
        return Ok(false);
    };
    let saved = entity.data.save_nbt(pos, scene.world.game_time());
    super::spend_data(&saved)?;
    let passes = components.passes(|id| loot::block_component(state, &saved, id), None)?;
    match nbt {
        Some(wanted) if passes => contains(&Tag::compound(saved), wanted),
        _ => Ok(passes),
    }
}

/// Whether saved data has all that a test wants of it.
pub(super) fn contains(saved: &Tag, wanted: &Tag) -> Ran<bool> {
    super::spend_search(super::bytes(wanted), saved)?;
    Ok(lock::subset(wanted, saved))
}

fn structures(tag: &Tag) -> Decoded<Vec<&'static str>> {
    let mut found = Vec::new();
    for name in many(tag) {
        let written = text(name)?;
        let id = match written.strip_prefix('#') {
            Some(name) => format!("#{}", identifier(name)?),
            None => identifier(written)?.into_owned(),
        };
        let names = glowberry_structures::named(&id)
            .ok_or_else(|| unknown("minecraft:worldgen/structure", &shown(name)))?;
        found.extend_from_slice(names);
    }
    Ok(found)
}
