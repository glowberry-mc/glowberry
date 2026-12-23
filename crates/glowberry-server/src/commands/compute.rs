//! Numbers a command works out: `data modify ... compute`. Built to the
//! datapack probe's `compute` recordings.

use super::*;
use glowberry_nbt::{Compound, Tag};
use path::Path;

/// The two kinds share their shapes and differ in how they round and where
/// they run out.
#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Int,
    Float,
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Many {
    Add,
    Mul,
    Max,
    Min,
    Avg,
}

#[derive(Clone, Copy)]
pub(super) enum Pair {
    Sub,
    Div,
    FloorDiv,
    FloorMod,
    Mod,
    Pow,
    Uniform,
}

pub(super) enum Provider {
    Int(i32),
    Float(f32),
    Many(Many, Vec<Provider>),
    Pair(Pair, Box<[Provider; 2]>),
    Abs(Box<Provider>),
    Negate(Box<Provider>),
    /// A float cut down to an integer.
    Truncate(Box<Provider>),
    /// How often something as likely as the second comes up in the first.
    Binomial(Box<[Provider; 2]>),
    Weighted(Vec<(u32, Provider)>),
    /// Without a name it asks about whoever the numbers are for.
    Score(Option<String>, String),
    Stored(String, Option<std::rc::Rc<Path>>),
    If(Compound, Box<Provider>, Option<Box<Provider>>),
}

impl Kind {
    fn registry(self) -> &'static str {
        match self {
            Self::Int => "minecraft:context_int_provider",
            Self::Float => "minecraft:context_float_provider",
        }
    }

    fn constant(self, tag: &Tag) -> Option<Provider> {
        Some(match (self, tag) {
            (Self::Int, Tag::Long(n)) => Provider::Int(*n as i32),
            (Self::Int, _) => Provider::Int(tag.as_double()? as i32),
            (Self::Float, _) => Provider::Float(tag.as_double()? as f32),
        })
    }

    fn either(self, error: &str) -> String {
        format!("Failed to parse either. First: Not a number; Second: {error}")
    }

    fn decode(self, tag: &Tag) -> Result<Provider, String> {
        if let Some(number) = self.constant(tag) {
            return Ok(number);
        }
        if let Some(id) = tag.as_str() {
            let id = arguments::normalise_id(id);
            return Err(format!(
                "Failed to get element {id} from registry {}",
                self.registry()
            ));
        }
        self.object(tag).map_err(|error| self.either(&error))
    }

    /// A provider written out in full, where a plain number won't do.
    fn object(self, tag: &Tag) -> Result<Provider, String> {
        let shown = || snbt::write(tag, 1000).unwrap_or_default();
        let Some(object) = tag.as_compound() else {
            return Err(format!("Not a map: {}", shown()));
        };
        let missing = |key: &str| format!("No key {key} in MapLike[{}]", shown());
        let field = |key: &str| object.get(key).ok_or_else(|| missing(key));
        let text = |key: &str| {
            field(key)?
                .as_str()
                .ok_or_else(|| "Not a string".to_owned())
        };
        let one = |key: &str| Ok::<_, String>(Box::new(self.decode(field(key)?)?));
        let two = |first: (Self, &str), second: (Self, &str)| {
            let read = |(kind, key): (Self, &str)| kind.decode(field(key)?);
            match (read(first), read(second)) {
                (Ok(a), Ok(b)) => Ok(Box::new([a, b])),
                (Err(a), Err(b)) => Err(format!("{b}; {a}")),
                (Err(e), _) | (_, Err(e)) => Err(e),
            }
        };
        let pair = |pair, first, second| {
            Ok::<_, String>(Provider::Pair(pair, two((self, first), (self, second))?))
        };
        let many = |many| {
            let inputs = field("inputs")?;
            Ok::<_, String>(Provider::Many(
                many,
                match inputs {
                    Tag::List(list) => list
                        .iter()
                        .map(|tag| self.decode(tag))
                        .collect::<Result<_, _>>()?,
                    one => vec![self.decode(one)?],
                },
            ))
        };
        let id = arguments::normalise_id(text("type")?);
        let int = self == Self::Int;
        Ok(match id.strip_prefix("minecraft:").unwrap_or(&id) {
            "constant" => self
                .constant(field("value")?)
                .ok_or_else(|| "Not a number".to_owned())?,
            "add" => many(Many::Add)?,
            "mul" => many(Many::Mul)?,
            "max" => many(Many::Max)?,
            "min" => many(Many::Min)?,
            "avg" => many(Many::Avg)?,
            "sub" => pair(Pair::Sub, "left", "right")?,
            "div" => pair(Pair::Div, "left", "right")?,
            "mod" => pair(Pair::Mod, "left", "right")?,
            "floor_div" if int => pair(Pair::FloorDiv, "left", "right")?,
            "floor_mod" if int => pair(Pair::FloorMod, "left", "right")?,
            "pow" => pair(Pair::Pow, "base", "exponent")?,
            "uniform" => pair(Pair::Uniform, "min", "max")?,
            "abs" => Provider::Abs(one("input")?),
            "negate" => Provider::Negate(one("input")?),
            "from_float" if int => {
                Provider::Truncate(Box::new(Self::Float.decode(field("input")?)?))
            }
            "binomial" if int => Provider::Binomial(two((self, "n"), (Self::Float, "p"))?),
            "weighted_list" => {
                let Tag::List(list) = field("distribution")? else {
                    return Err("Not a list".to_owned());
                };
                let mut entries = Vec::new();
                for entry in list.iter() {
                    let shown = || snbt::write(entry, 1000).unwrap_or_default();
                    let field = |key: &str| {
                        entry
                            .as_compound()
                            .and_then(|entry| entry.get(key))
                            .ok_or_else(|| format!("No key {key} in MapLike[{}]", shown()))
                    };
                    let weight = field("weight")?.as_double().ok_or("Not a number")? as i32;
                    let weight = u32::try_from(weight)
                        .map_err(|_| format!("Value must be non-negative: {weight}"))?;
                    entries.push((weight, self.decode(field("data")?)?));
                }
                let total: u64 = entries.iter().map(|&(weight, _)| u64::from(weight)).sum();
                if total == 0 || total > i32::MAX as u64 {
                    return Err(
                        "Weighted list must contain at least one entry with non-zero weight"
                            .to_owned(),
                    );
                }
                Provider::Weighted(entries)
            }
            "score" if int => {
                let who = match field("target")? {
                    Tag::String(who) if &**who == "this" => None,
                    Tag::Compound(who) => match who.str("type").map(arguments::normalise_id) {
                        Some(id) if id == "minecraft:fixed" => {
                            Some(who.str("name").ok_or("No key name")?.to_owned())
                        }
                        Some(id)
                            if id == "minecraft:context" && who.str("target") == Some("this") =>
                        {
                            None
                        }
                        _ => return Err("Unknown score holder".to_owned()),
                    },
                    _ => return Err("Unknown score holder".to_owned()),
                };
                Provider::Score(who, text("score")?.to_owned())
            }
            "storage" => {
                let mut id = Cursor::new(text("storage")?, 0);
                let storage = arguments::parse_resource_location(&mut id)
                    .ok()
                    .filter(|_| id.rest().is_empty())
                    .ok_or("Not a valid resource location")?;
                let storage = arguments::normalise_id(storage).into_owned();
                let path = match text("path")? {
                    // The whole of it, which is never a number.
                    "" => None,
                    path => Some(
                        Path::parse(&mut Cursor::new(path, 0))
                            .map_err(|_| "Not a path".to_owned())?,
                    ),
                };
                Provider::Stored(storage, path)
            }
            "conditional" => {
                let condition = field("condition")?
                    .as_compound()
                    .ok_or("Not a map")?
                    .clone();
                if !chain::is_predicate(&condition) {
                    return Err("Unknown condition".to_owned());
                }
                let other = object.get("on_false").map(|tag| self.decode(tag));
                Provider::If(condition, one("on_true")?, other.transpose()?.map(Box::new))
            }
            _ => {
                return Err(format!(
                    "Unknown registry key in ResourceKey[minecraft:root / {}_type]: {id}",
                    self.registry()
                ));
            }
        })
    }
}

impl Provider {
    /// Reads a provider written out in place. The names of the ones data
    /// packs hold aren't known here.
    pub(super) fn parse(reader: &mut Cursor<'_>, float: bool) -> Result<Self, CommandError> {
        let kind = if float { Kind::Float } else { Kind::Int };
        let named = |c: char| matches!(c, 'a'..='z' | '0'..='9' | '_' | '-' | '.' | '/' | ':');
        if reader.peek().is_some_and(named) {
            let id = arguments::normalise_id(arguments::parse_resource_location(reader)?);
            return Err(CommandError::with_args(
                "argument.resource_or_id.no_such_element",
                [id.into_owned().into(), kind.registry().to_owned().into()],
                Some(reader.pos),
            ));
        }
        let tag = snbt::parse(reader)?;
        kind.object(&tag).map_err(|error| {
            CommandError::with_args(
                "argument.resource_or_id.failed_to_parse",
                [kind.either(&error).into()],
                Some(reader.pos),
            )
        })
    }

    /// The number as `/data` stores it. Anything that can't be worked out
    /// makes the whole of it zero.
    pub(super) fn tag(
        &self,
        game: &mut Game,
        whose: Option<&str>,
        float: bool,
    ) -> Result<Tag, CommandError> {
        Ok(if float {
            Tag::Float(self.float(game, whose)?.unwrap_or(0.0))
        } else {
            Tag::Int(self.int(game, whose)?.unwrap_or(0))
        })
    }

    fn int(&self, game: &mut Game, whose: Option<&str>) -> Result<Option<i32>, CommandError> {
        // Everything is worked out in full first and has to fit at the end.
        let wide = match self {
            Self::Int(n) => return Ok(Some(*n)),
            Self::Float(n) => i128::from(*n as i64),
            Self::Truncate(input) => {
                let Some(n) = input.float(game, whose)? else {
                    return Ok(None);
                };
                n as i128
            }
            Self::Many(how, inputs) => {
                let mut total: i128 = match how {
                    Many::Add | Many::Avg => 0,
                    Many::Mul => 1,
                    Many::Max => i32::MIN.into(),
                    Many::Min => i32::MAX.into(),
                };
                for input in inputs {
                    let Some(n) = input.int(game, whose)?.map(i128::from) else {
                        return Ok(None);
                    };
                    total = match how {
                        Many::Add | Many::Avg => total + n,
                        Many::Mul => total.saturating_mul(n),
                        Many::Max => total.max(n),
                        Many::Min => total.min(n),
                    };
                }
                if *how == Many::Avg {
                    total /= inputs.len().max(1) as i128;
                }
                total
            }
            Self::Pair(how, pair) => {
                let (Some(a), Some(b)) = (pair[0].int(game, whose)?, pair[1].int(game, whose)?)
                else {
                    return Ok(None);
                };
                let result = match how {
                    Pair::Sub => a.checked_sub(b),
                    Pair::Div => a.checked_div(b),
                    Pair::Mod => a.checked_rem(b),
                    Pair::FloorDiv => a
                        .checked_div(b)
                        .map(|n| n - i32::from(a % b != 0 && (a < 0) != (b < 0))),
                    Pair::FloorMod => a.checked_rem(b).map(|n| {
                        if n != 0 && (n < 0) != (b < 0) {
                            n + b
                        } else {
                            n
                        }
                    }),
                    Pair::Pow if a == 0 && b == 0 => None,
                    Pair::Pow => u32::try_from(b).ok().and_then(|b| a.checked_pow(b)),
                    Pair::Uniform if a >= b => Some(a),
                    Pair::Uniform => {
                        let span = (i64::from(b) - i64::from(a) + 1) as u32;
                        // All of them at once doesn't fit.
                        let step = if span == 0 {
                            game.world.rng.next_u64() as u32
                        } else {
                            game.world.rng.below(span)
                        };
                        Some(a.wrapping_add_unsigned(step))
                    }
                };
                return Ok(result);
            }
            Self::Abs(input) => {
                return Ok(input.int(game, whose)?.and_then(i32::checked_abs));
            }
            Self::Negate(input) => {
                return Ok(input.int(game, whose)?.and_then(i32::checked_neg));
            }
            Self::Binomial(pair) => {
                let (Some(tries), Some(chance)) =
                    (pair[0].int(game, whose)?, pair[1].float(game, whose)?)
                else {
                    return Ok(None);
                };
                // Nothing here is worth holding a tick up for.
                let tries = tries.clamp(0, 1 << 20);
                (0..tries)
                    .filter(|_| game.world.rng.next_f32() < chance)
                    .count() as i128
            }
            Self::Score(name, objective) => {
                game.flush_scores();
                let board = game.world.board();
                return Ok(Some(
                    scoreboard::scores::objective(board, objective)
                        .ok()
                        .zip(name.as_deref().or(whose))
                        .and_then(|(id, name)| board.score(name, id))
                        .map_or(0, |score| score.value),
                ));
            }
            Self::Stored(id, path) => {
                return Ok(Some(match stored(game, id, path.as_deref()) {
                    Some(Tag::Long(n)) => n as i32,
                    Some(tag) => tag.as_double().unwrap_or(0.0) as i32,
                    None => 0,
                }));
            }
            Self::Weighted(_) | Self::If(..) => {
                return match self.chosen(game)? {
                    Some(input) => input.int(game, whose),
                    None => Ok(Some(0)),
                };
            }
        };
        Ok(i32::try_from(wide).ok())
    }

    fn float(&self, game: &mut Game, whose: Option<&str>) -> Result<Option<f32>, CommandError> {
        let number = match self {
            Self::Float(n) => *n,
            Self::Many(how, inputs) => {
                let mut total = match how {
                    Many::Add | Many::Avg => 0.0,
                    Many::Mul => 1.0,
                    Many::Max => f32::MIN,
                    Many::Min => f32::MAX,
                };
                for input in inputs {
                    let Some(n) = input.float(game, whose)? else {
                        return Ok(None);
                    };
                    total = match how {
                        Many::Add | Many::Avg => total + n,
                        Many::Mul => total * n,
                        Many::Max => n.max(total),
                        Many::Min => n.min(total),
                    };
                }
                if *how == Many::Avg {
                    total /= inputs.len().max(1) as f32;
                }
                total
            }
            Self::Pair(how, pair) => {
                let (Some(a), Some(b)) = (pair[0].float(game, whose)?, pair[1].float(game, whose)?)
                else {
                    return Ok(None);
                };
                match how {
                    Pair::Sub => a - b,
                    Pair::Div => a / b,
                    Pair::Mod => a % b,
                    Pair::Pow if a == 0.0 && b == 0.0 => return Ok(None),
                    Pair::Pow => f64::from(a).powf(f64::from(b)) as f32,
                    Pair::Uniform if a >= b => a,
                    Pair::Uniform => a + game.world.rng.next_f32() * (b - a),
                    // Only integers have these.
                    Pair::FloorDiv | Pair::FloorMod => return Ok(None),
                }
            }
            Self::Abs(input) => return Ok(input.float(game, whose)?.map(f32::abs)),
            Self::Negate(input) => return Ok(input.float(game, whose)?.map(|n| 0.0 - n)),
            Self::Stored(id, path) => stored(game, id, path.as_deref())
                .and_then(|tag| tag.as_double())
                .unwrap_or(0.0) as f32,
            Self::Weighted(_) | Self::If(..) => match self.chosen(game)? {
                Some(input) => return input.float(game, whose),
                None => 0.0,
            },
            Self::Int(_) | Self::Truncate(_) | Self::Binomial(_) | Self::Score(..) => {
                self.int(game, whose)?.unwrap_or(0) as f32
            }
        };
        // Never a minus zero.
        Ok(number.is_finite().then_some(number + 0.0))
    }

    /// Which of several this comes down to.
    fn chosen(&self, game: &mut Game) -> Result<Option<&Self>, CommandError> {
        match self {
            Self::Weighted(entries) => {
                let total = entries.iter().map(|&(weight, _)| weight).sum();
                let mut left = game.world.rng.below(total);
                Ok(entries
                    .iter()
                    .find(|&&(weight, _)| {
                        let found = left < weight;
                        left = left.saturating_sub(weight);
                        found
                    })
                    .map(|(_, input)| input))
            }
            Self::If(condition, then, other) => Ok(if chain::predicate(game, condition)? {
                Some(then)
            } else {
                other.as_deref()
            }),
            _ => Ok(Some(self)),
        }
    }
}

/// The one thing in a storage at a path.
fn stored(game: &Game, id: &str, path: Option<&Path>) -> Option<Tag> {
    let whole = game.world.command_storage_tag(id)?;
    path?.only(whole).ok().map(Cow::into_owned)
}

/// `compute` and what it can be worked out for.
pub(super) fn sources(run: NativeExecute) -> Builder {
    let literal = Builder::literal;
    let kinds = |node: Builder, context: &'static str| {
        let provider = |float| {
            Builder::argument("provider", CommandArgument::Provider { float, context })
                .executes(run)
        };
        node.then(literal("float").then(provider(true)))
            .then(literal("integer").then(provider(false)))
    };
    let entity = CommandArgument::Entity {
        single: true,
        players_only: false,
    };
    literal("compute")
        .then(kinds(
            literal("default"),
            "minecraft:command_compute_default",
        ))
        .then(literal("block").then(kinds(
            Builder::argument("computePos", CommandArgument::BlockPos),
            "minecraft:command_compute_position",
        )))
        .then(literal("entity").then(kinds(
            Builder::argument("computeTarget", entity),
            "minecraft:command_compute_entity",
        )))
}

/// Works out the number a command asks for, if it does.
pub(super) fn value(
    game: &mut Game,
    sender: Sender,
    context: &Context<'_>,
) -> Result<Option<Tag>, CommandError> {
    let Some(Argument::Provider(provider, float)) = context.get("provider") else {
        return Ok(None);
    };
    if context.get("computePos").is_some() {
        let pos = world::resolve_block_pos(game, sender, context, "computePos").expect("required");
        if game
            .world
            .loaded(crate::world::chunk::ChunkPos::of_block(pos))
            .is_none()
        {
            return Err(CommandError::new("argument.pos.unloaded"));
        }
    }
    let target = if context.get("computeTarget").is_some() {
        Some(
            *context
                .selection("computeTarget", game, sender)
                .first()
                .ok_or_else(|| CommandError::new("argument.entity.notfound.entity"))?,
        )
    } else {
        let mut own = Cursor::new("@s", 0);
        Selector::parse(&mut own, true, false, false)?
            .select_entities(game, sender.origin(game))
            .into_iter()
            .next()
    };
    let whose = target.and_then(|target| scoreboard::holder(game, target));
    provider.tag(game, whose.as_deref(), *float).map(Some)
}
