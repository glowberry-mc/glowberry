//! Resolve trusted text when it is placed or a book is first opened.
//! Client-authored lines and pages never enter this path.

mod nbt;

use glowberry_nbt::{Compound, Tag};
use glowberry_protocol::packets::block::BlockPos;

use super::{arguments::Target, *};
use crate::block_entity::BlockEntityData;

pub(super) fn resolve_block(game: &Game, pos: BlockPos, data: &mut BlockEntityData) {
    match data {
        BlockEntityData::Sign(sign) if sign.allows_commands() => {
            for face in &mut sign.faces {
                for key in ["messages", "filtered_messages"] {
                    if let Some(Tag::List(lines)) = face.get_mut(key) {
                        for line in lines {
                            resolve_text(game, Origin::Block(pos), line);
                        }
                    }
                }
            }
        }
        BlockEntityData::Lectern(desk) => {
            if let Some(book) = crate::books::resolve(&desk.book, |tag| {
                resolve_text(game, Origin::Block(pos), tag)
            }) {
                desk.book = book;
            }
        }
        _ => {}
    }
}

pub(in crate::game) fn resolve_text(game: &Game, origin: Origin<'_>, tag: &mut Tag) {
    Resolver {
        game,
        origin,
        interpretations_left: 64,
    }
    .resolve(tag, 0);
}

struct Resolver<'a> {
    game: &'a Game,
    origin: Origin<'a>,
    // An interpreted component can point back to itself more than once.
    // Bound the total number of reads as well as the nesting depth.
    interpretations_left: usize,
}

impl Resolver<'_> {
    fn resolve(&mut self, tag: &mut Tag, depth: u8) {
        if depth >= 64 {
            return;
        }
        if let Tag::List(parts) = tag {
            for part in parts {
                self.resolve(part, depth + 1);
            }
            return;
        }
        let Some(fields) = tag.as_compound_mut() else {
            return;
        };
        for key in ["extra", "with"] {
            if let Some(Tag::List(parts)) = fields.get_mut(key) {
                for part in parts {
                    self.resolve(part, depth + 1);
                }
            }
        }
        if let Some(separator) = fields.get_mut("separator") {
            self.resolve(separator, depth + 1);
        }
        if let Some(hover) = fields.compound_mut("hover_event")
            && hover.str("action") == Some("show_text")
            && let Some(text) = hover.get_mut("value")
        {
            self.resolve(text, depth + 1);
        }
        let value = if let Some(pattern) = fields.str("selector") {
            let Some(targets) = self.select(pattern) else {
                return;
            };
            fields.remove("selector");
            self.names(targets, fields.remove("separator"))
        } else if let Some(path) = fields.remove("nbt") {
            let value = path
                .as_str()
                .and_then(|key| self.read_data(fields, key, depth));
            for key in ["block", "entity", "storage", "interpret", "separator"] {
                fields.remove(key);
            }
            value.unwrap_or_else(|| Tag::string(""))
        } else if fields.remove("score").is_some() {
            // No scoreboard objectives exist yet.
            Tag::string("")
        } else {
            return;
        };
        *tag = decorate(value, std::mem::take(fields));
    }

    fn select(&self, pattern: &str) -> Option<Vec<Target>> {
        let selector = Selector::parse(&mut Cursor::new(pattern, 0), true, false, false).ok()?;
        Some(selector.select_entities(self.game, self.origin))
    }

    fn names(&self, targets: Vec<Target>, separator: Option<Tag>) -> Tag {
        let game = self.game;
        let names = targets.into_iter().filter_map(|target| match target {
            Target::Player(conn) => game
                .all_players()
                .find(|p| p.conn == conn)
                .map(display_name),
            Target::Entity(dim, slot) => game
                .entity_sets()
                .find(|(id, _, _)| *id == dim)
                .map(|(_, _, entities)| entity_display_name(entities, slot)),
        });
        let Some(separator) = separator else {
            return list_text(names).to_nbt();
        };
        let mut names = names.map(|name| name.to_nbt());
        let Some(first) = names.next() else {
            return Tag::string("");
        };
        let Some(second) = names.next() else {
            return first;
        };
        let mut parts = vec![first, separator.clone(), second];
        for name in names {
            parts.extend([separator.clone(), name]);
        }
        Tag::compound(Compound::new().with("text", "").with("extra", parts))
    }

    fn read_data(&mut self, fields: &Compound, path: &str, depth: u8) -> Option<Tag> {
        let game = self.game;
        let interpret = fields.bool("interpret") == Some(true);
        if interpret {
            self.interpretations_left = self.interpretations_left.checked_sub(1)?;
        }
        if let Some(coords) = fields.str("block") {
            let (yaw, pitch) = match self.origin {
                Origin::Player(player) => (player.yaw, player.pitch),
                Origin::Block(_) => (0.0, 0.0),
            };
            let pos = Coordinates::<3>::parse_block_pos(&mut Cursor::new(coords, 0))
                .ok()?
                .block_pos(self.origin.position(), yaw, pitch);
            let data = game
                .world
                .block_entity(pos)?
                .data
                .save_nbt(pos, game.world.game_time());
            return self.display(data, path, interpret, depth);
        }

        let mut values = self
            .select(fields.str("entity")?)?
            .into_iter()
            .filter_map(|target| {
                let Target::Player(conn) = target else {
                    return None;
                };
                let player = game.all_players().find(|player| player.conn == conn)?;
                let mut data =
                    Compound::new().with("Pos", Tag::list(player.position.map(Tag::Double)));
                if !path.starts_with("Pos")
                    && let Some(item) = player.inventory.main_hand().to_nbt(|_| {})
                {
                    data.insert("SelectedItem", item);
                }
                self.display(data, path, interpret, depth)
            });
        let first = values.next()?;
        let mut tail = Vec::new();
        for value in values {
            tail.push(
                fields
                    .get("separator")
                    .cloned()
                    .unwrap_or_else(|| Tag::string(", ")),
            );
            tail.push(value);
        }
        Some(append(first, tail))
    }

    fn display(&mut self, data: Compound, path: &str, interpret: bool, depth: u8) -> Option<Tag> {
        let root = Tag::compound(data);
        let value = lookup(&root, path)?;
        if !interpret {
            return nbt::styled(value);
        }
        // A string is already literal text, even when it looks like SNBT.
        let mut component = match value {
            Tag::String(_) => return Some(value.clone()),
            Tag::Compound(data)
                if ["text", "translate", "keybind", "selector", "nbt", "score"]
                    .iter()
                    .any(|key| data.contains(key)) =>
            {
                value.clone()
            }
            Tag::List(parts) => {
                let (first, rest) = parts.split_first()?;
                append(first.clone(), rest.to_vec())
            }
            _ => return None,
        };
        self.resolve(&mut component, depth + 1);
        Some(component)
    }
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
fn decorate(value: Tag, mut fields: Compound) -> Tag {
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

/// Look up compound members and list indices in the data exposed by the
/// read-only data command. An absent source produces empty text.
fn lookup<'a>(mut value: &'a Tag, path: &str) -> Option<&'a Tag> {
    let mut input = Cursor::new(path, 0);
    loop {
        let key = if matches!(input.peek(), Some('"' | '\'')) {
            Cow::Owned(input.string().ok()?)
        } else {
            let length = input.rest().find(['.', '[']).unwrap_or(input.rest().len());
            let key = &input.rest()[..length];
            input.pos += length;
            Cow::Borrowed(key)
        };
        value = value.as_compound()?.get(&key)?;
        while input.eat('[') {
            let (number, _) = input.rest().split_once(']')?;
            let index = number.parse::<isize>().ok()?;
            input.pos += number.len() + 1;
            let list = value.as_list()?;
            value = list.get(if index < 0 {
                list.len().checked_add_signed(index)?
            } else {
                index as usize
            })?;
        }
        if !input.eat('.') {
            break;
        }
    }
    if !input.rest().is_empty() {
        return None;
    }
    Some(value)
}
