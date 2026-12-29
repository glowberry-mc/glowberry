use super::*;

pub(super) fn register(commands: &mut Dispatcher) {
    let literal = Builder::literal;
    let targets = |single| {
        Builder::argument(
            "targets",
            CommandArgument::Entity {
                single,
                players_only: true,
            },
        )
        .suggests(suggest_entities)
    };
    let units = |node: Builder| {
        node.then(literal("points").executes(run))
            .then(literal("levels").executes(run))
    };
    let change = |name, min| {
        literal(name).then(targets(false).then(units(
            Builder::argument("amount", CommandArgument::Integer { min, max: None }).executes(run),
        )))
    };
    let root = commands.register(
        literal("experience")
            .requires(2)
            .then(change("add", None))
            .then(change("set", Some(0)))
            .then(literal("query").then(units(targets(true)))),
    );
    commands.register(literal("xp").requires(2).redirect(root));
}

fn run(game: &mut Game, source: Sender, context: &Context<'_>) -> Result<i32, CommandError> {
    let Some(Argument::Entity(selector, _)) = context.get("targets") else {
        unreachable!()
    };
    let targets = selector.select_players(game, source);
    if targets.is_empty() {
        return Err(CommandError::new("argument.entity.notfound.player"));
    }
    let levels = context.has_literal("levels");
    let unit = if levels { "levels" } else { "points" };
    let Some(Argument::Int(amount)) = context.get("amount") else {
        let player = game.all_players().find(|p| p.conn == targets[0]).unwrap();
        let value = if levels {
            player.experience.level
        } else {
            player.experience.points()
        };
        if matches!(source, Sender::Console) || game.world.game_rules().send_command_feedback() {
            source.reply(
                game,
                Text::translate(
                    format!("commands.experience.query.{unit}"),
                    [
                        display_name(game.world.board(), player).into(),
                        value.into(),
                    ],
                ),
            );
        }
        return Ok(value);
    };
    let set = context.has_literal("set");
    let mut changed = false;
    let name = (targets.len() == 1).then(|| {
        display_name(
            game.world.board(),
            game.all_players().find(|p| p.conn == targets[0]).unwrap(),
        )
    });
    for player in game.all_players_mut().filter(|p| targets.contains(&p.conn)) {
        let xp = &mut player.experience;
        match (set, levels) {
            (true, true) => xp.level = *amount,
            (true, false) => {
                if !xp.set_points(*amount) {
                    continue;
                }
            }
            (false, true) => xp.add_levels(*amount),
            (false, false) => xp.add(*amount),
        }
        changed = true;
        player.sync_experience();
    }
    if !changed {
        return Err(CommandError::new("commands.experience.set.points.invalid"));
    }
    let action = if set { "set" } else { "add" };
    let (suffix, target): (_, TranslationArg) = match name {
        Some(name) => ("single", name.into()),
        None => ("multiple", (targets.len() as i32).into()),
    };
    feedback(
        game,
        source,
        Text::translate(
            format!("commands.experience.{action}.{unit}.success.{suffix}"),
            [(*amount).into(), target],
        ),
    );
    Ok(targets.len() as i32)
}
