//! Holders can be arbitrary names, selectors, or every tracked holder.
use super::*;
use crate::world::scoreboard::*;
use bytes::Bytes;
use glowberry_nbt::{Compound, Tag};
use glowberry_protocol::packets::scoreboard as wire;

mod bars;
pub(super) mod scores;
mod teams;
pub(super) mod tree;

type ResultOf<T = ()> = Result<T, CommandError>;
pub(super) fn register(commands: &mut Dispatcher) {
    tree::register(commands);
    let team = commands.register(
        Builder::literal("teammsg")
            .then(Builder::argument("message", CommandArgument::Message).executes(teams::message)),
    );
    commands.register(Builder::literal("tm").redirect(team));
}

pub(super) fn parse_hex(reader: &mut Cursor<'_>) -> ResultOf<i32> {
    let text = reader.word();
    let width = match text.len() {
        3 => 1,
        6 => 2,
        _ => {
            return Err(CommandError::with_args(
                "argument.hexcolor.invalid",
                [text.to_owned().into()],
                Some(reader.pos),
            ));
        }
    };
    let mut rgb = 0;
    for start in (0..text.len()).step_by(width) {
        let channel = &text[start..start + width];
        if let Some(index) = channel.find(|ch: char| !ch.is_ascii_hexdigit()) {
            return Err(CommandError::with_args(
                "command.exception",
                [format!("Error at index {index} in: \"{channel}\"").into()],
                Some(reader.pos),
            ));
        }
        let n = i32::from_str_radix(channel, 16).unwrap();
        rgb = (rgb << 8) | if width == 1 { n * 17 } else { n };
    }
    Ok(rgb)
}

const OPERATIONS: [&str; 9] = ["=", "+=", "-=", "*=", "/=", "%=", "<", ">", "><"];

/// Bad arguments invalidate the whole line, before a store or a function can run.
pub(super) fn validate(kind: CommandArgument, text: &str, start: usize, end: usize) -> ResultOf {
    let (key, cursor) = match kind {
        CommandArgument::Criteria if !scores::valid_criterion(text) => {
            ("argument.criteria.invalid", start)
        }
        CommandArgument::Operation if !OPERATIONS.contains(&text) => {
            return Err(CommandError::new("arguments.operation.invalid"));
        }
        CommandArgument::ScoreboardSlot if slot(text).is_none() => {
            ("argument.scoreboardDisplaySlot.invalid", end)
        }
        CommandArgument::TeamColor if !COLOURS.contains(&text) && text != "reset" => {
            ("argument.color.invalid", end)
        }
        _ => return Ok(()),
    };
    Err(CommandError::with_args(
        key,
        [text.to_owned().into()],
        Some(cursor),
    ))
}

fn syntax() -> CommandError {
    CommandError::new("command.unknown.argument")
}
fn error(key: &'static str, value: &str) -> CommandError {
    CommandError::with_args(key, [value.to_owned().into()], None)
}
fn send(game: &Game, body: Bytes) {
    for p in game.all_players() {
        p.send_bytes(body.clone());
    }
}
fn reply(
    game: &Game,
    i: Sender,
    key: impl Into<Cow<'static, str>>,
    values: impl Into<Vec<TranslationArg>>,
) {
    feedback(game, i, Text::translate(key, values))
}
fn label(n: &Compound) -> Text {
    Text::from_nbt(
        n.get("DisplayName")
            .or_else(|| n.get("Name"))
            .cloned()
            .unwrap_or_else(|| Tag::string("")),
    )
}
fn title(n: &Compound) -> Text {
    let mut text = label(n);
    if n.contains("DisplayName") && !n.contains("CriteriaName") {
        let name = n.str("Name").unwrap_or_default().to_owned();
        text = text.hover_text(Text::plain(name.clone())).insertion(name);
    } else if n.contains("CriteriaName") {
        text = text.hover_text(Text::plain(n.str("Name").unwrap_or_default().to_owned()))
    }
    let mut title = Text::translate("chat.square_brackets", [text.into()]);
    if let Some(colour) = n.str("TeamColor") {
        title = title.color(colour.to_owned())
    }
    title
}
fn list(game: &Game, i: Sender, key: &str, items: impl Iterator<Item = Text>) {
    let items: Vec<_> = items.collect();
    if items.is_empty() {
        reply(game, i, format!("{key}.empty"), [])
    } else {
        reply(
            game,
            i,
            format!("{key}.success"),
            [
                (items.len() as i32).into(),
                list_text(items.into_iter()).into(),
            ],
        )
    }
}
// Keep the original components, including bare strings, when writing
// an automatic display. The normal text writer wraps plain siblings.
pub(in crate::game) fn automatic_name(mut text: Text) -> Tag {
    let children = std::mem::take(&mut text.extra);
    if children.is_empty() {
        return text.to_nbt();
    }
    let mut tag = text.to_nbt();
    if let Some(fields) = tag.as_compound_mut() {
        fields.insert(
            "extra",
            children.iter().map(Text::to_nbt).collect::<Vec<_>>(),
        );
    }
    tag
}

fn score_player(board: &Board, player: &Player) -> Text {
    let text = display_name(board, player).hover_text(Text::plain(player.name.clone()));
    Text::from_nbt(automatic_name(text))
}

fn entity_holder<'a>(
    game: &'a Game,
    name: &str,
) -> Option<(&'a crate::entity::Entities, crate::entity::Slot)> {
    let uuid = Uuid::parse_str(name).ok()?;
    game.entity_sets().find_map(|(_, _, pool)| {
        pool.all_slots()
            .find(|&slot| !pool.removed(slot) && pool.identity(slot).1 == uuid.as_u128())
            .map(|slot| (pool, slot))
    })
}

fn holder_display(game: &Game, name: &str) -> Text {
    let board = game.world.board();
    if let Some(player) = game.all_players().find(|p| p.name == name) {
        return score_player(board, player);
    }
    if let Some((pool, slot)) = entity_holder(game, name) {
        return team_name(board, name, names::entity_name(pool, slot).1)
            .hover_text(Text::plain(name.to_owned()))
            .insertion(name.to_owned());
    }
    Text::plain(name.to_owned())
}

pub(super) fn holder(game: &Game, target: arguments::Target) -> Option<String> {
    match target {
        arguments::Target::Player(conn) => game
            .all_players()
            .find(|p| p.conn == conn)
            .map(|p| p.name.clone()),
        arguments::Target::Entity(dim, slot) => game
            .entity_sets()
            .find(|(d, _, _)| *d == dim)
            .map(|(_, _, e)| Uuid::from_u128(e.identity(slot).1).to_string()),
    }
}
impl Context<'_> {
    // The parser records literals from the leaf back to the root.
    fn subcommand(&self, depth: usize) -> &str {
        self.literals
            .iter()
            .rev()
            .nth(depth)
            .copied()
            .unwrap_or_default()
    }

    fn component(&self, key: &str) -> Option<Tag> {
        match self.get(key) {
            Some(Argument::Component(value)) => Some(value.to_nbt()),
            _ => None,
        }
    }

    fn integer(&self, key: &str) -> i32 {
        let Some(&Argument::Int(n)) = self.get(key) else {
            unreachable!("missing {key}")
        };
        n
    }

    fn boolean(&self, key: &str) -> bool {
        let Some(&Argument::Bool(value)) = self.get(key) else {
            unreachable!("missing {key}")
        };
        value
    }

    fn holders(&self, game: &Game, i: Sender, key: &str) -> ResultOf<Vec<String>> {
        let holders = chain::holders(game, i, self, key);
        if matches!(self.get(key), Some(Argument::String(s)) if s == "*") {
            holders.map_err(|_| CommandError::new("argument.scoreHolder.empty"))
        } else {
            holders
        }
    }

    fn format_value(&self) -> Option<Tag> {
        let kind = match *self.literals.first()? {
            kind @ ("blank" | "fixed" | "styled") => kind,
            _ => return None,
        };
        let mut value = Compound::new().with("type", format!("minecraft:{kind}"));
        if let Some(contents) = self.component("contents") {
            value.insert("value", contents);
        }
        if let Some(Argument::NbtCompound(style)) = self.get("style") {
            value.insert("style", style.clone());
        }
        Some(Tag::compound(value))
    }
}
