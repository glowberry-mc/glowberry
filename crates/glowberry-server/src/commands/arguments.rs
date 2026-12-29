use std::collections::{BTreeMap, BTreeSet, HashSet};

use glowberry_data::{Aabb, BlockId, BlockState, EntityTypeId, ItemId, StaticRegistry, TagKey};
use glowberry_nbt::{Compound, Tag};
use glowberry_protocol::{
    Text,
    item::{ComponentType, ItemStack},
    packets::block::BlockPos,
};
use smallvec::SmallVec;
use uuid::Uuid;

use super::{
    CommandError, ConnId, Dimension, Game, Player, SUGGESTIONS, Sender, Suggestion, edit,
    filters::{self, Filters, Found},
    first_ids, locate, snbt, suggestion,
};
use crate::{
    entity::{Entities, Slot, Window},
    game::{effects::Living, storage::lock::subset},
    world::{World, chunk::ChunkPos},
};

pub(super) struct Cursor<'a> {
    pub input: &'a str,
    pub pos: usize,
    names: Option<Box<names::Pages>>,
}

impl<'a> Cursor<'a> {
    pub fn new(input: &'a str, pos: usize) -> Self {
        Self {
            input,
            pos,
            names: None,
        }
    }

    pub fn rest(&self) -> &'a str {
        &self.input[self.pos..]
    }

    pub fn peek(&self) -> Option<char> {
        self.rest().chars().next()
    }

    pub fn read(&mut self) -> Option<char> {
        let ch = self.peek()?;
        self.pos += ch.len_utf8();
        Some(ch)
    }

    pub fn eat(&mut self, ch: char) -> bool {
        if self.peek() == Some(ch) {
            self.read();
            true
        } else {
            false
        }
    }

    pub(super) fn skip_whitespace(&mut self) {
        while self.peek().is_some_and(char::is_whitespace) {
            self.read();
        }
    }

    pub fn word(&mut self) -> &'a str {
        let start = self.pos;
        while self
            .peek()
            .is_some_and(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-' | '.' | '+'))
        {
            self.read();
        }
        &self.input[start..self.pos]
    }

    pub fn string(&mut self) -> Result<String, CommandError> {
        self.text(false)
    }

    /// A string as SNBT writes it, which has more escapes than an argument.
    pub fn snbt_string(&mut self) -> Result<String, CommandError> {
        self.text(true)
    }

    fn text(&mut self, snbt: bool) -> Result<String, CommandError> {
        let Some(quote @ ('\'' | '"')) = self.peek() else {
            return Ok(self.word().to_owned());
        };
        self.read();
        let mut value = String::new();
        while let Some(ch) = self.read() {
            match ch {
                ch if ch == quote => return Ok(value),
                '\\' => match self.read() {
                    Some(ch) if ch == quote || ch == '\\' => value.push(ch),
                    Some('N') if snbt && self.eat('{') => {
                        let (name, _) = self
                            .rest()
                            .split_once('}')
                            .ok_or_else(|| self.error("snbt.parser.invalid_character_name"))?;
                        self.pos += name.len() + 1;
                        value.push(
                            names::lookup(&mut self.names, name)
                                .ok_or_else(|| self.error("snbt.parser.invalid_character_name"))?,
                        );
                    }
                    Some(ch) if snbt && let Some(ch) = self.escape(ch) => value.push(ch),
                    Some(ch) => {
                        return Err(CommandError::with_args(
                            "parsing.quote.escape",
                            [ch.to_string().into()],
                            Some(self.pos - ch.len_utf8()),
                        ));
                    }
                    None => break,
                },
                _ => value.push(ch),
            }
        }
        Err(self.error("parsing.quote.expected.end"))
    }

    /// What a letter after a backslash stands for in SNBT.
    fn escape(&mut self, letter: char) -> Option<char> {
        let digits = match letter {
            'b' => return Some('\u{8}'),
            'f' => return Some('\u{c}'),
            'n' => return Some('\n'),
            'r' => return Some('\r'),
            's' => return Some(' '),
            't' => return Some('\t'),
            '\'' | '"' => return Some(letter),
            'x' => 2,
            'u' => 4,
            'U' => 8,
            _ => return None,
        };
        let mut code = self.hex(digits)?;
        if digits == 4 && matches!(code, 0xd800..0xe000) {
            // Half of a character that takes two. One on its own is nothing.
            let at = self.pos;
            let low = (code < 0xdc00 && self.eat('\\') && self.eat('u'))
                .then(|| self.hex(4))
                .flatten()
                .filter(|low| matches!(low, 0xdc00..0xe000));
            code = match low {
                Some(low) => 0x10000 + ((code - 0xd800) << 10) + (low - 0xdc00),
                None => {
                    self.pos = at;
                    char::REPLACEMENT_CHARACTER.into()
                }
            };
        }
        char::from_u32(code)
    }

    fn hex(&mut self, digits: usize) -> Option<u32> {
        let code = self.rest().get(..digits)?;
        if !code.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        self.pos += digits;
        u32::from_str_radix(code, 16).ok()
    }

    /// A whole number, as an index is written.
    pub(super) fn whole(&mut self) -> Result<i32, CommandError> {
        let start = self.pos;
        let rest = self.rest();
        let end = rest
            .find(|ch: char| !ch.is_ascii_digit() && !matches!(ch, '-' | '.'))
            .unwrap_or(rest.len());
        self.pos += end;
        let text = &rest[..end];
        if text.is_empty() {
            return Err(self.error("parsing.int.expected"));
        }
        text.parse().map_err(|_| {
            CommandError::with_args("parsing.int.invalid", [text.to_owned().into()], Some(start))
        })
    }

    pub fn error(&self, key: &'static str) -> CommandError {
        CommandError::at(key, self.pos)
    }

    pub(super) fn number(&mut self) -> Result<f64, CommandError> {
        let start = self.pos;
        while self
            .peek()
            .is_some_and(|ch| ch.is_ascii_digit() || matches!(ch, '-' | '.'))
        {
            self.read();
        }
        let value = &self.input[start..self.pos];
        if value.is_empty() {
            return Err(self.error("parsing.double.expected"));
        }
        value.parse().map_err(|_| {
            CommandError::with_args(
                "parsing.double.invalid",
                [value.to_owned().into()],
                Some(start),
            )
        })
    }
}

#[derive(Clone, Copy)]
struct Axis {
    value: f64,
    relative: bool,
}

impl Axis {
    fn apply(self, origin: f64) -> f64 {
        self.value + if self.relative { origin } else { 0.0 }
    }
}

impl Default for Axis {
    fn default() -> Self {
        Self {
            value: 0.0,
            relative: false,
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct Coordinates<const N: usize> {
    axes: [Axis; N],
    pub(super) local: bool,
}

impl<const N: usize> Coordinates<N> {
    pub fn parse(reader: &mut Cursor<'_>, auto_center: bool) -> Result<Self, CommandError> {
        let start = reader.pos;
        let local = N == 3 && reader.peek() == Some('^');
        let incomplete = if N == 3 {
            "argument.pos3d.incomplete"
        } else if auto_center {
            "argument.pos2d.incomplete"
        } else {
            "argument.rotation.incomplete"
        };
        let mut axes = [Axis::default(); N];
        for (index, axis) in axes.iter_mut().enumerate() {
            if index > 0 && !reader.eat(' ') {
                return Err(CommandError::at(incomplete, start));
            }
            let Some(ch) = reader.peek() else {
                return Err(reader.error("argument.pos.missing.double"));
            };
            if (ch == '^') != local {
                return Err(CommandError::at(
                    "argument.pos.mixed",
                    if local { start } else { reader.pos },
                ));
            }
            let relative = reader.eat(if local { '^' } else { '~' });
            let number_start = reader.pos;
            let mut value = match reader.peek() {
                None | Some(' ') => 0.0,
                Some(_) => reader.number()?,
            };
            if auto_center
                && (N == 2 || index != 1)
                && !relative
                && !reader.input[number_start..reader.pos].contains('.')
            {
                value += 0.5;
            }
            *axis = Axis { value, relative };
        }
        Ok(Self { axes, local })
    }

    pub fn parse_block_pos(reader: &mut Cursor<'_>) -> Result<Self, CommandError> {
        let start = reader.pos;
        let local = reader.peek() == Some('^');
        let incomplete = if N == 3 {
            "argument.pos3d.incomplete"
        } else {
            "argument.pos2d.incomplete"
        };
        let mut axes = [Axis::default(); N];
        for (index, axis) in axes.iter_mut().enumerate() {
            if index > 0 && !reader.eat(' ') {
                return Err(CommandError::at(incomplete, start));
            }
            let Some(ch) = reader.peek() else {
                return Err(reader.error("argument.pos.missing.int"));
            };
            if (ch == '^') != local {
                return Err(CommandError::at(
                    "argument.pos.mixed",
                    if local { start } else { reader.pos },
                ));
            }
            let relative = reader.eat(if local { '^' } else { '~' });
            let value = match reader.peek() {
                None | Some(' ') => 0.0,
                Some(_) => {
                    if relative {
                        reader.number()?
                    } else {
                        f64::from(parse_int(reader, None, None)?)
                    }
                }
            };
            *axis = Axis { value, relative };
        }
        Ok(Self { axes, local })
    }

    pub fn relative(self) -> [bool; N] {
        self.axes.map(|axis| axis.relative)
    }
}

impl Coordinates<3> {
    /// Two whole block coordinates, for a column.
    pub fn parse_column(reader: &mut Cursor<'_>) -> Result<Self, CommandError> {
        let flat = Coordinates::<2>::parse_block_pos(reader)?;
        let [x, z] = flat.axes;
        let y = Axis {
            value: 0.0,
            relative: true,
        };
        Ok(Self {
            axes: [x, y, z],
            local: flat.local,
        })
    }

    pub fn position(self, origin: [f64; 3], yaw: f32, pitch: f32) -> [f64; 3] {
        if !self.local {
            return std::array::from_fn(|axis| self.axes[axis].apply(origin[axis]));
        }
        // Local coordinates use the nearest sample in a 65,536-entry sine table.
        fn sin(angle: f32) -> f32 {
            let index = (angle * 10_430.378).round() as i32 & 65535;
            (f64::from(index) * std::f64::consts::TAU / 65536.0).sin() as f32
        }
        fn cos(angle: f32) -> f32 {
            let index = ((angle * 10_430.378).round() as i32 + 16_384) & 65535;
            (f64::from(index) * std::f64::consts::TAU / 65536.0).sin() as f32
        }
        let yaw = (yaw + 90.0).to_radians();
        let up_angle = (-pitch + 90.0).to_radians();
        let pitch = (-pitch).to_radians();
        let direction =
            |angle| [cos(yaw) * cos(angle), sin(angle), sin(yaw) * cos(angle)].map(f64::from);
        let forward = direction(pitch);
        let up = direction(up_angle);
        let left = std::array::from_fn::<_, 3, _>(|i| {
            let (j, k) = ((i + 1) % 3, (i + 2) % 3);
            up[j] * forward[k] - up[k] * forward[j]
        });
        let [l, u, f] = self.axes.map(|axis| axis.value);
        std::array::from_fn(|i| origin[i] + (f * forward[i] + u * up[i] + l * left[i]))
    }

    pub fn block_pos(self, origin: [f64; 3], yaw: f32, pitch: f32) -> BlockPos {
        let [x, y, z] = self.position(origin, yaw, pitch);
        BlockPos::new(x.floor() as i32, y.floor() as i32, z.floor() as i32)
    }
}

impl Coordinates<2> {
    pub fn horizontal(self, [x, _, z]: [f64; 3]) -> [f64; 2] {
        [self.axes[0].apply(x), self.axes[1].apply(z)]
    }

    pub fn rotation(self, [yaw, pitch]: [f32; 2]) -> [f32; 2] {
        [
            self.axes[0].apply(yaw.into()) as f32,
            self.axes[1].apply(pitch.into()) as f32,
        ]
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Order {
    Arbitrary,
    Nearest,
    Furthest,
    Random,
}

/// Blocks have a position for distance tests but no entity for @s.
#[derive(Clone, Copy)]
pub(in crate::game) enum Origin<'a> {
    Player(&'a Player),
    Branch([f64; 3], Option<i32>),
    /// An entity still being put in the world. Only `@s` finds it, and it has
    /// no place of its own yet.
    Arriving(i32),
    Block(BlockPos),
    Position([f64; 3]),
}

impl Origin<'_> {
    /// Who `@s` is.
    pub(super) fn actor(self) -> Option<i32> {
        match self {
            Self::Player(player) => Some(player.entity_id),
            Self::Branch(_, id) => id,
            Self::Arriving(id) => Some(id),
            Self::Block(_) | Self::Position(_) => None,
        }
    }

    pub(super) fn position(self) -> [f64; 3] {
        match self {
            Self::Player(player) => player.position,
            Self::Block(pos) => [pos.x, pos.y, pos.z].map(|n| f64::from(n) + 0.5),
            Self::Position(pos) | Self::Branch(pos, _) => pos,
            Self::Arriving(_) => [0.0; 3],
        }
    }
}

pub(super) enum Selector {
    Name(String),
    Id(Uuid),
    Query(Box<Query>),
}

/// Slots belong to one dimension. A player can move during a command,
/// so keep the connection rather than an index into the player list.
#[derive(Clone, Copy)]
pub(super) enum Target {
    Player(ConnId),
    Entity(Dimension, Slot),
}

pub(super) struct Query {
    alive_only: bool,
    only_players: bool,
    source_only: bool,
    limit: usize,
    order: Order,
    name: Option<(String, bool)>,
    team: Option<(String, bool)>,
    tags: Vec<(String, bool)>,
    scores: Vec<(String, std::ops::RangeInclusive<i32>)>,
    types: SmallVec<[TypeFilter; 1]>,
    origin: [Option<f64>; 3],
    distance: Option<(f64, f64)>,
    filters: Option<Box<Filters>>,
}

#[derive(Clone, Copy)]
enum TypeFilter {
    Only(&'static str),
    Except(&'static str),
    // An unknown tag matches nothing, so its negation matches everything.
    Tag { key: Option<TagKey>, inverted: bool },
}

impl TypeFilter {
    fn parse(reader: &mut Cursor<'_>, previous: &[Self]) -> Result<Self, CommandError> {
        let start = reader.pos;
        let inverted = reader.eat('!');
        reader.skip_whitespace();
        let tag = reader.eat('#');
        // One tag can accompany any number of exclusions. A positive
        // concrete type must be the only type option.
        let applicable = if tag {
            !previous.iter().any(|f| matches!(f, Self::Tag { .. }))
        } else {
            inverted || previous.is_empty()
        };
        if !applicable {
            return Err(CommandError::with_args(
                "argument.entity.options.inapplicable",
                ["type".to_owned().into()],
                Some(start),
            ));
        }
        let kind = parse_resource_location(reader)?;
        if tag {
            return Ok(Self::Tag {
                key: TagKey::lookup("minecraft:entity_type", &normalise_id(kind)),
                inverted,
            });
        }
        let id = EntityTypeId::from_name(kind).ok_or_else(|| {
            CommandError::with_args(
                "argument.entity.options.type.invalid",
                [normalise_id(kind).into_owned().into()],
                Some(start),
            )
        })?;
        Ok(if inverted {
            Self::Except(id.name())
        } else {
            Self::Only(id.name())
        })
    }

    fn matches(self, kind: &str) -> bool {
        match self {
            Self::Only(name) => name == kind,
            Self::Except(name) => name != kind,
            Self::Tag { key, inverted } => {
                key.is_some_and(|tag| {
                    EntityTypeId::from_name(kind).is_some_and(|id| tag.contains(id.0))
                }) != inverted
            }
        }
    }
}

pub(super) const SELECTORS: [(&str, &str); 6] = [
    ("@p", "argument.entity.selector.nearestPlayer"),
    ("@a", "argument.entity.selector.allPlayers"),
    ("@r", "argument.entity.selector.randomPlayer"),
    ("@s", "argument.entity.selector.self"),
    ("@e", "argument.entity.selector.allEntities"),
    ("@n", "argument.entity.selector.nearestEntity"),
];

/// What a selector can ask for, in the order `Query::options` numbers them.
const OPTIONS: [&str; 21] = [
    "name",
    "x",
    "y",
    "z",
    "distance",
    "limit",
    "sort",
    "type",
    "team",
    "scores",
    "tag",
    "dx",
    "dy",
    "dz",
    "level",
    "y_rotation",
    "x_rotation",
    "gamemode",
    "advancements",
    "nbt",
    "predicate",
];

/// Complete the first option of a selector, replacing only its key or value.
pub(super) fn suggest_selector(prefix: &str, out: &mut Vec<Suggestion>) -> usize {
    let Some((selector, option)) = prefix.split_once('[') else {
        return 0;
    };
    if !SELECTORS.iter().any(|(name, _)| *name == selector) {
        return 0;
    }
    if let Some(value) = option.strip_prefix("type=") {
        let bare = value.strip_prefix('!').unwrap_or(value);
        let mut kinds = Vec::new();
        locate::suggest("minecraft:entity_type", bare, &mut kinds);
        if value.is_empty() || value.starts_with('!') {
            out.extend(
                kinds
                    .iter()
                    .map(|entry| suggestion(&format!("!{}", entry.text))),
            );
        }
        if !value.starts_with('!') {
            out.extend(kinds);
        }
        return prefix.len() - value.len();
    }
    out.extend(
        OPTIONS
            .into_iter()
            .filter(|key| {
                key.starts_with(option) && !(selector == "@s" && matches!(*key, "limit" | "sort"))
            })
            .map(|key| Suggestion {
                text: format!("{key}="),
                tooltip: Some(Text::translate(
                    format!("argument.entity.options.{key}.description"),
                    [],
                )),
            }),
    );
    selector.len() + 1
}

/// What a search is gathered into, and whether the order makes a difference.
trait Gather<T>: FromIterator<T> {
    const ORDERED: bool;
}

impl<T> Gather<T> for Vec<T> {
    const ORDERED: bool = true;
}

struct Count(usize);

impl Gather<Target> for Count {
    const ORDERED: bool = false;
}

impl FromIterator<Target> for Count {
    fn from_iter<I: IntoIterator<Item = Target>>(targets: I) -> Self {
        Self(targets.into_iter().count())
    }
}

impl Selector {
    pub fn parse(
        reader: &mut Cursor<'_>,
        allow_selectors: bool,
        single: bool,
        players_only: bool,
    ) -> Result<Self, CommandError> {
        let start = reader.pos;
        if reader.peek() == Some('@') {
            if !allow_selectors {
                return Err(reader.error("argument.entity.selector.not_allowed"));
            }
            let query = Query::parse(reader)?;
            if single && query.limit > 1 {
                let key = if players_only {
                    "argument.player.toomany"
                } else {
                    "argument.entity.toomany"
                };
                return Err(CommandError::at(key, 0));
            }
            if players_only && !query.only_players && !query.source_only {
                return Err(CommandError::at("argument.player.entities", 0));
            }
            return Ok(Self::Query(Box::new(query)));
        }
        let name = reader.string()?;
        if let Ok(id) = Uuid::try_parse(&name) {
            if players_only {
                return Err(CommandError::at("argument.player.entities", 0));
            }
            return Ok(Self::Id(id));
        }
        if name.is_empty() || name.encode_utf16().count() > 16 {
            return Err(CommandError::at("argument.entity.invalid", start));
        }
        Ok(Self::Name(name))
    }

    pub fn select(&self, game: &Game, source: Sender) -> Vec<usize> {
        self.resolve(
            game,
            source.origin(game),
            game.players.iter().enumerate(),
            std::iter::empty(),
        )
    }

    pub fn select_living(&self, game: &Game, source: Sender) -> Vec<Living> {
        self.resolve(
            game,
            source.origin(game),
            game.players
                .iter()
                .enumerate()
                .map(|(i, p)| (Living::Player(i), p)),
            game.entities
                .mob_slots()
                .map(|slot| (Living::Mob(slot), &game.entities, slot))
                .chain(
                    game.entities
                        .stand_slots()
                        .map(|slot| (Living::Stand(slot), &game.entities, slot)),
                ),
        )
    }

    pub fn select_players(&self, game: &Game, source: Sender) -> Vec<ConnId> {
        self.select_entities(game, source.origin(game))
            .into_iter()
            .filter_map(|target| match target {
                Target::Player(conn) => Some(conn),
                Target::Entity(..) => None,
            })
            .collect()
    }

    pub fn select_entities(&self, game: &Game, source: Origin<'_>) -> Vec<Target> {
        self.collect_entities(game, source)
    }

    pub fn count_entities(&self, game: &Game, source: Origin<'_>) -> usize {
        self.collect_entities::<Count>(game, source).0
    }

    fn collect_entities<C: Gather<Target>>(&self, game: &Game, source: Origin<'_>) -> C {
        // An explicit origin or distance (even 0..) limits the search to this dimension.
        let local = matches!(self, Self::Query(q) if q.distance.is_some()
            || q.origin.iter().any(Option::is_some)
            || q.area(source).is_some());
        let worlds = || {
            game.entity_sets()
                .filter(|(dim, _, _)| !local || *dim == game.dimension())
        };
        let players = worlds()
            .flat_map(|(_, players, _)| players.iter().map(|p| (Target::Player(p.conn), p)));
        if matches!(self, Self::Query(q) if q.source_only) {
            let actor = source.actor();
            let entities = worlds().filter_map(|(dim, _, pool)| {
                let slot = pool.by_id(actor?)?;
                Some((Target::Entity(dim, slot), pool, slot))
            });
            return self.resolve(game, source, players, entities);
        }
        let arriving = match source {
            Origin::Arriving(id) => Some(id),
            _ => None,
        };
        let present = move |id| arriving != Some(id);
        let selectable = move |world: &World, entities: &Entities, slot: Slot| {
            let (id, _, [x, _, z]) = entities.identity(slot);
            present(id) && world.loaded(ChunkPos::containing(x, z)).is_some()
        };
        if let Self::Query(query) = self
            && !query.only_players
            && let Some(area) = query.area(source)
        {
            // Everybody in a section comes out together, players among them. A
            // section is in one chunk, so that is only looked up once.
            let (dim, pool) = (game.dimension(), &game.entities);
            let mut found: Vec<_> = players
                .map(|(target, player)| {
                    let rank = Entities::section_rank(player.position);
                    (rank, Some((target, Found::Player(player))), &[][..])
                })
                .collect();
            for (rank, chunk, slots) in pool.sections_near(&area) {
                if game.world.loaded(chunk).is_some() {
                    found.push((rank, None, slots));
                }
            }
            if C::ORDERED {
                found.sort_by_key(|&(rank, ..)| rank);
            }
            let found = found.into_iter().flat_map(|(_, player, slots)| {
                let entities = slots
                    .iter()
                    .filter(|&&slot| !pool.removed(slot) && present(pool.identity(slot).0))
                    .flat_map(move |&slot| {
                        let parts = pool
                            .part_slots(slot, &area)
                            .filter(|&part| !pool.removed(part));
                        std::iter::once(slot).chain(parts)
                    })
                    .map(move |slot| (Target::Entity(dim, slot), Found::Entity(pool, slot)));
                player.into_iter().chain(entities)
            });
            return query.pick(game, source, found);
        }
        let entities = game
            .entity_worlds()
            .filter(|(world, _)| !local || world.dimension() == game.dimension())
            .flat_map(|(world, entities)| {
                let dim = world.dimension();
                entities
                    .all_slots()
                    .filter(move |&slot| selectable(world, entities, slot))
                    .map(move |slot| (Target::Entity(dim, slot), entities, slot))
            });
        self.resolve(game, source, players, entities)
    }

    /// Each command supplies just the kinds of target it can act on.
    fn resolve<'a, T, C: Gather<T>>(
        &self,
        game: &Game,
        source: Origin<'_>,
        mut players: impl Iterator<Item = (T, &'a Player)>,
        entities: impl Iterator<Item = (T, &'a Entities, Slot)>,
    ) -> C {
        let mut entities = entities.filter(|&(_, pool, slot)| !pool.removed(slot));
        match self {
            Self::Name(name) => players
                .find(|(_, p)| p.name.eq_ignore_ascii_case(name))
                .map(|(target, _)| target)
                .into_iter()
                .collect(),
            Self::Id(uuid) => players
                .find(|(_, p)| p.uuid == *uuid)
                .map(|(target, _)| target)
                .or_else(|| {
                    entities
                        .find(|&(_, pool, slot)| pool.identity(slot).1 == uuid.as_u128())
                        .map(|(target, _, _)| target)
                })
                .into_iter()
                .collect(),
            Self::Query(query) => query.select(game, source, players, entities),
        }
    }
}

impl Query {
    fn parse(reader: &mut Cursor<'_>) -> Result<Self, CommandError> {
        reader.eat('@');
        let pos = reader.pos;
        let Some(kind) = reader.read() else {
            return Err(reader.error("argument.entity.selector.missing"));
        };
        let (limit, order, only_players, source_only) = match kind {
            'a' => (i32::MAX as usize, Order::Arbitrary, true, false),
            'e' => (i32::MAX as usize, Order::Arbitrary, false, false),
            'p' => (1, Order::Nearest, true, false),
            'n' => (1, Order::Nearest, false, false),
            'r' => (1, Order::Random, true, false),
            's' => (1, Order::Arbitrary, false, true),
            _ => {
                return Err(CommandError::with_args(
                    "argument.entity.selector.unknown",
                    [format!("@{kind}").into()],
                    Some(pos),
                ));
            }
        };
        let mut query = Self {
            alive_only: matches!(kind, 'e' | 'n'),
            only_players,
            source_only,
            limit,
            order,
            name: None,
            team: None,
            tags: vec![],
            scores: vec![],
            types: SmallVec::new(),
            origin: [None; 3],
            distance: None,
            filters: None,
        };
        if reader.eat('[') {
            query.options(reader)?;
        }
        Ok(query)
    }

    fn options(&mut self, reader: &mut Cursor<'_>) -> Result<(), CommandError> {
        let mut seen = 0u32;
        let mut moded = false;
        loop {
            reader.skip_whitespace();
            if reader.eat(']') {
                return Ok(());
            }
            if reader.peek().is_none() {
                return Err(reader.error("argument.entity.options.unterminated"));
            }
            let start = reader.pos;
            let key = reader.string()?;
            let Some(option) = OPTIONS.iter().position(|option| *option == key) else {
                return Err(CommandError::with_args(
                    "argument.entity.options.unknown",
                    [key.into()],
                    Some(start),
                ));
            };
            if seen & (1 << option) != 0 || (self.source_only && matches!(option, 5 | 6)) {
                return Err(CommandError::with_args(
                    "argument.entity.options.inapplicable",
                    [key.into()],
                    Some(start),
                ));
            }
            if !matches!(option, 7 | 10 | 17 | 19 | 20) {
                seen |= 1 << option;
            }
            reader.skip_whitespace();
            if !reader.eat('=') {
                return Err(CommandError::with_args(
                    "argument.entity.options.valueless",
                    [key.into()],
                    Some(start),
                ));
            }
            reader.skip_whitespace();
            let value_start = reader.pos;
            match option {
                0 => {
                    let inverted = reader.eat('!');
                    reader.skip_whitespace();
                    self.name = Some((reader.string()?, inverted));
                }
                1..=3 => self.origin[option - 1] = Some(reader.number()?),
                4 => {
                    self.distance = Some(distance_range(reader)?);
                }
                5 => {
                    let start = reader.pos;
                    while reader
                        .peek()
                        .is_some_and(|ch| ch.is_ascii_digit() || ch == '-')
                    {
                        reader.read();
                    }
                    let value = &reader.input[start..reader.pos];
                    let limit: i32 = value.parse().map_err(|_| {
                        if value.is_empty() {
                            reader.error("parsing.int.expected")
                        } else {
                            CommandError::with_args(
                                "parsing.int.invalid",
                                [value.to_owned().into()],
                                Some(start),
                            )
                        }
                    })?;
                    if limit < 1 {
                        return Err(CommandError::at(
                            "argument.entity.options.limit.toosmall",
                            value_start,
                        ));
                    }
                    self.limit = limit as usize;
                }
                6 => {
                    self.order = match reader.word() {
                        "nearest" => Order::Nearest,
                        "furthest" => Order::Furthest,
                        "arbitrary" => Order::Arbitrary,
                        "random" => Order::Random,
                        other => {
                            return Err(CommandError::with_args(
                                "argument.entity.options.sort.irreversible",
                                [other.to_owned().into()],
                                Some(value_start),
                            ));
                        }
                    };
                }
                10 => {
                    let inverted = reader.eat('!');
                    reader.skip_whitespace();
                    self.tags.push((reader.word().to_owned(), inverted));
                }
                8 => {
                    let inverted = reader.eat('!');
                    reader.skip_whitespace();
                    self.team = Some((reader.word().into(), inverted));
                }
                9 => {
                    if !reader.eat('{') {
                        return Err(reader.error("argument.range.empty"));
                    }
                    loop {
                        reader.skip_whitespace();
                        if reader.eat('}') {
                            break;
                        }
                        let key = reader.word();
                        reader.skip_whitespace();
                        if key.is_empty() || !reader.eat('=') {
                            return Err(reader.error("argument.range.empty"));
                        }
                        reader.skip_whitespace();
                        let raw = reader.word();
                        let range = int_range(raw, reader)?;
                        self.scores.push((key.into(), range));
                        reader.skip_whitespace();
                        if !reader.eat(',') {
                            if !reader.eat('}') {
                                return Err(reader.error("argument.range.empty"));
                            }
                            break;
                        }
                    }
                }
                7 => {
                    let filter = TypeFilter::parse(reader, &self.types)?;
                    if let TypeFilter::Only(kind) = filter {
                        seen |= 1 << option;
                        self.only_players |= kind == "minecraft:player";
                    }
                    self.types.push(filter);
                }
                _ => {
                    let filters = self.filters.get_or_insert_default();
                    match option {
                        11..=13 => filters.extend(option - 11, reader.number()?),
                        14 => filters.level(reader)?,
                        15 | 16 => filters.rotation(option - 15, reader)?,
                        17 => {
                            // Any number of modes can be ruled out, or one asked for.
                            let first = !std::mem::replace(&mut moded, true);
                            if filters.mode(reader)? {
                                if !first {
                                    return Err(CommandError::with_args(
                                        "argument.entity.options.inapplicable",
                                        [key.into()],
                                        Some(start),
                                    ));
                                }
                                seen |= 1 << option;
                            }
                        }
                        18 => filters.advancements(reader)?,
                        19 => filters.nbt(reader)?,
                        _ => filters.predicate(reader)?,
                    }
                    self.only_players |= filters.players_only();
                }
            }
            reader.skip_whitespace();
            if reader.eat(']') {
                return Ok(());
            }
            if !reader.eat(',') {
                return Err(reader.error("argument.entity.options.unterminated"));
            }
        }
    }

    /// The part of the dimension it can only find anything in, if it says.
    fn area(&self, source: Origin<'_>) -> Option<Aabb> {
        let origin = self.corner(source);
        if let Some(volume) = self.filters.as_ref().and_then(|f| f.volume(origin)) {
            return Some(volume);
        }
        let (_, max) = self.distance.filter(|(_, max)| max.is_finite())?;
        Some(Aabb {
            min: origin.map(|n| n - max),
            max: origin.map(|n| n + max),
        })
    }

    fn corner(&self, source: Origin<'_>) -> [f64; 3] {
        let position = source.position();
        std::array::from_fn(|i| self.origin[i].unwrap_or(position[i]))
    }

    fn select<'a, T, C: Gather<T>>(
        &self,
        game: &Game,
        source: Origin<'_>,
        players: impl Iterator<Item = (T, &'a Player)>,
        entities: impl Iterator<Item = (T, &'a Entities, Slot)>,
    ) -> C {
        let include_entities =
            !self.only_players && (!self.source_only || source.actor().is_some());
        let found = players
            .map(|(target, player)| (target, Found::Player(player)))
            .chain(
                entities
                    .take(if include_entities { usize::MAX } else { 0 })
                    .map(|(target, pool, slot)| (target, Found::Entity(pool, slot))),
            );
        self.pick(game, source, found)
    }

    /// Keeps whatever passes every test, in the order and number asked for.
    fn pick<'a, T, C: Gather<T>>(
        &self,
        game: &Game,
        source: Origin<'_>,
        found: impl Iterator<Item = (T, Found<'a>)>,
    ) -> C {
        let board = game.world.board();
        let origin = self.corner(source);
        let distance = |position: [f64; 3]| {
            position
                .into_iter()
                .zip(origin)
                .map(|(a, b)| (a - b).powi(2))
                .sum::<f64>()
        };
        // Without a distance to keep to, even a place that is no number is in reach.
        let in_reach = |dist: f64| {
            self.distance
                .is_none_or(|(min, max)| (min.powi(2)..=max.powi(2)).contains(&dist))
        };
        let matches_holder = |name: &str| {
            self.team.as_ref().is_none_or(|(wanted, inverted)| {
                (board.team(name).map_or("", |t| t.name()) == wanted) != *inverted
            }) && self.scores.iter().all(|(key, range)| {
                board
                    .objective(key)
                    .and_then(|id| board.score(name, id))
                    .is_some_and(|score| range.contains(&score.value))
            })
        };
        let matches_tags = |data: Option<&Compound>| {
            let tags = data.and_then(|n| n.list("Tags")).unwrap_or_default();
            self.tags.iter().all(|(name, inverted)| {
                let found = if name.is_empty() {
                    tags.is_empty()
                } else {
                    tags.iter().any(|t| t.as_str() == Some(name))
                };
                found != *inverted
            })
        };
        let matches_type = |kind: &str| self.types.iter().all(|filter| filter.matches(kind));
        let volume = self.filters.as_ref().and_then(|f| f.volume(origin));
        // Players alone, or `@s`, don't go through sections.
        let window = (!self.only_players && !self.source_only)
            .then(|| self.area(source))
            .flatten()
            .map(|area| Window::around(&area));
        let near = |position| window.is_none_or(|window| window.holds(position));
        let candidates = found.filter_map(|(target, found)| {
            let dist = match found {
                Found::Player(player) => {
                    if self.source_only && source.actor() != Some(player.entity_id)
                        || self.alive_only && player.vitals.is_dead()
                    {
                        return None;
                    }
                    let dist = distance(player.position);
                    let passes = in_reach(dist)
                        && near(player.position)
                        && matches_type("minecraft:player")
                        && matches_holder(&player.name)
                        && matches_tags(player.data.as_ref().map(|d| &d.data))
                        && self
                            .name
                            .as_ref()
                            .is_none_or(|(name, inverted)| (player.name == *name) != *inverted);
                    passes.then_some(dist)?
                }
                Found::Entity(pool, slot) => {
                    if self.source_only && source.actor() != Some(pool.identity(slot).0) {
                        return None;
                    }
                    if self.alive_only && slot.is_mob() && pool.mob(slot).health <= 0.0 {
                        return None;
                    }
                    let dist = distance(pool.identity(slot).2);
                    let holder = || Uuid::from_u128(pool.identity(slot).1).to_string();
                    let passes = in_reach(dist)
                        // Parts came from the owner's section and have no section of their own.
                        && (near(pool.identity(slot).2)
                            || slot.pool() == crate::entity::PROPS && pool.prop(slot).is_part())
                        && (self.types.is_empty() || matches_type(pool.description(slot).0))
                        && (self.tags.is_empty() || matches_tags(pool.saved_fields(slot).1))
                        && ((self.team.is_none() && self.scores.is_empty())
                            || matches_holder(&holder()))
                        && self.name.as_ref().is_none_or(|(name, inverted)| {
                            super::names::entity_name_matches(pool, slot, name) != *inverted
                        });
                    passes.then_some(dist)?
                }
            };
            self.filters
                .as_ref()
                .is_none_or(|filters| filters.admits(found, volume.as_ref()))
                .then_some((target, found, dist))
        });
        // Predicates and saved data cost the most to work out, so only as many
        // as it takes to reach the limit are asked about them.
        let first = |candidates: &mut dyn Iterator<Item = (T, Found<'a>, f64)>| {
            candidates
                .filter(|&(_, found, _)| {
                    self.filters
                        .as_ref()
                        .is_none_or(|filters| filters.asked_last(game, found))
                })
                .take(self.limit)
                .map(|(target, ..)| target)
                .collect()
        };
        if !C::ORDERED || matches!(self.order, Order::Arbitrary) {
            return first(&mut { candidates });
        }
        let mut candidates: Vec<_> = candidates.collect();
        match self.order {
            Order::Arbitrary => unreachable!(),
            Order::Nearest => candidates.sort_by(|a, b| a.2.total_cmp(&b.2)),
            Order::Furthest => candidates.sort_by(|a, b| b.2.total_cmp(&a.2)),
            Order::Random => {
                for i in (1..candidates.len()).rev() {
                    let Ok(random) = crate::host::entropy() else {
                        break;
                    };
                    candidates.swap(i, (random % (i as u64 + 1)) as usize);
                }
            }
        }
        first(&mut candidates.into_iter())
    }
}

fn distance_range(reader: &mut Cursor<'_>) -> Result<(f64, f64), CommandError> {
    let key = "argument.entity.options.distance.negative";
    let (min, max) = filters::range(reader, "parsing.double.invalid", key)?;
    Ok((min.unwrap_or(0.0), max.unwrap_or(f64::INFINITY)))
}

pub(super) fn parse_bool(reader: &mut Cursor<'_>) -> Result<bool, CommandError> {
    let start = reader.pos;
    let word = reader.word();
    match word {
        "true" => Ok(true),
        "false" => Ok(false),
        "" => Err(CommandError::at("parsing.bool.expected", start)),
        other => Err(CommandError::with_args(
            "parsing.bool.invalid",
            [other.to_owned().into()],
            Some(start),
        )),
    }
}

pub(super) fn parse_int(
    reader: &mut Cursor<'_>,
    min: Option<i32>,
    max: Option<i32>,
) -> Result<i32, CommandError> {
    let start = reader.pos;
    while reader
        .peek()
        .is_some_and(|ch| ch.is_ascii_digit() || matches!(ch, '-' | '.'))
    {
        reader.read();
    }
    let raw = &reader.input[start..reader.pos];
    if raw.is_empty() {
        return Err(CommandError::at("parsing.int.expected", start));
    }
    let value: i32 = raw.parse().map_err(|_| {
        CommandError::with_args("parsing.int.invalid", [raw.to_owned().into()], Some(start))
    })?;
    if let Some(min) = min
        && value < min
    {
        return Err(CommandError::with_args(
            "argument.integer.low",
            [min.into(), value.into()],
            Some(start),
        ));
    }
    if let Some(max) = max
        && value > max
    {
        return Err(CommandError::with_args(
            "argument.integer.big",
            [max.into(), value.into()],
            Some(start),
        ));
    }
    Ok(value)
}

pub(super) fn parse_float(
    reader: &mut Cursor<'_>,
    min: Option<f32>,
    max: Option<f32>,
) -> Result<f32, CommandError> {
    // A number too long for a float reads as infinity, which no argument takes.
    let (min, max) = (min.unwrap_or(f32::MIN), max.unwrap_or(f32::MAX));
    let start = reader.pos;
    let value = reader.number().map_err(|mut error| {
        error.key = match error.key {
            "parsing.double.expected" => "parsing.float.expected",
            _ => "parsing.float.invalid",
        };
        error
    })? as f32;
    if value < min {
        return Err(CommandError::with_args(
            "argument.float.low",
            [min.into(), value.into()],
            Some(start),
        ));
    }
    if value > max {
        return Err(CommandError::with_args(
            "argument.float.big",
            [max.into(), value.into()],
            Some(start),
        ));
    }
    Ok(value)
}

pub(super) fn parse_time(reader: &mut Cursor<'_>, min: i32) -> Result<i32, CommandError> {
    let amount = reader.number()?;
    let unit = match reader.peek() {
        Some(ch) if ch.is_ascii_alphabetic() => {
            reader.read();
            ch
        }
        _ => 't',
    };
    let scale = match unit {
        'd' => 24_000.0,
        's' => 20.0,
        't' => 1.0,
        _ => return Err(CommandError::at("argument.time.invalid_unit", reader.pos)),
    };
    let ticks = (amount * scale).round();
    if ticks > f64::from(i32::MAX) {
        return Err(CommandError::with_args(
            "argument.time.tick_count_too_high",
            [i32::MAX.into(), (ticks as i64).into()],
            Some(reader.pos),
        ));
    }
    let ticks = ticks as i32;
    if ticks < min {
        return Err(CommandError::with_args(
            "argument.time.tick_count_too_low",
            [min.into(), i64::from(ticks).into()],
            Some(reader.pos),
        ));
    }
    Ok(ticks)
}

pub(super) fn parse_resource_location<'a>(
    reader: &mut Cursor<'a>,
) -> Result<&'a str, CommandError> {
    let start = reader.pos;
    let id = read_id(reader)?;
    if id.is_empty() {
        return Err(CommandError::at("argument.id.invalid", start));
    }
    Ok(id)
}

/// A function's name, or a tag's after a `#`. Vanilla lets either be empty.
pub(super) fn parse_function(reader: &mut Cursor<'_>) -> Result<String, CommandError> {
    let mark = if reader.eat('#') { "#" } else { "" };
    let id = read_id(reader)?;
    Ok(format!("{mark}{}", normalise_id(id)))
}

pub(super) fn read_id<'a>(reader: &mut Cursor<'a>) -> Result<&'a str, CommandError> {
    let start = reader.pos;
    while reader.peek().is_some_and(|ch| {
        ch.is_ascii_lowercase() || ch.is_ascii_digit() || matches!(ch, '_' | '-' | '.' | ':' | '/')
    }) {
        reader.read();
    }
    let id = &reader.input[start..reader.pos];
    if id.matches(':').count() > 1 {
        return Err(CommandError::at("argument.id.invalid", start));
    }
    Ok(id)
}

pub(crate) fn normalise_id(raw: &str) -> std::borrow::Cow<'_, str> {
    match raw.split_once(':') {
        Some(("", path)) => std::borrow::Cow::Owned(format!("minecraft:{path}")),
        Some(_) => std::borrow::Cow::Borrowed(raw),
        None => std::borrow::Cow::Owned(format!("minecraft:{raw}")),
    }
}

/// Static registry names are already sorted, so a long list only needs
/// storage for the answers that will fit in one reply.
pub(super) fn suggest_registry(registry: &str, prefix: &str, out: &mut Vec<Suggestion>) {
    let Some(registry) = StaticRegistry::get(registry) else {
        return;
    };
    out.extend(
        registry
            .by_name
            .iter()
            .map(|&(name, _)| name)
            .filter(|name| *name != prefix && locate::fits(name, prefix))
            .take(SUGGESTIONS)
            .map(suggestion),
    );
}

pub(super) fn suggest_item(prefix: &str, predicate: bool, out: &mut Vec<Suggestion>) -> usize {
    if let Some((item, key)) = prefix.split_once('[') {
        let wildcard = predicate && (item == "*" || item.starts_with('#'));
        if (!wildcard && ItemId::from_name(&normalise_id(item)).is_none())
            || key.contains(['=', ',', ']'])
        {
            return 0;
        }
        let removing = key.starts_with('!');
        let key = key.strip_prefix('!').unwrap_or(key);
        if predicate && !key.is_empty() {
            let id = normalise_id(key);
            if id == "minecraft:count" || ComponentType::persistent_names().any(|name| name == id) {
                out.extend([",", "=", "]", "|", "~"].map(suggestion));
                return prefix.len();
            }
        }
        if !removing && (key.is_empty() || !predicate) {
            out.push(suggestion("!"));
            if predicate {
                out.push(suggestion("]"));
            }
        }
        if predicate && locate::fits("minecraft:count", key) {
            out.push(suggestion("minecraft:count"));
        }
        let suffix = if removing || predicate { "" } else { "=" };
        out.extend(
            ComponentType::persistent_names()
                .filter(|name| locate::fits(name, key))
                .map(|name| suggestion(&format!("{name}{suffix}"))),
        );
        return prefix.len() - key.len();
    }
    if predicate && prefix.is_empty() {
        out.extend(["#", "*"].map(suggestion));
    }
    if predicate && (prefix == "*" || ItemId::from_name(&normalise_id(prefix)).is_some()) {
        out.push(suggestion("["));
        return prefix.len();
    }
    if predicate && let Some(tag) = prefix.strip_prefix('#') {
        let names = TagKey::registries()
            .filter(|(name, _)| *name == "minecraft:item")
            .flat_map(|(_, entries)| entries.map(|(name, _)| name))
            .filter(|name| locate::fits(name, tag));
        out.extend(first_ids(names).map(suggestion));
        return 1;
    }
    suggest_registry("minecraft:item", prefix, out);
    0
}

/// What could finish the block in `text`, and how far in that starts. With
/// `tags` it may be a tag.
pub(super) fn suggest_block(text: &str, tags: bool, out: &mut Vec<Suggestion>) -> usize {
    let end = text.find(['[', '{']).unwrap_or(text.len());
    let (name, rest) = text.split_at(end);
    let tag = name.strip_prefix('#').filter(|_| tags);
    let blocks: Vec<BlockId> = match tag {
        Some(tag) => TagKey::lookup("minecraft:block", &normalise_id(tag))
            .map_or(&[][..], TagKey::ids)
            .iter()
            .map(|&id| BlockId(id))
            .collect(),
        None => BlockId::from_name(&normalise_id(name))
            .into_iter()
            .collect(),
    };
    if blocks.is_empty() {
        if rest.is_empty() && tags {
            locate::suggest("minecraft:block", name, out);
        } else if rest.is_empty() {
            locate::suggest_ids("minecraft:block", name, out);
        }
        return 0;
    }
    let mut add = |text: &str| out.push(suggestion(text));
    let holds_data = |block: &BlockId| block.data().block_entity_type().is_some();
    let mut properties: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    for (key, values) in blocks.iter().flat_map(|block| block.property_values()) {
        properties.entry(key).or_default().extend(values);
    }
    let Some(list) = rest.strip_prefix('[') else {
        if rest.is_empty() {
            if !properties.is_empty() {
                add("[");
            }
            if blocks.iter().any(holds_data) {
                add("{");
            }
        }
        return text.len();
    };
    if let Some((_, after)) = list.split_once(']') {
        if after.is_empty() && blocks.iter().any(holds_data) {
            add("{");
        }
        return text.len();
    }
    let (given, last) = list.rsplit_once(',').unwrap_or(("", list));
    for set in given.split(',') {
        properties.remove(set.split('=').next().unwrap_or(set).trim());
    }
    let Some((key, value)) = last.split_once('=') else {
        let key = last.trim_start();
        if properties.contains_key(key) {
            add("=");
            return text.len();
        }
        if list.is_empty() {
            add("]");
        }
        for name in properties.keys().filter(|name| name.starts_with(key)) {
            add(&format!("{name}="));
        }
        return text.len() - key.len();
    };
    let value = value.trim_start();
    let values = properties.remove(key.trim()).unwrap_or_default();
    let done = values.contains(value);
    // A tag takes any value, so even none could be the end of one.
    if done || (tag.is_some() && value.is_empty()) {
        add("]");
        if !properties.is_empty() {
            add(",");
        }
    }
    if done {
        return text.len();
    }
    values.iter().for_each(|value| add(value));
    text.len() - value.len()
}

/// Reads `[name=value,...]`. With a `block` the names and values have to be
/// ones it has.
fn parse_block_properties(
    reader: &mut Cursor<'_>,
    block: Option<BlockId>,
) -> Result<Vec<(String, String)>, CommandError> {
    let mut props: Vec<(String, String)> = Vec::new();
    if !reader.eat('[') {
        return Ok(props);
    }
    reader.skip_whitespace();
    if reader.eat(']') {
        return Ok(props);
    }
    let unclosed = |at| CommandError::at("argument.block.property.unclosed", at);
    loop {
        reader.skip_whitespace();
        let start = reader.pos;
        let key = reader.string()?;
        if key.is_empty() {
            return Err(unclosed(start));
        }
        if let Some(block) = block {
            let name = block.name().to_owned();
            if block.default_state().get_str(&key).is_none() {
                return Err(CommandError::with_args(
                    "argument.block.property.unknown",
                    [name.into(), key.into()],
                    Some(start),
                ));
            }
            if props.iter().any(|(seen, _)| *seen == key) {
                return Err(CommandError::with_args(
                    "argument.block.property.duplicate",
                    [key.into(), name.into()],
                    Some(start),
                ));
            }
        }
        reader.skip_whitespace();
        if !reader.eat('=') {
            return Err(unclosed(reader.pos));
        }
        reader.skip_whitespace();
        let start = reader.pos;
        let value = reader.string()?;
        if let Some(block) = block
            && block.default_state().with_str(&key, &value).is_none()
        {
            return Err(CommandError::with_args(
                "argument.block.property.invalid",
                [block.name().to_owned().into(), value.into(), key.into()],
                Some(start),
            ));
        }
        props.push((key, value));
        reader.skip_whitespace();
        if reader.eat(']') {
            return Ok(props);
        }
        if !reader.eat(',') {
            return Err(unclosed(reader.pos));
        }
    }
}

fn parse_block_data(reader: &mut Cursor<'_>) -> Result<Option<Box<Compound>>, CommandError> {
    if reader.peek() != Some('{') {
        return Ok(None);
    }
    Ok(Some(Box::new(snbt::parse_compound(reader)?)))
}

/// A block id with its properties, and the `{...}` block entity data after it if given.
#[derive(Clone)]
pub(super) struct BlockInput {
    pub state: BlockState,
    pub data: Option<Box<Compound>>,
    /// The properties that were written out. An edit never reshapes those.
    pub given: Vec<(String, String)>,
}

pub(super) fn parse_block_state(reader: &mut Cursor<'_>) -> Result<BlockInput, CommandError> {
    let start = reader.pos;
    if reader.peek() == Some('#') {
        return Err(CommandError::at("argument.block.tag.disallowed", start));
    }
    let raw_id = read_id(reader)?;
    let full_id = normalise_id(raw_id);
    let block = BlockId::from_name(&full_id).ok_or_else(|| {
        CommandError::with_args(
            "argument.block.id.invalid",
            [full_id.into_owned().into()],
            Some(start),
        )
    })?;
    let given = parse_block_properties(reader, Some(block))?;
    let nbt = parse_block_data(reader)?;
    let state = given
        .iter()
        .fold(block.default_state(), |state, (key, value)| {
            state.with_str(key, value).unwrap_or(state)
        });
    Ok(BlockInput {
        state,
        data: nbt,
        given,
    })
}

#[derive(Clone)]
pub(super) struct BlockPredicate {
    target: BlockPredicateTarget,
    properties: Vec<(String, String)>,
    /// What the block's data has to include.
    data: Option<Box<Compound>>,
}

#[derive(Clone, Copy)]
enum BlockPredicateTarget {
    Block(BlockId),
    Tag(TagKey),
}

impl BlockPredicate {
    pub fn parse(reader: &mut Cursor<'_>) -> Result<Self, CommandError> {
        let start = reader.pos;
        let target = if reader.eat('#') {
            let raw_tag = parse_resource_location(reader)?;
            let full_tag = normalise_id(raw_tag);
            let tag = TagKey::lookup("minecraft:block", &full_tag).ok_or_else(|| {
                CommandError::with_args(
                    "arguments.block.tag.unknown",
                    [full_tag.into_owned().into()],
                    Some(start),
                )
            })?;
            BlockPredicateTarget::Tag(tag)
        } else {
            let raw_id = read_id(reader)?;
            let full_id = normalise_id(raw_id);
            let block = BlockId::from_name(&full_id).ok_or_else(|| {
                CommandError::with_args(
                    "argument.block.id.invalid",
                    [full_id.into_owned().into()],
                    Some(start),
                )
            })?;
            BlockPredicateTarget::Block(block)
        };
        let block = match target {
            BlockPredicateTarget::Block(block) => Some(block),
            BlockPredicateTarget::Tag(_) => None,
        };
        Ok(Self {
            target,
            properties: parse_block_properties(reader, block)?,
            data: parse_block_data(reader)?,
        })
    }

    pub fn matches(&self, world: &World, pos: BlockPos) -> bool {
        self.fits(world.block(pos))
            && self.data.as_ref().is_none_or(|data| {
                edit::contents(world, pos).is_some_and(|held| {
                    data.iter()
                        .all(|(key, value)| held.get(key).is_some_and(|held| subset(value, held)))
                })
            })
    }

    fn fits(&self, state: BlockState) -> bool {
        let block_ok = match self.target {
            BlockPredicateTarget::Block(id) => state.block() == id,
            BlockPredicateTarget::Tag(tag) => tag.contains(state.block().0),
        };
        block_ok
            && self
                .properties
                .iter()
                .all(|(k, v)| state.get_str(k).is_some_and(|actual| actual == v))
    }
}

pub(super) fn parse_component(reader: &mut Cursor<'_>) -> Result<Text, CommandError> {
    let start = reader.pos;
    let mut tag = snbt::parse(reader).map_err(|mut error| {
        // The component argument reports the first alternative at the
        // furthest cursor, including a possible operation after a word.
        match error.key {
            "parsing.quote.expected.end" => error.key = "snbt.parser.invalid_string_contents",
            "parsing.quote.escape" => {
                error.key = "argument.literal.incorrect";
                error.args = vec!["b".into()];
            }
            "argument.literal.incorrect"
                if matches!(error.args.as_slice(),
                [super::TranslationArg::String(s)] if matches!(s.as_ref(), "}" | "]")) =>
            {
                let end = reader.input[start..reader.pos].trim_end();
                let word = end.rsplit([':', '[', ',', ' ']).next().unwrap_or_default();
                let expected = if word.parse::<i64>().is_ok() {
                    "."
                } else if end.ends_with(['"', '\'', '}', ']', ')'])
                    || word.starts_with(|c: char| c.is_ascii_digit())
                {
                    ","
                } else {
                    "("
                };
                error.args = vec![expected.into()];
            }
            "snbt.parser.expected_unquoted_string"
                if reader.input[start..reader.pos].ends_with('[') =>
            {
                error.key = "argument.literal.incorrect";
                error.args = vec!["B".into()];
            }
            _ => {}
        }
        error
    })?;
    super::writing::command_text(&mut tag).map_err(|message| {
        CommandError::with_args("argument.component.invalid", [message.into()], Some(start))
    })?;
    Ok(Text::from_nbt(tag))
}

pub(crate) fn json_to_nbt(value: &serde_json::Value) -> Tag {
    match value {
        serde_json::Value::Null => Tag::string(""),
        serde_json::Value::Bool(b) => Tag::Byte(i8::from(*b)),
        serde_json::Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                if let Ok(i32_val) = i32::try_from(i) {
                    Tag::Int(i32_val)
                } else {
                    Tag::Long(i)
                }
            } else {
                Tag::Double(n.as_f64().unwrap_or(0.0))
            }
        }
        serde_json::Value::String(s) => Tag::string(s.as_str()),
        serde_json::Value::Array(items) => {
            // Lists in NBT must be homogeneous; wrap bare strings in compounds if mixed.
            let has_compound = items.iter().any(|v| v.is_object());
            let list: Vec<Tag> = items
                .iter()
                .map(|item| {
                    let tag = json_to_nbt(item);
                    if has_compound {
                        match tag {
                            Tag::String(s) => Tag::compound(Compound::new().with("text", s)),
                            other => other,
                        }
                    } else {
                        tag
                    }
                })
                .collect();
            Tag::List(list.into())
        }
        serde_json::Value::Object(map) => {
            let mut compound = Compound::new();
            for (k, v) in map {
                compound.insert(k.as_str(), json_to_nbt(v));
            }
            Tag::compound(compound)
        }
    }
}

mod names;
mod particle;
pub(super) use particle::{Particle, parse_particle};

/// Vanilla saves custom data predicates as SNBT strings, including those
/// supplied as compounds in an item argument.
fn encode_custom_data_predicates(tag: &mut Tag) -> Result<(), CommandError> {
    let tests = match tag {
        Tag::List(list) => list.as_mut(),
        single => std::slice::from_mut(single),
    };
    for test in tests {
        let Some(predicates) = test
            .as_compound_mut()
            .and_then(|test| test.compound_mut("predicates"))
        else {
            continue;
        };
        for (key, value) in predicates.iter_mut() {
            if matches!(key, "custom_data" | "minecraft:custom_data")
                && value.as_compound().is_some()
            {
                *value = snbt::write(value, 32_000)
                    .ok_or_else(|| CommandError::new("parsing.nbt_too_complex"))?
                    .into();
            }
        }
    }
    Ok(())
}

/// Expand command shorthand before the lossless stack reader compares a
/// component with its saved form. Leave unrelated NBT, including custom data, alone.
pub(super) fn item_names(data: &mut Compound) {
    for key in ["Item", "item", "Book"] {
        if let Some(item) = data.compound_mut(key) {
            stack_names(item);
        }
    }
    if let Some(Tag::List(items)) = data.get_mut("Items") {
        for item in items.iter_mut().filter_map(Tag::as_compound_mut) {
            stack_names(item);
        }
    }
    if let Some(gear) = data.compound_mut("equipment") {
        for (_, item) in gear.iter_mut() {
            if let Some(item) = item.as_compound_mut() {
                stack_names(item);
            }
        }
    }
}

fn stack_names(stack: &mut Compound) {
    let Some(parts) = stack.compound_mut("components") else {
        return;
    };
    for (key, mut value) in std::mem::take(parts) {
        let name = key.strip_prefix('!').unwrap_or(&key);
        let Some(ty) = ComponentType::from_name(&normalise_id(name)) else {
            parts.insert(key, value);
            continue;
        };
        if key.starts_with('!') {
            parts.insert(format!("!{}", ty.name()), value);
            continue;
        }
        match (ty.name(), &mut value) {
            ("minecraft:bundle_contents" | "minecraft:charged_projectiles", Tag::List(items)) => {
                for item in items.iter_mut().filter_map(Tag::as_compound_mut) {
                    stack_names(item);
                }
            }
            ("minecraft:container", Tag::List(entries)) => {
                for item in entries
                    .iter_mut()
                    .filter_map(Tag::as_compound_mut)
                    .filter_map(|e| e.compound_mut("item"))
                {
                    stack_names(item);
                }
            }
            ("minecraft:use_remainder", Tag::Compound(item)) => stack_names(item),
            // Summoned weapons can give reach in whole blocks. Saves use floats.
            ("minecraft:attack_range", Tag::Compound(_)) => {}
            _ => {
                parts.insert(ty.name(), value);
                continue;
            }
        }
        if let Some(full) = ty.canonical_nbt(&value)
            && spells_out(&value, &full)
        {
            value = full;
        }
        parts.insert(ty.name(), value);
    }
}

/// Parses a vanilla `minecraft:item_stack` argument such as `diamond_sword` or
/// `diamond_sword[minecraft:damage=5,!minecraft:attribute_modifiers]`.
pub(super) fn parse_item_stack(reader: &mut Cursor<'_>) -> Result<ItemStack, CommandError> {
    let id_start = reader.pos;
    let raw_id = read_id(reader)?;
    let full_id = if raw_id.contains(':') {
        raw_id.to_owned()
    } else {
        format!("minecraft:{raw_id}")
    };
    let Some(item) = ItemId::from_name(&full_id) else {
        return Err(CommandError::with_args(
            "argument.item.id.invalid",
            [full_id.into()],
            Some(id_start),
        ));
    };
    if !reader.eat('[') {
        return Ok(ItemStack::new(item, 1, None));
    }

    let mut components = Compound::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut added_keys: Vec<(String, usize)> = Vec::new();
    reader.skip_whitespace();
    if !reader.eat(']') {
        loop {
            reader.skip_whitespace();
            let comp_start = reader.pos;
            let removal = reader.eat('!');
            let raw_comp = parse_resource_location(reader)?;
            let full_comp = if raw_comp.contains(':') {
                raw_comp.to_owned()
            } else {
                format!("minecraft:{raw_comp}")
            };
            if ComponentType::from_name(&full_comp).is_none() {
                return Err(CommandError::with_args(
                    "arguments.item.component.unknown",
                    [full_comp.into()],
                    Some(comp_start),
                ));
            }
            if !seen.insert(full_comp.clone()) {
                return Err(CommandError::with_args(
                    "arguments.item.component.repeated",
                    [full_comp.into()],
                    Some(comp_start),
                ));
            }
            reader.skip_whitespace();
            if removal {
                components.insert(format!("!{full_comp}"), Compound::new());
            } else {
                if !reader.eat('=') {
                    return Err(reader.error("arguments.item.component.expected"));
                }
                reader.skip_whitespace();
                let val_start = reader.pos;
                let mut tag = snbt::parse(reader)?;
                // A bare potion id is shorthand for the component's base potion.
                if full_comp == "minecraft:potion_contents" && tag.as_str().is_some() {
                    tag = Compound::new().with("potion", tag).into();
                }
                // Commands accept whole seconds. The lossless saved stack codec
                // expects the float that vanilla writes to disk.
                if full_comp == "minecraft:use_cooldown"
                    && let Some(data) = tag.as_compound_mut()
                    && let Some(seconds) = data.float("seconds")
                {
                    data.insert("seconds", seconds);
                }
                if matches!(
                    full_comp.as_str(),
                    "minecraft:can_break" | "minecraft:can_place_on"
                ) {
                    encode_custom_data_predicates(&mut tag)?;
                    let ty = ComponentType::from_name(&full_comp).unwrap();
                    tag = ty.canonical_nbt(&tag).ok_or_else(|| {
                        CommandError::at("arguments.item.component.malformed", val_start)
                    })?;
                }
                // The saved form has every name and number written out.
                if let Some(full) =
                    ComponentType::from_name(&full_comp).and_then(|ty| ty.canonical_nbt(&tag))
                    && spells_out(&tag, &full)
                {
                    tag = full;
                }
                components.insert(full_comp.clone(), tag);
                added_keys.push((full_comp, val_start));
            }
            reader.skip_whitespace();
            if reader.eat(',') {
                reader.skip_whitespace();
                if reader.eat(']') {
                    break;
                }
                continue;
            }
            if reader.eat(']') {
                break;
            }
            return Err(reader.error("arguments.item.component.expected"));
        }
    }

    let mut nbt = Compound::new().with("id", full_id).with("count", 1i32);
    if !components.is_empty() {
        nbt.insert("components", components);
    }
    if item.0 == 0 {
        return Ok(ItemStack::EMPTY);
    }
    let stack = ItemStack::from_nbt(&nbt)
        .map_err(|_| CommandError::at("argument.item.id.invalid", id_start))?;
    // Reject components whose value didn't match our codec (which from_nbt puts in `kept`).
    if let Some(patch) = stack.patch() {
        for (key, val_start) in added_keys {
            if let Some(tag) = patch.kept().get(&key) {
                let problem = ComponentType::from_name(&key)
                    .and_then(|ty| ty.missing_entry(tag))
                    .unwrap_or_else(|| "invalid value".to_owned());
                return Err(CommandError::with_args(
                    "arguments.item.component.malformed",
                    [key.into(), problem.into()],
                    Some(val_start),
                ));
            }
        }
    }
    Ok(stack)
}

/// Whether `full` is what `given` says, with the namespaces written out,
/// numbers of the right kind and without numbers that go without saying.
fn spells_out(given: &Tag, full: &Tag) -> bool {
    if given == full {
        return true;
    }
    if let (Some(given), Some(full)) = (given.as_double(), full.as_double()) {
        return given as f32 == full as f32;
    }
    let items = |tag: &Tag| match tag {
        Tag::List(items) => Some(items.to_vec()),
        Tag::IntArray(items) => Some(items.iter().copied().map(Tag::Int).collect()),
        _ => None,
    };
    if let (Some(given), Some(full)) = (items(given), items(full)) {
        return given.len() == full.len()
            && given
                .iter()
                .zip(&full)
                .all(|(given, full)| spells_out(given, full));
    }
    match (given, full) {
        // Registry selections save a single id without the surrounding list.
        (Tag::List(ids), Tag::String(_)) if ids.len() == 1 => spells_out(&ids[0], full),
        (Tag::String(given), Tag::String(full)) => {
            match (given.strip_prefix('#'), full.strip_prefix('#')) {
                (Some(tag), Some(name)) => normalise_id(tag) == name,
                _ => *normalise_id(given) == **full,
            }
        }
        (Tag::Compound(given), Tag::Compound(full)) => given.iter().all(|(key, value)| match full
            .get(key)
            .or_else(|| full.get(&normalise_id(key)))
        {
            Some(full) => spells_out(value, full),
            None => value.as_double().is_some(),
        }),
        // Text with nothing filtered out of it.
        (_, Tag::Compound(full)) if full.len() == 1 => {
            full.get("raw").is_some_and(|raw| spells_out(given, raw))
        }
        _ => false,
    }
}

pub(super) fn int_range(
    raw: &str,
    reader: &Cursor<'_>,
) -> Result<std::ops::RangeInclusive<i32>, CommandError> {
    let number = |s: &str| {
        s.parse::<i32>()
            .map_err(|_| reader.error("argument.range.empty"))
    };
    let range = if let Some((lo, hi)) = raw.split_once("..") {
        if lo.is_empty() && hi.is_empty() {
            return Err(reader.error("argument.range.empty"));
        }
        let lo = if lo.is_empty() { i32::MIN } else { number(lo)? };
        let hi = if hi.is_empty() { i32::MAX } else { number(hi)? };
        if lo > hi {
            let start = reader.pos - raw.len();
            return Err(CommandError::at("argument.range.swapped", start));
        }
        lo..=hi
    } else {
        let n = number(raw)?;
        n..=n
    };
    Ok(range)
}

/// `0.5..`, `..2` or `1..2.5`.
pub(super) fn double_range(
    reader: &mut Cursor<'_>,
) -> Result<(Option<f64>, Option<f64>), CommandError> {
    let start = reader.pos;
    while reader
        .peek()
        .is_some_and(|ch| ch.is_ascii_digit() || matches!(ch, '-' | '.'))
    {
        reader.read();
    }
    let raw = &reader.input[start..reader.pos];
    let bound = |text: &str| {
        if text.is_empty() {
            return Ok(None);
        }
        let invalid = |_| {
            CommandError::with_args(
                "parsing.double.invalid",
                [text.to_owned().into()],
                Some(start),
            )
        };
        text.parse::<f64>().map(Some).map_err(invalid)
    };
    let (min, max) = match raw.split_once("..") {
        Some((min, max)) => (bound(min)?, bound(max)?),
        None => (bound(raw)?, bound(raw)?),
    };
    if min.is_none() && max.is_none() {
        return Err(CommandError::at("argument.range.empty", start));
    }
    if min.zip(max).is_some_and(|(min, max)| min > max) {
        return Err(CommandError::at("argument.range.swapped", start));
    }
    Ok((min, max))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn component_errors_point_to_the_bad_syntax_or_the_whole_value() {
        for (input, key, offset) in [
            ("{text:}", "snbt.parser.expected_unquoted_string", 6),
            ("{bad", "argument.literal.incorrect", 4),
            ("{text:'oops", "snbt.parser.invalid_string_contents", 11),
            ("[]", "argument.component.invalid", 0),
            ("{text:42}", "argument.component.invalid", 0),
            ("[hi,1]", "argument.component.invalid", 0),
        ] {
            let line = format!("tellraw @s {input}");
            let start = line.len() - input.len();
            let err = parse_component(&mut Cursor::new(&line, start))
                .err()
                .unwrap();
            assert_eq!(
                (err.key, err.cursor),
                (key, Some(start + offset)),
                "{input}"
            );
        }
    }

    #[test]
    fn a_stated_type_picks_the_content_of_a_component() {
        let parse = |line: &str| parse_component(&mut Cursor::new(line, 0));
        let text = parse("{type:translatable,translate:foo,text:bar}")
            .ok()
            .unwrap();
        assert_eq!(
            text.to_nbt(),
            Tag::compound(Compound::new().with("translate", "foo"))
        );
        for line in ["{type:bogus,text:hi}", "{type:text,translate:foo}"] {
            assert_eq!(
                parse(line).err().unwrap().key,
                "argument.component.invalid",
                "{line}"
            );
        }
    }

    #[test]
    fn text_lists_obey_the_component_depth_limit() {
        for depth in [63, 64] {
            let line = format!("{}hi{}", "[".repeat(depth), "]".repeat(depth));
            assert_eq!(
                parse_component(&mut Cursor::new(&line, 0)).is_ok(),
                depth < 64
            );
        }
    }

    #[test]
    fn deeply_nested_snbt_is_rejected() {
        let nested = format!("{}0{}", "{key:".repeat(512), "}".repeat(512));
        assert!(snbt::parse_compound(&mut Cursor::new(&nested, 0)).is_err());
    }

    #[test]
    fn summon_snbt_accepts_unquoted_keys_and_nested_compounds() {
        let mut input = Cursor::new(
            r#"{Health:7.5f,NoAI:1b,Item:{id:"minecraft:egg",count:2}}"#,
            0,
        );
        let tag = snbt::parse_compound(&mut input).unwrap_or_else(|e| panic!("{}", e.key));
        assert_eq!(tag.float("Health"), Some(7.5));
        assert_eq!(tag.bool("NoAI"), Some(true));
        let item = tag.compound("Item").unwrap();
        assert_eq!(item.str("id"), Some("minecraft:egg"));
        assert_eq!(item.int("count"), Some(2));
        assert_eq!(input.rest(), "");
    }

    #[test]
    fn vec3_matches_vanilla_coordinate_reader() {
        // Local coordinate examples captured from vanilla 26.3.
        let origin = [10.0, 20.0, 30.0];
        for (input, auto_center, position, relative) in [
            ("1 -60 ~", true, [1.5, -60.0, 30.0], [false, false, true]),
            ("1.0 2 3.0", true, [1.0, 2.0, 3.0], [false; 3]),
            ("1 2 3", false, [1.0, 2.0, 3.0], [false; 3]),
            ("~ ~1 ~-2", true, [10.0, 21.0, 28.0], [true; 3]),
            ("^1 ^2 ^3", true, [11.0, 22.0, 33.0], [true; 3]),
        ] {
            let mut reader = Cursor::new(input, 0);
            let parsed = Coordinates::<3>::parse(&mut reader, auto_center)
                .ok()
                .unwrap();
            assert_eq!(parsed.position(origin, 0.0, 0.0), position, "{input}");
            assert_eq!(parsed.relative(), relative, "{input}");
            assert_eq!(reader.pos, input.len());
        }

        for (input, key, cursor) in [
            ("1 ^2 3", "argument.pos.mixed", 2),
            ("^1 2 ^3", "argument.pos.mixed", 0),
            ("~ ~", "argument.pos3d.incomplete", 0),
            ("~ ~ ", "argument.pos.missing.double", 4),
            ("nope 0 0", "parsing.double.expected", 0),
            ("1e2 0 0", "argument.pos3d.incomplete", 0),
        ] {
            let error = Coordinates::<3>::parse(&mut Cursor::new(input, 0), true)
                .err()
                .unwrap();
            assert_eq!(error.key, key, "{input}");
            assert_eq!(error.cursor, Some(cursor), "{input}");
        }
    }

    #[test]
    fn entity_cardinality_matches_vanilla() {
        // Vanilla checks a selector's maximum result count, even when only
        // one player is online. @s can be used for a players-only argument.
        for input in [
            "@s",
            "@p",
            "Alice",
            "\"Alice\"",
            "@a[limit=1]",
            "@p[distance=..5]",
        ] {
            assert!(
                Selector::parse(&mut Cursor::new(input, 0), true, true, false).is_ok(),
                "{input}"
            );
            assert!(
                Selector::parse(&mut Cursor::new(input, 0), true, false, true).is_ok(),
                "{input}"
            );
        }
        for (input, single, players_only, cursor, key) in [
            ("@a", true, false, 0, "argument.entity.toomany"),
            ("@e", false, true, 0, "argument.player.entities"),
            ("@", false, true, 1, "argument.entity.selector.missing"),
            (
                "@e[type=!pgi]",
                false,
                false,
                8,
                "argument.entity.options.type.invalid",
            ),
            (
                "@e[type=pig,type=!item]",
                false,
                false,
                12,
                "argument.entity.options.inapplicable",
            ),
            (
                "@e[type=!item,type=pig]",
                false,
                false,
                19,
                "argument.entity.options.inapplicable",
            ),
            (
                "@e[type=#undead,type=#undead]",
                false,
                false,
                21,
                "argument.entity.options.inapplicable",
            ),
            (
                "12345678901234567",
                false,
                true,
                0,
                "argument.entity.invalid",
            ),
        ] {
            let error = Selector::parse(&mut Cursor::new(input, 0), true, single, players_only)
                .err()
                .unwrap();
            assert_eq!(error.key, key, "{input}");
            assert_eq!(error.cursor, Some(cursor), "{input}");
        }
        assert!(Selector::parse(&mut Cursor::new("@a", 0), true, false, true).is_ok());
        let error = Selector::parse(&mut Cursor::new("@s", 0), false, true, false)
            .err()
            .unwrap();
        assert_eq!(error.key, "argument.entity.selector.not_allowed");
    }

    #[test]
    fn block_pos_and_time_and_block_state_parse_like_vanilla() {
        let mut cursor = Cursor::new("10 -60 ~2", 0);
        let pos = Coordinates::<3>::parse_block_pos(&mut cursor).ok().unwrap();
        assert_eq!(
            pos.block_pos([0.5, 64.0, 5.5], 0.0, 0.0),
            BlockPos::new(10, -60, 7)
        );

        assert_eq!(parse_time(&mut Cursor::new("1d", 0), 0).ok(), Some(24_000));
        assert_eq!(parse_time(&mut Cursor::new("5s", 0), 0).ok(), Some(100));
        assert_eq!(parse_time(&mut Cursor::new("20t", 0), 0).ok(), Some(20));
        assert_eq!(parse_time(&mut Cursor::new("42", 0), 0).ok(), Some(42));
        assert_eq!(
            parse_time(&mut Cursor::new("0", 0), 1).err().unwrap().key,
            "argument.time.tick_count_too_low"
        );

        let BlockInput { state: stone, .. } = parse_block_state(&mut Cursor::new("stone", 0))
            .ok()
            .unwrap();
        assert_eq!(stone.block().name(), "minecraft:stone");
        let BlockInput { state: stairs, .. } = parse_block_state(&mut Cursor::new(
            "minecraft:oak_stairs[facing=north,half=top]",
            0,
        ))
        .ok()
        .unwrap();
        assert_eq!(stairs.get_str("facing"), Some("north"));
        assert_eq!(stairs.get_str("half"), Some("top"));
        assert_eq!(
            parse_block_state(&mut Cursor::new("not_a_block", 0))
                .err()
                .unwrap()
                .key,
            "argument.block.id.invalid"
        );

        let pred = BlockPredicate::parse(&mut Cursor::new("#minecraft:planks", 0))
            .ok()
            .unwrap();
        let BlockInput {
            state: oak_planks, ..
        } = parse_block_state(&mut Cursor::new("oak_planks", 0))
            .ok()
            .unwrap();
        assert!(pred.fits(oak_planks));
        assert!(!pred.fits(stone));

        let comp = parse_component(&mut Cursor::new(r#"{"text":"hello","color":"gold"}"#, 0))
            .ok()
            .unwrap();
        assert!(matches!(comp.to_nbt(), Tag::Compound(_)));
        assert_eq!(
            parse_component(&mut Cursor::new("{bad", 0))
                .err()
                .unwrap()
                .key,
            "argument.literal.incorrect"
        );

        let Particle { id, name, .. } = parse_particle(&mut Cursor::new("flame", 0)).ok().unwrap();
        assert_eq!(name, "minecraft:flame");
        assert!(id >= 0);
        assert_eq!(
            parse_particle(&mut Cursor::new("not_a_particle", 0))
                .err()
                .unwrap()
                .key,
            "particle.notFound"
        );
    }

    #[test]
    fn adventure_predicate_saves_custom_data_as_snbt() {
        let mut cursor = Cursor::new(
            r#"diamond_axe[can_break={blocks:"chest",predicates:{"minecraft:custom_data":{a:1b}}}]"#,
            0,
        );
        let stack = parse_item_stack(&mut cursor).ok().unwrap();
        let saved = stack.to_nbt(|_| panic!("skipped component")).unwrap();
        let test = saved
            .compound("components")
            .unwrap()
            .compound("minecraft:can_break")
            .unwrap();
        assert_eq!(test.str("blocks"), Some("minecraft:chest"));
        assert_eq!(
            test.compound("predicates")
                .unwrap()
                .str("minecraft:custom_data"),
            Some("{a:1b}")
        );
    }

    #[test]
    fn weapon_component_limits_match_vanilla() {
        let valid = "stick[attack_range={max_reach:64,hitbox_margin:1,mob_factor:2},minimum_attack_charge=1,piercing_weapon={},damage_type=magic]";
        assert!(parse_item_stack(&mut Cursor::new(valid, 0)).is_ok());
        for item in [
            "stick[attack_range={max_reach:65}]",
            "stick[attack_range={min_creative_reach:-1}]",
            "stick[attack_range={hitbox_margin:2}]",
            "stick[attack_range={mob_factor:3}]",
            "stick[minimum_attack_charge=1.01]",
        ] {
            assert!(
                parse_item_stack(&mut Cursor::new(item, 0)).is_err(),
                "{item}"
            );
        }
    }

    #[test]
    fn kinetic_weapon_limits() {
        for field in [
            "contact_cooldown_ticks:-1",
            "delay_ticks:-1",
            "damage_conditions:{max_duration_ticks:-1}",
            "damage_multiplier:Infinity",
            "damage_multiplier:1e39f",
        ] {
            let text = format!("stick[kinetic_weapon={{{field}}}]");
            assert!(
                parse_item_stack(&mut Cursor::new(&text, 0)).is_err(),
                "{field}"
            );
        }
    }

    #[test]
    fn item_stack_parser_handles_components_removals_and_errors() {
        let mut cursor = Cursor::new("diamond_sword[minecraft:damage=5,unbreakable={}]", 0);
        let sword = parse_item_stack(&mut cursor).ok().unwrap();
        assert_eq!(sword.item().name(), "minecraft:diamond_sword");
        assert_eq!(
            sword.integer_component("minecraft:damage", Some(0)),
            Some(5)
        );
        assert!(sword.has_unit_component("minecraft:unbreakable"));

        let sword = |enchantment: &str| {
            let text = format!("iron_sword[enchantments={{{enchantment}:3}}]");
            let stack = parse_item_stack(&mut Cursor::new(&text, 0)).ok()?;
            stack.to_nbt(|_| {})
        };
        assert!(sword("looting").is_some());
        assert!(sword("looting") == sword("\"minecraft:looting\""));
        assert!(sword("no_such_thing").is_none());

        let mut cursor = Cursor::new("minecraft:stone[max_stack_size=16,!minecraft:rarity]", 0);
        let stone = parse_item_stack(&mut cursor).ok().unwrap();
        assert_eq!(stone.max_stack_size(), 16);

        // Air is an empty stack, whatever is written on it.
        assert!(
            parse_item_stack(&mut Cursor::new("air[damage=1]", 0))
                .ok()
                .unwrap()
                .is_empty()
        );
        // Unknown item, unknown component, duplicate component and malformed value all error.
        assert_eq!(
            parse_item_stack(&mut Cursor::new("not_an_item", 0))
                .err()
                .unwrap()
                .key,
            "argument.item.id.invalid"
        );
        assert_eq!(
            parse_item_stack(&mut Cursor::new("stone[nope=1]", 0))
                .err()
                .unwrap()
                .key,
            "arguments.item.component.unknown"
        );
        assert_eq!(
            parse_item_stack(&mut Cursor::new(
                "diamond_sword[damage=1,minecraft:damage=2]",
                0
            ))
            .err()
            .unwrap()
            .key,
            "arguments.item.component.repeated"
        );
        assert_eq!(
            parse_item_stack(&mut Cursor::new("diamond_sword[damage=\"oops\"]", 0))
                .err()
                .unwrap()
                .key,
            "arguments.item.component.malformed"
        );
    }
}
