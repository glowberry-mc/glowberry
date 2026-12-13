//! Block text resolves against the block centre with no executing entity.
//! Client-authored lines and pages never enter this path.
use glowberry_nbt::{Compound, Tag};
use glowberry_protocol::packets::block::BlockPos;

use super::{arguments::Target, *};
use crate::block_entity::BlockEntityData;

pub(in crate::game) fn resolve_block(game: &Game, pos: BlockPos, data: &mut BlockEntityData) {
    match data {
        BlockEntityData::Sign(sign) if sign.allows_commands() => {
            for face in &mut sign.faces {
                for key in ["messages", "filtered_messages"] {
                    if let Some(Tag::List(lines)) = face.get_mut(key) {
                        for line in lines {
                            resolve_text(game, pos, line);
                        }
                    }
                }
            }
        }
        BlockEntityData::Lectern(desk) => {
            if let Some(book) =
                crate::books::resolve(&desk.book, |tag| resolve_text(game, pos, tag))
            {
                desk.book = book;
            }
        }
        _ => {}
    }
}

pub(in crate::game) fn resolve_text(game: &Game, pos: BlockPos, tag: &mut Tag) {
    let origin = [pos.x, pos.y, pos.z].map(|n| f64::from(n) + 0.5);
    resolve(game, origin, tag, 0);
}

fn resolve(game: &Game, origin: [f64; 3], tag: &mut Tag, depth: u8) {
    if depth >= 64 {
        return;
    }
    if let Tag::List(parts) = tag {
        for part in parts {
            resolve(game, origin, part, depth + 1);
        }
        return;
    }
    let Some(fields) = tag.as_compound_mut() else {
        return;
    };
    for key in ["extra", "with"] {
        if let Some(Tag::List(parts)) = fields.get_mut(key) {
            for part in parts {
                resolve(game, origin, part, depth + 1);
            }
        }
    }
    if let Some(hover) = fields.compound_mut("hover_event")
        && hover.str("action") == Some("show_text")
        && let Some(text) = hover.get_mut("value")
    {
        resolve(game, origin, text, depth + 1);
    }
    let value = if let Some(pattern) = fields.str("selector") {
        let mut input = Cursor::new(pattern, 0);
        let Ok(selector) = Selector::parse(&mut input, true, false, false) else {
            return;
        };
        let targets = selector.select_from_block(game, origin);
        let names = targets.into_iter().filter_map(|target| match target {
            Target::Player(conn) => game
                .players
                .iter()
                .find(|p| p.conn == conn)
                .map(display_name),
            Target::Entity(_, slot) => Some(entity_display_name(&game.entities, slot)),
        });
        let result = if let Some(mut separator) = fields.remove("separator") {
            resolve(game, origin, &mut separator, depth + 1);
            let mut names = names;
            let first = names.next().unwrap_or_default();
            names.fold(first, |text, next| {
                text.append(Text::from_nbt(separator.clone())).append(next)
            })
        } else {
            list_text(names)
        };
        fields.remove("selector");
        result.to_nbt()
    } else if let Some(path) = fields.remove("nbt") {
        let value = path
            .as_str()
            .and_then(|key| read_data(game, origin, fields, key));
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
    if fields.is_empty() {
        *tag = value;
    } else {
        let mut result = match value {
            Tag::Compound(fields) => *fields,
            other => Compound::new().with("text", other),
        };
        for (key, value) in std::mem::take(fields) {
            result.insert(key, value);
        }
        *tag = Tag::compound(result);
    }
}

/// Look up compound members and list indices in the same data exposed by
/// the read-only data command. An absent source produces empty text.
fn read_data(game: &Game, origin: [f64; 3], fields: &Compound, path: &str) -> Option<Tag> {
    let root = if let Some(coords) = fields.str("block") {
        let pos = Coordinates::<3>::parse_block_pos(&mut Cursor::new(coords, 0))
            .ok()?
            .block_pos(origin, 0.0, 0.0);
        game.world
            .block_entity(pos)?
            .data
            .save_nbt(pos, game.world.game_time())
    } else {
        let mut input = Cursor::new(fields.str("entity")?, 0);
        let selector = Selector::parse(&mut input, true, false, false).ok()?;
        let Target::Player(conn) = selector
            .select_from_block(game, origin)
            .into_iter()
            .next()?
        else {
            return None;
        };
        let player = game.players.iter().find(|player| player.conn == conn)?;
        let mut data = Compound::new().with("Pos", Tag::list(player.position.map(Tag::Double)));
        if let Some(item) = player.inventory.main_hand().to_nbt(|_| {}) {
            data.insert("SelectedItem", item);
        }
        data
    };
    let root = Tag::compound(root);
    let mut value = &root;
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
    if fields.bool("interpret") == Some(true) {
        return match value {
            Tag::String(_) | Tag::Compound(_) => Some(value.clone()),
            _ => None,
        };
    }
    let text = data::snbt(value).ok()?;
    let parts = match value {
        Tag::String(_) => vec![
            Tag::string("\""),
            Text::plain(text[1..text.len() - 1].to_owned())
                .color("green")
                .to_nbt(),
            Tag::string("\""),
        ],
        Tag::Int(_) => vec![Text::plain(text).color("gold").to_nbt()],
        _ => return Some(Tag::string(text)),
    };
    Some(Tag::compound(
        Compound::new().with("text", "").with("extra", parts),
    ))
}
