//! Server administration commands: operators, bans, whitelist, saving,
//! shutdown, seed and difficulty.

use std::net::IpAddr;

use patinamc_anvil::Difficulty;

use super::*;
use crate::net::offline_uuid;

pub(super) fn register(commands: &mut Dispatcher) {
    let literal = Builder::literal;
    let argument = Builder::argument;

    commands.register(
        literal("op").requires(3).then(
            argument("targets", CommandArgument::GameProfile)
                .suggests(suggest_non_ops)
                .executes(op),
        ),
    );
    commands.register(
        literal("deop").requires(3).then(
            argument("targets", CommandArgument::GameProfile)
                .suggests(suggest_ops)
                .executes(deop),
        ),
    );
    commands.register(
        literal("ban").requires(3).then(
            argument("targets", CommandArgument::GameProfile)
                .executes(ban)
                .then(argument("reason", CommandArgument::Message).executes(ban)),
        ),
    );
    commands.register(
        literal("ban-ip").requires(3).then(
            argument("target", CommandArgument::Word)
                .executes(ban_ip)
                .then(argument("reason", CommandArgument::Message).executes(ban_ip)),
        ),
    );
    commands.register(
        literal("pardon").requires(3).then(
            argument("targets", CommandArgument::GameProfile)
                .suggests(suggest_banned_players)
                .executes(pardon),
        ),
    );
    commands.register(
        literal("pardon-ip").requires(3).then(
            argument("target", CommandArgument::Word)
                .suggests(suggest_banned_ips)
                .executes(pardon_ip),
        ),
    );
    commands.register(
        literal("banlist")
            .requires(3)
            .executes(banlist_all)
            .then(literal("ips").executes(banlist_ips))
            .then(literal("players").executes(banlist_players)),
    );
    commands.register(
        literal("whitelist")
            .requires(3)
            .then(literal("on").executes(whitelist_on))
            .then(literal("off").executes(whitelist_off))
            .then(literal("list").executes(whitelist_list))
            .then(literal("reload").executes(whitelist_reload))
            .then(
                literal("add").then(
                    argument("targets", CommandArgument::GameProfile)
                        .suggests(suggest_non_whitelisted)
                        .executes(whitelist_add),
                ),
            )
            .then(
                literal("remove").then(
                    argument("targets", CommandArgument::GameProfile)
                        .suggests(suggest_whitelisted)
                        .executes(whitelist_remove),
                ),
            ),
    );

    commands.register(literal("stop").requires(4).executes(stop));
    commands.register(
        literal("save-all")
            .requires(4)
            .executes(save_all)
            .then(literal("flush").executes(save_all_flush)),
    );
    commands.register(literal("save-on").requires(4).executes(save_on));
    commands.register(literal("save-off").requires(4).executes(save_off));

    commands.register(literal("seed").requires(2).executes(seed));
    commands.register(
        literal("difficulty")
            .requires(2)
            .executes(difficulty_query)
            .then(literal("peaceful").executes(difficulty_peaceful))
            .then(literal("easy").executes(difficulty_easy))
            .then(literal("normal").executes(difficulty_normal))
            .then(literal("hard").executes(difficulty_hard)),
    );
}

/// Resolves a `game_profile` argument to one or more `(uuid, name)` pairs.
fn resolve_profiles(
    game: &Game,
    source: usize,
    context: &Context<'_>,
) -> Result<Vec<(Uuid, String)>, CommandError> {
    let Some(Argument::GameProfile(target)) = context.get("targets") else {
        unreachable!()
    };
    match target {
        GameProfileTarget::Selector(selector) => {
            let indices = selector.select(game, source);
            if indices.is_empty() {
                return Err(CommandError::new("argument.entity.notfound.player"));
            }
            Ok(indices
                .into_iter()
                .map(|i| (game.players[i].uuid, game.players[i].name.clone()))
                .collect())
        }
        GameProfileTarget::Name(name) => {
            if let Some(player) = game
                .players
                .iter()
                .find(|p| p.name.eq_ignore_ascii_case(name))
            {
                return Ok(vec![(player.uuid, player.name.clone())]);
            }
            if let Some(known) = game
                .shared
                .admin
                .read()
                .expect("admin lock poisoned")
                .find_known_profile(name)
            {
                return Ok(vec![known]);
            }
            Ok(vec![(offline_uuid(name), name.clone())])
        }
    }
}

fn suggest_matching(names: impl IntoIterator<Item = String>, prefix: &str) -> Vec<Suggestion> {
    let prefix = prefix.to_ascii_lowercase();
    names
        .into_iter()
        .filter(|name| name.to_ascii_lowercase().starts_with(&prefix))
        .map(|name| suggestion(&name))
        .collect()
}

fn suggest_non_ops(game: &Game, _: usize, prefix: &str) -> Vec<Suggestion> {
    let admin = game.shared.admin.read().expect("admin lock poisoned");
    suggest_matching(
        game.players
            .iter()
            .filter(|p| !admin.is_operator(p.uuid))
            .map(|p| p.name.clone()),
        prefix,
    )
}

fn suggest_ops(game: &Game, _: usize, prefix: &str) -> Vec<Suggestion> {
    let names = game
        .shared
        .admin
        .read()
        .expect("admin lock poisoned")
        .op_names();
    suggest_matching(names, prefix)
}

fn suggest_banned_players(game: &Game, _: usize, prefix: &str) -> Vec<Suggestion> {
    let names: Vec<_> = game
        .shared
        .admin
        .write()
        .expect("admin lock poisoned")
        .banned_players()
        .into_iter()
        .map(|e| e.name)
        .collect();
    suggest_matching(names, prefix)
}

fn suggest_banned_ips(game: &Game, _: usize, prefix: &str) -> Vec<Suggestion> {
    let ips: Vec<_> = game
        .shared
        .admin
        .write()
        .expect("admin lock poisoned")
        .banned_ips()
        .into_iter()
        .map(|e| e.ip)
        .collect();
    suggest_matching(ips, prefix)
}

fn suggest_whitelisted(game: &Game, _: usize, prefix: &str) -> Vec<Suggestion> {
    let names = game
        .shared
        .admin
        .read()
        .expect("admin lock poisoned")
        .whitelist_names();
    suggest_matching(names, prefix)
}

fn suggest_non_whitelisted(game: &Game, _: usize, prefix: &str) -> Vec<Suggestion> {
    let listed = game
        .shared
        .admin
        .read()
        .expect("admin lock poisoned")
        .whitelist_names();
    suggest_matching(
        game.players
            .iter()
            .filter(|p| !listed.iter().any(|n| n.eq_ignore_ascii_case(&p.name)))
            .map(|p| p.name.clone()),
        prefix,
    )
}

fn op(game: &mut Game, source: usize, context: &Context<'_>) -> Result<(), CommandError> {
    let targets = resolve_profiles(game, source, context)?;
    let mut changed = Vec::new();
    {
        let mut admin = game.shared.admin.write().expect("admin lock poisoned");
        for (uuid, name) in targets {
            if admin.op(uuid, name.clone()) {
                changed.push((uuid, name));
            }
        }
    }
    if changed.is_empty() {
        return Err(CommandError::new("commands.op.failed"));
    }
    for (uuid, name) in changed {
        if let Some(player) = game.players.iter().find(|p| p.uuid == uuid) {
            game.commands.send_tree(&game.shared, player);
        }
        feedback(
            game,
            source,
            Text::translate("commands.op.success", [name.into()]),
        );
    }
    Ok(())
}

fn deop(game: &mut Game, source: usize, context: &Context<'_>) -> Result<(), CommandError> {
    let targets = resolve_profiles(game, source, context)?;
    let mut changed = Vec::new();
    {
        let mut admin = game.shared.admin.write().expect("admin lock poisoned");
        for (uuid, name) in targets {
            if admin.deop(uuid) {
                changed.push((uuid, name));
            }
        }
    }
    if changed.is_empty() {
        return Err(CommandError::new("commands.deop.failed"));
    }
    for (uuid, name) in changed {
        if let Some(player) = game.players.iter().find(|p| p.uuid == uuid) {
            game.commands.send_tree(&game.shared, player);
        }
        feedback(
            game,
            source,
            Text::translate("commands.deop.success", [name.into()]),
        );
    }
    Ok(())
}

fn ban(game: &mut Game, source: usize, context: &Context<'_>) -> Result<(), CommandError> {
    let targets = resolve_profiles(game, source, context)?;
    let reason = context.get("reason").map(|arg| match arg {
        Argument::Message(msg) => msg.raw.to_owned(),
        _ => unreachable!(),
    });
    let source_conn = game.players[source].conn;
    let source_name = game.players[source].name.clone();
    let sender = display_name(&game.players[source]);

    let mut banned = Vec::new();
    {
        let mut admin = game.shared.admin.write().expect("admin lock poisoned");
        for (uuid, name) in targets {
            if let Some(entry) = admin.ban_player(uuid, name, source_name.clone(), reason.clone()) {
                banned.push(entry);
            }
        }
    }
    if banned.is_empty() {
        return Err(CommandError::new("commands.ban.failed"));
    }
    let disconnect = Text::translate("multiplayer.disconnect.banned", []);
    for entry in banned {
        let message = Text::translate(
            "commands.ban.success",
            [entry.name.into(), entry.reason.into()],
        );
        send_feedback(game, source_conn, &sender, message);
        if let Some(conn) = game
            .players
            .iter()
            .find(|p| p.uuid == entry.uuid)
            .map(|p| p.conn)
        {
            if let Some(player) = game.players.iter().find(|p| p.conn == conn) {
                player.send(&play::Disconnect(&disconnect));
            }
            game.leave(conn, None);
        }
    }
    Ok(())
}

fn ban_ip(game: &mut Game, source: usize, context: &Context<'_>) -> Result<(), CommandError> {
    let Some(Argument::String(raw)) = context.get("target") else {
        unreachable!()
    };
    let ip = if let Ok(addr) = raw.parse::<IpAddr>() {
        addr.to_string()
    } else if let Some(player) = game
        .players
        .iter()
        .find(|p| p.name.eq_ignore_ascii_case(raw))
    {
        player.ip.to_string()
    } else {
        return Err(CommandError::new("commands.banip.invalid"));
    };

    let reason = context.get("reason").map(|arg| match arg {
        Argument::Message(msg) => msg.raw.to_owned(),
        _ => unreachable!(),
    });
    let source_conn = game.players[source].conn;
    let source_name = game.players[source].name.clone();
    let sender = display_name(&game.players[source]);

    let entry = game
        .shared
        .admin
        .write()
        .expect("admin lock poisoned")
        .ban_ip(ip.clone(), source_name, reason)
        .ok_or_else(|| CommandError::new("commands.banip.failed"))?;

    send_feedback(
        game,
        source_conn,
        &sender,
        Text::translate(
            "commands.banip.success",
            [entry.ip.clone().into(), entry.reason.into()],
        ),
    );

    let affected: Vec<(ConnId, Text)> = game
        .players
        .iter()
        .filter(|p| p.ip.to_string() == entry.ip)
        .map(|p| (p.conn, display_name(p)))
        .collect();
    if !affected.is_empty() {
        let names = list_text(affected.iter().map(|(_, name)| name.clone()));
        send_feedback(
            game,
            source_conn,
            &sender,
            Text::translate(
                "commands.banip.info",
                [(affected.len() as i32).into(), names.into()],
            ),
        );
        let disconnect = Text::translate("multiplayer.disconnect.ip_banned", []);
        for (conn, _) in affected {
            if let Some(player) = game.players.iter().find(|p| p.conn == conn) {
                player.send(&play::Disconnect(&disconnect));
            }
            game.leave(conn, None);
        }
    }
    Ok(())
}

fn pardon(game: &mut Game, source: usize, context: &Context<'_>) -> Result<(), CommandError> {
    let targets = resolve_profiles(game, source, context)?;
    let mut pardoned = Vec::new();
    {
        let mut admin = game.shared.admin.write().expect("admin lock poisoned");
        for (uuid, name) in targets {
            if admin.pardon_player(uuid) {
                pardoned.push(name);
            }
        }
    }
    if pardoned.is_empty() {
        return Err(CommandError::new("commands.pardon.failed"));
    }
    for name in pardoned {
        feedback(
            game,
            source,
            Text::translate("commands.pardon.success", [name.into()]),
        );
    }
    Ok(())
}

fn pardon_ip(game: &mut Game, source: usize, context: &Context<'_>) -> Result<(), CommandError> {
    let Some(Argument::String(raw)) = context.get("target") else {
        unreachable!()
    };
    let ip = raw
        .parse::<IpAddr>()
        .map_err(|_| CommandError::new("commands.pardonip.invalid"))?
        .to_string();
    let removed = game
        .shared
        .admin
        .write()
        .expect("admin lock poisoned")
        .pardon_ip(&ip);
    if !removed {
        return Err(CommandError::new("commands.pardonip.failed"));
    }
    feedback(
        game,
        source,
        Text::translate("commands.pardonip.success", [ip.into()]),
    );
    Ok(())
}

fn banlist_all(game: &mut Game, source: usize, _: &Context<'_>) -> Result<(), CommandError> {
    show_banlist(game, source, true, true);
    Ok(())
}

fn banlist_ips(game: &mut Game, source: usize, _: &Context<'_>) -> Result<(), CommandError> {
    show_banlist(game, source, false, true);
    Ok(())
}

fn banlist_players(game: &mut Game, source: usize, _: &Context<'_>) -> Result<(), CommandError> {
    show_banlist(game, source, true, false);
    Ok(())
}

fn show_banlist(game: &Game, source: usize, include_players: bool, include_ips: bool) {
    let mut rows = Vec::new();
    {
        let mut admin = game.shared.admin.write().expect("admin lock poisoned");
        if include_players {
            for entry in admin.banned_players() {
                rows.push((entry.name, entry.source, entry.reason));
            }
        }
        if include_ips {
            for entry in admin.banned_ips() {
                rows.push((entry.ip, entry.source, entry.reason));
            }
        }
    }
    let player = &game.players[source];
    if rows.is_empty() {
        system(player, Text::translate("commands.banlist.none", []));
        return;
    }
    system(
        player,
        Text::translate("commands.banlist.list", [(rows.len() as i32).into()]),
    );
    for (target, by, reason) in rows {
        system(
            player,
            Text::translate(
                "commands.banlist.entry",
                [target.into(), by.into(), reason.into()],
            ),
        );
    }
}

fn whitelist_on(game: &mut Game, source: usize, _: &Context<'_>) -> Result<(), CommandError> {
    let changed = game
        .shared
        .admin
        .write()
        .expect("admin lock poisoned")
        .set_whitelist_enabled(true);
    if !changed {
        return Err(CommandError::new("commands.whitelist.alreadyOn"));
    }
    feedback(
        game,
        source,
        Text::translate("commands.whitelist.enabled", []),
    );
    Ok(())
}

fn whitelist_off(game: &mut Game, source: usize, _: &Context<'_>) -> Result<(), CommandError> {
    let changed = game
        .shared
        .admin
        .write()
        .expect("admin lock poisoned")
        .set_whitelist_enabled(false);
    if !changed {
        return Err(CommandError::new("commands.whitelist.alreadyOff"));
    }
    feedback(
        game,
        source,
        Text::translate("commands.whitelist.disabled", []),
    );
    Ok(())
}

fn whitelist_add(
    game: &mut Game,
    source: usize,
    context: &Context<'_>,
) -> Result<(), CommandError> {
    let targets = resolve_profiles(game, source, context)?;
    let mut added = Vec::new();
    {
        let mut admin = game.shared.admin.write().expect("admin lock poisoned");
        for (uuid, name) in targets {
            if admin.whitelist_add(uuid, name.clone()) {
                added.push(name);
            }
        }
    }
    if added.is_empty() {
        return Err(CommandError::new("commands.whitelist.add.failed"));
    }
    for name in added {
        feedback(
            game,
            source,
            Text::translate("commands.whitelist.add.success", [name.into()]),
        );
    }
    Ok(())
}

fn whitelist_remove(
    game: &mut Game,
    source: usize,
    context: &Context<'_>,
) -> Result<(), CommandError> {
    let targets = resolve_profiles(game, source, context)?;
    let mut removed = Vec::new();
    {
        let mut admin = game.shared.admin.write().expect("admin lock poisoned");
        for (uuid, name) in targets {
            if admin.whitelist_remove(uuid) {
                removed.push(name);
            }
        }
    }
    if removed.is_empty() {
        return Err(CommandError::new("commands.whitelist.remove.failed"));
    }
    for name in removed {
        feedback(
            game,
            source,
            Text::translate("commands.whitelist.remove.success", [name.into()]),
        );
    }
    Ok(())
}

fn whitelist_list(game: &mut Game, source: usize, _: &Context<'_>) -> Result<(), CommandError> {
    let names = game
        .shared
        .admin
        .read()
        .expect("admin lock poisoned")
        .whitelist_names();
    let player = &game.players[source];
    if names.is_empty() {
        system(player, Text::translate("commands.whitelist.none", []));
    } else {
        system(
            player,
            Text::translate(
                "commands.whitelist.list",
                [(names.len() as i32).into(), names.join(", ").into()],
            ),
        );
    }
    Ok(())
}

fn whitelist_reload(game: &mut Game, source: usize, _: &Context<'_>) -> Result<(), CommandError> {
    game.shared
        .admin
        .write()
        .expect("admin lock poisoned")
        .reload_whitelist();
    feedback(
        game,
        source,
        Text::translate("commands.whitelist.reloaded", []),
    );
    Ok(())
}

fn stop(game: &mut Game, source: usize, _: &Context<'_>) -> Result<(), CommandError> {
    feedback(game, source, Text::translate("commands.stop.stopping", []));
    let reason = Text::translate("multiplayer.disconnect.server_shutdown", []);
    let conns: Vec<ConnId> = game.players.iter().map(|p| p.conn).collect();
    for conn in conns {
        if let Some(player) = game.players.iter().find(|p| p.conn == conn) {
            player.send(&play::Disconnect(&reason));
        }
        game.leave(conn, None);
    }
    game.shared.shutdown.notify_one();
    Ok(())
}

fn save_all(game: &mut Game, source: usize, _: &Context<'_>) -> Result<(), CommandError> {
    system(
        &game.players[source],
        Text::translate("commands.save.saving", []),
    );
    game.save();
    feedback(game, source, Text::translate("commands.save.success", []));
    Ok(())
}

/// `save-all flush` answers once the save is on disk, where a plain
/// `save-all` answers as soon as the save has begun.
fn save_all_flush(game: &mut Game, source: usize, _: &Context<'_>) -> Result<(), CommandError> {
    system(
        &game.players[source],
        Text::translate("commands.save.saving", []),
    );
    game.save_and_flush();
    feedback(game, source, Text::translate("commands.save.success", []));
    Ok(())
}

fn save_on(game: &mut Game, source: usize, _: &Context<'_>) -> Result<(), CommandError> {
    if game.autosave {
        return Err(CommandError::new("commands.save.alreadyOn"));
    }
    game.autosave = true;
    feedback(game, source, Text::translate("commands.save.enabled", []));
    Ok(())
}

fn save_off(game: &mut Game, source: usize, _: &Context<'_>) -> Result<(), CommandError> {
    if !game.autosave {
        return Err(CommandError::new("commands.save.alreadyOff"));
    }
    game.autosave = false;
    feedback(game, source, Text::translate("commands.save.disabled", []));
    Ok(())
}

fn seed(game: &mut Game, source: usize, _: &Context<'_>) -> Result<(), CommandError> {
    let value = game.world.seed().to_string();
    let copyable = Text::plain(value.clone())
        .color("green")
        .copy_to_clipboard(value.clone())
        .hover_text(Text::translate("chat.copy.click", []))
        .insertion(value);
    let bracketed = Text::plain("[").append(copyable).append(Text::plain("]"));
    system(
        &game.players[source],
        Text::translate("commands.seed.success", [bracketed.into()]),
    );
    Ok(())
}

fn difficulty_query(game: &mut Game, source: usize, _: &Context<'_>) -> Result<(), CommandError> {
    let current = game.world.difficulty();
    system(
        &game.players[source],
        Text::translate(
            "commands.difficulty.query",
            [Text::translate(current.translation_key(), []).into()],
        ),
    );
    Ok(())
}

fn difficulty_peaceful(
    game: &mut Game,
    source: usize,
    _: &Context<'_>,
) -> Result<(), CommandError> {
    set_difficulty(game, source, Difficulty::Peaceful)
}

fn difficulty_easy(game: &mut Game, source: usize, _: &Context<'_>) -> Result<(), CommandError> {
    set_difficulty(game, source, Difficulty::Easy)
}

fn difficulty_normal(game: &mut Game, source: usize, _: &Context<'_>) -> Result<(), CommandError> {
    set_difficulty(game, source, Difficulty::Normal)
}

fn difficulty_hard(game: &mut Game, source: usize, _: &Context<'_>) -> Result<(), CommandError> {
    set_difficulty(game, source, Difficulty::Hard)
}

fn set_difficulty(game: &mut Game, source: usize, target: Difficulty) -> Result<(), CommandError> {
    if game.world.difficulty() == target {
        return Err(CommandError::with_args(
            "commands.difficulty.failure",
            [target.as_str().to_owned().into()],
            None,
        ));
    }
    game.world.set_difficulty(target);
    game.difficulty_changed();
    game.broadcast(&play::ChangeDifficulty {
        difficulty: target as u8,
        locked: game.world.difficulty_locked(),
    });
    feedback(
        game,
        source,
        Text::translate(
            "commands.difficulty.success",
            [Text::translate(target.translation_key(), []).into()],
        ),
    );
    Ok(())
}
