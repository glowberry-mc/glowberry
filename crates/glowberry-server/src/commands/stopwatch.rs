//! `/stopwatch`: named timers that follow the real clock, whatever the tick
//! rate.

use super::*;

pub(super) fn register(commands: &mut Dispatcher) {
    let lit = Builder::literal;
    let id = || Builder::argument("id", CommandArgument::ResourceId);
    commands.register(
        lit("stopwatch")
            .requires(2)
            .then(lit("create").then(id().executes(create)))
            .then(
                lit("query").then(
                    id().suggests(suggest)
                        .executes(query)
                        .then(Builder::argument("scale", CommandArgument::Double).executes(query)),
                ),
            )
            .then(lit("restart").then(id().suggests(suggest).executes(restart)))
            .then(lit("remove").then(id().suggests(suggest).executes(remove))),
    );
}

pub(super) fn suggest(game: &Game, _: usize, prefix: &str) -> Vec<Suggestion> {
    functions::complete(game.world.stopwatches().ids(), prefix)
}

fn missing(id: &str) -> CommandError {
    CommandError::with_args(
        "commands.stopwatch.does_not_exist",
        [id.to_owned().into()],
        None,
    )
}

/// The full id, which the command tree has already checked.
fn id<'a>(ctx: &'a Context<'_>) -> Cow<'a, str> {
    arguments::normalise_id(ctx.word("id"))
}

fn create(game: &mut Game, source: Sender, ctx: &Context<'_>) -> Result<(), CommandError> {
    let id = id(ctx);
    if !game.world.stopwatches_mut().create(&id) {
        return Err(CommandError::with_args(
            "commands.stopwatch.already_exists",
            [id.into_owned().into()],
            None,
        ));
    }
    done(game, source, "commands.stopwatch.create.success", &id);
    Ok(())
}

fn restart(game: &mut Game, source: Sender, ctx: &Context<'_>) -> Result<(), CommandError> {
    let id = id(ctx);
    if !game.world.stopwatches_mut().restart(&id) {
        return Err(missing(&id));
    }
    done(game, source, "commands.stopwatch.restart.success", &id);
    Ok(())
}

fn remove(game: &mut Game, source: Sender, ctx: &Context<'_>) -> Result<(), CommandError> {
    let id = id(ctx);
    if !game.world.stopwatches_mut().remove(&id) {
        return Err(missing(&id));
    }
    done(game, source, "commands.stopwatch.remove.success", &id);
    Ok(())
}

fn done(game: &Game, source: Sender, key: &'static str, id: &str) {
    feedback(game, source, Text::translate(key, [id.to_owned().into()]));
}

fn seconds(game: &Game, id: &str) -> Result<f64, CommandError> {
    let elapsed = game.world.stopwatches().elapsed(id);
    Ok(elapsed.ok_or_else(|| missing(id))? as f64 / 1000.0)
}

fn query(game: &mut Game, source: Sender, ctx: &Context<'_>) -> Result<(), CommandError> {
    let id = id(ctx);
    let seconds = seconds(game, &id)?;
    let scale = match ctx.get("scale") {
        Some(&Argument::Double(scale)) => scale,
        _ => 1.0,
    };
    ctx.result.set(Some((seconds * scale) as i32));
    feedback(
        game,
        source,
        Text::translate(
            "commands.stopwatch.query",
            [id.into_owned().into(), seconds.into()],
        ),
    );
    Ok(())
}

/// Whether the stopwatch of `execute if stopwatch` reads within its range.
pub(super) fn within(game: &Game, ctx: &Context<'_>) -> Result<bool, CommandError> {
    let seconds = seconds(game, &id(ctx))?;
    let Some(Argument::DoubleRange(min, max)) = ctx.get("range") else {
        unreachable!()
    };
    Ok(min.is_none_or(|min| seconds >= min) && max.is_none_or(|max| seconds <= max))
}
