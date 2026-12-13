//! The team options relevant to combat, and live player passengers.
use super::vanilla::{ENTITY, PLAYERS, select};
use super::*;
use crate::game::effects::Living;

pub(super) fn register(commands: &mut Dispatcher) {
    let literal = Builder::literal;
    let entity = |name, kind| Builder::argument(name, kind).suggests(suggest_entities);
    let team = || Builder::argument("team", CommandArgument::Word);
    commands.register(
        literal("team")
            .requires(2)
            .then(literal("add").then(team().executes(change_team)))
            .then(literal("remove").then(team().executes(change_team)))
            .then(
                literal("join").then(
                    team()
                        .executes(change_team)
                        .then(entity("members", PLAYERS).executes(change_team)),
                ),
            )
            .then(literal("leave").then(entity("members", PLAYERS).executes(change_team)))
            .then(literal("modify").then(
                team().then(
                    literal("friendlyFire").then(
                        Builder::argument("value", CommandArgument::Bool).executes(change_team),
                    ),
                ),
            )),
    );
    commands.register(
        literal("ride").requires(2).then(
            entity(
                "target",
                CommandArgument::Entity {
                    single: true,
                    players_only: true,
                },
            )
            .then(literal("mount").then(entity("vehicle", ENTITY).executes(ride)))
            .then(literal("dismount").executes(ride)),
        ),
    );
}

fn change_team(game: &mut Game, source: usize, context: &Context<'_>) -> Result<(), CommandError> {
    let name = match context.get("team") {
        Some(Argument::String(name)) => name.as_ref(),
        _ => "",
    };
    let id = game.teams.iter().position(|team| team.name == name);
    let label = Text::plain(name.to_owned());
    let message = if context.has_literal("add") {
        if id.is_some() {
            return Err(CommandError::new("commands.team.add.duplicate"));
        }
        game.teams.push(crate::game::combat::Team {
            name: name.to_owned(),
            friendly_fire: true,
        });
        Text::translate("commands.team.add.success", [label.into()])
    } else if context.has_literal("leave") {
        let members = select(game, source, context, "members")?;
        for &index in &members {
            game.players[index].combat.team = None;
        }
        if let [index] = members[..] {
            Text::translate(
                "commands.team.leave.success.single",
                [display_name(&game.players[index]).into()],
            )
        } else {
            Text::translate(
                "commands.team.leave.success.multiple",
                [(members.len() as i32).into()],
            )
        }
    } else {
        let id = id.ok_or_else(|| {
            CommandError::with_args("team.notFound", [Text::plain(name.to_owned()).into()], None)
        })?;
        if context.has_literal("remove") {
            game.teams.swap_remove(id);
            let last = game.teams.len();
            for player in game.all_players_mut() {
                if player.combat.team == Some(id) {
                    player.combat.team = None;
                } else if player.combat.team == Some(last) {
                    player.combat.team = Some(id);
                }
            }
            Text::translate("commands.team.remove.success", [label.into()])
        } else if let Some(&Argument::Bool(value)) = context.get("value") {
            let team = &mut game.teams[id];
            if team.friendly_fire == value {
                return Err(CommandError::new(if value {
                    "commands.team.option.friendlyfire.alreadyEnabled"
                } else {
                    "commands.team.option.friendlyfire.alreadyDisabled"
                }));
            }
            team.friendly_fire = value;
            Text::translate(
                if value {
                    "commands.team.option.friendlyfire.enabled"
                } else {
                    "commands.team.option.friendlyfire.disabled"
                },
                [label.into()],
            )
        } else {
            let members = select(game, source, context, "members")?;
            for &index in &members {
                game.players[index].combat.team = Some(id);
            }
            if let [index] = members[..] {
                Text::translate(
                    "commands.team.join.success.single",
                    [display_name(&game.players[index]).into(), label.into()],
                )
            } else {
                Text::translate(
                    "commands.team.join.success.multiple",
                    [(members.len() as i32).into(), label.into()],
                )
            }
        }
    };
    feedback(game, source, message);
    Ok(())
}

fn ride(game: &mut Game, source: usize, context: &Context<'_>) -> Result<(), CommandError> {
    let index = select(game, source, context, "target")?[0];
    let rider = display_name(&game.players[index]);
    let (key, slot) = if let Some(Argument::Entity(selector, _)) = context.get("vehicle") {
        let slot = match selector.select_living(game, source).first() {
            Some(&Living::Mob(slot)) => slot,
            Some(Living::Player(_)) => {
                return Err(CommandError::new(
                    "commands.ride.mount.failure.cant_ride_players",
                ));
            }
            None => return Err(CommandError::new("argument.entity.notfound.entity")),
        };
        if !game.mount(index, slot) {
            return Err(CommandError::with_args(
                "commands.ride.mount.failure.generic",
                [
                    rider.into(),
                    entity_display_name(&game.entities, slot).into(),
                ],
                None,
            ));
        }
        ("commands.ride.mount.success", slot)
    } else {
        let Some(slot) = game.dismount(index) else {
            return Err(CommandError::with_args(
                "commands.ride.not_riding",
                [rider.into()],
                None,
            ));
        };
        ("commands.ride.dismount.success", slot)
    };
    feedback(
        game,
        source,
        Text::translate(
            key,
            [
                rider.into(),
                entity_display_name(&game.entities, slot).into(),
            ],
        ),
    );
    Ok(())
}
