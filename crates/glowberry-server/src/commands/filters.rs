//! The selector arguments that ask more of an entity than who and where it is.
//! Few selectors have any, so a query only keeps these once it is given one.

use std::{ops::RangeInclusive, str::FromStr};

use glowberry_nbt::Compound;
use glowberry_protocol::packets::play::GameMode;

use super::{
    CommandError, Game, Player,
    arguments::{self, Cursor, parse_bool},
    path, snbt, wrap_degrees,
};
use crate::{
    entity::{Entities, Slot},
    game::advancements::Progress,
};
use glowberry_data::{Aabb, advancements as tree};

type Parsed<T> = Result<T, CommandError>;

/// The predicates the jar ships. All of them ask about a tool or a block, so
/// none ever holds for an entity.
pub(super) const SHIPPED_PREDICATES: [&str; 3] = [
    "minecraft:block/fast_cooking",
    "minecraft:tool/can_shear",
    "minecraft:tool/can_silk_touch",
];

#[derive(Default)]
pub(super) struct Filters {
    /// How far the volume reaches from its corner.
    reach: Option<[f64; 3]>,
    /// The yaw and the pitch it may face, from the first round to the second.
    facing: [Option<[f32; 2]>; 2],
    levels: Option<RangeInclusive<i32>>,
    /// One bit for each game mode that will do.
    modes: Option<u8>,
    advancements: Vec<(String, Wanted)>,
    data: Vec<(Compound, bool)>,
    /// A predicate nobody passes.
    nobody: bool,
}

enum Wanted {
    Done(bool),
    Criteria(Vec<(String, bool)>),
}

/// What a selector has found, to read its data only if it comes to that.
#[derive(Clone, Copy)]
pub(super) enum Found<'a> {
    Player(&'a Player),
    Entity(&'a Entities, Slot),
}

impl Found<'_> {
    fn bounds(self) -> Aabb {
        match self {
            Self::Player(player) => player.hitbox(),
            Self::Entity(pool, slot) => pool.volume(slot),
        }
    }

    fn rotation(self) -> [f32; 2] {
        match self {
            Self::Player(player) => [player.yaw, player.pitch],
            Self::Entity(pool, slot) => pool.rotation(slot),
        }
    }

    fn data(self, game: &Game) -> Compound {
        match self {
            Self::Player(player) => game.snapshot_player(player.conn),
            Self::Entity(pool, slot) => pool.snapshot_data(slot),
        }
        .unwrap_or_default()
    }
}

impl Filters {
    /// Sets how far the volume goes along one axis. The others only cover
    /// their own block until they are given too.
    pub fn extend(&mut self, axis: usize, reach: f64) {
        self.reach.get_or_insert_default()[axis] = reach;
    }

    pub fn level(&mut self, reader: &mut Cursor<'_>) -> Parsed<()> {
        let key = "argument.entity.options.level.negative";
        let (min, max) = range(reader, "parsing.int.invalid", key)?;
        self.levels = Some(min.unwrap_or(0)..=max.unwrap_or(i32::MAX));
        Ok(())
    }

    /// `axis` is 0 for the yaw and 1 for the pitch.
    pub fn rotation(&mut self, axis: usize, reader: &mut Cursor<'_>) -> Parsed<()> {
        let (min, max) = bounds::<f32>(reader, "parsing.float.invalid")?;
        // An open end stops where a full turn does, not at the last angle.
        self.facing[axis] = Some([min.unwrap_or(0.0), max.unwrap_or(359.0)].map(wrap_degrees));
        Ok(())
    }

    /// Says whether it was one mode rather than all but one.
    pub fn mode(&mut self, reader: &mut Cursor<'_>) -> Parsed<bool> {
        let (start, inverted) = negated(reader);
        let name = reader.word();
        let mode = GameMode::from_name(name).ok_or_else(|| {
            CommandError::with_args(
                "argument.entity.options.mode.invalid",
                [name.to_owned().into()],
                Some(start),
            )
        })?;
        let bit = 1 << mode as u8;
        self.modes = Some(if inverted {
            self.modes.unwrap_or(u8::MAX) & !bit
        } else {
            bit
        });
        Ok(!inverted)
    }

    pub fn nbt(&mut self, reader: &mut Cursor<'_>) -> Parsed<()> {
        let (_, inverted) = negated(reader);
        self.data.push((snbt::parse_compound(reader)?, inverted));
        Ok(())
    }

    /// Glowberry reads no predicates from packs. As in vanilla, one that isn't
    /// there passes nobody, whichever way round it is asked.
    pub fn predicate(&mut self, reader: &mut Cursor<'_>) -> Parsed<()> {
        let (_, inverted) = negated(reader);
        let id = arguments::parse_function(reader)?;
        self.nobody |= !(inverted && SHIPPED_PREDICATES.contains(&id.as_str()));
        Ok(())
    }

    pub fn advancements(&mut self, reader: &mut Cursor<'_>) -> Parsed<()> {
        self.advancements = pairs(reader, |reader| {
            let id = arguments::normalise_id(arguments::read_id(reader)?).into_owned();
            equals(reader)?;
            let wanted = if reader.peek() == Some('{') {
                Wanted::Criteria(pairs(reader, |reader| {
                    let name = reader.word().to_owned();
                    equals(reader)?;
                    Ok((name, parse_bool(reader)?))
                })?)
            } else {
                Wanted::Done(parse_bool(reader)?)
            };
            Ok((id, wanted))
        })?;
        Ok(())
    }

    /// Whether it asks for something that only players have.
    pub fn players_only(&self) -> bool {
        self.levels.is_some() || self.modes.is_some() || !self.advancements.is_empty()
    }

    /// The box that has to touch an entity, from the corner at `origin`.
    pub fn volume(&self, origin: [f64; 3]) -> Option<Aabb> {
        let reach = self.reach?;
        Some(Aabb {
            min: std::array::from_fn(|i| origin[i] + reach[i].min(0.0)),
            max: std::array::from_fn(|i| origin[i] + reach[i].max(0.0) + 1.0),
        })
    }

    /// Everything but the saved data, which costs the most to look at.
    pub fn admits(&self, found: Found<'_>, volume: Option<&Aabb>) -> bool {
        if self.nobody {
            return false;
        }
        match found {
            Found::Player(player) => {
                if self
                    .modes
                    .is_some_and(|m| m & (1 << player.game_mode as u8) == 0)
                    || self
                        .levels
                        .as_ref()
                        .is_some_and(|levels| !levels.contains(&player.experience.level))
                    || !self
                        .advancements
                        .iter()
                        .all(|(id, wanted)| wanted.met(id, &player.progress))
                {
                    return false;
                }
            }
            Found::Entity(..) if self.players_only() => return false,
            Found::Entity(..) => {}
        }
        volume.is_none_or(|volume| crate::entity::intersects(volume, &found.bounds()))
            && (self.facing.iter().zip(found.rotation())).all(|(range, angle)| {
                let angle = wrap_degrees(angle);
                range.is_none_or(|[from, to]| {
                    if from > to {
                        angle >= from || angle <= to
                    } else {
                        (from..=to).contains(&angle)
                    }
                })
            })
    }

    pub fn data_matches(&self, game: &Game, found: Found<'_>) -> bool {
        if self.data.is_empty() {
            return true;
        }
        let data = found.data(game);
        self.data
            .iter()
            .all(|(wanted, inverted)| path::within(wanted, &data) != *inverted)
    }
}

impl Wanted {
    fn met(&self, id: &str, progress: &Progress) -> bool {
        tree::find(id).is_some_and(|i| match self {
            Self::Done(done) => progress.done(i) == *done,
            Self::Criteria(wanted) => wanted.iter().all(|(name, met)| {
                tree::get(i)
                    .criteria()
                    .find(|&c| tree::criterion_name(c) == name)
                    .is_some_and(|c| progress.met(c) == *met)
            }),
        })
    }
}

/// Reads past a `!` and the space around it. Returns where it began.
fn negated(reader: &mut Cursor<'_>) -> (usize, bool) {
    let start = reader.pos;
    let inverted = reader.eat('!');
    reader.skip_whitespace();
    (start, inverted)
}

fn expect(reader: &mut Cursor<'_>, ch: char) -> Parsed<()> {
    if reader.eat(ch) {
        reader.skip_whitespace();
        return Ok(());
    }
    Err(CommandError::with_args(
        "parsing.expected",
        [ch.to_string().into()],
        Some(reader.pos),
    ))
}

fn equals(reader: &mut Cursor<'_>) -> Parsed<()> {
    reader.skip_whitespace();
    expect(reader, '=')
}

/// `{a=b,c=d}`, where the last of any that share a name counts. Vanilla
/// doesn't miss a comma.
fn pairs<T>(
    reader: &mut Cursor<'_>,
    mut pair: impl FnMut(&mut Cursor<'_>) -> Parsed<(String, T)>,
) -> Parsed<Vec<(String, T)>> {
    let mut found: Vec<(String, T)> = Vec::new();
    expect(reader, '{')?;
    while reader.peek().is_some_and(|ch| ch != '}') {
        let (key, value) = pair(reader)?;
        found.retain(|(name, _)| *name != key);
        found.push((key, value));
        reader.skip_whitespace();
        reader.eat(',');
        reader.skip_whitespace();
    }
    expect(reader, '}')?;
    Ok(found)
}

/// `1`, `1..`, `..2` or `1..2`. Stops at the first thing that can't be part of
/// it, which is for the caller to make sense of.
fn bounds<T: FromStr + Copy>(
    reader: &mut Cursor<'_>,
    invalid: &'static str,
) -> Parsed<(Option<T>, Option<T>)> {
    let start = reader.pos;
    let bound = |reader: &mut Cursor<'_>| {
        let start = reader.pos;
        while reader.peek().is_some_and(|ch| {
            ch.is_ascii_digit() || ch == '-' || (ch == '.' && !reader.rest().starts_with(".."))
        }) {
            reader.read();
        }
        let value = &reader.input[start..reader.pos];
        if value.is_empty() {
            return Ok(None);
        }
        value
            .parse::<T>()
            .map(Some)
            .map_err(|_| CommandError::with_args(invalid, [value.to_owned().into()], Some(start)))
    };
    let min = bound(reader)?;
    let max = if reader.rest().starts_with("..") {
        reader.pos += 2;
        bound(reader)?
    } else {
        min
    };
    if min.is_none() && max.is_none() {
        return Err(CommandError::at("argument.range.empty", start));
    }
    Ok((min, max))
}

/// Bounds that have to be in order and can't be `negative`.
pub(super) fn range<T: FromStr + Copy + PartialOrd + Default>(
    reader: &mut Cursor<'_>,
    invalid: &'static str,
    negative: &'static str,
) -> Parsed<(Option<T>, Option<T>)> {
    let start = reader.pos;
    let (min, max) = bounds::<T>(reader, invalid)?;
    let key = if min.zip(max).is_some_and(|(min, max)| min > max) {
        "argument.range.swapped"
    } else if min.or(max).is_some_and(|n| n < T::default()) {
        negative
    } else {
        return Ok((min, max));
    };
    Err(CommandError::at(key, start))
}
