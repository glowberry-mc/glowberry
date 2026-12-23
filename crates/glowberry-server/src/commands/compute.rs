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

/// A number, or why there isn't one.
type Outcome<T> = Result<Result<T, Cow<'static, str>>, CommandError>;

const OVERFLOW: &str = "integer overflow";

fn unfit(number: &impl std::fmt::Display) -> Cow<'static, str> {
    format!("Value {number} can't be safely converted to int").into()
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

    fn int(&self, game: &mut Game, whose: Option<&str>) -> Outcome<i32> {
        // Everything is worked out in full first and has to fit at the end.
        let wide = match self {
            Self::Int(n) => return Ok(Ok(*n)),
            Self::Float(n) => i128::from(*n as i64),
            Self::Truncate(input) => {
                let n = match input.float(game, whose)? {
                    Ok(n) => n,
                    Err(n) => return Ok(Err(unfit(&n))),
                };
                i128::from(n as i64)
            }
            Self::Many(how, inputs) => {
                let mut total: i128 = match how {
                    Many::Add | Many::Avg => 0,
                    Many::Mul => 1,
                    Many::Max => i32::MIN.into(),
                    Many::Min => i32::MAX.into(),
                };
                for input in inputs {
                    let n = match input.int(game, whose)? {
                        Ok(n) => i128::from(n),
                        Err(why) => return Ok(Err(why)),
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
                let (a, b) = match (pair[0].int(game, whose)?, pair[1].int(game, whose)?) {
                    (Ok(a), Ok(b)) => (a, b),
                    (Err(why), _) | (_, Err(why)) => return Ok(Err(why)),
                };
                let result = match how {
                    Pair::Div | Pair::Mod | Pair::FloorDiv | Pair::FloorMod if b == 0 => {
                        return Ok(Err("/ by zero".into()));
                    }
                    Pair::Sub => a.checked_sub(b),
                    Pair::Div => a.checked_div(b),
                    Pair::Mod => Some(a.wrapping_rem(b)),
                    Pair::FloorDiv => a
                        .checked_div(b)
                        .map(|n| n - i32::from(a % b != 0 && (a < 0) != (b < 0))),
                    Pair::FloorMod => Some(a.wrapping_rem(b)).map(|n| {
                        if n != 0 && (n < 0) != (b < 0) {
                            n + b
                        } else {
                            n
                        }
                    }),
                    Pair::Pow if a == 0 && b == 0 => {
                        return Ok(Err("Result of 0 to the power of 0 is undefined".into()));
                    }
                    Pair::Pow if b < 0 => return Ok(Err("negative exponent".into())),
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
                return Ok(result.ok_or(OVERFLOW.into()));
            }
            Self::Abs(input) => {
                return Ok(input.int(game, whose)?.and_then(|n| {
                    let why = "Overflow to represent absolute value of Integer.MIN_VALUE";
                    n.checked_abs().ok_or(why.into())
                }));
            }
            Self::Negate(input) => {
                return Ok(input
                    .int(game, whose)?
                    .and_then(|n| n.checked_neg().ok_or(OVERFLOW.into())));
            }
            Self::Binomial(pair) => {
                let (tries, chance) = match (pair[0].int(game, whose)?, pair[1].float(game, whose)?)
                {
                    (Ok(tries), Ok(chance)) => (tries, chance),
                    (Err(why), _) | (_, Err(why)) => return Ok(Err(why)),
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
                return Ok(Ok(scoreboard::scores::objective(board, objective)
                    .ok()
                    .zip(name.as_deref().or(whose))
                    .and_then(|(id, name)| board.score(name, id))
                    .map_or(0, |score| score.value)));
            }
            Self::Stored(id, path) => {
                return Ok(Ok(match stored(game, id, path.as_deref()) {
                    Some(Tag::Long(n)) => n as i32,
                    Some(tag) => tag.as_double().unwrap_or(0.0) as i32,
                    None => 0,
                }));
            }
            Self::Weighted(_) | Self::If(..) => {
                return match self.chosen(game)? {
                    Some(input) => input.int(game, whose),
                    None => Ok(Ok(0)),
                };
            }
        };
        Ok(i32::try_from(wide).map_err(|_| unfit(&wide)))
    }

    fn float(&self, game: &mut Game, whose: Option<&str>) -> Outcome<f32> {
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
                    let n = match input.float(game, whose)? {
                        Ok(n) => n,
                        Err(why) => return Ok(Err(why)),
                    };
                    total = match how {
                        Many::Add | Many::Avg => total + n,
                        Many::Mul => total * n,
                        Many::Max => n.max(total),
                        Many::Min => n.min(total),
                    };
                }
                if *how == Many::Avg {
                    total /= inputs.len() as f32;
                }
                total
            }
            Self::Pair(how, pair) => {
                let (a, b) = match (pair[0].float(game, whose)?, pair[1].float(game, whose)?) {
                    (Ok(a), Ok(b)) => (a, b),
                    (Err(why), _) | (_, Err(why)) => return Ok(Err(why)),
                };
                match how {
                    Pair::Sub => a - b,
                    Pair::Div => a / b,
                    Pair::Mod => a % b,
                    Pair::Pow if a == 0.0 && b == 0.0 => f32::NAN,
                    Pair::Pow => f64::from(a).powf(f64::from(b)) as f32,
                    Pair::Uniform if a >= b => a,
                    Pair::Uniform => a + game.world.rng.next_f32() * (b - a),
                    // Only integers have these.
                    Pair::FloorDiv | Pair::FloorMod => f32::NAN,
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
        Ok(if number.is_finite() {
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
        })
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

/// `/compute`. Built to the datapack probe's `compute` and
/// `compute_invalid` recordings.
pub(super) fn register(commands: &mut Dispatcher) {
    commands.register(sources(compute, true).requires(2));
}

/// `compute` and what it can be worked out for. Only the command of its own
/// scales a float.
pub(super) fn sources(run: NativeExecute, scaled: bool) -> Builder {
    let literal = Builder::literal;
    let kinds = |node: Builder, context: &'static str| {
        let provider = |float| {
            Builder::argument("provider", CommandArgument::Provider { float, context })
                .executes(run)
        };
        let mut float = provider(true);
        if scaled {
            let scale = CommandArgument::Float {
                min: None,
                max: None,
            };
            float = float.then(Builder::argument("scale", scale).executes(run));
        }
        node.then(literal("float").then(float))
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

/// Works out the number `/data` asks for, if it does.
pub(super) fn value(
    game: &mut Game,
    sender: Sender,
    context: &Context<'_>,
) -> Result<Option<Tag>, CommandError> {
    let Some(Argument::Provider(provider, float)) = context.get("provider") else {
        return Ok(None);
    };
    let whose = subject(game, sender, context)?.or_else(|| own_name(game, sender));
    provider.tag(game, whose.as_deref(), *float).map(Some)
}

/// Checks what the numbers are for, and names it if it is an entity.
fn subject(
    game: &Game,
    sender: Sender,
    context: &Context<'_>,
) -> Result<Option<String>, CommandError> {
    if let Some(pos) = world::resolve_block_pos(game, sender, context, "computePos") {
        world::check_pos_loaded(game, pos)?;
    }
    if context.get("computeTarget").is_none() {
        return Ok(None);
    }
    let targets = context.selection("computeTarget", game, sender);
    match targets.first() {
        Some(&target) => Ok(scoreboard::holder(game, target)),
        None => Err(CommandError::new("argument.entity.notfound.entity")),
    }
}

/// Whoever runs the command, as the scoreboard knows them.
fn own_name(game: &Game, sender: Sender) -> Option<String> {
    let own = Selector::parse(&mut Cursor::new("@s", 0), true, false, false).ok()?;
    let own = own.select_entities(game, sender.origin(game));
    scoreboard::holder(game, *own.first()?)
}

fn compute(game: &mut Game, sender: Sender, context: &Context<'_>) -> Result<(), CommandError> {
    let Some(Argument::Provider(provider, float)) = context.get("provider") else {
        unreachable!()
    };
    // Scores are always the sender's own here, even with an entity named.
    subject(game, sender, context)?;
    let whose = own_name(game, sender);
    let (result, key, args): (_, _, Vec<TranslationArg>) = if *float {
        let scale = match context.get("scale") {
            Some(&Argument::Float(scale)) => scale,
            _ => 1.0,
        };
        match provider.float(game, whose.as_deref())? {
            Err(why) => return Err(invalid(why)),
            Ok(n) => {
                let rounded = (n * scale).floor() as i32;
                if rounded as f32 == n && rounded != i32::MAX {
                    (rounded, "exact", vec![rounded.into()])
                } else {
                    (rounded, "rounded", vec![n.into(), rounded.into()])
                }
            }
        }
    } else {
        match provider.int(game, whose.as_deref())? {
            Err(why) => return Err(invalid(why)),
            Ok(n) => (n, "exact", vec![n.into()]),
        }
    };
    context.result.set(Some(result));
    // Vanilla's language file has these under `command`, so a client shows
    // the key. That is what it is sent.
    let key = format!("commands.compute.result.unnamed.{key}");
    feedback(game, sender, Text::translate(key, args));
    Ok(())
}

fn invalid(why: Cow<'static, str>) -> CommandError {
    CommandError::with_args(
        "commands.compute.result.unnamed.invalid",
        [why.into_owned().into()],
        None,
    )
}
