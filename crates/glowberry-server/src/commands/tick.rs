//! `/tick`: the tick rate, a frozen world and sprints.

use super::*;
use crate::game::stats;

pub(super) fn register(commands: &mut Dispatcher) {
    let lit = Builder::literal;
    let time = || Builder::argument("time", CommandArgument::Time { min: 1 });
    let rate = CommandArgument::Float {
        min: Some(1.0),
        max: Some(10_000.0),
    };
    commands.register(
        lit("tick")
            .requires(3)
            .then(lit("query").executes_world(query))
            .then(
                lit("rate").then(
                    Builder::argument("rate", rate)
                        .hints(&(&["20"] as &[_]))
                        .executes_world(set_rate),
                ),
            )
            .then(
                lit("step")
                    .executes_world(step)
                    .then(lit("stop").executes_world(stop_step))
                    .then(time().hints(&(&["1t", "1s"] as &[_])).executes_world(step)),
            )
            .then(
                lit("sprint")
                    .then(lit("stop").executes_world(stop_sprint))
                    .then(
                        time()
                            .hints(&(&["60s", "1d", "3d"] as &[_]))
                            .executes_world(sprint),
                    ),
            )
            .then(lit("unfreeze").executes_world(unfreeze))
            .then(lit("freeze").executes_world(freeze)),
    );
}

/// A number to `places` decimals. Java rounds ties away from zero.
fn decimal(value: f64, places: usize) -> String {
    let scale = 10_f64.powi(places as i32);
    format!("{:.places$}", (value * scale).round() / scale)
}

fn message(key: &'static str) -> Text {
    Text::translate(key, [])
}

fn query(game: &mut Game, source: Sender, ctx: &Context<'_>) -> Result<(), CommandError> {
    let rate = f64::from(game.pace.rate());
    let target = 1000.0 / rate;
    let times = game.tick_times.recent();
    let sprinting = game.pace.sprinting();
    source.reply(
        game,
        message(if sprinting {
            "commands.tick.status.sprinting"
        } else if game.pace.frozen() {
            "commands.tick.status.frozen"
        } else if times.mean > target {
            "commands.tick.status.lagging"
        } else {
            "commands.tick.status.running"
        }),
    );
    let (rate, mean) = (decimal(rate, 1), decimal(times.mean, 1));
    source.reply(
        game,
        if sprinting {
            Text::translate(
                "commands.tick.query.rate.sprinting",
                [rate.into(), mean.into()],
            )
        } else {
            Text::translate(
                "commands.tick.query.rate.running",
                [rate.into(), mean.into(), decimal(target, 1).into()],
            )
        },
    );
    let [p50, p95, p99] = times.percentiles.map(|ms| decimal(ms, 1).into());
    source.reply(
        game,
        Text::translate(
            "commands.tick.query.percentiles",
            [p50, p95, p99, (stats::SAMPLE as i32).into()],
        ),
    );
    ctx.result.set(Some(game.pace.rate() as i32));
    Ok(())
}

fn set_rate(game: &mut Game, source: Sender, ctx: &Context<'_>) -> Result<(), CommandError> {
    let Some(&Argument::Float(rate)) = ctx.get("rate") else {
        unreachable!()
    };
    game.set_tick_rate(rate);
    ctx.result.set(Some(rate as i32));
    feedback(
        game,
        source,
        Text::translate(
            "commands.tick.rate.success",
            [decimal(f64::from(rate), 1).into()],
        ),
    );
    Ok(())
}

fn freeze(game: &mut Game, source: Sender, ctx: &Context<'_>) -> Result<(), CommandError> {
    end_sprint(game, source);
    game.stop_stepping();
    game.set_frozen(true);
    ctx.result.set(Some(1));
    feedback(game, source, message("commands.tick.status.frozen"));
    Ok(())
}

fn unfreeze(game: &mut Game, source: Sender, ctx: &Context<'_>) -> Result<(), CommandError> {
    game.set_frozen(false);
    ctx.result.set(Some(0));
    feedback(game, source, message("commands.tick.status.running"));
    Ok(())
}

fn step(game: &mut Game, source: Sender, ctx: &Context<'_>) -> Result<(), CommandError> {
    let ticks = match ctx.get("time") {
        Some(&Argument::Int(ticks)) => ticks,
        _ => 1,
    };
    if !game.pace.frozen() {
        return Err(CommandError::new("commands.tick.step.fail"));
    }
    game.step_ticks(ticks);
    ctx.result.set(Some(1));
    feedback(
        game,
        source,
        Text::translate("commands.tick.step.success", [ticks.into()]),
    );
    Ok(())
}

fn stop_step(game: &mut Game, source: Sender, ctx: &Context<'_>) -> Result<(), CommandError> {
    if !game.stop_stepping() {
        return Err(CommandError::new("commands.tick.step.stop.fail"));
    }
    ctx.result.set(Some(1));
    feedback(game, source, message("commands.tick.step.stop.success"));
    Ok(())
}

fn sprint(game: &mut Game, source: Sender, ctx: &Context<'_>) -> Result<(), CommandError> {
    let Some(&Argument::Int(ticks)) = ctx.get("time") else {
        unreachable!()
    };
    if game.sprint(ticks) {
        feedback(game, source, message("commands.tick.sprint.stop.success"));
    }
    ctx.result.set(Some(1));
    feedback(game, source, message("commands.tick.status.sprinting"));
    Ok(())
}

fn stop_sprint(game: &mut Game, source: Sender, ctx: &Context<'_>) -> Result<(), CommandError> {
    if !end_sprint(game, source) {
        return Err(CommandError::new("commands.tick.sprint.stop.fail"));
    }
    ctx.result.set(Some(1));
    feedback(game, source, message("commands.tick.sprint.stop.success"));
    Ok(())
}

/// Reports a sprint, if there is one, then freezes the world again if it was
/// frozen before.
fn end_sprint(game: &mut Game, source: Sender) -> bool {
    let Some(report) = game.stop_sprinting() else {
        return false;
    };
    let text = Text::translate(
        "commands.tick.sprint.report",
        [
            report.ticks_per_second.into(),
            decimal(report.millis_per_tick, 2).into(),
        ],
    );
    feedback(game, source, text);
    game.set_frozen(report.refreeze);
    true
}

/// A sprint nobody stopped reports to the operators itself.
pub(in crate::game) fn sprint_over(game: &mut Game) {
    end_sprint(game, Sender::Console);
}

#[cfg(test)]
mod tests;
