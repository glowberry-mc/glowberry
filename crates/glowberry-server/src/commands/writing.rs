//! Resolve text on placement or first opening. A lectern can receive an
//! arbitrary written book, including references to the book itself.

mod budget;
mod nbt;
mod style;

pub(in crate::game) use nbt::hash_order;

use std::collections::{HashMap, hash_map::Entry};

use glowberry_nbt::{Compound, Tag};
use glowberry_protocol::packets::block::BlockPos;

use self::{
    Failure::{Invalid, Limit},
    budget::Budget,
};
use super::{arguments::Target, path::Path, *};
use crate::{
    block_entity::{BlockEntityData, Sign},
    entity::Slot,
};

pub(super) fn resolve_block(game: &Game, pos: BlockPos, data: &mut BlockEntityData) {
    let origin = Origin::Block(pos);
    match data {
        BlockEntityData::Sign(sign) if sign.allows_commands() => {
            let mut resolver = Resolver::new(game, origin);
            for face in &mut sign.faces {
                let mut valid = |lines: &mut Tag| {
                    let Tag::List(lines) = lines else {
                        return false;
                    };
                    lines.len() == 4 && lines.iter_mut().all(|line| resolver.text(line).is_ok())
                };
                if !face.get_mut("messages").is_some_and(&mut valid) {
                    *face = Sign::blank_face();
                } else if let Some(filtered) = face.get_mut("filtered_messages")
                    && !valid(filtered)
                {
                    face.remove("filtered_messages");
                }
            }
        }
        BlockEntityData::Lectern(desk) => {
            if let Some(book) = resolve_book(game, origin, &desk.book) {
                desk.book = book;
            }
        }
        _ => {}
    }
}

pub(in crate::game) fn resolve_book(
    game: &Game,
    origin: Origin<'_>,
    stack: &ItemStack,
) -> Option<ItemStack> {
    let allowed = match origin {
        Origin::Player(player) => game.commands.permission(&game.shared, player.uuid) >= 2,
        Origin::Block(_) | Origin::Position(_) | Origin::Branch(..) | Origin::Arriving(..) => true,
    };
    let mut resolver = Resolver::new(game, origin);
    crate::books::resolve(stack, |tag| {
        if allowed && resolver.text(tag).is_err() {
            *tag = Tag::string("");
        }
    })
}

/// Fills in what a text display says. Returns nothing if it isn't text, but
/// unlike a sign or a book it only loses the parts of a style that are bad.
pub(in crate::game) fn resolve_words(
    game: &Game,
    origin: Origin<'_>,
    mut text: Tag,
) -> Option<Tag> {
    let mut resolver = Resolver::new(game, origin);
    resolver.lenient = true;
    resolver.text(&mut text).ok()?;
    Some(text)
}

/// Text in the form vanilla saves it, with nothing looked up, or nothing if it
/// isn't text.
pub(crate) fn tidy_text(tag: &Tag) -> Option<Tag> {
    fn tidy(tag: &mut Tag, depth: u8) -> Option<()> {
        let fields = match tag {
            _ if depth >= 64 => return None,
            Tag::String(_) => return Some(()),
            Tag::List(parts) => {
                let mut parts = std::mem::take(parts).into_vec();
                for part in &mut parts {
                    tidy(part, depth + 1)?;
                }
                let first = (!parts.is_empty()).then(|| parts.remove(0))?;
                *tag = append(first, parts);
                return Some(());
            }
            Tag::Compound(fields) => fields.as_mut(),
            _ => return None,
        };
        style::validate(fields, true).ok()?;
        if let Some(Tag::List(extra)) = fields.get_mut("extra") {
            for part in extra {
                tidy(part, depth + 1)?;
            }
        }
        let shows = PLAIN.iter().any(|(kind, _)| fields.str(kind).is_some())
            || ["selector", "nbt", "score", "sprite", "player"]
                .iter()
                .any(|kind| fields.contains(kind));
        if !shows {
            return None;
        }
        if fields.len() == 1
            && let Some(text) = fields.remove("text")
        {
            *tag = text;
        }
        Some(())
    }
    let mut text = tag.clone();
    tidy(&mut text, 0)?;
    Some(text)
}

pub(super) fn command_style(value: Tag) -> Result<Compound, String> {
    let Tag::Compound(fields) = value else {
        let shown = snbt::write(&value, 32_000).unwrap_or_else(|| "<...>".into());
        return Err(format!("Not a map: {shown}"));
    };
    validate_colour(&fields)?;
    Ok(*fields)
}

fn validate_colour(fields: &Compound) -> Result<(), String> {
    if let Some(color) = fields.get("color") {
        let color = color.as_str().ok_or("Not a string")?;
        if glowberry_protocol::text::parse_color(color).is_none() {
            let kind = if color.starts_with('#') {
                "value"
            } else {
                "name"
            };
            return Err(format!("Invalid color {kind}: {color}"));
        }
    }
    Ok(())
}

/// Check the component before dispatch, including when a function is loaded.
/// Selectors and data lookups still belong to the eventual sender.
pub(super) fn command_text(tag: &mut Tag) -> Result<(), String> {
    fn shown(tag: &Tag) -> String {
        snbt::write(tag, 32_000).unwrap_or_else(|| "<...>".into())
    }

    fn invalid(tag: &Tag) -> String {
        let value = shown(tag);
        let list = if matches!(tag, Tag::List(_)) {
            "List must have contents".into()
        } else {
            format!("Not a list: {value}")
        };
        let map = if matches!(tag, Tag::Compound(_)) {
            "No matching codec found".into()
        } else {
            format!("Not a map: {value}")
        };
        format!(
            "Failed to parse either. First: Failed to parse either. First: Not a string; Second: {list}; Second: {map}"
        )
    }

    fn check(tag: &mut Tag, depth: u8) -> Result<(), String> {
        if depth >= 64 {
            return Err("Component too deep".into());
        }
        let fields = match tag {
            Tag::String(_) => return Ok(()),
            Tag::List(parts) if !parts.is_empty() => {
                let mut parts = std::mem::take(parts).into_vec();
                for part in &mut parts {
                    check(part, depth + 1)?;
                }
                *tag = append(parts.remove(0), parts);
                return Ok(());
            }
            Tag::Compound(fields) => fields,
            _ => return Err(invalid(tag)),
        };
        // A stated type picks the content, and any other kind's is dropped.
        if let Some(kind) = fields.get("type") {
            const KINDS: [(&str, &[&str]); 7] = [
                ("text", &["text"]),
                ("translatable", &["translate"]),
                ("keybind", &["keybind"]),
                ("score", &["score"]),
                ("selector", &["selector"]),
                ("nbt", &["nbt"]),
                ("object", &["sprite", "player"]),
            ];
            let kind = kind.as_str().ok_or("Not a string")?;
            let (name, keys) = *KINDS
                .iter()
                .find(|(name, _)| *name == kind)
                .ok_or_else(|| format!("Unknown element id: {kind}"))?;
            if keys.iter().all(|key| fields.get(key).is_none()) {
                return Err(format!("No key {} in MapLike[{}]", keys[0], shown(tag)));
            }
            fields.remove("type");
            for (_, keys) in KINDS.iter().filter(|(other, _)| *other != name) {
                for key in *keys {
                    fields.remove(key);
                }
            }
        }
        let selector = |pattern: &str| {
            let mut input = Cursor::new(pattern, 0);
            Selector::parse(&mut input, true, false, false).is_ok() && input.rest().is_empty()
        };
        let content = fields.str("text").is_some()
            || fields.str("keybind").is_some()
            || fields.str("translate").is_some()
                && matches!(fields.get("with"), None | Some(Tag::List(_)))
            || fields.str("selector").is_some_and(selector)
            || fields.str("nbt").is_some()
                && (fields.str("block").is_some()
                    || fields.str("storage").is_some()
                    || fields.str("entity").is_some_and(selector))
            || fields.compound("score").is_some_and(|score| {
                score.str("name").is_some() && score.str("objective").is_some()
            })
            || fields.str("sprite").is_some()
            || matches!(
                fields.get("player"),
                Some(Tag::String(_) | Tag::Compound(_))
            );
        if !content {
            return Err(invalid(tag));
        }
        validate_colour(fields)?;
        if let Some(font) = fields.get_mut("font") {
            let id = font.as_str().ok_or("Not a string")?;
            let full = arguments::normalise_id(id);
            if !glowberry_protocol::codec::valid_identifier(id) {
                let namespace = full.split_once(':').unwrap().0;
                let reason = if namespace.contains('/')
                    || !glowberry_protocol::codec::valid_identifier(namespace)
                {
                    "Non [a-z0-9_.-] character in namespace of identifier"
                } else {
                    "Non [a-z0-9/._-] character in path of location"
                };
                return Err(format!(
                    "Not a valid resource location: {id} {reason}: {full}"
                ));
            }
            if let std::borrow::Cow::Owned(full) = full {
                *font = Tag::string(full);
            }
        }
        if fields
            .get("insertion")
            .is_some_and(|v| v.as_str().is_none())
        {
            return Err("Not a string".into());
        }
        for key in ["click_event", "hover_event"] {
            let Some(event) = fields.get(key) else {
                continue;
            };
            let map = event
                .as_compound()
                .ok_or_else(|| format!("Not a map: {}", shown(event)))?;
            let field = |key: &str| {
                map.get(key)
                    .ok_or_else(|| format!("No key {key} in MapLike[{}]", shown(event)))
            };
            let action = field("action")?.as_str().ok_or("Not a string")?;
            let required = match (key, action) {
                ("click_event", "run_command" | "suggest_command") => "command",
                ("click_event", "copy_to_clipboard") => "value",
                ("click_event", "open_url") => "url",
                ("click_event", "custom") | ("hover_event", "show_item" | "show_entity") => "id",
                ("click_event", "change_page") => {
                    let page = field("page")?.as_int().ok_or("Not a number")?;
                    if page <= 0 {
                        return Err(format!("Value must be positive: {page}"));
                    }
                    continue;
                }
                ("click_event", "show_dialog") | ("hover_event", "show_text") => {
                    field(if action == "show_text" {
                        "value"
                    } else {
                        "dialog"
                    })?;
                    continue;
                }
                _ => return Err(format!("Unknown element name: {action}")),
            };
            field(required)?.as_str().ok_or("Not a string")?;
        }
        // A plain component only carries its own content and style.
        if fields.str("text").is_some() {
            let mut plain = Compound::new();
            for key in [
                "text",
                "extra",
                "color",
                "shadow_color",
                "bold",
                "italic",
                "underlined",
                "strikethrough",
                "obfuscated",
                "insertion",
                "font",
                "click_event",
                "hover_event",
            ] {
                if let Some(value) = fields.remove(key) {
                    plain.insert(key, value);
                }
            }
            **fields = plain;
        }
        style::validate(fields, false).map_err(|_| {
            if let Some(value) = fields.get("shadow_color").filter(|v| v.as_int().is_none()) {
                let error = match value {
                    Tag::List(_) | Tag::ByteArray(_) | Tag::IntArray(_) | Tag::LongArray(_) => {
                        "Input is not a list of 4 elements".to_owned()
                    }
                    _ => format!("Not a list: {}", shown(value)),
                };
                format!("Failed to parse either. First: Not a number; Second: {error}")
            } else {
                "Not a number".into()
            }
        })?;
        for key in ["extra", "with"] {
            let Some(value) = fields.get_mut(key) else {
                continue;
            };
            let Tag::List(parts) = value else {
                return Err(format!("Not a list: {}", shown(value)));
            };
            if key == "extra" && parts.is_empty() {
                return Err("List must have contents".into());
            }
            let only_child = key == "extra" && parts.len() == 1;
            for part in parts {
                if key == "extra" || part.as_double().is_none() {
                    check(part, depth + 1).map_err(|mut error| {
                        if only_child && error.starts_with("Failed to parse either.") {
                            error.push_str("; List must have contents");
                        }
                        error
                    })?;
                }
            }
        }
        if let Some(separator) = fields.get_mut("separator") {
            check(separator, depth + 1)?;
        }
        if let Some(hover) = style::hover_text(fields).map_err(|_| "Invalid hover event")? {
            check(hover, depth + 1)?;
        }
        if fields.len() == 1
            && let Some(text) = fields.remove("text")
        {
            *tag = text;
        }
        Ok(())
    }
    check(tag, 0)
}

/// Sends each of `targets` what `text` comes to, in the packet `encode`
/// makes of it. Text that can't be worked out is left as it is.
pub(super) fn tell<'a>(
    game: &Game,
    sender: Sender,
    targets: impl Iterator<Item = &'a Player>,
    text: &Text,
    encode: impl Fn(&Text) -> bytes::Bytes,
) -> Result<(), CommandError> {
    let mut last = None;
    for player in targets {
        let packet = if let Some(packet) = last.take() {
            packet
        } else {
            let mut resolver = Resolver::new(game, sender.origin(game));
            resolver.lenient = true;
            resolver.reader = Some(&player.name);
            let mut filled = text.to_nbt();
            let packet = match resolver.text(&mut filled) {
                Ok(()) => encode(&Text::from_nbt(filled)),
                Err(Failure::MultipleScores) => {
                    return Err(CommandError::new("argument.entity.toomany"));
                }
                Err(_) => encode(text),
            };
            (packet, resolver.personal)
        };
        player.send_bytes(packet.0.clone());
        // Most text says the same to everybody.
        last = Some(packet).filter(|(_, personal)| !personal);
    }
    Ok(())
}

enum Failure {
    MultipleScores,
    Invalid,
    Limit,
}

type Resolved<T> = Result<T, Failure>;

// Keep position reads independent of the size of the player's held item.
#[derive(PartialEq, Eq, Hash)]
enum Source {
    Block(BlockPos),
    Position(ConnId),
    SelectedItem(ConnId),
    Player(ConnId),
    Entity(Dimension, Slot),
    Storage(String),
}

/// What becomes of the data a component reads: more text, or the data itself
/// written out.
#[derive(Clone, Copy)]
enum Shape {
    Interpreted,
    Written { plain: bool },
}

/// Content that needs nothing looked up, plainest first, with its fields. Each
/// kind is known by a string under its own name.
const PLAIN: [(&str, &[&str]); 3] = [
    ("text", &["text"]),
    ("translate", &["translate", "fallback", "with"]),
    ("keybind", &["keybind"]),
];

/// The fields that say what a component shows.
const CONTENT: [&str; 19] = [
    "text",
    "translate",
    "fallback",
    "with",
    "keybind",
    "selector",
    "nbt",
    "block",
    "entity",
    "storage",
    "source",
    "interpret",
    "plain",
    "separator",
    "score",
    "object",
    "sprite",
    "atlas",
    "player",
];

struct Resolver<'a> {
    game: &'a Game,
    origin: Origin<'a>,
    lenient: bool,
    /// Whose score `*` is.
    reader: Option<&'a str>,
    /// Whether somebody else would read something else.
    personal: bool,
    budget: Budget,
    sources: HashMap<Source, Tag>,
}

impl<'a> Resolver<'a> {
    fn new(game: &'a Game, origin: Origin<'a>) -> Self {
        Self {
            game,
            origin,
            lenient: false,
            reader: match origin {
                Origin::Player(player) => Some(&player.name),
                _ => None,
            },
            personal: false,
            budget: Budget::new(),
            sources: HashMap::new(),
        }
    }

    /// Never expose a partial expansion. Exhaustion blanks this and all
    /// later entries, while malformed text is handled by the book or sign.
    fn text(&mut self, tag: &mut Tag) -> Resolved<()> {
        match self.budget.charge(tag).and_then(|()| self.resolve(tag, 0)) {
            Err(Limit) => {
                self.budget.stop();
                *tag = Tag::string("");
                Ok(())
            }
            result => result,
        }
    }

    fn resolve(&mut self, tag: &mut Tag, depth: u8) -> Resolved<()> {
        if depth >= 64 {
            // As far as it goes. Text that quotes itself ends up here, and
            // vanilla shows nothing for what is left of it.
            return Ok(());
        }
        let fields = match tag {
            Tag::String(_) => return Ok(()),
            Tag::List(parts) => {
                // Each list is a component. Its first element owns the
                // remaining siblings, including any it already had.
                let mut parts = std::mem::take(parts).into_vec().into_iter();
                let mut first = parts.next().ok_or(Invalid)?;
                self.resolve(&mut first, depth + 1)?;
                for part in parts.as_mut_slice() {
                    self.resolve(part, depth + 1)?;
                }
                *tag = append(first, parts.collect());
                return Ok(());
            }
            Tag::Compound(fields) => fields.as_mut(),
            _ => return Err(Invalid),
        };
        style::validate(fields, self.lenient)?;
        if let Some(extra) = fields.get_mut("extra") {
            let Tag::List(parts) = extra else {
                return Err(Invalid);
            };
            if parts.is_empty() {
                return Err(Invalid);
            }
            for part in parts {
                self.resolve(part, depth + 1)?;
            }
        }
        if let Some(args) = fields.get_mut("with") {
            let Tag::List(parts) = args else {
                return Err(Invalid);
            };
            for part in parts {
                if part.as_double().is_none() {
                    self.resolve(part, depth + 1)?;
                }
            }
        }
        if let Some(separator) = fields.get_mut("separator") {
            match separator {
                Tag::String(_) | Tag::List(_) | Tag::Compound(_) => {
                    self.resolve(separator, depth + 1)?;
                }
                // Text of the wrong kind counts as none.
                _ => drop(fields.remove("separator")),
            }
        }
        if let Some(text) = style::hover_text(fields)? {
            self.resolve(text, depth + 1)?;
        }
        for (kind, _) in PLAIN {
            if fields.contains(kind) && fields.str(kind).is_none() {
                fields.remove(kind);
            }
        }
        // With several kinds of content in it, only the plainest one counts.
        if let Some(&(_, own)) = PLAIN.iter().find(|(kind, _)| fields.contains(kind)) {
            for key in CONTENT.iter().filter(|key| !own.contains(key)) {
                fields.remove(key);
            }
        }
        if fields.contains("text") {
            if fields.len() == 1 {
                *tag = fields.remove("text").unwrap();
            }
            return Ok(());
        }
        if fields.contains("translate") || fields.contains("keybind") {
            return Ok(());
        }
        let value = if let Some(pattern) = fields.remove("selector") {
            let targets = self.select(pattern.as_str().ok_or(Invalid)?)?;
            self.names(targets, fields.remove("separator"))?
        } else if let Some(path) = fields.remove("nbt") {
            let value = self.read_data(fields, path.as_str().ok_or(Invalid)?, depth)?;
            for key in [
                "source",
                "block",
                "entity",
                "storage",
                "interpret",
                "plain",
                "separator",
            ] {
                fields.remove(key);
            }
            value
        } else if fields.compound("score").is_some() {
            let score = fields
                .remove("score")
                .and_then(Tag::into_compound)
                .ok_or(Invalid)?;
            let name = score.str("name").ok_or(Invalid)?;
            let holder = if name.starts_with('@') {
                let selected = self.select(name)?;
                match selected.as_slice() {
                    [] => name.to_owned(),
                    [target] => super::scoreboard::holder(self.game, *target).ok_or(Invalid)?,
                    _ => return Err(Failure::MultipleScores),
                }
            } else if name == "*"
                && let Some(reader) = self.reader
            {
                self.personal = true;
                reader.to_owned()
            } else {
                name.to_owned()
            };
            let board = self.game.world.board();
            let objective = score.str("objective").ok_or(Invalid)?;
            Tag::string(
                board
                    .objective(objective)
                    .and_then(|id| board.score(&holder, id))
                    .map(|s| s.value.to_string())
                    .unwrap_or_default(),
            )
        } else if let Some(sprite) = fields.str("sprite") {
            let sprite = arguments::normalise_id(sprite).into_owned();
            fields.insert("sprite", sprite);
            fields.remove("object");
            return Ok(());
        } else if let Some(player) = fields.get_mut("player") {
            if let Tag::String(_) = player {
                let name = std::mem::replace(player, Tag::Byte(0));
                *player = Tag::compound(Compound::new().with("name", name));
            }
            fields.remove("object");
            return Ok(());
        } else {
            return Err(Invalid);
        };
        *tag = decorate(value, std::mem::take(fields));
        Ok(())
    }

    fn select(&mut self, pattern: &str) -> Resolved<Vec<Target>> {
        self.budget.lookup()?;
        let mut input = Cursor::new(pattern, 0);
        let selector = Selector::parse(&mut input, true, false, false).map_err(|_| Invalid)?;
        if !input.rest().is_empty() {
            return Err(Invalid);
        }
        let targets = selector.select_entities(self.game, self.origin);
        self.budget.spend(size_of_val(targets.as_slice()))?;
        Ok(targets)
    }

    fn names(&mut self, targets: Vec<Target>, mut separator: Option<Tag>) -> Resolved<Tag> {
        let game = self.game;
        let names = targets
            .into_iter()
            .filter_map(|target| target_name(game, target));
        let mut parts = Vec::new();
        for name in names {
            if !parts.is_empty() {
                let gap = separator.get_or_insert_with(|| Text::plain(", ").color("gray").to_nbt());
                parts.push(self.budget.copy(gap)?);
            }
            let name = name.to_nbt();
            self.budget.charge(&name)?;
            parts.push(name);
        }
        Ok(match parts.len() {
            0 => Tag::string(""),
            1 => parts.pop().unwrap(),
            _ => Tag::compound(Compound::new().with("text", "").with("extra", parts)),
        })
    }

    /// Everything one component found, with a gap between each.
    fn join(&mut self, found: Vec<Tag>, separator: Option<&Tag>) -> Resolved<Tag> {
        let mut found = found.into_iter();
        let first = found.next().unwrap_or_else(|| Tag::string(""));
        let mut tail = Vec::new();
        for value in found {
            let gap = Tag::string(", ");
            tail.push(self.budget.copy(separator.unwrap_or(&gap))?);
            tail.push(value);
        }
        Ok(append(first, tail))
    }

    fn read_data(&mut self, fields: &Compound, path: &str, depth: u8) -> Resolved<Tag> {
        let mut input = Cursor::new(path, 0);
        let member = member(&mut Cursor::new(path, 0));
        // An empty path reads the whole of the data.
        let path = match path {
            "" => Path::parse(&mut Cursor::new("{}", 0)),
            _ => Path::parse(&mut input),
        }
        .map_err(|_| Invalid)?;
        if !input.rest().is_empty() {
            return Err(Invalid);
        }
        let shape = match (fields.bool("interpret"), fields.bool("plain")) {
            (Some(true), Some(true)) => return Err(Invalid),
            (Some(true), _) => Shape::Interpreted,
            (_, plain) => Shape::Written {
                plain: plain == Some(true),
            },
        };
        // The source can be named. If it isn't, an entity comes first.
        let named = fields.str("source");
        let source = ["entity", "block", "storage"]
            .into_iter()
            .find(|kind| named.map_or(fields.str(kind).is_some(), |named| named == *kind))
            .and_then(|kind| Some((kind, fields.str(kind)?)));
        self.budget.lookup()?;
        let sources = match source.ok_or(Invalid)? {
            ("entity", pattern) => self
                .select(pattern)?
                .into_iter()
                .map(|target| match (target, member.as_deref()) {
                    (Target::Player(conn), Some("Pos")) => Source::Position(conn),
                    (Target::Player(conn), Some("SelectedItem")) => Source::SelectedItem(conn),
                    (Target::Player(conn), _) => Source::Player(conn),
                    (Target::Entity(dim, slot), _) => Source::Entity(dim, slot),
                })
                .collect(),
            ("block", coords) => {
                let (yaw, pitch) = match self.origin {
                    Origin::Player(player) => (player.yaw, player.pitch),
                    Origin::Block(_)
                    | Origin::Position(_)
                    | Origin::Branch(..)
                    | Origin::Arriving(..) => (0.0, 0.0),
                };
                let mut input = Cursor::new(coords, 0);
                let coords = Coordinates::<3>::parse_block_pos(&mut input).map_err(|_| Invalid)?;
                if !input.rest().is_empty() {
                    return Err(Invalid);
                }
                vec![Source::Block(coords.block_pos(
                    self.origin.position(),
                    yaw,
                    pitch,
                ))]
            }
            (_, id) => vec![Source::Storage(arguments::normalise_id(id).into_owned())],
        };
        let mut found = Vec::new();
        for (i, source) in sources.into_iter().enumerate() {
            if i > 0 {
                self.budget.lookup()?;
            }
            found.extend(self.display(source, &path, shape, depth)?);
        }
        self.join(found, fields.get("separator"))
    }

    /// Shows each thing the path finds in `source`.
    fn display(
        &mut self,
        source: Source,
        path: &Path,
        shape: Shape,
        depth: u8,
    ) -> Resolved<Vec<Tag>> {
        let root = match self.sources.entry(source) {
            Entry::Occupied(entry) => entry.into_mut(),
            Entry::Vacant(entry) => {
                let root = self.budget.snapshot(self.game, entry.key())?;
                entry.insert(root)
            }
        };
        let mut found = Vec::new();
        for value in path.find(root).unwrap_or_default() {
            found.push(match shape {
                Shape::Interpreted => self.budget.copy(&value)?,
                Shape::Written { plain } => nbt::styled(&value, plain, &mut self.budget)?,
            });
        }
        if matches!(shape, Shape::Written { .. }) {
            return Ok(found);
        }
        // A nested reference to this source uses the same snapshot.
        let mut shown = Vec::new();
        for mut component in found {
            match self.resolve(&mut component, depth + 1) {
                Ok(()) => shown.push(component),
                Err(Invalid | Failure::MultipleScores) => {}
                Err(Limit) => return Err(Limit),
            }
        }
        Ok(shown)
    }
}

/// A loot roll has its own entity snapshot and allowance. Keep the same
/// token colours and quoting as text resolved by a command.
pub(in crate::game) fn nbt_words(
    root: &Tag,
    path: &Path,
    plain: bool,
    interpret: bool,
    bytes: usize,
) -> Option<Vec<Tag>> {
    let mut budget = Budget::limited(bytes);
    path.find(root)
        .unwrap_or_default()
        .into_iter()
        .map(|value| {
            if interpret {
                budget.copy(&value).ok()
            } else {
                nbt::styled(&value, plain, &mut budget).ok()
            }
        })
        .collect()
}

fn append(first: Tag, tail: Vec<Tag>) -> Tag {
    if tail.is_empty() {
        first
    } else {
        decorate(first, Compound::new().with("extra", tail))
    }
}

/// The resolved value can already have siblings, such as the individual
/// names in a selector or the coloured tokens of an NBT value.
pub(in crate::game) fn decorate(value: Tag, mut fields: Compound) -> Tag {
    if fields.is_empty() {
        return value;
    }
    let mut result = match value {
        Tag::Compound(fields) => *fields,
        other => Compound::new().with("text", other),
    };
    if let Some(Tag::List(parts)) = result.get_mut("extra")
        && let Some(Tag::List(tail)) = fields.remove("extra")
    {
        let mut merged = std::mem::take(parts).into_vec();
        merged.extend(tail.into_vec());
        *parts = merged.into();
    }
    for (key, value) in fields {
        result.insert(key, value);
    }
    Tag::compound(result)
}

fn member<'a>(input: &mut Cursor<'a>) -> Option<Cow<'a, str>> {
    if matches!(input.peek(), Some('"' | '\'')) {
        return input.string().ok().map(Cow::Owned);
    }
    let length = input.rest().find(['.', '[']).unwrap_or(input.rest().len());
    let key = &input.rest()[..length];
    input.pos += length;
    Some(Cow::Borrowed(key))
}
