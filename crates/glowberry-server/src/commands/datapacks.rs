//! `/reload` and `/datapack`.
//!
//! Both look through the pack folders again, and all but a listing can
//! rebuild every table a pack changes. That is too much for a tick, so a
//! thread does it while the command waits as any other in [`later`] does.
//! One request runs at a time, in the order they were given. The game thread
//! only swaps the finished tables in (`game/reload.rs`), so a pack that
//! doesn't load changes nothing.

use std::collections::VecDeque;

use glowberry_nbt::Tag;

use super::{later::Outcome, *};
use crate::packs::{self, Listed, Origin, Place};

#[cfg(not(target_arch = "wasm32"))]
mod worker;

/// What a command asks of the packs.
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
pub(super) enum Ask {
    Reload,
    List {
        enabled: bool,
        available: bool,
    },
    Enable {
        id: String,
        place: Place,
    },
    Disable {
        id: String,
    },
    Create {
        name: String,
        description: serde_json::Value,
    },
}

/// Requests under way. The game only has one of these while there are any.
#[derive(Default)]
pub(in crate::game) struct Reloads {
    last: u32,
    waiting: VecDeque<(u32, Ask)>,
    current: Option<Current>,
    /// `#minecraft:load` waits for the requests up to this one, which were
    /// given before it could run.
    hold: u32,
}

struct Current {
    id: u32,
    stage: Stage,
}

enum Stage {
    #[cfg(not(target_arch = "wasm32"))]
    Working(std::thread::JoinHandle<worker::Answer>),
    /// `None` for a world without pack folders.
    #[cfg(not(target_arch = "wasm32"))]
    Done(Box<worker::Answer>),
    /// The world has no pack folders, as one held in memory doesn't.
    Folderless(Ask),
}

impl Reloads {
    pub(in crate::game) fn holds_load(&self) -> bool {
        let current = self.current.as_ref().map(|current| current.id);
        let next = current.or(self.waiting.front().map(|(id, _)| *id));
        next.is_some_and(|id| id <= self.hold)
    }
}

pub(super) fn register(commands: &mut Dispatcher) {
    let lit = Builder::literal;
    let arg = Builder::argument;
    let pack = |name| arg(name, CommandArgument::QuotedString);

    commands.register(lit("reload").requires(2).executes(reload));
    commands.register(
        lit("datapack")
            .requires(2)
            .then(
                lit("enable").then(
                    pack("name")
                        .suggests(suggest_available)
                        .executes(enable)
                        .then(lit("first").executes(enable))
                        .then(lit("last").executes(enable))
                        .then(
                            lit("before")
                                .then(pack("existing").suggests(suggest_enabled).executes(enable)),
                        )
                        .then(
                            lit("after")
                                .then(pack("existing").suggests(suggest_enabled).executes(enable)),
                        ),
                ),
            )
            .then(lit("disable").then(pack("name").suggests(suggest_enabled).executes(disable)))
            .then(
                lit("list")
                    .executes(list)
                    .then(lit("available").executes(list))
                    .then(lit("enabled").executes(list)),
            )
            .then(
                lit("create").requires(4).then(
                    arg("id", CommandArgument::QuotedString)
                        .then(arg("description", CommandArgument::Component).executes(create)),
                ),
            ),
    );
}

fn reload(game: &mut Game, source: Sender, context: &Context<'_>) -> Result<i32, CommandError> {
    later::room(game)?;
    feedback(game, source, Text::translate("commands.reload.success", []));
    ask(game, context, Ask::Reload)
}

fn list(game: &mut Game, _: Sender, context: &Context<'_>) -> Result<i32, CommandError> {
    let ask_for = Ask::List {
        enabled: !context.has_literal("available"),
        available: !context.has_literal("enabled"),
    };
    ask(game, context, ask_for)
}

fn enable(game: &mut Game, _: Sender, context: &Context<'_>) -> Result<i32, CommandError> {
    let place = if context.has_literal("before") {
        Place::Before(context.word("existing").to_owned())
    } else if context.has_literal("after") {
        Place::After(context.word("existing").to_owned())
    } else if context.has_literal("first") {
        Place::First
    } else {
        Place::Last
    };
    let id = context.word("name").to_owned();
    ask(game, context, Ask::Enable { id, place })
}

fn disable(game: &mut Game, _: Sender, context: &Context<'_>) -> Result<i32, CommandError> {
    let id = context.word("name").to_owned();
    ask(game, context, Ask::Disable { id })
}

fn create(game: &mut Game, _: Sender, context: &Context<'_>) -> Result<i32, CommandError> {
    let Some(Argument::Component(description)) = context.get("description") else {
        unreachable!("the parser requires a description")
    };
    let name = context.word("id").to_owned();
    let description = json(&description.to_nbt());
    ask(game, context, Ask::Create { name, description })
}

/// A text component as JSON. Its only bytes are flags.
fn json(tag: &Tag) -> serde_json::Value {
    match tag {
        Tag::Byte(flag) => (*flag != 0).into(),
        Tag::Short(n) => (*n).into(),
        Tag::Int(n) => (*n).into(),
        Tag::Long(n) => (*n).into(),
        Tag::Float(n) => (*n).into(),
        Tag::Double(n) => (*n).into(),
        Tag::String(text) => text.as_ref().into(),
        Tag::List(items) => items.iter().map(json).collect(),
        Tag::Compound(fields) => fields
            .iter()
            .map(|(key, value)| (key.to_owned(), json(value)))
            .collect::<serde_json::Map<_, _>>()
            .into(),
        Tag::ByteArray(items) => items.iter().map(|n| serde_json::Value::from(*n)).collect(),
        Tag::IntArray(items) => items.iter().map(|n| serde_json::Value::from(*n)).collect(),
        Tag::LongArray(items) => items.iter().map(|n| serde_json::Value::from(*n)).collect(),
    }
}

/// Lines a request up and leaves the command waiting for it.
fn ask(game: &mut Game, context: &Context<'_>, ask: Ask) -> Result<i32, CommandError> {
    later::room(game)?;
    let reloads = game.reloads.get_or_insert_default();
    reloads.last += 1;
    let id = reloads.last;
    reloads.waiting.push_back((id, ask));
    start(game);
    context.later.set(Some(later::Job::Packs(id)));
    Ok(0)
}

/// Starts on the next request if nothing is under way.
fn start(game: &mut Game) {
    let Some(reloads) = &mut game.reloads else {
        return;
    };
    if reloads.current.is_some() {
        return;
    }
    let Some((id, ask)) = reloads.waiting.pop_front() else {
        game.reloads = None;
        return;
    };
    #[cfg(not(target_arch = "wasm32"))]
    let stage = worker::start(game, ask);
    #[cfg(target_arch = "wasm32")]
    let stage = Stage::Folderless(ask);
    let reloads = game.reloads.as_mut().expect("it was there above");
    reloads.current = Some(Current { id, stage });
}

/// Looks whether the request under way has been dealt with.
pub(super) fn advance(game: &mut Game) {
    #[cfg(not(target_arch = "wasm32"))]
    if let Some(current) = game.reloads.as_mut().and_then(|r| r.current.as_mut())
        && matches!(&current.stage, Stage::Working(thread) if thread.is_finished())
        && let Stage::Working(thread) =
            std::mem::replace(&mut current.stage, Stage::Folderless(Ask::Reload))
    {
        let answer = thread.join().unwrap_or_else(|_| worker::Answer::panicked());
        current.stage = Stage::Done(Box::new(answer));
    }
    #[cfg(target_arch = "wasm32")]
    let _ = game;
}

/// Gives a command its answer, once there is one.
pub(super) fn poll(game: &mut Game, source: Sender, id: u32) -> std::task::Poll<Outcome> {
    match take(game, Some(id)) {
        Some(stage) => {
            // Everything it says goes to whoever is asking, wherever a
            // player has got to in the list.
            let source = source.pinned(game);
            std::task::Poll::Ready(answer(game, Some(source), stage))
        }
        None => std::task::Poll::Pending,
    }
}

/// Carries out a request whose sender has gone, then starts the next.
pub(super) fn settle(game: &mut Game, asked: impl Fn(&Game, u32) -> bool) {
    let current = game.reloads.as_ref().and_then(|r| r.current.as_ref());
    if let Some(id) = current.map(|current| current.id)
        && !asked(game, id)
        && let Some(stage) = take(game, None)
    {
        let _ = answer(game, None, stage);
    }
    start(game);
}

fn take(game: &mut Game, id: Option<u32>) -> Option<Stage> {
    let current = &mut game.reloads.as_mut()?.current;
    let current = current.take_if(|current| {
        #[cfg(not(target_arch = "wasm32"))]
        let working = matches!(current.stage, Stage::Working(_));
        #[cfg(target_arch = "wasm32")]
        let working = false;
        !working && id.is_none_or(|id| id == current.id)
    });
    current.map(|current| current.stage)
}

fn answer(game: &mut Game, source: Option<Sender>, stage: Stage) -> Outcome {
    match stage {
        #[cfg(not(target_arch = "wasm32"))]
        Stage::Working(_) => unreachable!("only a finished request is taken"),
        #[cfg(not(target_arch = "wasm32"))]
        Stage::Done(answer) => answer.apply(game, source),
        Stage::Folderless(ask) => folderless(game, source, ask),
    }
}

/// Without folders there is only vanilla's own pack.
fn folderless(game: &mut Game, source: Option<Sender>, ask: Ask) -> Outcome {
    let refuse = |key, id: String| Err(CommandError::with_args(key, [id.into()], None));
    match ask {
        Ask::Reload => {
            hold_load(game);
            functions::rerun_load(game);
            game.world.structures().reload();
            game.resend_tables();
            Ok(0)
        }
        Ask::List { enabled, available } => {
            Ok(source.map_or(0, |source| show(game, source, enabled, available)))
        }
        Ask::Enable { id, .. } if id == packs::VANILLA => {
            refuse("commands.datapack.enable.failed", id)
        }
        Ask::Enable { id, .. } | Ask::Disable { id } if id != packs::VANILLA => {
            refuse("commands.datapack.unknown", id)
        }
        Ask::Enable { .. } | Ask::Disable { .. } => Err(plain(
            "Glowberry can't run without vanilla's own data pack".into(),
        )),
        Ask::Create { name, .. } => refuse("commands.datapack.create.io_failure", name),
    }
}

/// An error in words of our own.
fn plain(reason: String) -> CommandError {
    CommandError::with_args("%s", [reason.into()], None)
}

/// Functions are about to be replaced. Vanilla carries out several reloads in
/// a row before `#minecraft:load` gets to run, so it waits for those given
/// already.
fn hold_load(game: &mut Game) {
    if game.functions.has_loaded()
        && let Some(reloads) = &mut game.reloads
    {
        reloads.hold = reloads.last;
    }
}

/// Lists the packs. Returns how many there were.
fn show(game: &Game, source: Sender, enabled: bool, available: bool) -> i32 {
    let mut total = 0;
    let packs = game.world.packs();
    if enabled {
        let list: Vec<Text> = packs.enabled().map(link).collect();
        total += list.len() as i32;
        let args = [(list.len() as i32).into(), comma_list(list).into()];
        let key = "commands.datapack.list.enabled.success";
        source.reply(game, Text::translate(key, args));
    }
    if available {
        let list: Vec<Text> = packs.available().map(link).collect();
        total += list.len() as i32;
        let text = if list.is_empty() {
            Text::translate("commands.datapack.list.available.none", [])
        } else {
            let args = [(list.len() as i32).into(), comma_list(list).into()];
            Text::translate("commands.datapack.list.available.success", args)
        };
        source.reply(game, text);
    }
    total
}

/// A pack as vanilla lists one: `[id (source)]`, green when on, and shift
/// click inserts the id as a command argument. Vanilla's hover shows the
/// pack's description, which Glowberry doesn't keep.
fn link(pack: &Listed) -> Text {
    let source = match pack.origin {
        Origin::Builtin => Text::translate("pack.source.builtin", []),
        Origin::Feature => Text::translate("pack.source.feature", []),
        Origin::World => Text::translate("pack.source.world", []),
        // Vanilla has no packs for every world, and so no name for them.
        Origin::Mods => Text::plain("mods"),
    };
    let name = Text::translate(
        "pack.nameAndSource",
        [Text::plain(pack.id.clone()).into(), source.into()],
    )
    .color("gray");
    Text::translate("chat.square_brackets", [name.into()])
        .color(if pack.enabled { "green" } else { "red" })
        .insertion(argument(&pack.id))
}

/// An id as it is typed. One with a slash only parses in quotes.
fn argument(id: &str) -> String {
    let bare = |c: char| c.is_ascii_alphanumeric() || "_-.+".contains(c);
    if !id.is_empty() && id.chars().all(bare) {
        id.to_owned()
    } else {
        format!("\"{}\"", id.replace('\\', "\\\\").replace('"', "\\\""))
    }
}

fn comma_list(items: Vec<Text>) -> Text {
    let mut list = Text::default();
    for (index, item) in items.into_iter().enumerate() {
        if index > 0 {
            list = list.append(Text::plain(", ").color("gray"));
        }
        list = list.append(item);
    }
    list
}

fn suggest_enabled(game: &Game, _: usize, prefix: &str) -> Vec<Suggestion> {
    suggest(game.world.packs().enabled(), prefix)
}

fn suggest_available(game: &Game, _: usize, prefix: &str) -> Vec<Suggestion> {
    suggest(game.world.packs().available(), prefix)
}

fn suggest<'a>(packs: impl Iterator<Item = &'a Listed>, prefix: &str) -> Vec<Suggestion> {
    packs
        // A pack for every world can't be turned off or placed beside.
        .filter(|pack| pack.origin != Origin::Mods)
        .map(|pack| argument(&pack.id))
        .filter(|id| id.starts_with(prefix))
        .map(|id| suggestion(&id))
        .collect()
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;
