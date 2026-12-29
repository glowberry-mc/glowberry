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
fn args<'a>(ctx: &'a Context<'_>) -> Cursor<'a> {
    Cursor::new(ctx.raw_args, 0)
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
impl<'a> Cursor<'a> {
    fn token(&mut self) -> &'a str {
        self.skip_whitespace();
        let raw = self.rest().split_whitespace().next().unwrap_or_default();
        self.pos += raw.len();
        self.skip_whitespace();
        raw
    }
    fn end(&self) -> ResultOf {
        if self.rest().trim().is_empty() {
            Ok(())
        } else {
            Err(syntax())
        }
    }
    fn component(&mut self) -> ResultOf<Tag> {
        self.skip_whitespace();
        let value = arguments::parse_component(self)?.to_nbt();
        self.end()?;
        Ok(value)
    }
    fn holders(&mut self, game: &Game, i: Sender) -> ResultOf<Vec<String>> {
        self.skip_whitespace();
        let names = if self.peek() == Some('@') {
            let selector = Selector::parse(self, true, false, false)?;
            self.skip_whitespace();
            selector
                .select_entities(game, i.origin(game))
                .into_iter()
                .filter_map(|t| holder(game, t))
                .collect()
        } else {
            match self.token() {
                "" => return Err(syntax()),
                "*" => game
                    .world
                    .board()
                    .holders
                    .keys()
                    .map(ToString::to_string)
                    .collect(),
                name => vec![name.into()],
            }
        };
        if names.is_empty() {
            return Err(CommandError::new("argument.scoreHolder.empty"));
        }
        Ok(names)
    }
    fn integer(&mut self, min: Option<i32>) -> ResultOf<i32> {
        let n = arguments::parse_int(self, min, None)?;
        self.end()?;
        Ok(n)
    }
    fn boolean(&mut self) -> ResultOf<bool> {
        let value = self.token().parse().map_err(|_| syntax())?;
        self.end()?;
        Ok(value)
    }
    fn format_value(&mut self) -> ResultOf<Option<Tag>> {
        let kind = self.token();
        let mut value = Compound::new().with("type", format!("minecraft:{kind}"));
        match kind {
            "" => return Ok(None),
            "blank" => (),
            "fixed" => {
                value.insert("value", self.component()?);
            }
            "styled" => {
                value.insert("style", snbt::parse_compound(self)?);
            }
            _ => return Err(syntax()),
        }
        self.end()?;
        Ok(Some(Tag::compound(value)))
    }
}
