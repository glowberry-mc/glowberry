use super::*;
use wire::TeamChange;
pub(super) fn message(game: &mut Game, i: Sender, ctx: &Context<'_>) -> ResultOf<i32> {
    let Some(Argument::Message(message)) = ctx.get("message") else {
        unreachable!()
    };
    let player = i
        .player()
        .map_err(|_| CommandError::new("permissions.requires.entity"))?;
    let team = game
        .world
        .board()
        .team(&game.players[player].name)
        .ok_or_else(|| CommandError::new("commands.teammsg.failed.noteam"))?;
    let players: Vec<_> = game
        .all_players()
        .filter(|p| game.world.board().in_team(&p.name, team))
        .map(|p| p.conn)
        .collect();
    let count = players.len() as i32;
    game.deliver(
        player,
        message.raw,
        message.decorated(game, i),
        vanilla::chat_type("minecraft:team_msg_command_incoming"),
        Some((
            players,
            vanilla::chat_type("minecraft:team_msg_command_outgoing"),
        )),
        Some(title(&team.data)),
    );
    Ok(count)
}
fn leave(game: &mut Game, name: &str) -> bool {
    let board = game.world.board_mut();
    if let Some(id) = board.membership.remove(name) {
        let team = &board.teams[id];
        let body = encode(&wire::Team(team.name(), TeamChange::Leave(&[name])));
        board.changed = true;
        send(game, body);
        true
    } else {
        false
    }
}
fn members(game: &Game, names: &[String]) -> (&'static str, TranslationArg) {
    if names.len() == 1 {
        ("single", holder_display(game, &names[0]).into())
    } else {
        ("multiple", (names.len() as i32).into())
    }
}
pub(super) fn team(game: &mut Game, i: Sender, ctx: &Context<'_>) -> ResultOf<i32> {
    let action = ctx.subcommand(1);
    if action == "leave" {
        let mut names = ctx.holders(game, i, "members")?;
        names.retain(|name| leave(game, name));
        let (count, value) = members(game, &names);
        reply(
            game,
            i,
            format!("commands.team.leave.success.{count}"),
            [value],
        );
        return Ok(names.len() as i32);
    }
    let b = game.world.board();
    if action == "list" && ctx.get("team").is_none() {
        list(
            game,
            i,
            "commands.team.list.teams",
            b.teams.iter().map(|t| title(&t.data)),
        );
        return Ok(b.teams.len() as i32);
    }
    let key = ctx.word("team");
    let id = b.teams.iter().position(|t| t.name() == key);
    if action == "add" {
        if id.is_some() {
            return Err(CommandError::new("commands.team.add.duplicate"));
        }
        let display = ctx
            .component("displayName")
            .unwrap_or_else(|| Tag::string(key));
        let team = Team {
            data: Compound::new()
                .with("Name", key)
                .with("DisplayName", display),
        };
        send(game, team.packet(Some(&[])));
        send(game, team.packet(None));
        reply(
            game,
            i,
            "commands.team.add.success",
            [title(&team.data).into()],
        );
        let b = game.world.board_mut();
        b.changed = true;
        b.teams.push(team);
        return Ok(b.teams.len() as i32);
    }
    let id = id.ok_or_else(|| error("team.notFound", key))?;
    let team = &b.teams[id];
    let label = title(&team.data);
    let result = match action {
        "list" => {
            let members: Vec<_> = b.members(id).collect();
            if members.is_empty() {
                reply(game, i, "commands.team.list.members.empty", [label.into()])
            } else {
                reply(
                    game,
                    i,
                    "commands.team.list.members.success",
                    [
                        label.into(),
                        (members.len() as i32).into(),
                        list_text(
                            members
                                .iter()
                                .map(|m| Text::plain(m.to_string()).color("green")),
                        )
                        .into(),
                    ],
                )
            }
            return Ok(members.len() as i32);
        }
        "remove" => {
            let board = game.world.board_mut();
            board.teams.remove(id);
            board.membership.retain(|_, team| {
                if *team == id {
                    return false;
                }
                if *team > id {
                    *team -= 1
                }
                true
            });
            game.broadcast(&wire::Team(key, TeamChange::Remove));
            reply(game, i, "commands.team.remove.success", [label.into()]);
            game.world.board().teams.len() as i32
        }
        "empty" => {
            let names: Vec<_> = b.members(id).map(str::to_owned).collect();
            if names.is_empty() {
                return Err(CommandError::new("commands.team.empty.unchanged"));
            }
            game.world
                .board_mut()
                .membership
                .retain(|_, team| *team != id);
            for name in &names {
                game.broadcast(&wire::Team(key, TeamChange::Leave(&[name])))
            }
            reply(
                game,
                i,
                "commands.team.empty.success",
                [(names.len() as i32).into(), label.into()],
            );
            names.len() as i32
        }
        "join" => {
            let names = if ctx.get("members").is_none() {
                vec![game.players[i.player()?].name.clone()]
            } else {
                ctx.holders(game, i, "members")?
            };
            for name in &names {
                leave(game, name);
                game.world
                    .board_mut()
                    .membership
                    .insert(name.as_str().into(), id);
                game.broadcast(&wire::Team(key, TeamChange::Join(&[name])))
            }
            let (count, value) = members(game, &names);
            reply(
                game,
                i,
                format!("commands.team.join.success.{count}"),
                [value, label.into()],
            );
            names.len() as i32
        }
        "modify" => {
            let option = ctx.subcommand(2);
            let (field, value, suffix) = match option {
                "displayName" => (
                    "DisplayName",
                    ctx.component(option).ok_or_else(syntax)?,
                    "name.success",
                ),
                "prefix" => (
                    "MemberNamePrefix",
                    ctx.component(option).ok_or_else(syntax)?,
                    "prefix.success",
                ),
                "suffix" => (
                    "MemberNameSuffix",
                    ctx.component(option).ok_or_else(syntax)?,
                    "suffix.success",
                ),
                "friendlyFire" | "seeFriendlyInvisibles" => {
                    let on = ctx.boolean("allowed");
                    let fire = option == "friendlyFire";
                    let field = if fire {
                        "AllowFriendlyFire"
                    } else {
                        "SeeFriendlyInvisibles"
                    };
                    if team.data.bool(field).unwrap_or(true) == on {
                        return Err(CommandError::new(match (fire, on) {
                            (true, true) => "commands.team.option.friendlyfire.alreadyEnabled",
                            (true, false) => "commands.team.option.friendlyfire.alreadyDisabled",
                            (false, true) => {
                                "commands.team.option.seeFriendlyInvisibles.alreadyEnabled"
                            }
                            _ => "commands.team.option.seeFriendlyInvisibles.alreadyDisabled",
                        }));
                    }
                    (
                        field,
                        Tag::from(on),
                        match (fire, on) {
                            (true, true) => "friendlyfire.enabled",
                            (true, false) => "friendlyfire.disabled",
                            (false, true) => "seeFriendlyInvisibles.enabled",
                            _ => "seeFriendlyInvisibles.disabled",
                        },
                    )
                }
                _ => {
                    let v = if ctx.get("value").is_some() {
                        ctx.word("value")
                    } else {
                        ctx.subcommand(3)
                    };
                    let (field, suffix) = match option {
                        "color" if COLOURS.contains(&v) => ("TeamColor", "color.success"),
                        "color" if v == "reset" => ("TeamColor", "color.clear.success"),
                        "nametagVisibility" if VISIBILITY.contains(&v) => {
                            ("NameTagVisibility", "nametagVisibility.success")
                        }
                        "deathMessageVisibility" if VISIBILITY.contains(&v) => {
                            ("DeathMessageVisibility", "deathMessageVisibility.success")
                        }
                        "collisionRule" if COLLISION.contains(&v) => {
                            ("CollisionRule", "collisionRule.success")
                        }
                        _ => return Err(syntax()),
                    };
                    let default = if field == "TeamColor" {
                        "reset"
                    } else {
                        "always"
                    };
                    if team.data.str(field).unwrap_or(default) == v {
                        return Err(CommandError::new(match field {
                            "TeamColor" => "commands.team.option.color.unchanged",
                            "NameTagVisibility" => {
                                "commands.team.option.nametagVisibility.unchanged"
                            }
                            "DeathMessageVisibility" => {
                                "commands.team.option.deathMessageVisibility.unchanged"
                            }
                            _ => "commands.team.option.collisionRule.unchanged",
                        }));
                    }
                    (field, Tag::string(v), suffix)
                }
            };
            if field == "DisplayName" && team.data.get(field) == Some(&value) {
                return Err(CommandError::new("commands.team.option.name.unchanged"));
            }
            let mut values = vec![label.into()];
            if matches!(option, "prefix" | "suffix") {
                values[0] = Text::from_nbt(value.clone()).into()
            } else if let Some(v) = value.as_str() {
                match field {
                    "CollisionRule" => {
                        values.push(Text::translate(format!("team.collision.{v}"), []).into())
                    }
                    "NameTagVisibility" | "DeathMessageVisibility" => {
                        values.push(Text::translate(format!("team.visibility.{v}"), []).into())
                    }
                    "TeamColor" if v != "reset" => values.push(v.to_owned().into()),
                    _ => (),
                }
            }
            let team = &mut game.world.board_mut().teams[id];
            if field == "TeamColor" && value.as_str() == Some("reset") {
                team.data.remove(field);
            } else {
                team.data.insert(field, value);
            }
            if field == "TeamColor" {
                values[0] = title(&team.data).into();
            }
            let body = team.packet(None);
            send(game, body);
            reply(game, i, format!("commands.team.option.{suffix}"), values);
            i32::from(matches!(option, "prefix" | "suffix"))
        }
        _ => return Err(syntax()),
    };
    game.world.board_mut().changed = true;
    Ok(result)
}
