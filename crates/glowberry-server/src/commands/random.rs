//! `/random`: draws from the world's random numbers, or from one of the named
//! sequences loot and trades share.

use glowberry_terrain::random::Rng as _;

use super::*;
use crate::world::sequences;

pub(super) fn register(commands: &mut Dispatcher) {
    let lit = Builder::literal;
    let arg = Builder::argument;
    let draw = |name| {
        lit(name).then(
            arg("range", CommandArgument::IntRange)
                .executes_world(draw)
                .then(
                    arg("sequence", CommandArgument::ResourceId)
                        .requires(2)
                        .suggests(suggest)
                        .executes_world(draw),
                ),
        )
    };
    let seeded = |target: Builder| {
        let flag = |name| arg(name, CommandArgument::Bool).executes_world(reset);
        let seed = CommandArgument::Integer {
            min: None,
            max: None,
        };
        target.executes_world(reset).then(
            arg("seed", seed)
                .executes_world(reset)
                .then(flag("includeWorldSeed").then(flag("includeSequenceId"))),
        )
    };
    commands.register(lit("random").then(draw("value")).then(draw("roll")).then(
        lit("reset").requires(2).then(seeded(lit("*"))).then(seeded(
            arg("sequence", CommandArgument::ResourceId).suggests(suggest),
        )),
    ));
}

fn suggest(game: &Game, _: usize, prefix: &str) -> Vec<Suggestion> {
    functions::complete(game.world.sequences(), prefix)
}

fn draw(game: &mut Game, source: Sender, ctx: &Context<'_>) -> Result<(), CommandError> {
    let Some(Argument::Range(range)) = ctx.get("range") else {
        unreachable!()
    };
    let (min, max) = (*range.start(), *range.end());
    let size = i64::from(max) - i64::from(min) + 1;
    if size < 2 {
        return Err(CommandError::new("commands.random.error.range_too_small"));
    }
    let size = i32::try_from(size)
        .map_err(|_| CommandError::new("commands.random.error.range_too_large"))?;
    let drawn = if let Some(Argument::String(id)) = ctx.get("sequence") {
        let id = arguments::normalise_id(id);
        let mut random = game.world.sequence(&id);
        let drawn = random.next_int_below(size);
        game.world.store_sequence(&id, random);
        drawn
    } else {
        game.world.block_random.next_int_below(size)
    };
    let value = min + drawn;
    ctx.result.set(Some(value));
    if ctx.has_literal("roll") {
        let text = &Text::translate(
            "commands.random.roll",
            [
                source.name(game).into(),
                value.into(),
                min.into(),
                max.into(),
            ],
        );
        log_message(text);
        game.broadcast(&play::SystemChat {
            text,
            overlay: false,
        });
    } else {
        source.reply(
            game,
            Text::translate("commands.random.sample.success", [value.into()]),
        );
    }
    Ok(())
}

fn reset(game: &mut Game, source: Sender, ctx: &Context<'_>) -> Result<(), CommandError> {
    let flag = |name| !matches!(ctx.get(name), Some(Argument::Bool(false)));
    let start = match ctx.get("seed") {
        Some(&Argument::Int(salt)) => Some(sequences::Start {
            salt,
            world_seed: flag("includeWorldSeed"),
            sequence_id: flag("includeSequenceId"),
        }),
        _ => None,
    };
    let text = if let Some(Argument::String(id)) = ctx.get("sequence") {
        let id = arguments::normalise_id(id);
        game.world.reset_sequence(&id, start);
        ctx.result.set(Some(1));
        Text::translate("commands.random.reset.success", [id.into_owned().into()])
    } else {
        let count = game.world.reset_sequences(start.unwrap_or_default()) as i32;
        ctx.result.set(Some(count));
        Text::translate("commands.random.reset.all.success", [count.into()])
    };
    source.reply(game, text);
    Ok(())
}
