//! Functions from the enabled packs, and the commands that call them.

use std::{borrow::Cow, rc::Rc, sync::Arc};

use super::{chain::Source, chain::nbt::Address, *};
use crate::world::schedule::Event;
use glowberry_nbt::{Compound, Tag};

mod library;
mod macros;
pub(super) use library::{Called, Library};
pub(super) use macros::valid as valid_template;

/// The longest command a line can hold, in UTF-16 units.
const MAX_COMMAND: usize = 2_000_000;
/// How much of a longer one its error shows.
const SHOWN: usize = 512;

/// A command put together from parts. What doesn't fit is counted but not
/// kept, beyond what the error shows.
#[derive(Default)]
struct Command {
    text: String,
    units: usize,
}

impl Command {
    fn append(&mut self, text: &str) {
        let before = self.units;
        self.units += text.encode_utf16().count();
        if self.units <= MAX_COMMAND {
            self.text.push_str(text);
        } else if before < SHOWN {
            let mut units = before;
            self.text.extend(text.chars().take_while(|ch| {
                units += ch.len_utf16();
                units <= SHOWN
            }));
        }
    }

    /// Refuses one that is too long in vanilla's words, which count the
    /// `\` of a line that goes on.
    fn check(&self, goes_on: bool) -> Result<(), String> {
        let units = self.units + usize::from(goes_on);
        if units <= MAX_COMMAND {
            return Ok(());
        }
        let mut shown = 0;
        let head = self.text.chars().take_while(|ch| {
            shown += ch.len_utf16();
            shown <= SHOWN
        });
        let head: String = head.collect();
        Err(format!(
            "Command too long: {units} characters, contents: {head}..."
        ))
    }
}

/// A function's macro lines, filled in.
pub(super) type Filled = Rc<[Box<str>]>;

/// Why a function can't be called.
pub(super) enum Refusal {
    Error(CommandError),
    /// Its lines take more than what is left for the run.
    Full,
}

/// Empty, and costing nothing, unless a pack has functions.
#[derive(Default)]
pub(in crate::game) struct Functions {
    library: Option<Rc<Library>>,
    /// Whether `#minecraft:load` has run since the last reload.
    loaded: bool,
    /// Advancement rewards waiting for the command, packet or dimension that
    /// earned them to finish.
    rewards: Vec<(Rc<Library>, Source, u32)>,
}

pub(super) fn register(commands: &mut Dispatcher) {
    let lit = Builder::literal;
    let arg = Builder::argument;
    let function = |name| arg(name, CommandArgument::Function).suggests(suggest);
    let run = |mut node: Builder, execute| {
        node.node.execute = Some(execute);
        node
    };

    let mut with = lit("with");
    for (kind, source) in [
        ("entity", arg("source", vanilla::ENTITY)),
        ("block", arg("source", CommandArgument::BlockPos)),
        ("storage", chain::storage("source")),
    ] {
        let path = arg("path", CommandArgument::NbtPath);
        let source = run(source, Execute::Function).then(run(path, Execute::Function));
        with = with.then(lit(kind).then(source));
    }
    commands.register(
        lit("function").requires(2).then(
            run(function("name"), Execute::Function)
                .then(run(
                    arg("arguments", CommandArgument::NbtCompound),
                    Execute::Function,
                ))
                .then(with),
        ),
    );

    let value = arg(
        "value",
        CommandArgument::Integer {
            min: None,
            max: None,
        },
    );
    commands.register(
        lit("return")
            .requires(2)
            .then(run(value, Execute::Return))
            .then(run(lit("fail"), Execute::Return))
            .then(lit("run").redirect(ROOT)),
    );

    commands.register(
        lit("schedule")
            .requires(2)
            .then(
                lit("function").then(
                    function("function").then(
                        arg("time", CommandArgument::Time { min: 0 })
                            .executes(schedule)
                            .then(lit("append").executes(schedule))
                            .then(lit("replace").executes(schedule)),
                    ),
                ),
            )
            .then(
                lit("clear").then(
                    arg("function", CommandArgument::ResourceId)
                        .suggests(|game, _, prefix| {
                            // A tag can't be cleared by name.
                            let names = game.world.scheduled();
                            complete(names.filter(|name| !name.starts_with('#')), prefix)
                        })
                        .executes(clear),
                ),
            ),
    );
}

/// Compiles the packs' functions once every command is registered.
pub(in crate::game) fn load(game: &mut Game) {
    let files = game.world.take_functions();
    let level = game.shared.config.function_permission_level;
    let library = Library::load(&files, &game.commands.dispatcher, level);
    if library.is_some() {
        drop(files);
        // Reading and checking them took several times what is kept.
        #[cfg(not(target_arch = "wasm32"))]
        crate::memory::trim();
    }
    replace(game, library);
}

/// Takes on the functions of a reload. A function under way keeps its own
/// lines, and calls the new ones by name.
pub(super) fn replace(game: &mut Game, library: Option<Library>) {
    game.functions.library = library.map(Rc::new);
    game.functions.loaded = false;
}

/// Has `#minecraft:load` run again, after a reload with nothing to read.
pub(super) fn rerun_load(game: &mut Game) {
    game.functions.loaded = false;
}

impl Functions {
    pub(super) fn has_loaded(&self) -> bool {
        self.loaded
    }
}

pub(super) fn library(game: &Game) -> Option<Rc<Library>> {
    game.functions.library.clone()
}

/// Runs what `#minecraft:load` and `#minecraft:tick` ask for.
pub(in crate::game) fn tick(game: &mut Game) {
    let held = game.reloads.as_ref().is_some_and(|r| r.holds_load());
    if game.functions.library.is_none() || (held && !game.functions.loaded) {
        return;
    }
    if !std::mem::replace(&mut game.functions.loaded, true) {
        call(game, "#minecraft:load", None);
    }
    call(game, "#minecraft:tick", None);
}

/// Runs the functions whose time has come. Each has a budget of its own.
pub(in crate::game) fn run_scheduled(game: &mut Game) {
    while let Some(event) = game.world.next_scheduled() {
        call(game, event.name(), Some(&event));
    }
}

/// Runs a function or tag for the server itself, at the world spawn. A
/// missing one says nothing. `event` is kept for as long as any of it waits.
fn call(game: &mut Game, name: &str, event: Option<&Arc<Event>>) {
    let Ok(called) = resolve(game, name) else {
        return;
    };
    let library = library(game).expect("it was found there");
    for &function in called.functions(&library) {
        game.enter(Dimension::Overworld);
        let source = Source::new(game, Sender::Console).silenced();
        run::Run::new(game)
            .scheduled_by(event)
            .function(game, &library, source, function);
    }
    game.enter(Dimension::Overworld);
}

/// Takes note of the function an advancement rewards a player with.
pub(in crate::game) fn reward(game: &mut Game, player: usize, name: &str) {
    if let Some(library) = library(game)
        && let Some(function) = library.function(name)
    {
        // The pack rewards the player, who needs no permission for it.
        let source = Source::new(game, player.into()).silenced().trusted();
        game.functions.rewards.push((library, source, function));
    }
}

pub(super) fn next_reward(game: &mut Game) -> Option<(Rc<Library>, Source, u32)> {
    let rewards = &mut game.functions.rewards;
    (!rewards.is_empty()).then(|| rewards.remove(0))
}

/// Runs the rewards players have earned, now that nothing is in the middle
/// of using a player.
pub(in crate::game) fn run_rewards(game: &mut Game) {
    if game.functions.rewards.is_empty() {
        return;
    }
    let home = game.dimension();
    while let Some((library, source, function)) = next_reward(game) {
        run::Run::new(game).function(game, &library, source, function);
    }
    game.enter(home);
}

/// The functions a name stands for: one, or a tag's after a `#`.
fn resolve(game: &Game, name: &str) -> Result<Called, CommandError> {
    let library = game.functions.library.as_deref();
    let (key, id, found) = match name.strip_prefix('#') {
        Some(id) => (
            "arguments.function.tag.unknown",
            id,
            library.and_then(|l| l.tag(id)).map(Called::Tag),
        ),
        None => (
            "arguments.function.unknown",
            name,
            library.and_then(|l| l.function(name)).map(Called::One),
        ),
    };
    found.ok_or_else(|| CommandError::with_args(key, [id.to_owned().into()], None))
}

/// The functions the command names, at least one.
pub(super) fn named(game: &Game, context: &Context<'_>) -> Result<Called, CommandError> {
    let name = context.word("name");
    let called = resolve(game, name)?;
    let library = game.functions.library.as_ref().expect("it was found there");
    if called.functions(library).is_empty() {
        let id = name.trim_start_matches('#').to_owned();
        return Err(CommandError::with_args(
            "commands.function.scheduled.no_functions",
            [id.into()],
            None,
        ));
    }
    Ok(called)
}

/// The arguments a `/function` gives, read `with` something as they are now.
pub(super) fn arguments<'a>(
    game: &mut Game,
    sender: Sender,
    context: &'a Context<'_>,
) -> Result<Option<Cow<'a, Compound>>, CommandError> {
    if context.has_literal("with") {
        return stored(game, sender, context).map(|arguments| Some(Cow::Owned(arguments)));
    }
    Ok(match context.get("arguments") {
        Some(Argument::NbtCompound(arguments)) => Some(Cow::Borrowed(arguments)),
        _ => None,
    })
}

fn stored(
    game: &mut Game,
    sender: Sender,
    context: &Context<'_>,
) -> Result<Compound, CommandError> {
    let found = Address::bind(game, sender, context, "source")?.view(game, |data| {
        let Some(Argument::NbtPath(path)) = context.get("path") else {
            return Ok(data.clone());
        };
        path.only(data).map(Cow::into_owned)
    })??;
    match found {
        Tag::Compound(arguments) => Ok(*arguments),
        other => Err(CommandError::with_args(
            "commands.function.error.argument_not_compound",
            [type_name(&other).into()],
            None,
        )),
    }
}

/// What vanilla calls a tag's type.
fn type_name(tag: &Tag) -> &'static str {
    match tag {
        Tag::Byte(_) => "BYTE",
        Tag::Short(_) => "SHORT",
        Tag::Int(_) => "INT",
        Tag::Long(_) => "LONG",
        Tag::Float(_) => "FLOAT",
        Tag::Double(_) => "DOUBLE",
        Tag::String(_) => "STRING",
        Tag::List(_) => "LIST",
        Tag::Compound(_) => "COMPOUND",
        Tag::ByteArray(_) => "BYTE[]",
        Tag::IntArray(_) => "INT[]",
        Tag::LongArray(_) => "LONG[]",
    }
}

/// Fills a function's macro lines in and checks them. They come out of
/// `room`, the bytes left for them.
pub(super) fn fill(
    game: &Game,
    library: &Library,
    function: u32,
    arguments: Option<&Compound>,
    room: &mut usize,
) -> Result<Option<Filled>, Refusal> {
    if !library.is_macro(function) {
        return Ok(None);
    }
    let name = || TranslationArg::from(library.name(function).to_owned());
    let fail = |key, args: Vec<TranslationArg>| {
        Refusal::Error(CommandError::with_args(
            "commands.function.instantiationFailure",
            [name(), Text::translate(key, args).into()],
            None,
        ))
    };
    let arguments =
        arguments.ok_or_else(|| fail("commands.function.error.missing_arguments", vec![name()]))?;
    let level = game.shared.config.function_permission_level;
    let mut left = *room;
    let lines = (0..library.len(function))
        .filter_map(|line| library.line(function, line).strip_prefix('$'))
        .map(|line| {
            let line = macros::expand(line, arguments).map_err(|refusal| match refusal {
                macros::Refusal::Missing(missing) => fail(
                    "commands.function.error.missing_argument",
                    vec![name(), missing.to_owned().into()],
                ),
                macros::Refusal::TooLong(reason) => fail(
                    "commands.function.error.validation",
                    vec![name(), reason.into()],
                ),
            })?;
            if let Err(reason) = game.commands.dispatcher.check(&line, level) {
                return Err(fail(
                    "commands.function.error.parse",
                    vec![name(), line.into(), reason.into()],
                ));
            }
            left = left
                .checked_sub(line.len() + size_of::<Box<str>>())
                .ok_or(Refusal::Full)?;
            Ok(line.into())
        })
        .collect::<Result<Vec<Box<str>>, _>>()?;
    *room = left;
    Ok(Some(lines.into()))
}

/// Says which functions are about to run.
pub(super) fn announce(game: &Game, sender: Sender, called: Called) {
    if matches!(sender, Sender::Branch(source) if source.silent) {
        return;
    }
    let library = game.functions.library.as_ref().expect("it was found there");
    let functions = called.functions(library).iter();
    let names: Vec<_> = functions.map(|&f| library.name(f)).collect();
    let key = if let [_] = names[..] {
        "commands.function.scheduled.single"
    } else {
        "commands.function.scheduled.multiple"
    };
    feedback(
        game,
        sender,
        Text::translate(key, [names.join(", ").into()]),
    );
}

/// Says what a function returned.
pub(super) fn report(game: &mut Game, source: Source, function: &str, value: Option<i32>) {
    if source.silent {
        return;
    }
    let sender = source.enter(game);
    let text = Text::translate(
        "commands.function.result",
        [function.to_owned().into(), value.unwrap_or(0).into()],
    );
    feedback(game, sender, text);
}

fn schedule(game: &mut Game, sender: Sender, context: &Context<'_>) -> Result<(), CommandError> {
    let &Argument::Int(delay) = context.get("time").expect("the parser requires a time") else {
        unreachable!("a time is a number of ticks")
    };
    if delay == 0 {
        return Err(CommandError::new("commands.schedule.same_tick"));
    }
    let name = context.word("function");
    let called = resolve(game, name)?;
    let library = game.functions.library.as_ref().expect("it was found there");
    let (key, id) = match called {
        Called::Tag(_) => (
            "commands.schedule.created.tag",
            name.trim_start_matches('#'),
        ),
        Called::One(function) if library.is_macro(function) => {
            return Err(CommandError::new("commands.schedule.macro"));
        }
        Called::One(_) => ("commands.schedule.created.function", name),
    };
    let at = game.world.game_time() + i64::from(delay);
    let append = context.has_literal("append");
    game.world.schedule_function(name, at, !append);
    let args = [id.to_owned().into(), delay.into(), at.into()];
    feedback(game, sender, Text::translate(key, args));
    context.result.set(Some(at as i32));
    Ok(())
}

fn clear(game: &mut Game, sender: Sender, context: &Context<'_>) -> Result<(), CommandError> {
    let id = arguments::normalise_id(context.word("function")).into_owned();
    let count = game.world.unschedule(&id) as i32;
    if count == 0 {
        return Err(CommandError::with_args(
            "commands.schedule.cleared.failure",
            [id.into()],
            None,
        ));
    }
    feedback(
        game,
        sender,
        Text::translate(
            "commands.schedule.cleared.success",
            [count.into(), id.into()],
        ),
    );
    context.result.set(Some(count));
    Ok(())
}

pub(super) fn suggest(game: &Game, _: usize, prefix: &str) -> Vec<Suggestion> {
    let Some(library) = &game.functions.library else {
        return Vec::new();
    };
    let (functions, tags) = library.names();
    if let Some(prefix) = prefix.strip_prefix('#') {
        return complete(tags, prefix)
            .into_iter()
            .map(|tag| suggestion(&format!("#{}", tag.text)))
            .collect();
    }
    let mut found = complete(functions, prefix);
    if prefix.is_empty() {
        found.extend(tags.map(|tag| suggestion(&format!("#{tag}"))));
    }
    found
}

/// The ids with `prefix` at the start of a word in their namespace or path,
/// or in the whole id once it has a colon.
pub(super) fn complete<'a>(ids: impl Iterator<Item = &'a str>, prefix: &str) -> Vec<Suggestion> {
    let starts = |text: &str| {
        text.starts_with(prefix)
            || text
                .match_indices(['/', '_', '.'])
                .any(|(index, _)| text[index + 1..].starts_with(prefix))
    };
    ids.filter(|id| match id.split_once(':') {
        Some((namespace, path)) if !prefix.contains(':') => starts(namespace) || starts(path),
        _ => starts(id),
    })
    .map(suggestion)
    .collect()
}

#[cfg(test)]
pub(super) mod tests;
