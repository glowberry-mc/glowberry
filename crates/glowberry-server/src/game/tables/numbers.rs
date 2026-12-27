//! Numbers a definition or a command works out.

use std::{borrow::Cow, rc::Rc};

use glowberry_data::definitions::Kind;
use glowberry_nbt::Tag;

use super::{
    Definition, Ran, Roll, Scene, Stopped,
    conditions::Test,
    decode::{
        Decoded, Decoder, Map, Needs, double, flag, integer, list, many, plain, text, unknown_type,
    },
    entity::Person,
};
use crate::{
    container::enchanting::EnchantRandom,
    game::commands::{self, path::Path},
    loot::LootRandom,
};

/// Why there is no number.
type Why = Cow<'static, str>;

/// What keeps a number from being worked out. Only the first kind can count
/// as a zero.
pub(crate) enum Fault {
    Why(Why),
    Stopped,
}

impl From<Stopped> for Fault {
    fn from(_: Stopped) -> Self {
        Self::Stopped
    }
}

impl<T: Into<Why>> From<T> for Fault {
    fn from(why: T) -> Self {
        Self::Why(why.into())
    }
}

type Worked<T> = Result<T, Fault>;
type Work<T> = Box<dyn Fn(&mut Roll<'_>) -> Worked<T>>;

pub(crate) enum Number<T> {
    Fixed(T),
    /// With the steps it takes, besides those of the numbers in it.
    Worked(u32, Work<T>),
}

const OVERFLOW: &str = "integer overflow";

fn unfit(number: &impl std::fmt::Display) -> Fault {
    format!("Value {number} can't be safely converted to int").into()
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Many {
    Add,
    Mul,
    Max,
    Min,
    Avg,
}

#[derive(Clone, Copy)]
pub(crate) enum Pair {
    Sub,
    Div,
    FloorDiv,
    FloorMod,
    Mod,
    Pow,
    Uniform,
}

/// The two kinds of number share their shapes and differ in how they round
/// and where they run out.
pub(crate) trait Numeric: Copy + PartialOrd + Default + 'static {
    const KIND: Kind;
    /// The registry of its types.
    const TYPES: &'static str;
    fn plain(tag: &Tag) -> Decoded<Self>;
    /// Itself, unless it is out of range.
    fn settle(self) -> Worked<Self> {
        Ok(self)
    }
    fn stored(tag: &Tag) -> Self;
    /// The types only this kind has.
    fn own(decoder: &mut Decoder, kind: &str, map: Map<'_>) -> Option<Decoded<Number<Self>>>;
    fn many(how: Many, inputs: &[Number<Self>], roll: &mut Roll<'_>) -> Worked<Self>;
    fn pair(how: Pair, a: Self, b: Self, roll: &mut Roll<'_>) -> Worked<Self>;
    fn abs(self) -> Worked<Self>;
    fn negate(self) -> Worked<Self>;
}

impl<T: Numeric> Definition for Number<T> {
    const KIND: Kind = T::KIND;

    fn read(decoder: &mut Decoder, tag: &Tag) -> Decoded<Self> {
        if tag.as_double().is_some() {
            return T::plain(tag).map(Self::Fixed);
        }
        if let Some(name) = tag.as_str() {
            let named = decoder.refer::<Self>(name)?;
            return Ok(Self::work(move |roll| match named.get() {
                Some(number) => number.work_out(roll),
                None => Ok(T::default()),
            }));
        }
        Self::written(decoder, tag)
    }

    fn written(decoder: &mut Decoder, tag: &Tag) -> Decoded<Self> {
        let read = decoder.weigh(tag, |decoder| Self::object(decoder, tag));
        let (mut number, cost) = read.map_err(|error| either(&error))?;
        if let Self::Worked(steps, _) = &mut number {
            *steps = cost;
        }
        Ok(number)
    }
}

fn either(error: &str) -> String {
    format!("Failed to parse either. First: Not a number; Second: {error}")
}

impl<T: Numeric> Number<T> {
    fn work(work: impl Fn(&mut Roll<'_>) -> Worked<T> + 'static) -> Self {
        Self::Worked(1, Box::new(work))
    }

    fn work_out(&self, roll: &mut Roll<'_>) -> Worked<T> {
        match self {
            Self::Fixed(number) => number.settle(),
            Self::Worked(steps, work) => {
                roll.spend(*steps)?;
                work(roll)
            }
        }
    }

    /// The number, or why there isn't one.
    pub(crate) fn get(&self, roll: &mut Roll<'_>) -> Ran<Result<T, Why>> {
        match self.work_out(roll) {
            Ok(number) => Ok(Ok(number)),
            Err(Fault::Why(why)) => Ok(Err(why)),
            Err(Fault::Stopped) => Err(Stopped),
        }
    }

    /// What can't be worked out counts as zero.
    pub(super) fn or_zero(&self, roll: &mut Roll<'_>) -> Ran<T> {
        Ok(self.get(roll)?.unwrap_or_default())
    }

    /// A provider written out in full, where a plain number won't do.
    fn object(decoder: &mut Decoder, tag: &Tag) -> Decoded<Self> {
        let map = Map::of(tag)?;
        let id = map.kind()?;
        let kind = plain(&id);
        decoder.nest(|decoder| {
            if let Some(own) = T::own(decoder, kind, map) {
                return own;
            }
            match kind {
                "constant" => T::plain(map.need("value")?).map(Self::Fixed),
                "add" => Self::many(decoder, map, Many::Add),
                "mul" => Self::many(decoder, map, Many::Mul),
                "max" => Self::many(decoder, map, Many::Max),
                "min" => Self::many(decoder, map, Many::Min),
                "avg" => Self::many(decoder, map, Many::Avg),
                "sub" => Self::pair(decoder, map, Pair::Sub, ["left", "right"]),
                "div" => Self::pair(decoder, map, Pair::Div, ["left", "right"]),
                "mod" => Self::pair(decoder, map, Pair::Mod, ["left", "right"]),
                "pow" => Self::pair(decoder, map, Pair::Pow, ["base", "exponent"]),
                "uniform" => Self::pair(decoder, map, Pair::Uniform, ["min", "max"]),
                "abs" => Self::one(decoder, map, T::abs),
                "negate" => Self::one(decoder, map, T::negate),
                "weighted_list" => Self::weighted(decoder, map),
                "storage" => Self::storage(map),
                "conditional" => Self::conditional(decoder, map),
                "number_dispatcher" => Self::dispatch(decoder, map),
                "environment_attribute" => Err(format!(
                    "{} cannot be converted to an integer",
                    super::environment::key(map)?
                )),
                _ => Err(unknown_type(T::TYPES, &id)),
            }
        })
    }

    fn many(decoder: &mut Decoder, map: Map<'_>, how: Many) -> Decoded<Self> {
        let inputs = many(map.need("inputs")?).iter();
        let inputs = inputs.map(|tag| Self::read(decoder, tag));
        let inputs = inputs.collect::<Decoded<Box<[_]>>>()?;
        Ok(Self::work(move |roll| T::many(how, &inputs, roll)))
    }

    fn pair(decoder: &mut Decoder, map: Map<'_>, how: Pair, keys: [&str; 2]) -> Decoded<Self> {
        let [a, b] = two(
            |decoder| Self::read(decoder, map.need(keys[0])?),
            |decoder| Self::read(decoder, map.need(keys[1])?),
            decoder,
        )
        .map(|(a, b)| [a, b])?;
        Ok(Self::work(move |roll| {
            let (a, b) = (a.get(roll)?, b.get(roll)?);
            T::pair(how, a?, b?, roll)
        }))
    }

    fn one(decoder: &mut Decoder, map: Map<'_>, change: fn(T) -> Worked<T>) -> Decoded<Self> {
        let input = Self::read(decoder, map.need("input")?)?;
        Ok(Self::work(move |roll| change(input.work_out(roll)?)))
    }

    fn weighted(decoder: &mut Decoder, map: Map<'_>) -> Decoded<Self> {
        let mut entries = Vec::new();
        for entry in list(map.need("distribution")?)? {
            let entry = Map::of(entry)?;
            let weight = integer(entry.need("weight")?)?;
            let weight = u32::try_from(weight)
                .map_err(|_| format!("Value must be non-negative: {weight}"))?;
            entries.push((weight, Self::read(decoder, entry.need("data")?)?));
        }
        let total: u64 = entries.iter().map(|&(weight, _)| u64::from(weight)).sum();
        if total == 0 || total > i32::MAX as u64 {
            return Err(
                "Weighted list must contain at least one entry with non-zero weight".to_owned(),
            );
        }
        Ok(Self::work(move |roll| {
            let mut left = roll.below(total as u32);
            for (weight, input) in &entries {
                if left < *weight {
                    return input.work_out(roll);
                }
                left -= weight;
            }
            Ok(T::default())
        }))
    }

    fn storage(map: Map<'_>) -> Decoded<Self> {
        let storage = super::decode::identifier(text(map.need("storage")?)?)?.into_owned();
        // The whole of it is never a number.
        let path = text(map.need("path")?)?;
        if path.is_empty() {
            return Ok(Self::Fixed(T::default()));
        }
        let (path, size) = (read_path(path)?, path.len());
        Ok(Self::work(move |roll| {
            let whole = roll.scene.level.command_storage_tag(&storage);
            // A path can compare all there is with what it looks for.
            whole.map_or(Ok(()), |whole| super::spend_search(size, whole))?;
            let found = whole.and_then(|whole| path.single(whole));
            Ok(found.map_or(T::default(), |tag| T::stored(&tag)))
        }))
    }

    fn conditional(decoder: &mut Decoder, map: Map<'_>) -> Decoded<Self> {
        let condition = map.need("condition")?;
        let test = decoder.asking(|decoder| Test::read(decoder, condition))?;
        let then = Self::read(decoder, map.need("on_true")?)?;
        let other = map.maybe("on_false", |tag| Self::read(decoder, tag))?;
        Ok(Self::work(move |roll| {
            if test.passes(roll)? {
                then.work_out(roll)
            } else {
                other
                    .as_ref()
                    .map_or(Ok(T::default()), |n| n.work_out(roll))
            }
        }))
    }

    fn dispatch(decoder: &mut Decoder, map: Map<'_>) -> Decoded<Self> {
        let mut cases = Vec::new();
        for case in list(map.need("cases")?)? {
            let case = Map::of(case)?;
            let condition = case.need("condition")?;
            let test = decoder.asking(|decoder| Test::read(decoder, condition))?;
            cases.push((test, Self::read(decoder, case.need("value")?)?));
        }
        let default = map.maybe("default", |tag| Self::read(decoder, tag))?;
        Ok(Self::work(move |roll| {
            let mut found = default.as_ref();
            for (test, number) in &cases {
                if test.passes(roll)? {
                    found = Some(number);
                    break;
                }
            }
            found.map_or(Ok(T::default()), |number| number.work_out(roll))
        }))
    }
}

/// Reads two fields, and has something to say about both.
fn two<A, B>(
    first: impl FnOnce(&mut Decoder) -> Decoded<A>,
    second: impl FnOnce(&mut Decoder) -> Decoded<B>,
    decoder: &mut Decoder,
) -> Decoded<(A, B)> {
    match (first(decoder), second(decoder)) {
        (Ok(a), Ok(b)) => Ok((a, b)),
        (Err(a), Err(b)) => Err(format!("{b}; {a}")),
        (Err(e), _) | (_, Err(e)) => Err(e),
    }
}

pub(super) fn read_path(path: &str) -> Decoded<Rc<Path>> {
    commands::whole_path(path).ok_or_else(|| format!("Not a path: {path}"))
}

impl Numeric for i32 {
    const KIND: Kind = Kind::IntProvider;
    const TYPES: &'static str = "minecraft:context_int_provider_type";

    fn plain(tag: &Tag) -> Decoded<Self> {
        integer(tag)
    }

    fn stored(tag: &Tag) -> Self {
        integer(tag).unwrap_or_default()
    }

    fn own(decoder: &mut Decoder, kind: &str, map: Map<'_>) -> Option<Decoded<Number<Self>>> {
        Some(match kind {
            "floor_div" => Number::pair(decoder, map, Pair::FloorDiv, ["left", "right"]),
            "floor_mod" => Number::pair(decoder, map, Pair::FloorMod, ["left", "right"]),
            "from_float" => map
                .need("input")
                .and_then(|tag| Number::<f32>::read(decoder, tag))
                .map(|input| {
                    Number::work(move |roll| match input.get(roll)? {
                        Ok(n) => i32::try_from(n as i64).map_err(|_| unfit(&(n as i64))),
                        Err(n) => Err(unfit(&n)),
                    })
                }),
            "binomial" => two(
                |decoder| Number::<i32>::read(decoder, map.need("n")?),
                |decoder| Number::<f32>::read(decoder, map.need("p")?),
                decoder,
            )
            .map(|(tries, chance)| {
                Number::work(move |roll| {
                    let (tries, chance) = (tries.get(roll)?, chance.get(roll)?);
                    // Nothing here is worth holding a tick up for.
                    let (tries, chance) = (tries?.clamp(0, 1 << 20), chance?);
                    roll.spend(tries as u32 / 8)?;
                    Ok((0..tries).filter(|_| roll.fraction() < chance).count() as i32)
                })
            }),
            "score" => score(decoder, map),
            _ => return None,
        })
    }

    fn many(how: Many, inputs: &[Number<Self>], roll: &mut Roll<'_>) -> Worked<Self> {
        // Everything is worked out in full first and has to fit at the end.
        let mut total: i128 = match how {
            Many::Add | Many::Avg => 0,
            Many::Mul => 1,
            Many::Max => i32::MIN.into(),
            Many::Min => i32::MAX.into(),
        };
        for input in inputs {
            let n = i128::from(input.work_out(roll)?);
            total = match how {
                Many::Add | Many::Avg => total + n,
                Many::Mul => total.saturating_mul(n),
                Many::Max => total.max(n),
                Many::Min => total.min(n),
            };
        }
        if how == Many::Avg {
            total /= inputs.len().max(1) as i128;
        }
        i32::try_from(total).map_err(|_| unfit(&total))
    }

    fn pair(how: Pair, a: Self, b: Self, roll: &mut Roll<'_>) -> Worked<Self> {
        let result = match how {
            Pair::Div | Pair::Mod | Pair::FloorDiv | Pair::FloorMod if b == 0 => {
                return Err("/ by zero".into());
            }
            Pair::Sub => a.checked_sub(b),
            Pair::Div => a.checked_div(b),
            Pair::Mod => Some(a.wrapping_rem(b)),
            Pair::FloorDiv => a
                .checked_div(b)
                .map(|n| n - i32::from(a.wrapping_rem(b) != 0 && (a < 0) != (b < 0))),
            Pair::FloorMod => Some(a.wrapping_rem(b)).map(|n| {
                if n != 0 && (n < 0) != (b < 0) {
                    n + b
                } else {
                    n
                }
            }),
            Pair::Pow if a == 0 && b == 0 => {
                return Err("Result of 0 to the power of 0 is undefined".into());
            }
            Pair::Pow if b < 0 => return Err("negative exponent".into()),
            Pair::Pow => u32::try_from(b).ok().and_then(|b| a.checked_pow(b)),
            Pair::Uniform => Some(roll.between(a.into(), b.into()) as i32),
        };
        result.ok_or(OVERFLOW.into())
    }

    fn abs(self) -> Worked<Self> {
        let why = "Overflow to represent absolute value of Integer.MIN_VALUE";
        self.checked_abs().ok_or(why.into())
    }

    fn negate(self) -> Worked<Self> {
        self.checked_neg().ok_or(OVERFLOW.into())
    }
}

fn score(decoder: &mut Decoder, map: Map<'_>) -> Decoded<Number<i32>> {
    let target = map.need("target")?;
    let (who, named) = if target.as_str().is_some() {
        (Some(Person::read(decoder, target)?), None)
    } else {
        let target = Map::of(target)?;
        let id = target.kind()?;
        match plain(&id) {
            "context" => (Some(Person::read(decoder, target.need("target")?)?), None),
            "fixed" => (None, Some(text(target.need("name")?)?.to_owned())),
            _ => return Err(unknown_type("minecraft:loot_score_provider_type", &id)),
        }
    };
    let objective = text(map.need("score")?)?.to_owned();
    Ok(Number::work(move |roll| {
        let scene = roll.scene;
        let name = match (&named, who) {
            (Some(name), _) => Some(Cow::Borrowed(name.as_str())),
            (None, Some(who)) => who.of(&scene.cast).map(super::Who::holder),
            (None, None) => None,
        };
        let score = name.and_then(|name| score_of(scene, &name, &objective));
        Ok(score.unwrap_or(0))
    }))
}

pub(super) fn score_of(scene: &Scene<'_>, holder: &str, objective: &str) -> Option<i32> {
    let board = scene.level.board();
    let score = board.score(holder, board.objective(objective)?)?;
    Some(score.value)
}

/// Never a minus zero, nor anything that isn't a number.
fn finite(number: f32) -> Worked<f32> {
    if number.is_finite() {
        Ok(number + 0.0)
    } else if number.is_nan() {
        Err("NaN".into())
    } else {
        Err(if number > 0.0 {
            "Infinity"
        } else {
            "-Infinity"
        }
        .into())
    }
}

/// The sine of the nearest of the 65,536 angles vanilla knows it for, some
/// steps on. They are added first, as the conversion stops at the last `i64`.
fn wave(radians: f32, ahead: f64) -> f32 {
    const STEPS: f64 = 65_536. / std::f64::consts::TAU;
    let step = ((f64::from(radians) * STEPS).round() + ahead) as i64 & 0xFFFF;
    (step as f64 / STEPS).sin() as f32
}

impl Numeric for f32 {
    const KIND: Kind = Kind::FloatProvider;
    const TYPES: &'static str = "minecraft:context_float_provider_type";

    fn plain(tag: &Tag) -> Decoded<Self> {
        Ok(double(tag)? as f32)
    }

    fn settle(self) -> Worked<Self> {
        finite(self)
    }

    fn stored(tag: &Tag) -> Self {
        double(tag).map_or(0.0, |n| finite(n as f32).unwrap_or(0.0))
    }

    fn own(decoder: &mut Decoder, kind: &str, map: Map<'_>) -> Option<Decoded<Number<Self>>> {
        if kind == "environment_attribute" {
            return Some(
                super::environment::key(map)
                    .and_then(super::environment::number)
                    .map(|sample| Number::work(move |roll| finite(sample(&roll.scene)))),
            );
        }
        let change: fn(f32) -> f32 = match kind {
            "ceil" => f32::ceil,
            "floor" => f32::floor,
            "truncate" => f32::trunc,
            "round" => |n| (f64::from(n) + 0.5).floor() as f32,
            "sin" => |n| wave(n, 0.),
            "cos" => |n| wave(n, 16_384.),
            "sqrt" => f32::sqrt,
            "from_int" => {
                let input = map.need("input");
                return Some(
                    input
                        .and_then(|tag| Number::<i32>::read(decoder, tag))
                        .map(|input| Number::work(move |roll| Ok(input.work_out(roll)? as f32))),
                );
            }
            "length" => return Some(length(decoder, map)),
            "enchantment_level" => {
                decoder.need(Needs::LEVEL);
                // Only enchantments' own effects have a level, and those
                // aren't read here.
                return Some(
                    map.need("amount")
                        .and_then(super::conditions::levelled)
                        .map(|_| Number::Fixed(0.0)),
                );
            }
            _ => return None,
        };
        let input = map.need("input");
        Some(
            input
                .and_then(|tag| Number::<f32>::read(decoder, tag))
                .map(|input| Number::work(move |roll| finite(change(input.work_out(roll)?)))),
        )
    }

    fn many(how: Many, inputs: &[Number<Self>], roll: &mut Roll<'_>) -> Worked<Self> {
        let mut total = match how {
            Many::Add | Many::Avg => 0.0,
            Many::Mul => 1.0,
            Many::Max => f32::MIN,
            Many::Min => f32::MAX,
        };
        for input in inputs {
            let n = input.work_out(roll)?;
            total = match how {
                Many::Add | Many::Avg => total + n,
                Many::Mul => total * n,
                Many::Max => n.max(total),
                Many::Min => n.min(total),
            };
        }
        if how == Many::Avg {
            total /= inputs.len() as f32;
        }
        finite(total)
    }

    fn pair(how: Pair, a: Self, b: Self, roll: &mut Roll<'_>) -> Worked<Self> {
        finite(match how {
            Pair::Sub => a - b,
            Pair::Div => a / b,
            Pair::Mod => a % b,
            Pair::Pow if a == 0.0 && b == 0.0 => f32::NAN,
            Pair::Pow => f64::from(a).powf(f64::from(b)) as f32,
            Pair::Uniform if a >= b => a,
            Pair::Uniform => a + roll.fraction() * (b - a),
            // Only integers have these.
            Pair::FloorDiv | Pair::FloorMod => f32::NAN,
        })
    }

    fn abs(self) -> Worked<Self> {
        Ok(f32::abs(self))
    }

    fn negate(self) -> Worked<Self> {
        Ok(0.0 - self)
    }
}

/// How long the line with these sides is.
fn length(decoder: &mut Decoder, map: Map<'_>) -> Decoded<Number<f32>> {
    let inputs = many(map.need("inputs")?).iter();
    let inputs = inputs.map(|tag| Number::<f32>::read(decoder, tag));
    let inputs = inputs.collect::<Decoded<Box<[_]>>>()?;
    Ok(Number::work(move |roll| {
        let mut total = 0.0;
        for input in &inputs {
            let n = input.work_out(roll)?;
            total += n * n;
        }
        finite(total.sqrt())
    }))
}

/// A number, or the least and the most it can be, worked out when asked.
pub(super) enum Limits<T> {
    Exactly(Number<T>),
    Between(Option<Number<T>>, Option<Number<T>>),
}

impl<T: Numeric> Limits<T> {
    pub fn read(decoder: &mut Decoder, tag: &Tag) -> Decoded<Self> {
        let exact = match tag.as_compound() {
            Some(map) => map.contains("type"),
            None => true,
        };
        if exact {
            return Number::read(decoder, tag).map(Self::Exactly);
        }
        Self::ends(decoder, Map::of(tag)?)
    }

    pub fn ends(decoder: &mut Decoder, map: Map<'_>) -> Decoded<Self> {
        let min = map.maybe("min", |tag| Number::read(decoder, tag))?;
        let max = map.maybe("max", |tag| Number::read(decoder, tag))?;
        Ok(Self::Between(min, max))
    }

    pub fn hold(&self, value: T, roll: &mut Roll<'_>) -> Ran<bool> {
        match self {
            Self::Exactly(number) => Ok(number.or_zero(roll)? == value),
            Self::Between(min, max) => {
                let above = match min {
                    Some(min) => value >= min.or_zero(roll)?,
                    None => true,
                };
                Ok(above
                    && match max {
                        Some(max) => value <= max.or_zero(roll)?,
                        None => true,
                    })
            }
        }
    }

    /// The nearest value within them.
    pub fn clamp(&self, value: T, roll: &mut Roll<'_>) -> Ran<T> {
        match self {
            Self::Exactly(number) => number.or_zero(roll),
            Self::Between(min, max) => {
                let mut value = value;
                if let Some(min) = min {
                    let min = min.or_zero(roll)?;
                    value = if value < min { min } else { value };
                }
                if let Some(max) = max {
                    let max = max.or_zero(roll)?;
                    value = if value > max { max } else { value };
                }
                Ok(value)
            }
        }
    }
}

/// Reads a flag that is there or isn't.
pub(super) fn optional_flag(map: Map<'_>, key: &str) -> Decoded<Option<bool>> {
    map.maybe(key, flag)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Any finite number can get here from a pack. The first height is what
    /// vanilla's `/compute` gives.
    #[test]
    fn waves_go_on_for_ever() {
        for n in [1e38, 8.9e14, f32::MAX, f32::INFINITY] {
            for ahead in [0., 16_384.] {
                assert_eq!(wave(n, ahead), -9.587_38e-5, "{n} {ahead}");
                assert!(wave(-n, ahead).abs() < 1e-4, "-{n} {ahead}");
            }
        }
        assert_eq!(wave(f32::NAN, 0.), 0.);
        assert_eq!(wave(0., 16_384.), 1.);
    }
}
