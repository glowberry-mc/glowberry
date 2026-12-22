//! Functions from the enabled packs, and the commands that call them.

use std::rc::Rc;

use smallvec::SmallVec;

use super::{chain::Source, chain::nbt::Address, *};
use glowberry_nbt::{Compound, Tag};

mod library;
mod macros;
pub(super) use library::Library;

/// A function's macro lines, filled in.
pub(super) type Filled = Rc<[Box<str>]>;

/// Empty, and costing nothing, unless a pack has functions.
#[derive(Default)]
pub(in crate::game) struct Functions {
    library: Option<Rc<Library>>,
    /// Whether `#minecraft:load` has run.
    loaded: bool,
    /// Advancement rewards waiting for the command, packet or dimension that
    /// earned them to finish.
    rewards: Vec<(Source, u32)>,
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
    game.functions.library = Library::load(&files, &game.commands.dispatcher, level).map(Rc::new);
    if game.functions.library.is_some() {
        drop(files);
        // Reading and checking them took several times what is kept.
        #[cfg(not(target_arch = "wasm32"))]
        crate::memory::trim();
    }
}

pub(super) fn library(game: &Game) -> Option<Rc<Library>> {
    game.functions.library.clone()
}

/// Runs what `#minecraft:load` and `#minecraft:tick` ask for.
pub(in crate::game) fn tick(game: &mut Game) {
    if game.functions.library.is_none() {
        return;
    }
    if !std::mem::replace(&mut game.functions.loaded, true) {
        call(game, "#minecraft:load");
    }
    call(game, "#minecraft:tick");
}

/// Runs the functions whose time has come. Each has a budget of its own.
pub(in crate::game) fn run_scheduled(game: &mut Game) {
    while let Some(name) = game.world.next_scheduled() {
        call(game, &name);
    }
}

/// Runs a function or tag for the server itself, at the world spawn. A
/// missing one says nothing.
fn call(game: &mut Game, name: &str) {
    let Ok(functions) = resolve(game, name) else {
        return;
    };
    for function in functions {
        game.enter(Dimension::Overworld);
        let source = Source::new(game, Sender::Console).silenced();
        run::Run::new(game).function(game, source, function);
    }
    game.enter(Dimension::Overworld);
}

/// Takes note of the function an advancement rewards a player with.
pub(in crate::game) fn reward(game: &mut Game, player: usize, name: &str) {
    if let Some(function) = game
        .functions
        .library
        .as_ref()
        .and_then(|library| library.function(name))
    {
        let source = Source::new(game, player.into()).silenced();
        game.functions.rewards.push((source, function));
    }
}

pub(super) fn next_reward(game: &mut Game) -> Option<(Source, u32)> {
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
    while let Some((source, function)) = next_reward(game) {
        run::Run::new(game).function(game, source, function);
    }
    game.enter(home);
}

/// The functions a name stands for: one, or a tag's after a `#`.
fn resolve(game: &Game, name: &str) -> Result<SmallVec<[u32; 1]>, CommandError> {
    let library = game.functions.library.as_deref();
    let (key, id, found) = match name.strip_prefix('#') {
        Some(id) => (
            "arguments.function.tag.unknown",
            id,
            library.and_then(|l| l.tag(id)).map(SmallVec::from_slice),
        ),
        None => (
            "arguments.function.unknown",
            name,
            library
                .and_then(|l| l.function(name))
                .map(|function| SmallVec::from_slice(&[function])),
        ),
    };
    found.ok_or_else(|| CommandError::with_args(key, [id.to_owned().into()], None))
}

/// The functions the command names, at least one.
pub(super) fn named(
    game: &Game,
    context: &Context<'_>,
) -> Result<SmallVec<[u32; 1]>, CommandError> {
    let name = context.word("name");
    let functions = resolve(game, name)?;
    if functions.is_empty() {
        let id = name.trim_start_matches('#').to_owned();
        return Err(CommandError::with_args(
            "commands.function.scheduled.no_functions",
            [id.into()],
            None,
        ));
    }
    Ok(functions)
}

/// What a `/function` calls, and with which arguments.
pub(super) fn called(
    game: &mut Game,
    sender: Sender,
    context: &Context<'_>,
) -> Result<(SmallVec<[u32; 1]>, Option<Compound>), CommandError> {
    let arguments = if context.has_literal("with") {
        Some(stored(game, sender, context)?)
    } else {
        match context.get("arguments") {
            Some(Argument::NbtCompound(arguments)) => Some(arguments.clone()),
            _ => None,
        }
    };
    Ok((named(game, context)?, arguments))
}

fn stored(
    game: &mut Game,
    sender: Sender,
    context: &Context<'_>,
) -> Result<Compound, CommandError> {
    let data = Address::bind(game, sender, context, "source")?
        .load(game)
        .ok_or_else(|| CommandError::new("argument.entity.notfound.entity"))?;
    let Some(Argument::NbtPath(path)) = context.get("path") else {
        return Ok(data);
    };
    match path.only(&Tag::compound(data))?.into_owned() {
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

/// Fills a function's macro lines in and checks them.
pub(super) fn fill(
    game: &Game,
    function: u32,
    arguments: Option<&Compound>,
) -> Result<Option<Filled>, CommandError> {
    let library = game.functions.library.as_ref().expect("it was found there");
    if !library.is_macro(function) {
        return Ok(None);
    }
    let name = || TranslationArg::from(library.name(function).to_owned());
    let fail = |key, args: Vec<TranslationArg>| {
        CommandError::with_args(
            "commands.function.instantiationFailure",
            [name(), Text::translate(key, args).into()],
            None,
        )
    };
    let arguments =
        arguments.ok_or_else(|| fail("commands.function.error.missing_arguments", vec![name()]))?;
    let level = game.shared.config.function_permission_level;
    (0..library.len(function))
        .filter_map(|line| library.line(function, line).strip_prefix('$'))
        .map(|line| {
            let line = macros::expand(line, arguments).map_err(|missing| {
                fail(
                    "commands.function.error.missing_argument",
                    vec![name(), missing.to_owned().into()],
                )
            })?;
            if let Err(reason) = game.commands.dispatcher.check(&line, level) {
                return Err(fail(
                    "commands.function.error.parse",
                    vec![name(), line.into(), reason.into()],
                ));
            }
            Ok(line.into())
        })
        .collect::<Result<Vec<_>, _>>()
        .map(|lines| Some(lines.into()))
}

/// Says which functions are about to run.
pub(super) fn announce(game: &Game, sender: Sender, functions: &[u32]) {
    if matches!(sender, Sender::Branch(source) if source.silent) {
        return;
    }
    let library = game.functions.library.as_ref().expect("it was found there");
    let names: Vec<_> = functions.iter().map(|&f| library.name(f)).collect();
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
pub(super) fn report(game: &mut Game, source: Source, function: u32, value: Option<i32>) {
    if source.silent {
        return;
    }
    let sender = source.enter(game);
    let library = game.functions.library.as_ref().expect("it was found there");
    let name = library.name(function).to_owned();
    let text = Text::translate(
        "commands.function.result",
        [name.into(), value.unwrap_or(0).into()],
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
    let functions = resolve(game, name)?;
    let library = game.functions.library.as_ref().expect("it was found there");
    let (key, id) = match name.strip_prefix('#') {
        Some(id) => ("commands.schedule.created.tag", id),
        None if library.is_macro(functions[0]) => {
            return Err(CommandError::new("commands.schedule.macro"));
        }
        None => ("commands.schedule.created.function", name),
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
fn complete<'a>(ids: impl Iterator<Item = &'a str>, prefix: &str) -> Vec<Suggestion> {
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
mod tests;
