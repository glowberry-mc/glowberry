//! Resolve text on placement or first opening. A lectern can receive an
//! arbitrary written book, including references to the book itself.

mod budget;
mod nbt;

use glowberry_nbt::{Compound, Tag};
use glowberry_protocol::packets::block::BlockPos;

use self::{
    Failure::{Invalid, Limit},
    budget::Budget,
};
use super::{arguments::Target, *};
use crate::block_entity::{BlockEntityData, Sign};

pub(super) fn resolve_block(game: &Game, pos: BlockPos, data: &mut BlockEntityData) {
    let origin = Origin::Block(pos);
    match data {
        BlockEntityData::Sign(sign) if sign.allows_commands() => {
            let mut resolver = Resolver::new(game, origin);
            for face in &mut sign.faces {
                for key in ["messages", "filtered_messages"] {
                    if let Some(Tag::List(lines)) = face.get_mut(key)
                        && lines
                            .iter_mut()
                            .try_for_each(|line| resolver.text(line))
                            .is_err()
                    {
                        // A malformed line invalidates the four-line face.
                        *face = Sign::blank_face();
                        break;
                    }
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
        Origin::Block(_) => true,
    };
    let mut resolver = Resolver::new(game, origin);
    crate::books::resolve(stack, |tag| {
        if allowed && resolver.text(tag).is_err() {
            *tag = Tag::string("");
        }
    })
}

enum Failure {
    Invalid,
    Limit,
}

type Resolved<T> = Result<T, Failure>;

struct Resolver<'a> {
    game: &'a Game,
    origin: Origin<'a>,
    budget: Budget,
}

impl<'a> Resolver<'a> {
    fn new(game: &'a Game, origin: Origin<'a>) -> Self {
        Self {
            game,
            origin,
            budget: Budget::new(),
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
            return Err(Limit);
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
            self.resolve(separator, depth + 1)?;
        }
        if let Some(hover) = fields.compound_mut("hover_event")
            && hover.str("action") == Some("show_text")
            && let Some(text) = hover.get_mut("value")
        {
            self.resolve(text, depth + 1)?;
        }
        if fields.contains("text") && fields.str("text").is_none() {
            return Err(Invalid);
        }
        let value = if let Some(pattern) = fields.remove("selector") {
            let targets = self.select(pattern.as_str().ok_or(Invalid)?)?;
            self.names(targets, fields.remove("separator"))?
        } else if let Some(path) = fields.remove("nbt") {
            let value = self.read_data(fields, path.as_str().ok_or(Invalid)?, depth)?;
            for key in ["block", "entity", "storage", "interpret", "separator"] {
                fields.remove(key);
            }
            value
        } else if fields.compound("score").is_some() {
            // No scoreboard objectives exist yet.
            fields.remove("score");
            Tag::string("")
        } else if fields.str("text").is_some() {
            if fields.len() == 1 {
                *tag = fields.remove("text").unwrap();
            }
            return Ok(());
        } else if fields.str("translate").is_some() || fields.str("keybind").is_some() {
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

    fn read_data(&mut self, fields: &Compound, path: &str, depth: u8) -> Resolved<Tag> {
        let game = self.game;
        let interpret = fields.bool("interpret") == Some(true);
        if let Some(coords) = fields.str("block") {
            self.budget.lookup()?;
            let (yaw, pitch) = match self.origin {
                Origin::Player(player) => (player.yaw, player.pitch),
                Origin::Block(_) => (0.0, 0.0),
            };
            let pos = Coordinates::<3>::parse_block_pos(&mut Cursor::new(coords, 0))
                .map_err(|_| Invalid)?
                .block_pos(self.origin.position(), yaw, pitch);
            let Some(block) = game.world.block_entity(pos) else {
                return Ok(Tag::string(""));
            };
            let data = block.data.save_nbt(pos, game.world.game_time());
            return Ok(self
                .display(data, path, interpret, depth)?
                .unwrap_or_else(|| Tag::string("")));
        }
        if fields.str("storage").is_some() {
            // No command storage yet.
            return Ok(Tag::string(""));
        }
        let pattern = fields.str("entity").ok_or(Invalid)?;
        let mut first = None;
        let mut tail = Vec::new();
        for target in self.select(pattern)? {
            let Target::Player(conn) = target else {
                continue;
            };
            self.budget.lookup()?;
            let Some(player) = game.all_players().find(|player| player.conn == conn) else {
                continue;
            };
            let mut data = Compound::new().with("Pos", Tag::list(player.position.map(Tag::Double)));
            if !path.starts_with("Pos")
                && let Some(item) = player.inventory.main_hand().to_nbt(|_| {})
            {
                data.insert("SelectedItem", item);
            }
            let Some(value) = self.display(data, path, interpret, depth)? else {
                continue;
            };
            if first.is_none() {
                first = Some(value);
            } else {
                tail.push(match fields.get("separator") {
                    Some(separator) => self.budget.copy(separator)?,
                    None => {
                        let gap = Tag::string(", ");
                        self.budget.charge(&gap)?;
                        gap
                    }
                });
                tail.push(value);
            }
        }
        Ok(append(first.unwrap_or_else(|| Tag::string("")), tail))
    }

    fn display(
        &mut self,
        data: Compound,
        path: &str,
        interpret: bool,
        depth: u8,
    ) -> Resolved<Option<Tag>> {
        let root = Tag::compound(data);
        let Some(value) = lookup(&root, path) else {
            return Ok(None);
        };
        if !interpret {
            return nbt::styled(value, &mut self.budget).map(Some);
        }
        let mut component = self.budget.copy(value)?;
        // An interpreted value can refer back to this item. Release its
        // full snapshot before following the next reference.
        drop(root);
        match self.resolve(&mut component, depth + 1) {
            Ok(()) => Ok(Some(component)),
            Err(Invalid) => Ok(None),
            Err(Limit) => Err(Limit),
        }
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
