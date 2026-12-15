//! Server administration commands: operators, bans, whitelist, saving,
//! shutdown, seed and difficulty.

use std::net::IpAddr;

use glowberry_anvil::Difficulty;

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
        literal("datapack").requires(2).then(
            literal("list")
                .executes(datapack_list)
                .then(literal("available").executes(datapack_list_available))
                .then(literal("enabled").executes(datapack_list_enabled)),
        ),
    );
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
    let sender = display_name(game.world.board(), &game.players[source]);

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
    let sender = display_name(game.world.board(), &game.players[source]);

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
        .map(|p| (p.conn, display_name(game.world.board(), p)))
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
    #[cfg(not(target_arch = "wasm32"))]
    if let Err(error) = game.shared.config.save_property("white-list", "true") {
        tracing::warn!("{error}");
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
    #[cfg(not(target_arch = "wasm32"))]
    if let Err(error) = game.shared.config.save_property("white-list", "false") {
        tracing::warn!("{error}");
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
    #[cfg(feature = "embedded")]
    crate::host::stop();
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

fn datapack_list(
    game: &mut Game,
    source: usize,
    context: &Context<'_>,
) -> Result<(), CommandError> {
    datapack_list_enabled(game, source, context)?;
    datapack_list_available(game, source, context)
}

fn datapack_list_enabled(
    game: &mut Game,
    source: usize,
    _: &Context<'_>,
) -> Result<(), CommandError> {
    // Vanilla's own pack is baked in and always on, at the bottom.
    let vanilla = pack_link("vanilla", Text::translate("pack.source.builtin", []), true);
    let packs: Vec<Text> = std::iter::once(vanilla)
        .chain(game.world.packs().enabled().map(listed_pack))
        .collect();
    system(
        &game.players[source],
        Text::translate(
            "commands.datapack.list.enabled.success",
            [(packs.len() as i32).into(), comma_list(packs).into()],
        ),
    );
    Ok(())
}

fn datapack_list_available(
    game: &mut Game,
    source: usize,
    _: &Context<'_>,
) -> Result<(), CommandError> {
    let packs: Vec<Text> = game.world.packs().available().map(listed_pack).collect();
    let message = if packs.is_empty() {
        Text::translate("commands.datapack.list.available.none", [])
    } else {
        Text::translate(
            "commands.datapack.list.available.success",
            [(packs.len() as i32).into(), comma_list(packs).into()],
        )
    };
    system(&game.players[source], message);
    Ok(())
}

fn listed_pack(pack: &crate::packs::Listed) -> Text {
    let source = match pack.origin {
        crate::packs::Origin::World => Text::translate("pack.source.world", []),
        // Vanilla has no packs for every world, and so no name for them.
        crate::packs::Origin::Mods => Text::plain("mods"),
    };
    pack_link(&pack.id, source, pack.enabled)
}

/// A pack as vanilla lists one: `[id (source)]`, green when on, and shift
/// click inserts the id as a command argument. Vanilla's hover shows the
/// pack's description, which Glowberry doesn't keep.
fn pack_link(id: &str, source: Text, enabled: bool) -> Text {
    let name = Text::translate(
        "pack.nameAndSource",
        [Text::plain(id.to_owned()).into(), source.into()],
    )
    .color("gray");
    // An id with a slash only parses as an argument in quotes.
    let bare = |c: char| c.is_ascii_alphanumeric() || "_-.+".contains(c);
    let argument = if id.chars().all(bare) {
        id.to_owned()
    } else {
        format!("\"{}\"", id.replace('\\', "\\\\").replace('"', "\\\""))
    };
    Text::translate("chat.square_brackets", [name.into()])
        .color(if enabled { "green" } else { "red" })
        .insertion(argument)
}

fn comma_list(items: Vec<Text>) -> Text {
    let mut list = Text::default();
    for (index, item) in items.into_iter().enumerate() {
        if index > 0 {
            list = list.append(Text::plain(", ").color("gray"));
        }
        list = list.append(item);
    }
    list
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
    #[cfg(not(target_arch = "wasm32"))]
    if let Err(error) = game
        .shared
        .config
        .save_property("difficulty", target.as_str())
    {
        tracing::warn!("{error}");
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

#[cfg(test)]
mod tests {
    use crate::net::play_channel;
    use glowberry_data::{DATA_PACK_VERSION, packets::play::clientbound};
    use glowberry_protocol::{
        Reader,
        nbt::{Limits, read_network_slice},
    };

    use super::*;
    use crate::game::{
        Joining,
        entity_chunks::tests::{TestWorld, open_game},
    };

    /// `/datapack list` answers with vanilla's two messages, naming a pack in
    /// the world's folder as vanilla does.
    #[test]
    fn datapack_list_names_the_worlds_packs() {
        let dir = TestWorld(
            std::env::temp_dir().join(format!("glowberry-datapack-list-{}", Uuid::new_v4())),
        );
        open_game(&dir.0).world.shutdown();
        let mut level = glowberry_anvil::LevelData::read(&dir.0).unwrap().unwrap();
        level.set_data_packs(
            &[
                "vanilla".into(),
                "file/z-last".into(),
                "file/a-first".into(),
            ],
            &["file/off-z".into(), "file/off-a".into()],
        );
        level.write(&dir.0).unwrap();

        let (major, _) = DATA_PACK_VERSION;
        for name in ["a-first", "z-last", "off-a", "off-z"] {
            let pack = dir.0.join("datapacks").join(name);
            std::fs::create_dir_all(&pack).unwrap();
            std::fs::write(
                pack.join("pack.mcmeta"),
                format!(r#"{{"pack": {{"description": "", "min_format": {major}, "max_format": {major}}}}}"#),
            ).unwrap();
        }
        let mut game = open_game(&dir.0);
        let uuid = Uuid::new_v4();
        game.shared.admin.write().unwrap().op(uuid, "Lister".into());
        let (out, mut packets) = play_channel();
        game.join(
            Joining {
                conn: 1,
                ip: std::net::Ipv4Addr::LOCALHOST.into(),
                uuid,
                name: "Lister".into(),
                properties: Vec::new(),
                client: Default::default(),
                out,
            },
            Ok(None),
        );
        while packets.try_recv().is_ok() {}

        execute(&mut game, 0, "datapack list");
        let mut chat = Vec::new();
        while let Ok(packet) = packets.try_recv() {
            let mut reader = Reader::new(&packet);
            if reader.varint().unwrap() == clientbound::SYSTEM_CHAT {
                let mut payload = reader.bytes(reader.remaining()).unwrap();
                chat.push(read_network_slice(&mut payload, Limits::network()).unwrap());
                assert_eq!(payload, [0], "the message is shown in chat");
            }
        }
        assert_eq!(chat.len(), 2);
        for (message, key, colour, ids) in [
            (
                &chat[0],
                "commands.datapack.list.enabled.success",
                "green",
                &["vanilla", "file/z-last", "file/a-first"][..],
            ),
            (
                &chat[1],
                "commands.datapack.list.available.success",
                "red",
                &["file/off-a", "file/off-z"][..],
            ),
        ] {
            let message = message.as_compound().unwrap();
            assert_eq!(message.str("translate"), Some(key));
            let args = message.list("with").unwrap();
            assert_eq!(args.len(), 2);
            assert_eq!(args[0].as_int(), Some(ids.len() as i32));
            let list = args[1].as_compound().unwrap().list("extra").unwrap();
            assert_eq!(list.len(), 2 * ids.len() - 1);
            for (index, id) in ids.iter().enumerate() {
                if index > 0 {
                    assert_eq!(
                        list[2 * index - 1].as_compound().unwrap().str("text"),
                        Some(", ")
                    );
                }
                let link = list[2 * index].as_compound().unwrap();
                assert_eq!(link.str("translate"), Some("chat.square_brackets"));
                assert_eq!(link.str("color"), Some(colour));
                let (insertion, source) = if *id == "vanilla" {
                    (id.to_string(), "pack.source.builtin")
                } else {
                    (format!(r#""{id}""#), "pack.source.world")
                };
                assert_eq!(link.str("insertion"), Some(insertion.as_str()));
                let [name] = link.list("with").unwrap() else {
                    panic!("expected one bracket argument")
                };
                let name = name.as_compound().unwrap();
                assert_eq!(name.str("translate"), Some("pack.nameAndSource"));
                let [displayed_id, displayed_source] = name.list("with").unwrap() else {
                    panic!("expected id and source")
                };
                assert_eq!(displayed_id.as_str(), Some(*id));
                assert_eq!(
                    displayed_source.as_compound().unwrap().str("translate"),
                    Some(source)
                );
            }
        }
        game.world.shutdown();
    }
}
