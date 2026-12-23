use std::collections::HashSet;

use glowberry_data::{BlockId, BlockState, EntityTypeId, ItemId, StaticRegistry, TagKey};
use glowberry_nbt::{Compound, Tag};
use glowberry_protocol::{
    Text,
    item::{ComponentType, ItemStack},
    packets::block::BlockPos,
};
use smallvec::SmallVec;
use uuid::Uuid;

use super::{CommandError, ConnId, Dimension, Game, Player, Sender};
use crate::{
    entity::{Entities, Slot},
    game::effects::Living,
};

pub(super) struct Cursor<'a> {
    pub input: &'a str,
    pub pos: usize,
}

impl<'a> Cursor<'a> {
    pub fn new(input: &'a str, pos: usize) -> Self {
        Self { input, pos }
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
        let code = self.rest().get(..digits)?;
        let ch = char::from_u32(u32::from_str_radix(code, 16).ok()?)?;
        self.pos += digits;
        Some(ch)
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
    fn actor(self) -> Option<i32> {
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

struct Count(usize);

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
            game.world.board(),
            source.origin(game),
            game.players.iter().enumerate(),
            std::iter::empty(),
        )
    }

    pub fn select_living(&self, game: &Game, source: Sender) -> Vec<Living> {
        self.resolve(
            game.world.board(),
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

    fn collect_entities<C: FromIterator<Target>>(&self, game: &Game, source: Origin<'_>) -> C {
        // An explicit origin or distance (even 0..) limits the search to this dimension.
        let local = matches!(self, Self::Query(q) if q.distance.is_some()
            || q.origin.iter().any(Option::is_some));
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
            return self.resolve(game.world.board(), source, players, entities);
        }
        let entities = game
            .entity_worlds()
            .filter(|(world, _)| !local || world.dimension() == game.dimension())
            .flat_map(|(world, entities)| {
                let dim = world.dimension();
                let arriving = match source {
                    Origin::Arriving(id) => Some(id),
                    _ => None,
                };
                entities
                    .all_slots()
                    .filter(move |&slot| {
                        let (id, _, [x, _, z]) = entities.identity(slot);
                        arriving != Some(id)
                            && world
                                .loaded(crate::world::chunk::ChunkPos::containing(x, z))
                                .is_some()
                    })
                    .map(move |slot| (Target::Entity(dim, slot), entities, slot))
            });
        self.resolve(game.world.board(), source, players, entities)
    }

    /// Each command supplies just the kinds of target it can act on.
    fn resolve<'a, T, C: FromIterator<T>>(
        &self,
        board: &crate::world::scoreboard::Board,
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
            Self::Query(query) => query.select(board, source, players, entities),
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
        };
        if reader.eat('[') {
            query.options(reader)?;
        }
        Ok(query)
    }

    fn options(&mut self, reader: &mut Cursor<'_>) -> Result<(), CommandError> {
        let mut seen = 0u16;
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
            let option = match key.as_str() {
                "name" => 0,
                "x" => 1,
                "y" => 2,
                "z" => 3,
                "distance" => 4,
                "limit" => 5,
                "sort" => 6,
                "type" => 7,
                "team" => 8,
                "scores" => 9,
                "tag" => 10,
                _ => {
                    return Err(CommandError::with_args(
                        "argument.entity.options.unknown",
                        [key.into()],
                        Some(start),
                    ));
                }
            };
            if seen & (1 << option) != 0 || (self.source_only && matches!(option, 5 | 6)) {
                return Err(CommandError::with_args(
                    "argument.entity.options.inapplicable",
                    [key.into()],
                    Some(start),
                ));
            }
            if !matches!(option, 7 | 10) {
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
                    self.tags.push((reader.word().to_owned(), inverted));
                }
                8 => {
                    let inverted = reader.eat('!');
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
                _ => unreachable!(),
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

    fn select<'a, T, C: FromIterator<T>>(
        &self,
        board: &crate::world::scoreboard::Board,
        source: Origin<'_>,
        players: impl Iterator<Item = (T, &'a Player)>,
        entities: impl Iterator<Item = (T, &'a Entities, Slot)>,
    ) -> C {
        let position = source.position();
        let origin: [f64; 3] = std::array::from_fn(|i| self.origin[i].unwrap_or(position[i]));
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
        let players = players.filter_map(|(target, player)| {
            if self.source_only && source.actor() != Some(player.entity_id)
                || self.alive_only && player.vitals.is_dead()
            {
                return None;
            }
            let dist = distance(player.position);
            (in_reach(dist)
                && matches_type("minecraft:player")
                && matches_holder(&player.name)
                && matches_tags(player.data.as_ref().map(|d| &d.data))
                && self
                    .name
                    .as_ref()
                    .is_none_or(|(name, inverted)| (player.name == *name) != *inverted))
            .then_some((target, dist))
        });
        let include_entities =
            !self.only_players && (!self.source_only || source.actor().is_some());
        let entities = entities
            .take(if include_entities { usize::MAX } else { 0 })
            .filter_map(|(target, pool, slot)| {
                if self.source_only && source.actor() != Some(pool.identity(slot).0) {
                    return None;
                }
                if self.alive_only && slot.is_mob() && pool.mob(slot).health <= 0.0 {
                    return None;
                }
                let dist = distance(pool.identity(slot).2);
                (in_reach(dist)
                    && (self.types.is_empty() || matches_type(pool.description(slot).0))
                    && (self.tags.is_empty() || matches_tags(pool.saved_fields(slot).1))
                    && ((self.team.is_none() && self.scores.is_empty())
                        || matches_holder(&Uuid::from_u128(pool.identity(slot).1).to_string()))
                    && self.name.as_ref().is_none_or(|(name, inverted)| {
                        super::names::entity_name_matches(pool, slot, name) != *inverted
                    }))
                .then_some((target, dist))
            });
        let candidates = players.chain(entities);
        if matches!(self.order, Order::Arbitrary) {
            return candidates
                .take(self.limit)
                .map(|(target, _)| target)
                .collect();
        }
        let mut candidates: Vec<_> = candidates.collect();
        match self.order {
            Order::Arbitrary => unreachable!(),
            Order::Nearest => candidates.sort_by(|a, b| a.1.total_cmp(&b.1)),
            Order::Furthest => candidates.sort_by(|a, b| b.1.total_cmp(&a.1)),
            Order::Random => {
                for i in (1..candidates.len()).rev() {
                    let Ok(random) = crate::host::entropy() else {
                        break;
                    };
                    candidates.swap(i, (random % (i as u64 + 1)) as usize);
                }
            }
        }
        candidates.truncate(self.limit);
        candidates.into_iter().map(|(target, _)| target).collect()
    }
}

fn distance_range(reader: &mut Cursor<'_>) -> Result<(f64, f64), CommandError> {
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
        value.parse::<f64>().map(Some).map_err(|_| {
            CommandError::with_args(
                "parsing.double.invalid",
                [value.to_owned().into()],
                Some(start),
            )
        })
    };
    let min = bound(reader)?;
    let max = if reader.rest().starts_with("..") {
        reader.pos += 2;
        bound(reader)?
    } else {
        min
    };
    let key = match (min, max) {
        (None, None) => "argument.range.empty",
        (Some(min), Some(max)) if min > max => "argument.range.swapped",
        (min, max) if min.or(max).is_some_and(|n| n < 0.0) => {
            "argument.entity.options.distance.negative"
        }
        (min, max) => return Ok((min.unwrap_or(0.0), max.unwrap_or(f64::INFINITY))),
    };
    Err(CommandError::at(key, start))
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

fn read_id<'a>(reader: &mut Cursor<'a>) -> Result<&'a str, CommandError> {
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

pub(super) fn normalise_id(raw: &str) -> std::borrow::Cow<'_, str> {
    match raw.split_once(':') {
        Some(("", path)) => std::borrow::Cow::Owned(format!("minecraft:{path}")),
        Some(_) => std::borrow::Cow::Borrowed(raw),
        None => std::borrow::Cow::Owned(format!("minecraft:{raw}")),
    }
}

fn parse_block_properties(reader: &mut Cursor<'_>) -> Result<Vec<(String, String)>, CommandError> {
    if !reader.eat('[') {
        return Ok(Vec::new());
    }
    let mut props = Vec::new();
    reader.skip_whitespace();
    if reader.eat(']') {
        return Ok(props);
    }
    loop {
        reader.skip_whitespace();
        let key_start = reader.pos;
        let key = reader.string()?;
        if key.is_empty() {
            return Err(CommandError::at(
                "argument.block.property.unclosed",
                key_start,
            ));
        }
        reader.skip_whitespace();
        if !reader.eat('=') {
            return Err(CommandError::at(
                "argument.block.property.unclosed",
                reader.pos,
            ));
        }
        reader.skip_whitespace();
        let val = reader.string()?;
        props.push((key, val));
        reader.skip_whitespace();
        if reader.eat(']') {
            return Ok(props);
        }
        if !reader.eat(',') {
            return Err(CommandError::at(
                "argument.block.property.unclosed",
                reader.pos,
            ));
        }
    }
}

/// Skips an optional `{...}` SNBT block entity suffix without interpreting it.
fn skip_optional_nbt(reader: &mut Cursor<'_>) -> Result<(), CommandError> {
    if reader.peek() != Some('{') {
        return Ok(());
    }
    let start = reader.pos;
    let mut depth = 0usize;
    let mut in_quote: Option<char> = None;
    while let Some(ch) = reader.read() {
        if let Some(q) = in_quote {
            if ch == '\\' {
                reader.read();
            } else if ch == q {
                in_quote = None;
            }
            continue;
        }
        match ch {
            '"' | '\'' => in_quote = Some(ch),
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return Ok(());
                }
            }
            _ => {}
        }
    }
    Err(CommandError::at("parsing.expected.end_of_compound", start))
}

/// A block id with its properties, and the `{...}` block entity data after it if given.
pub(super) fn parse_block_state(
    reader: &mut Cursor<'_>,
) -> Result<(BlockState, Option<Box<Compound>>), CommandError> {
    let start = reader.pos;
    if reader.peek() == Some('#') {
        return Err(CommandError::at("argument.block.tag.disallowed", start));
    }
    let raw_id = parse_resource_location(reader)?;
    let full_id = normalise_id(raw_id);
    let block = BlockId::from_name(&full_id).ok_or_else(|| {
        CommandError::with_args(
            "argument.block.id.invalid",
            [full_id.into_owned().into()],
            Some(start),
        )
    })?;
    let props = parse_block_properties(reader)?;
    let nbt = if reader.peek() == Some('{') {
        Some(Box::new(parse_compound(reader)?))
    } else {
        None
    };
    let mut state = block.default_state();
    let mut seen: Vec<&str> = Vec::new();
    for (key, val) in &props {
        if seen.contains(&key.as_str()) {
            return Err(CommandError::with_args(
                "argument.block.property.duplicate",
                [key.clone().into(), block.name().to_owned().into()],
                Some(start),
            ));
        }
        if state.get_str(key).is_none() {
            return Err(CommandError::with_args(
                "argument.block.property.unknown",
                [block.name().to_owned().into(), key.clone().into()],
                Some(start),
            ));
        }
        state = state.with_str(key, val).ok_or_else(|| {
            CommandError::with_args(
                "argument.block.property.invalid",
                [
                    block.name().to_owned().into(),
                    val.clone().into(),
                    key.clone().into(),
                ],
                Some(start),
            )
        })?;
        seen.push(key.as_str());
    }
    Ok((state, nbt))
}

pub(super) struct BlockPredicate {
    target: BlockPredicateTarget,
    properties: Vec<(String, String)>,
}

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
            let raw_id = parse_resource_location(reader)?;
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
        let properties = parse_block_properties(reader)?;
        skip_optional_nbt(reader)?;
        Ok(Self { target, properties })
    }

    pub fn matches(&self, state: BlockState) -> bool {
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
    let rest = reader.rest();
    if rest.is_empty() {
        return Err(CommandError::with_args(
            "argument.component.invalid",
            ["expected component".to_owned().into()],
            Some(start),
        ));
    }
    let mut stream = serde_json::Deserializer::from_str(rest).into_iter::<serde_json::Value>();
    let value = match stream.next() {
        Some(Ok(value)) => value,
        Some(Err(err)) => {
            return Err(CommandError::with_args(
                "argument.component.invalid",
                [err.to_string().into()],
                Some(start),
            ));
        }
        None => {
            return Err(CommandError::with_args(
                "argument.component.invalid",
                ["expected component".to_owned().into()],
                Some(start),
            ));
        }
    };
    reader.pos += stream.byte_offset();
    Ok(Text::from_nbt(json_to_nbt(&value)))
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

pub(super) fn parse_particle(reader: &mut Cursor<'_>) -> Result<(i32, String), CommandError> {
    let start = reader.pos;
    let raw = parse_resource_location(reader)?;
    let full = normalise_id(raw);
    let id = StaticRegistry::get("minecraft:particle_type")
        .and_then(|registry| registry.id_of(&full))
        .ok_or_else(|| {
            CommandError::with_args(
                "particle.notFound",
                [full.as_ref().to_owned().into()],
                Some(start),
            )
        })?;
    Ok((id as i32, full.into_owned()))
}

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
                *value = super::data::snbt(value)?.into();
            }
        }
    }
    Ok(())
}

/// Parses a vanilla `minecraft:item_stack` argument such as `diamond_sword` or
/// `diamond_sword[minecraft:damage=5,!minecraft:attribute_modifiers]`.
pub(super) fn parse_item_stack(reader: &mut Cursor<'_>) -> Result<ItemStack, CommandError> {
    let id_start = reader.pos;
    let raw_id = parse_resource_location(reader)?;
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
    if item.0 == 0 {
        return Err(CommandError::with_args(
            "argument.item.id.invalid",
            [full_id.into()],
            Some(id_start),
        ));
    }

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
                let mut tag = parse_snbt(reader, 0)?;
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
                // The id of the data may come without its namespace.
                if matches!(
                    full_comp.as_str(),
                    "minecraft:entity_data" | "minecraft:block_entity_data"
                ) && let Some(full) =
                    ComponentType::from_name(&full_comp).and_then(|ty| ty.canonical_nbt(&tag))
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
    let stack = ItemStack::from_nbt(&nbt)
        .map_err(|_| CommandError::at("argument.item.id.invalid", id_start))?;
    // Reject components whose value didn't match our codec (which from_nbt puts in `kept`).
    if let Some(patch) = stack.patch() {
        for (key, val_start) in added_keys {
            if patch.kept().get(&key).is_some() {
                return Err(CommandError::with_args(
                    "arguments.item.component.malformed",
                    [key.into(), "invalid value".to_owned().into()],
                    Some(val_start),
                ));
            }
        }
    }
    Ok(stack)
}

/// Parses one SNBT tag value (compound, list, typed array, string, boolean,
/// or numeric literal with optional type suffix).
fn parse_snbt(reader: &mut Cursor<'_>, depth: usize) -> Result<Tag, CommandError> {
    // SNBT runs on the game thread with its native stack.
    if depth >= 128 {
        return Err(reader.error("parsing.nbt_too_complex"));
    }
    reader.skip_whitespace();
    match reader.peek() {
        Some('{') => parse_snbt_compound(reader, depth).map(Tag::compound),
        Some('[') => parse_snbt_list_or_array(reader, depth),
        Some('"' | '\'') => Ok(Tag::string(reader.snbt_string()?)),
        Some(_) => parse_snbt_scalar(reader),
        None => Err(reader.error("parsing.expected.value")),
    }
}

pub(super) fn parse_compound(reader: &mut Cursor<'_>) -> Result<Compound, CommandError> {
    if reader.peek() != Some('{') {
        parse_snbt(reader, 0)?;
        return Err(reader.error("argument.nbt.expected.compound"));
    }
    parse_snbt_compound(reader, 0)
}

fn parse_snbt_compound(reader: &mut Cursor<'_>, depth: usize) -> Result<Compound, CommandError> {
    reader.eat('{');
    let mut compound = Compound::new();
    reader.skip_whitespace();
    if reader.eat('}') {
        return Ok(compound);
    }
    loop {
        reader.skip_whitespace();
        let start = reader.pos;
        let key = reader.snbt_string()?;
        if reader.pos == start {
            return Err(reader.error("parsing.expected.key"));
        }
        reader.skip_whitespace();
        if !reader.eat(':') {
            return Err(reader.error("parsing.expected.colon"));
        }
        let value = parse_snbt(reader, depth + 1)?;
        compound.insert(key, value);
        reader.skip_whitespace();
        if reader.eat(',') {
            reader.skip_whitespace();
            if reader.eat('}') {
                break;
            }
            continue;
        }
        if reader.eat('}') {
            break;
        }
        return Err(reader.error("parsing.expected.end"));
    }
    Ok(compound)
}

fn parse_snbt_list_or_array(reader: &mut Cursor<'_>, depth: usize) -> Result<Tag, CommandError> {
    reader.eat('[');
    reader.skip_whitespace();
    if reader.eat(']') {
        return Ok(Tag::list(Vec::new()));
    }
    // Check for typed array prefix: B; I; L;
    let rest = reader.rest();
    if rest.len() >= 2 && rest.as_bytes()[1] == b';' {
        let kind = rest.as_bytes()[0];
        if matches!(kind, b'B' | b'I' | b'L') {
            reader.pos += 2;
            let mut items = Vec::new();
            reader.skip_whitespace();
            if !reader.eat(']') {
                loop {
                    items.push(parse_snbt(reader, depth + 1)?);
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
                    return Err(reader.error("parsing.expected.end"));
                }
            }
            return match kind {
                b'B' => {
                    let mut out = Vec::with_capacity(items.len());
                    for t in items {
                        let Tag::Byte(v) = t else {
                            return Err(reader.error("parsing.array.invalid"));
                        };
                        out.push(v);
                    }
                    Ok(Tag::ByteArray(out.into()))
                }
                b'I' => {
                    let mut out = Vec::with_capacity(items.len());
                    for t in items {
                        let Tag::Int(v) = t else {
                            return Err(reader.error("parsing.array.invalid"));
                        };
                        out.push(v);
                    }
                    Ok(Tag::IntArray(out.into()))
                }
                _ => {
                    let mut out = Vec::with_capacity(items.len());
                    for t in items {
                        let Tag::Long(v) = t else {
                            return Err(reader.error("parsing.array.invalid"));
                        };
                        out.push(v);
                    }
                    Ok(Tag::LongArray(out.into()))
                }
            };
        }
    }

    let mut list = Vec::new();
    loop {
        list.push(parse_snbt(reader, depth + 1)?);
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
        return Err(reader.error("parsing.expected.end"));
    }
    Ok(Tag::list(list))
}

fn parse_snbt_scalar(reader: &mut Cursor<'_>) -> Result<Tag, CommandError> {
    let start = reader.pos;
    while reader
        .peek()
        .is_some_and(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-' | '.' | '+' | ':'))
    {
        reader.read();
    }
    let token = &reader.input[start..reader.pos];
    if token.is_empty() {
        return Err(reader.error("parsing.expected.value"));
    }
    if token == "true" {
        return Ok(Tag::Byte(1));
    }
    if token == "false" {
        return Ok(Tag::Byte(0));
    }
    if let Some(body) = token.strip_suffix(['b', 'B'])
        && let Ok(v) = body.parse::<i8>()
    {
        return Ok(Tag::Byte(v));
    }
    if let Some(body) = token.strip_suffix(['s', 'S'])
        && let Ok(v) = body.parse::<i16>()
    {
        return Ok(Tag::Short(v));
    }
    if let Some(body) = token.strip_suffix(['l', 'L'])
        && let Ok(v) = body.parse::<i64>()
    {
        return Ok(Tag::Long(v));
    }
    if let Some(body) = token.strip_suffix(['f', 'F'])
        && let Ok(v) = body.parse::<f32>()
    {
        return Ok(Tag::Float(v));
    }
    if let Some(body) = token.strip_suffix(['d', 'D'])
        && let Ok(v) = body.parse::<f64>()
    {
        return Ok(Tag::Double(v));
    }
    if let Ok(v) = token.parse::<i32>() {
        return Ok(Tag::Int(v));
    }
    if token.contains(['.', 'e', 'E'])
        && let Ok(v) = token.parse::<f64>()
    {
        return Ok(Tag::Double(v));
    }
    Ok(Tag::string(token))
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
    fn deeply_nested_snbt_is_rejected() {
        let nested = format!("{}0{}", "{key:".repeat(512), "}".repeat(512));
        assert!(parse_compound(&mut Cursor::new(&nested, 0)).is_err());
    }

    #[test]
    fn summon_snbt_accepts_unquoted_keys_and_nested_compounds() {
        let mut input = Cursor::new(
            r#"{Health:7.5f,NoAI:1b,Item:{id:"minecraft:egg",count:2}}"#,
            0,
        );
        let tag = parse_compound(&mut input).unwrap_or_else(|e| panic!("{}", e.key));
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

        let (stone, _) = parse_block_state(&mut Cursor::new("stone", 0))
            .ok()
            .unwrap();
        assert_eq!(stone.block().name(), "minecraft:stone");
        let (stairs, _) = parse_block_state(&mut Cursor::new(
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
        let (oak_planks, _) = parse_block_state(&mut Cursor::new("oak_planks", 0))
            .ok()
            .unwrap();
        assert!(pred.matches(oak_planks));
        assert!(!pred.matches(stone));

        let comp = parse_component(&mut Cursor::new(r#"{"text":"hello","color":"gold"}"#, 0))
            .ok()
            .unwrap();
        assert!(matches!(comp.to_nbt(), Tag::Compound(_)));
        assert_eq!(
            parse_component(&mut Cursor::new("{bad", 0))
                .err()
                .unwrap()
                .key,
            "argument.component.invalid"
        );

        let (id, name) = parse_particle(&mut Cursor::new("flame", 0)).ok().unwrap();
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
    fn item_stack_parser_handles_components_removals_and_errors() {
        let mut cursor = Cursor::new("diamond_sword[minecraft:damage=5,unbreakable={}]", 0);
        let sword = parse_item_stack(&mut cursor).ok().unwrap();
        assert_eq!(sword.item().name(), "minecraft:diamond_sword");
        assert_eq!(
            sword.integer_component("minecraft:damage", Some(0)),
            Some(5)
        );
        assert!(sword.has_unit_component("minecraft:unbreakable"));

        let mut cursor = Cursor::new("minecraft:stone[max_stack_size=16,!minecraft:rarity]", 0);
        let stone = parse_item_stack(&mut cursor).ok().unwrap();
        assert_eq!(stone.max_stack_size(), 16);

        // Unknown item, air, unknown component, duplicate component and malformed value all error.
        assert_eq!(
            parse_item_stack(&mut Cursor::new("not_an_item", 0))
                .err()
                .unwrap()
                .key,
            "argument.item.id.invalid"
        );
        assert_eq!(
            parse_item_stack(&mut Cursor::new("air", 0))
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
