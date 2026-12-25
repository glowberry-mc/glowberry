//! Numbers a command works out: `/compute` and `data modify ... compute`.
//! Built to the datapack probe's `compute`, `compute_invalid` and `numbers`
//! recordings.

use super::*;
use crate::game::tables::{Number, Numeric};
use glowberry_nbt::Tag;
use glowberry_protocol::packets::block::BlockPos;

type Outcome<T> = Result<Result<T, Cow<'static, str>>, CommandError>;

pub(super) fn register(commands: &mut Dispatcher) {
    commands.register(sources(compute, true).requires(2));
}

/// `compute` and what it can be worked out for. Only the command of its own
/// scales a float.
pub(super) fn sources(run: NativeExecute, scaled: bool) -> Builder {
    let literal = Builder::literal;
    let kinds = |node: Builder, context: &'static str| {
        let provider = |float| {
            Builder::argument("provider", CommandArgument::Provider { float, context })
                .executes(run)
        };
        let mut float = provider(true);
        if scaled {
            let scale = CommandArgument::Float {
                min: None,
                max: None,
            };
            float = float.then(Builder::argument("scale", scale).executes(run));
        }
        node.then(literal("float").then(float))
            .then(literal("integer").then(provider(false)))
    };
    let entity = CommandArgument::Entity {
        single: true,
        players_only: false,
    };
    literal("compute")
        .then(kinds(
            literal("default"),
            "minecraft:command_compute_default",
        ))
        .then(literal("block").then(kinds(
            Builder::argument("computePos", CommandArgument::BlockPos),
            "minecraft:command_compute_position",
        )))
        .then(literal("entity").then(kinds(
            Builder::argument("computeTarget", entity),
            "minecraft:command_compute_entity",
        )))
}

/// What the numbers are worked out for.
enum Subject {
    None,
    Block(BlockPos),
    Entity(arguments::Target),
}

fn subject(game: &Game, sender: Sender, context: &Context<'_>) -> Result<Subject, CommandError> {
    if let Some(pos) = world::resolve_block_pos(game, sender, context, "computePos") {
        world::check_pos_loaded(game, pos)?;
        return Ok(Subject::Block(pos));
    }
    if context.get("computeTarget").is_none() {
        return Ok(Subject::None);
    }
    let targets = context.selection("computeTarget", game, sender);
    let missing = || CommandError::new("argument.entity.notfound.entity");
    targets
        .first()
        .map(|&target| Subject::Entity(target))
        .ok_or_else(missing)
}

/// `named` says whether an entity that is named is also who it is about.
/// `/compute` keeps to whoever runs it.
fn work_out<T: Numeric>(
    game: &mut Game,
    sender: Sender,
    context: &Context<'_>,
    number: &Number<T>,
    named: bool,
) -> Outcome<T> {
    let subject = subject(game, sender, context)?;
    let origin = sender.origin(game);
    let (own, at) = (origin.actor(), origin.position());
    let target = match subject {
        Subject::Entity(target) => network_id(game, target),
        _ => None,
    };
    let (state, saved) = match subject {
        Subject::Block(pos) => (
            Some(game.world.block(pos)),
            crate::loot::saved_block(&game.world, pos),
        ),
        _ => (None, None),
    };
    let this = target.filter(|_| named).or(own);
    let set = |scene: &mut tables::Scene<'_>| {
        scene.state = state;
        scene.cast.target = target.and_then(|id| scene.cast.find(id));
    };
    definitions::ask(game, this, at, saved.as_ref(), set, |roll| number.get(roll))
}

fn network_id(game: &Game, target: arguments::Target) -> Option<i32> {
    use arguments::Target;
    match target {
        Target::Player(conn) => {
            let player = game.all_players().find(|player| player.conn == conn)?;
            Some(player.entity_id)
        }
        Target::Entity(home, slot) => {
            let mut sets = game.entity_sets();
            let (_, _, pool) = sets.find(|(dimension, ..)| *dimension == home)?;
            Some(pool.identity(slot).0)
        }
    }
}

/// Works out the number `/data` asks for, if it does.
pub(super) fn value(
    game: &mut Game,
    sender: Sender,
    context: &Context<'_>,
) -> Result<Option<Tag>, CommandError> {
    // One that can't be worked out counts as nothing here.
    Ok(match context.get("provider") {
        Some(Argument::IntProvider(given)) => {
            let n = work_out(game, sender, context, given.get(), true)?;
            Some(Tag::Int(n.unwrap_or(0)))
        }
        Some(Argument::FloatProvider(given)) => {
            let n = work_out(game, sender, context, given.get(), true)?;
            Some(Tag::Float(n.unwrap_or(0.)))
        }
        _ => None,
    })
}

fn compute(game: &mut Game, sender: Sender, context: &Context<'_>) -> Result<(), CommandError> {
    let (name, (result, key, mut args)): (_, (_, _, Vec<TranslationArg>)) =
        match context.get("provider") {
            Some(Argument::FloatProvider(given)) => {
                let scale = match context.get("scale") {
                    Some(&Argument::Float(scale)) => scale,
                    _ => 1.0,
                };
                let n = work_out(game, sender, context, given.get(), false)?
                    .map_err(|why| invalid(given.name.as_deref(), why))?;
                let rounded = (n * scale).floor() as i32;
                let shown = if rounded as f32 == n && rounded != i32::MAX {
                    (rounded, "exact", vec![rounded.into()])
                } else {
                    (rounded, "rounded", vec![n.into(), rounded.into()])
                };
                (&given.name, shown)
            }
            Some(Argument::IntProvider(given)) => {
                let n = work_out(game, sender, context, given.get(), false)?
                    .map_err(|why| invalid(given.name.as_deref(), why))?;
                (&given.name, (n, "exact", vec![n.into()]))
            }
            _ => unreachable!(),
        };
    context.result.set(Some(result));
    let named = match name {
        Some(name) => {
            args.insert(0, name.clone().into());
            "named"
        }
        None => "unnamed",
    };
    // Vanilla's language file has these under `command`, so a client shows
    // the key. That is what it is sent.
    let key = format!("commands.compute.result.{named}.{key}");
    feedback(game, sender, Text::translate(key, args));
    Ok(())
}

fn invalid(name: Option<&str>, why: Cow<'static, str>) -> CommandError {
    let why = why.into_owned();
    match name {
        Some(name) => CommandError::with_args(
            "commands.compute.result.named.invalid",
            [name.to_owned().into(), why.into()],
            None,
        ),
        None => CommandError::with_args(
            "commands.compute.result.unnamed.invalid",
            [why.into()],
            None,
        ),
    }
}
