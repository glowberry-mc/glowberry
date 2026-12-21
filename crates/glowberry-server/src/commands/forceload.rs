use super::*;
use crate::world::chunk::ChunkPos;

/// The most chunks one command may change.
const LIMIT: i64 = 256;
/// The first block coordinate outside the world.
const EDGE: i32 = 30_000_000;

pub(super) fn register(commands: &mut Dispatcher) {
    let lit = Builder::literal;
    let column = |name| Builder::argument(name, CommandArgument::ColumnPos);
    let area = |name| {
        lit(name).then(
            column("from")
                .executes_world(change)
                .then(column("to").executes_world(change)),
        )
    };
    commands.register(
        lit("forceload")
            .requires(2)
            .then(area("add"))
            .then(area("remove").then(lit("all").executes_world(clear)))
            .then(
                lit("query")
                    .executes_world(list)
                    .then(column("pos").executes_world(query)),
            ),
    );
}

fn column(game: &Game, source: Sender, ctx: &Context<'_>, name: &str) -> Option<[i32; 2]> {
    let Some(&Argument::Column(pos)) = ctx.get(name) else {
        return None;
    };
    // Columns ignore how far up or down the source looks.
    let (origin, yaw, _) = source.location(game, ctx);
    let pos = pos.block_pos(origin, yaw, 0.);
    Some([pos.x, pos.z])
}

fn show(ChunkPos { x, z }: ChunkPos) -> TranslationArg {
    format!("[{x}, {z}]").into()
}

fn chunk([x, z]: [i32; 2]) -> ChunkPos {
    ChunkPos {
        x: x >> 4,
        z: z >> 4,
    }
}

fn change(game: &mut Game, source: Sender, ctx: &Context<'_>) -> Result<(), CommandError> {
    let from = column(game, source, ctx, "from").expect("a corner");
    let to = column(game, source, ctx, "to").unwrap_or(from);
    if [from, to]
        .as_flattened()
        .iter()
        .any(|n| !(-EDGE..EDGE).contains(n))
    {
        return Err(CommandError::new("argument.pos.outofworld"));
    }
    let low = chunk([from[0].min(to[0]), from[1].min(to[1])]);
    let high = chunk([from[0].max(to[0]), from[1].max(to[1])]);
    let count = i64::from(high.x - low.x + 1) * i64::from(high.z - low.z + 1);
    if count > LIMIT {
        return Err(CommandError::with_args(
            "commands.forceload.toobig",
            [(LIMIT as i32).into(), count.into()],
            None,
        ));
    }
    let add = ctx.has_literal("add");
    let mut first = None;
    let mut changed = 0;
    for x in low.x..=high.x {
        for z in low.z..=high.z {
            let pos = ChunkPos { x, z };
            if game.world.forced.set(pos, add) {
                first.get_or_insert(pos);
                changed += 1;
            }
        }
    }
    let Some(first) = first else {
        return Err(CommandError::new(if add {
            "commands.forceload.added.failure"
        } else {
            "commands.forceload.removed.failure"
        }));
    };
    ctx.result.set(Some(changed));
    let dimension = game.dimension().id().into();
    let message = if changed == 1 {
        let key = if add {
            "commands.forceload.added.single"
        } else {
            "commands.forceload.removed.single"
        };
        Text::translate(key, [show(first), dimension])
    } else {
        let key = if add {
            "commands.forceload.added.multiple"
        } else {
            "commands.forceload.removed.multiple"
        };
        Text::translate(key, [changed.into(), dimension, show(low), show(high)])
    };
    feedback(game, source, message);
    Ok(())
}

fn clear(game: &mut Game, source: Sender, ctx: &Context<'_>) -> Result<(), CommandError> {
    game.world.forced.clear();
    ctx.result.set(Some(0));
    let dimension = game.dimension().id();
    feedback(
        game,
        source,
        Text::translate("commands.forceload.removed.all", [dimension.into()]),
    );
    Ok(())
}

fn query(game: &mut Game, source: Sender, ctx: &Context<'_>) -> Result<(), CommandError> {
    let pos = chunk(column(game, source, ctx, "pos").expect("a position"));
    let args = [show(pos), game.dimension().id().into()];
    if !game.world.forced.contains(pos) {
        return Err(CommandError::with_args(
            "commands.forceload.query.failure",
            args,
            None,
        ));
    }
    source.reply(
        game,
        Text::translate("commands.forceload.query.success", args),
    );
    Ok(())
}

fn list(game: &mut Game, source: Sender, ctx: &Context<'_>) -> Result<(), CommandError> {
    let chunks = game.world.forced.chunks();
    let dimension = game.dimension().id();
    ctx.result.set(Some(chunks.len() as i32));
    let message = match chunks {
        [] => Text::default().color("red").append(Text::translate(
            "commands.forceload.added.none",
            [dimension.into()],
        )),
        &[pos] => Text::translate(
            "commands.forceload.list.single",
            [dimension.into(), show(pos)],
        ),
        chunks => {
            let names: Vec<_> = chunks
                .iter()
                .map(|pos| format!("[{}, {}]", pos.x, pos.z))
                .collect();
            Text::translate(
                "commands.forceload.list.multiple",
                [
                    (chunks.len() as i32).into(),
                    dimension.into(),
                    names.join(", ").into(),
                ],
            )
        }
    };
    source.reply(game, message);
    Ok(())
}
