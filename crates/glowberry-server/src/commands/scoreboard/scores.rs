use super::*;
pub(in crate::game::commands) fn objective(board: &Board, key: &str) -> ResultOf<usize> {
    board
        .objective(key)
        .ok_or_else(|| error("arguments.objective.notFound", key))
}
fn criterion(data: &Compound) -> &str {
    data.str("CriteriaName").unwrap_or("dummy")
}
fn automatic(key: &str) -> bool {
    matches!(key, "health" | "food" | "air" | "armor" | "xp" | "level")
}
fn valid(key: &str) -> bool {
    automatic(key)
        || matches!(
            key,
            "dummy" | "trigger" | "deathCount" | "playerKillCount" | "totalKillCount"
        )
        || key
            .strip_prefix("teamkill.")
            .or_else(|| key.strip_prefix("killedByTeam."))
            .is_some_and(|s| COLOURS.contains(&s))
        || crate::player_data::Statistics::criterion(key).is_some()
}
pub(super) fn scoreboard(game: &mut Game, i: Sender, ctx: &Context<'_>) -> ResultOf<i32> {
    game.flush_scores();
    let mut r = args(ctx);
    match r.token() {
        "objectives" => objectives(game, i, r),
        "players" => players(game, i, r),
        _ => Err(syntax()),
    }
}
fn objectives(game: &mut Game, i: Sender, mut r: Cursor<'_>) -> ResultOf<i32> {
    let action = r.token();
    let key = r.token();
    let b = game.world.board();
    match action {
        "list" if key.is_empty() => {
            list(
                game,
                i,
                "commands.scoreboard.objectives.list",
                b.objectives.iter().map(title),
            );
            return Ok(b.objectives.len() as i32);
        }
        "add" => {
            if b.objective(key).is_some() {
                return Err(CommandError::new(
                    "commands.scoreboard.objectives.add.duplicate",
                ));
            }
            let c = r.token();
            if !valid(c) {
                return Err(error("argument.criteria.invalid", c));
            }
            let display = if r.rest().is_empty() {
                Tag::string(key)
            } else {
                r.component()?
            };
            let mut n = Compound::with_capacity(if c == "health" { 4 } else { 3 })
                .with("Name", key)
                .with("CriteriaName", c)
                .with("DisplayName", display);
            if c == "health" {
                n.insert("RenderType", "hearts");
            }
            reply(
                game,
                i,
                "commands.scoreboard.objectives.add.success",
                [title(&n).into()],
            );
            game.world.board_mut().add_objective(n);
            game.watch_added(c);
        }
        "remove" => {
            r.end()?;
            let id = objective(b, key)?;
            if b.visible(id) {
                game.broadcast(&wire::Objective {
                    name: key,
                    change: None,
                })
            }
            let b = game.world.board_mut();
            let old = b.objectives.remove(id);
            for name in b
                .slots
                .iter()
                .filter(|(_, v)| v.as_str() == Some(key))
                .map(|(s, _)| s.to_owned())
                .collect::<Vec<_>>()
            {
                b.slots.remove(&name);
            }
            b.holders.retain(|_, scores| {
                scores.retain(|s| s.objective != id);
                for s in scores.iter_mut() {
                    if s.objective > id {
                        s.objective -= 1
                    }
                }
                !scores.is_empty()
            });
            game.watch_removed(id);
            reply(
                game,
                i,
                "commands.scoreboard.objectives.remove.success",
                [title(&old).into()],
            );
        }
        "setdisplay" => {
            let slot =
                slot(key).ok_or_else(|| error("argument.scoreboardDisplaySlot.invalid", key))?;
            let name = r.token();
            r.end()?;
            let new = if name.is_empty() {
                None
            } else {
                Some(objective(b, name)?)
            };
            let old = b.slots.str(key).and_then(|s| b.objective(s));
            if old == new {
                return Err(CommandError::new(if new.is_none() {
                    "commands.scoreboard.objectives.display.alreadyEmpty"
                } else {
                    "commands.scoreboard.objectives.display.alreadySet"
                }));
            }
            let known = new.is_some_and(|id| b.visible(id));
            let b = game.world.board_mut();
            if new.is_some() {
                b.slots.insert(key, name);
            } else {
                b.slots.remove(key);
            }
            let b = game.world.board();
            if let Some(id) = old
                && !b.visible(id)
            {
                game.broadcast(&wire::Objective {
                    name: b.name(id),
                    change: None,
                })
            }
            if let Some(id) = new {
                if known {
                    game.broadcast(&wire::Display(slot, name))
                } else {
                    b.initial(id, |body| send(game, body))
                }
                reply(
                    game,
                    i,
                    "commands.scoreboard.objectives.display.set",
                    [key.to_owned().into(), label(&b.objectives[id]).into()],
                )
            } else {
                if old.is_some_and(|id| b.visible(id)) {
                    game.broadcast(&wire::Display(slot, ""))
                }
                reply(
                    game,
                    i,
                    "commands.scoreboard.objectives.display.cleared",
                    [key.to_owned().into()],
                )
            }
        }
        "modify" => {
            let id = objective(b, key)?;
            let (field, value, suffix) = match r.token() {
                "displayname" => ("DisplayName", Some(r.component()?), "displayname"),
                "rendertype" => {
                    let kind = r.token();
                    if !matches!(kind, "integer" | "hearts") {
                        return Err(syntax());
                    }
                    ("RenderType", Some(Tag::string(kind)), "rendertype")
                }
                "displayautoupdate" => {
                    let on = r.boolean()?;
                    (
                        "display_auto_update",
                        Some(Tag::from(on)),
                        if on {
                            "displayAutoUpdate.enable"
                        } else {
                            "displayAutoUpdate.disable"
                        },
                    )
                }
                "numberformat" => {
                    let f = r.format_value()?;
                    let set = f.is_some();
                    (
                        "format",
                        f,
                        if set {
                            "objectiveFormat.set"
                        } else {
                            "objectiveFormat.clear"
                        },
                    )
                }
                _ => return Err(syntax()),
            };
            r.end()?;
            let obj = &mut game.world.board_mut().objectives[id];
            if let Some(value) = value {
                obj.insert(field, value);
            } else {
                obj.remove(field);
            }
            let b = game.world.board();
            if b.visible(id) {
                send(game, b.objective_packet(id, true))
            }
            reply(
                game,
                i,
                format!("commands.scoreboard.objectives.modify.{suffix}"),
                if field == "display_auto_update" {
                    vec![key.to_owned().into(), title(&b.objectives[id]).into()]
                } else {
                    vec![label(&b.objectives[id]).into()]
                },
            )
        }
        _ => return Err(syntax()),
    }
    game.world.board_mut().changed = true;
    Ok(if matches!(action, "add" | "remove") {
        game.world.board().objectives.len() as i32
    } else {
        0
    })
}
pub(in crate::game::commands) fn value_changed(game: &mut Game, name: &str, id: usize) {
    let board = game.world.board();
    if board.objectives[id]
        .bool("display_auto_update")
        .unwrap_or(false)
    {
        let display = game
            .all_players()
            .find(|p| p.name == name)
            .map(|p| display_name(board, p))
            .or_else(|| {
                entity_holder(game, name)
                    .map(|(entities, slot)| entity_display_name(board, entities, slot))
            })
            .map(automatic_name);
        if let Some(display) = display {
            game.world
                .board_mut()
                .score_mut(name, id)
                .extra
                .get_or_insert_default()
                .insert("display", display);
        }
    }
    sync(game, name, id);
}
fn sync(game: &Game, name: &str, id: usize) {
    let b = game.world.board();
    if b.visible(id)
        && let Some(score) = b.score(name, id)
    {
        send(game, b.score_packet(name, score))
    }
}
pub(super) fn trigger(game: &mut Game, i: Sender, ctx: &Context<'_>) -> ResultOf<i32> {
    let name = game.players[i.player()?].name.clone();
    let mut r = args(ctx);
    let key = r.token();
    let b = game.world.board();
    let id = objective(b, key)?;
    if criterion(&b.objectives[id]) != "trigger" {
        return Err(CommandError::new("commands.trigger.failed.invalid"));
    }
    let score = b
        .score(&name, id)
        .filter(|s| s.enabled)
        .ok_or_else(|| CommandError::new("commands.trigger.failed.unprimed"))?;
    let mut values = vec![title(&b.objectives[id]).into()];
    let action = r.token();
    let value = match action {
        "" => score.value.wrapping_add(1),
        "add" | "set" => {
            let n = r.integer(None)?;
            values.push(n.into());
            if action == "set" {
                n
            } else {
                score.value.wrapping_add(n)
            }
        }
        _ => return Err(syntax()),
    };
    let s = game.world.board_mut().score_mut(&name, id);
    s.value = value;
    s.enabled = false;
    value_changed(game, &name, id);
    reply(
        game,
        i,
        format!(
            "commands.trigger.{}.success",
            if action.is_empty() { "simple" } else { action }
        ),
        values,
    );
    Ok(value)
}
fn operation(op: &str, a: i32, b: i32) -> ResultOf<i32> {
    Ok(match op {
        "=" | "><" => b,
        "+=" => a.wrapping_add(b),
        "-=" => a.wrapping_sub(b),
        "*=" => a.wrapping_mul(b),
        "<" => a.min(b),
        ">" => a.max(b),
        "/=" | "%=" if b == 0 => return Err(CommandError::new("arguments.operation.div0")),
        "/=" => a
            .wrapping_div(b)
            .wrapping_sub(i32::from((a ^ b) < 0 && a.wrapping_rem(b) != 0)),
        "%=" => {
            let r = a.wrapping_rem(b);
            if r != 0 && (r ^ b) < 0 { r + b } else { r }
        }
        _ => return Err(CommandError::new("arguments.operation.invalid")),
    })
}
fn players(game: &mut Game, i: Sender, mut r: Cursor<'_>) -> ResultOf<i32> {
    let action = r.token();
    let b = game.world.board();
    if action == "list" && r.rest().is_empty() {
        list(
            game,
            i,
            "commands.scoreboard.players.list",
            b.holders.keys().map(|n| Text::plain(n.to_string())),
        );
        return Ok(b.holders.len() as i32);
    }
    let display = if action == "display" { r.token() } else { "" };
    let names = r.holders(game, i)?;
    let targets = names.len() as i32;
    let single = names.len() == 1;
    let count = if single { "single" } else { "multiple" };
    let who: TranslationArg = if single {
        holder_display(game, &names[0]).into()
    } else {
        (names.len() as i32).into()
    };
    if action == "list" {
        r.end()?;
        if !single {
            return Err(syntax());
        }
        if let Some(scores) = b.holders.get(names[0].as_str()) {
            reply(
                game,
                i,
                "commands.scoreboard.players.list.entity.success",
                [who, (scores.len() as i32).into()],
            );
            for s in scores {
                reply(
                    game,
                    i,
                    "commands.scoreboard.players.list.entity.entry",
                    [title(&b.objectives[s.objective]).into(), s.value.into()],
                )
            }
            return Ok(scores.len() as i32);
        }
        reply(
            game,
            i,
            "commands.scoreboard.players.list.entity.empty",
            [who],
        );
        return Ok(0);
    }
    let key = r.token();
    if action == "reset" {
        r.end()?;
        let id = if key.is_empty() {
            None
        } else {
            Some(objective(b, key)?)
        };
        let mut values = vec![];
        if let Some(id) = id {
            values.push(title(&b.objectives[id]).into())
        }
        values.push(who);
        for name in names {
            let b = game.world.board_mut();
            let Some(entries) = b.holders.get_mut(name.as_str()) else {
                continue;
            };
            let before = entries.len();
            entries.retain(|s| id.is_some_and(|id| id != s.objective));
            if before == entries.len() {
                continue;
            }
            b.changed = true;
            if entries.is_empty() {
                b.holders.remove(name.as_str());
                game.broadcast(&wire::Reset(&name, None))
            } else if id.is_some_and(|id| b.visible(id)) {
                game.broadcast(&wire::Reset(&name, Some(key)))
            }
        }
        reply(
            game,
            i,
            format!(
                "commands.scoreboard.players.reset.{}.{count}",
                if id.is_some() { "specific" } else { "all" }
            ),
            values,
        );
        return Ok(targets);
    }
    let id = objective(b, key)?;
    let obj = &b.objectives[id];
    let label: TranslationArg = title(obj).into();
    let c = criterion(obj);
    if action == "get" && single {
        r.end()?;
        let s = b.score(&names[0], id).ok_or_else(|| {
            CommandError::with_args(
                "commands.scoreboard.players.get.null",
                [key.to_owned().into(), who.clone()],
                None,
            )
        })?;
        reply(
            game,
            i,
            "commands.scoreboard.players.get.success",
            [who, s.value.into(), label],
        );
        return Ok(s.value);
    }
    if automatic(c) && action != "display" {
        return Err(error("arguments.objective.readonly", key));
    }
    let mut values = vec![label.clone(), who.clone()];
    let mut total: i32 = 0;
    let mut suffix = format!("{action}.success");
    match action {
        "display" => {
            total = targets;
            let (field, kind, value) = match display {
                "name" => (
                    "display",
                    "name",
                    if r.rest().is_empty() {
                        None
                    } else {
                        Some(r.component()?)
                    },
                ),
                "numberformat" => ("format", "numberFormat", r.format_value()?),
                _ => return Err(syntax()),
            };
            values = vec![who, label];
            if field == "display"
                && let Some(tag) = &value
            {
                values.insert(0, Text::from_nbt(tag.clone()).into())
            }
            suffix = format!(
                "display.{kind}.{}.success",
                if value.is_some() { "set" } else { "clear" }
            );
            for name in names {
                let s = game.world.board_mut().score_mut(&name, id);
                if let Some(tag) = &value {
                    s.extra.get_or_insert_default().insert(field, tag.clone());
                } else if let Some(extra) = &mut s.extra {
                    extra.remove(field);
                }
                sync(game, &name, id)
            }
        }
        "enable" => {
            r.end()?;
            if c != "trigger" {
                return Err(CommandError::new(
                    "commands.scoreboard.players.enable.invalid",
                ));
            }
            for name in names {
                let s = game.world.board_mut().score_mut(&name, id);
                if !s.enabled {
                    s.enabled = true;
                    total += 1;
                    sync(game, &name, id)
                }
            }
            if total == 0 {
                return Err(CommandError::new(
                    "commands.scoreboard.players.enable.failed",
                ));
            }
        }
        "operation" => {
            let op = r.token();
            if !matches!(
                op,
                "=" | "+=" | "-=" | "*=" | "/=" | "%=" | "<" | ">" | "><"
            ) {
                return Err(CommandError::new("arguments.operation.invalid"));
            }
            let sources = r.holders(game, i)?;
            let other = objective(b, r.token())?;
            r.end()?;
            for name in names {
                for source in &sources {
                    let b = game.world.board_mut();
                    let a = b.score_mut(&name, id).value;
                    let v = b.score_mut(source, other).value;
                    let result = operation(op, a, v)?;
                    b.score_mut(&name, id).value = result;
                    if op == "><" {
                        b.score_mut(source, other).value = a;
                        value_changed(game, source, other)
                    }
                }
                value_changed(game, &name, id);
                let value = game.world.board().score(&name, id).unwrap().value;
                total = total.wrapping_add(value);
                if single {
                    values.push(value.into())
                }
            }
        }
        "set" | "add" | "remove" => {
            let amount = r.integer((action != "set").then_some(0))?;
            if action != "set" {
                values.insert(0, amount.into())
            }
            for name in names {
                let score = game.world.board_mut().score_mut(&name, id);
                score.value = match action {
                    "add" => score.value.wrapping_add(amount),
                    "remove" => score.value.wrapping_sub(amount),
                    _ => amount,
                };
                total = total.wrapping_add(score.value);
                if single {
                    values.push(score.value.into())
                }
                value_changed(game, &name, id)
            }
            if !single && action == "set" {
                values.push(amount.into())
            }
        }
        _ => return Err(syntax()),
    }
    reply(
        game,
        i,
        format!("commands.scoreboard.players.{suffix}.{count}"),
        values,
    );
    Ok(total)
}
