use super::*;
use crate::world::border::{LIMIT, MAX_SIZE};

pub(super) fn register(commands: &mut Dispatcher) {
    let lit = Builder::literal;
    let arg = Builder::argument;
    let time = CommandArgument::Time { min: 0 };
    let resize = |name| {
        lit(name).then(
            arg(
                "distance",
                CommandArgument::BoundedDouble {
                    min: -MAX_SIZE,
                    max: MAX_SIZE,
                },
            )
            .executes_world(size)
            .then(arg("time", time).executes_world(size)),
        )
    };
    let nonnegative = CommandArgument::Float {
        min: Some(0.),
        max: None,
    };
    commands.register(
        lit("worldborder")
            .requires(2)
            .then(resize("add"))
            .then(resize("set"))
            .then(lit("center").then(arg("pos", CommandArgument::Vec2).executes_world(center)))
            .then(
                lit("damage")
                    .then(
                        lit("amount")
                            .then(arg("damagePerBlock", nonnegative).executes_world(damage)),
                    )
                    .then(lit("buffer").then(arg("distance", nonnegative).executes_world(damage))),
            )
            .then(lit("get").executes_world(get))
            .then(
                lit("warning")
                    .then(
                        lit("distance").then(
                            arg(
                                "distance",
                                CommandArgument::Integer {
                                    min: Some(0),
                                    max: None,
                                },
                            )
                            .executes_world(warning),
                        ),
                    )
                    .then(lit("time").then(arg("time", time).executes_world(warning))),
            ),
    );
}

fn get(game: &mut Game, source: Sender, ctx: &Context<'_>) -> Result<(), CommandError> {
    let size = game.world.border().packet.size.round() as i32;
    ctx.result.set(Some(size));
    source.reply(
        game,
        Text::translate("commands.worldborder.get", [size.to_string().into()]),
    );
    Ok(())
}

fn size(game: &mut Game, source: Sender, ctx: &Context<'_>) -> Result<(), CommandError> {
    let Some(&Argument::Double(distance)) = ctx.get("distance") else {
        unreachable!()
    };
    let mut border = game.world.border();
    let p = &mut border.packet;
    let add = ctx.has_literal("add");
    let target = if add { p.size + distance } else { distance };
    if target == p.size {
        return Err(CommandError::new(
            "commands.worldborder.set.failed.nochange",
        ));
    }
    if target < 1. {
        return Err(CommandError::new("commands.worldborder.set.failed.small"));
    }
    if target > MAX_SIZE {
        return Err(CommandError::with_args(
            "commands.worldborder.set.failed.big",
            [format!("{MAX_SIZE:E}").into()],
            None,
        ));
    }
    p.ticks = match ctx.get("time") {
        Some(&Argument::Int(t)) => i64::from(t).saturating_add(if add { p.ticks } else { 0 }),
        _ => 0,
    };
    p.target = target;
    ctx.result.set(Some((target - p.size) as i32));
    // Java rounds ties away from zero when formatting a decimal.
    let width = format!("{:.1}", (target * 10.).round() / 10.);
    let message = if p.ticks > 0 {
        game.broadcast_in(
            game.dimension(),
            &play::SetBorderLerpSize(p.size, target, p.ticks),
        );
        let key = if target > p.size {
            "commands.worldborder.set.grow"
        } else {
            "commands.worldborder.set.shrink"
        };
        Text::translate(
            key,
            [width.into(), format!("{:.2}", p.ticks as f64 / 20.).into()],
        )
    } else {
        p.size = target;
        game.broadcast_in(game.dimension(), &play::SetBorderSize(target));
        Text::translate("commands.worldborder.set.immediate", [width.into()])
    };
    game.world.set_border(border);
    feedback(game, source, message);
    Ok(())
}

fn center(game: &mut Game, source: Sender, ctx: &Context<'_>) -> Result<(), CommandError> {
    let Some(&Argument::Horizontal(pos)) = ctx.get("pos") else {
        unreachable!()
    };
    let mut border = game.world.border();
    let center = pos
        .horizontal(source.origin(game).position())
        .map(|v| f64::from(v as f32));
    if center == border.packet.center {
        return Err(CommandError::new("commands.worldborder.center.failed"));
    }
    if center.iter().any(|n| n.abs() > f64::from(LIMIT)) {
        return Err(CommandError::with_args(
            "commands.worldborder.set.failed.far",
            [format!("{:E}", f64::from(LIMIT)).into()],
            None,
        ));
    }
    border.packet.center = center;
    game.world.set_border(border);
    game.broadcast_in(game.dimension(), &play::SetBorderCenter(center));
    ctx.result.set(Some(0));
    feedback(
        game,
        source,
        Text::translate(
            "commands.worldborder.center.success",
            center.map(|v| format!("{:.2}", (v * 100.).round() / 100.).into()),
        ),
    );
    Ok(())
}

fn damage(game: &mut Game, source: Sender, ctx: &Context<'_>) -> Result<(), CommandError> {
    let mut border = game.world.border();
    let (name, field, failed, success) = if ctx.has_literal("amount") {
        (
            "damagePerBlock",
            &mut border.damage,
            "commands.worldborder.damage.amount.failed",
            "commands.worldborder.damage.amount.success",
        )
    } else {
        (
            "distance",
            &mut border.buffer,
            "commands.worldborder.damage.buffer.failed",
            "commands.worldborder.damage.buffer.success",
        )
    };
    let Some(&Argument::Float(n)) = ctx.get(name) else {
        unreachable!()
    };
    if *field == f64::from(n) {
        return Err(CommandError::new(failed));
    }
    *field = f64::from(n);
    game.world.set_border(border);
    ctx.result.set(Some(n as i32));
    feedback(
        game,
        source,
        Text::translate(
            success,
            [format!("{:.2}", (f64::from(n) * 100.).round() / 100.).into()],
        ),
    );
    Ok(())
}

fn warning(game: &mut Game, source: Sender, ctx: &Context<'_>) -> Result<(), CommandError> {
    let mut border = game.world.border();
    let p = &mut border.packet;
    let (result, message) = match ctx.get("time") {
        Some(&Argument::Int(t)) => {
            if p.warning_time == t {
                return Err(CommandError::new(
                    "commands.worldborder.warning.time.failed",
                ));
            }
            p.warning_time = t;
            game.broadcast_in(game.dimension(), &play::SetBorderWarningDelay(t));
            (
                t,
                Text::translate(
                    "commands.worldborder.warning.time.success",
                    [format!("{:.2}", f64::from(t) / 20.).into()],
                ),
            )
        }
        _ => {
            let Some(&Argument::Int(d)) = ctx.get("distance") else {
                unreachable!()
            };
            if p.warning_blocks == d {
                return Err(CommandError::new(
                    "commands.worldborder.warning.distance.failed",
                ));
            }
            p.warning_blocks = d;
            game.broadcast_in(game.dimension(), &play::SetBorderWarningDistance(d));
            (
                d,
                Text::translate("commands.worldborder.warning.distance.success", [d.into()]),
            )
        }
    };
    game.world.set_border(border);
    ctx.result.set(Some(result));
    feedback(game, source, message);
    Ok(())
}

#[cfg(test)]
mod tests;
