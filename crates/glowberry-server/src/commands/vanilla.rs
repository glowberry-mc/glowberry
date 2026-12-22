use glowberry_data::{SoundEventId, SyncedRegistry};
use glowberry_protocol::packets::block::Sound;

use super::*;
use glowberry_protocol::packets::config::Visibility;

pub(super) const ENTITY: CommandArgument = CommandArgument::Entity {
    single: true,
    players_only: false,
};
pub(super) const ENTITIES: CommandArgument = CommandArgument::Entity {
    single: false,
    players_only: false,
};
const PLAYERS: CommandArgument = CommandArgument::Entity {
    single: false,
    players_only: true,
};

pub(super) fn register(commands: &mut Dispatcher, has_feature: &dyn Fn(&str) -> bool) {
    let literal = Builder::literal;
    let argument = Builder::argument;
    let entity = |name, kind| argument(name, kind).suggests(suggest_entities);

    commands
        .register(literal("me").then(argument("action", CommandArgument::Message).executes(emote)));
    commands.register(
        literal("help")
            .executes(help)
            .then(argument("command", CommandArgument::GreedyString).executes(help)),
    );
    commands.register(
        literal("kick").requires(3).then(
            entity("targets", PLAYERS)
                .executes(kick)
                .then(argument("reason", CommandArgument::Message).executes(kick)),
        ),
    );
    commands.register(
        literal("list")
            .executes(list)
            .then(literal("uuids").executes(list_uuids)),
    );
    let msg_node = commands.register(
        literal("msg").then(
            entity("targets", PLAYERS)
                .then(argument("message", CommandArgument::Message).executes(message)),
        ),
    );
    commands.register(literal("tell").redirect(msg_node));
    commands.register(literal("w").redirect(msg_node));
    commands.register(
        literal("say")
            .requires(2)
            .then(argument("message", CommandArgument::Message).executes(say)),
    );

    let teleport_node = commands.register(
        literal("teleport")
            .requires(2)
            .then(
                argument("location", CommandArgument::Vec3 { auto_center: true })
                    .executes(teleport),
            )
            .then(entity("destination", ENTITY).executes(teleport))
            .then(
                entity("targets", ENTITIES)
                    .then(
                        argument("location", CommandArgument::Vec3 { auto_center: true })
                            .executes(teleport)
                            .then(
                                argument("rotation", CommandArgument::Rotation).executes(teleport),
                            )
                            .then(
                                literal("facing")
                                    .then(
                                        literal("entity").then(
                                            entity("facingEntity", ENTITY).executes(teleport).then(
                                                argument(
                                                    "facingAnchor",
                                                    CommandArgument::EntityAnchor,
                                                )
                                                .executes(teleport),
                                            ),
                                        ),
                                    )
                                    .then(
                                        argument(
                                            "facingLocation",
                                            CommandArgument::Vec3 { auto_center: true },
                                        )
                                        .executes(teleport),
                                    ),
                            ),
                    )
                    .then(entity("destination", ENTITY).executes(teleport)),
            ),
    );
    commands.register(literal("tp").requires(2).redirect(teleport_node));
    chain::register(commands);
    functions::register(commands);
    tags::register(commands);
    scoreboard::register(commands);
    admin::register(commands);
    world::register(commands, has_feature);
    border::register(commands);
    forceload::register(commands);
    locate::register(commands);
    spread::register(commands);
    data::register(commands);
    summon::register(commands);
    effects::register(commands);
    feedback::register(commands);
    advancement::register(commands);
    recipe::register(commands);
    experience::register(commands);
    commands.register(
        literal("defaultgamemode")
            .requires(2)
            .then(argument("gamemode", CommandArgument::GameMode).executes(default_gamemode)),
    );
    commands.register(
        literal("gamemode").requires(2).then(
            argument("gamemode", CommandArgument::GameMode)
                .executes(gamemode)
                .then(entity("target", PLAYERS).executes(gamemode)),
        ),
    );
    commands.register(
        literal("kill")
            .requires(2)
            .executes(kill)
            .then(entity("targets", ENTITIES).executes(kill)),
    );
    commands.register(
        literal("give").requires(2).then(
            entity("targets", PLAYERS).then(
                argument("item", CommandArgument::ItemStack)
                    .executes(give)
                    .then(
                        argument(
                            "count",
                            CommandArgument::Integer {
                                min: Some(1),
                                max: None,
                            },
                        )
                        .executes(give),
                    ),
            ),
        ),
    );
}

fn give(game: &mut Game, source: Sender, context: &Context<'_>) -> Result<(), CommandError> {
    let Some(Argument::ItemStack(template)) = context.get("item") else {
        unreachable!("the parser requires an item stack");
    };
    let count = match context.get("count") {
        Some(&Argument::Int(n)) => n,
        _ => 1,
    };
    let max_stack = i32::from(template.max_stack_size());
    let limit = max_stack * 100;
    let display = item_display_name(template);
    if count > limit {
        return Err(CommandError::with_args(
            "commands.give.failed.toomanyitems",
            [limit.into(), display.into()],
            None,
        ));
    }
    let targets = select(game, source, context, "targets")?;
    context.result.set(Some(targets.len() as i32));
    let pickup_sound = SoundEventId::from_name("minecraft:entity.item.pickup");
    for &target in &targets {
        let mut remaining = count;
        while remaining > 0 {
            let chunk = remaining.min(max_stack);
            remaining -= chunk;
            let stack = crate::inventory::with_count(template, chunk);
            let left = game.players[target].inventory.add(stack);
            if left.is_empty() {
                if let Some(sound) = pickup_sound {
                    let pos = game.players[target].position;
                    let pitch = ((game.rng.next_f32() - game.rng.next_f32()) * 0.7 + 1.0) * 2.0;
                    let seed = game.rng.next_u64() as i64;
                    // Sound source 7 is PLAYERS in vanilla.
                    let body = glowberry_protocol::encode(&Sound {
                        sound,
                        source: 7,
                        position: pos,
                        volume: 0.2,
                        pitch,
                        seed,
                    });
                    for viewer in &game.players {
                        let dist_sq: f64 =
                            (0..3).map(|i| (pos[i] - viewer.position[i]).powi(2)).sum();
                        if dist_sq < 16.0 * 16.0 {
                            viewer.send_bytes(body.clone());
                        }
                    }
                }
            } else {
                game.drop_given_item(target, left);
            }
        }
    }
    let response = if targets.len() == 1 {
        Text::translate(
            "commands.give.success.single",
            [
                count.into(),
                display.into(),
                display_name(game.world.board(), &game.players[targets[0]]).into(),
            ],
        )
    } else {
        Text::translate(
            "commands.give.success.multiple",
            [
                count.into(),
                display.into(),
                TranslationArg::Number(targets.len() as i32),
            ],
        )
    };
    feedback(game, source, response);
    Ok(())
}

/// Vanilla's `[Item Name]` display text used in `/give` feedback.
pub(super) fn item_display_name(stack: &ItemStack) -> Text {
    let name = Text::translate(stack.item().translation_key(), []);
    Text::translate("chat.square_brackets", [name.into()])
}

fn kill(game: &mut Game, source: Sender, context: &Context<'_>) -> Result<(), CommandError> {
    use crate::vitals::DamageKind;
    use arguments::Target;

    // Take the whole selection before any of the deaths can add drops.
    let sender = source.conn(game);
    let targets = match context.get("targets") {
        Some(Argument::Entity(selector, _)) => selector.select_entities(game, source.origin(game)),
        _ if matches!(source, Sender::Branch(_)) => {
            Selector::parse(&mut Cursor::new("@s", 0), true, true, false)?
                .select_entities(game, source.origin(game))
        }
        _ => vec![Target::Player(sender.ok_or_else(|| {
            CommandError::new("permissions.requires.entity")
        })?)],
    };
    let count = targets.len();
    context.result.set(Some(count as i32));
    if count == 0 {
        return Err(CommandError::new("argument.entity.notfound.entity"));
    }
    let source = source.pinned(game);
    let source_name = source.name(game);
    let home = game.dimension();

    let mut name = None;
    let mut discard = std::collections::HashSet::new();
    for target in targets {
        match target {
            Target::Player(conn) => {
                if let Some(index) = game.locate(conn) {
                    if count == 1 {
                        name = Some(display_name(game.world.board(), &game.players[index]));
                    }
                    game.kill(index);
                }
            }
            Target::Entity(dimension, slot) => {
                if count == 1
                    || slot.is_mob()
                    || matches!(slot.pool(), crate::entity::CARTS | crate::entity::BOATS)
                {
                    game.enter(dimension);
                }
                if count == 1 {
                    name = Some(entity_display_name(
                        game.world.board(),
                        &game.entities,
                        slot,
                    ));
                }
                if slot.is_mob() {
                    game.damage_mob(
                        slot,
                        f32::MAX,
                        DamageKind::GenericKill.registry_name(),
                        None,
                        0,
                        true,
                    );
                } else {
                    if matches!(slot.pool(), crate::entity::CARTS | crate::entity::BOATS) {
                        game.destroy_vehicle(slot, false);
                    }
                    discard.insert((dimension, slot));
                }
            }
        }
    }
    // Remove non-living entities in one pass per dimension, before a
    // falling block can land or primed TNT can explode.
    for dimension in Dimension::ALL {
        if discard.iter().any(|&(dim, _)| dim == dimension) {
            game.enter(dimension);
            let gone = game.entities.remove_where(|entities, slot| {
                let remove = discard.remove(&(dimension, slot));
                if remove && slot.pool() == crate::entity::FRAMES {
                    game.world.maps().remove_frame(entities.frame(slot));
                }
                game.views_changed |= remove && slot.pool() == crate::entity::PEARLS;
                remove
            });
            game.untrack_entities(&gone);
        }
    }
    {
        game.enter(home);
        let response = match name {
            Some(name) => Text::translate("commands.kill.success.single", [name.into()]),
            None => Text::translate("commands.kill.success.multiple", [(count as i32).into()]),
        };
        feedback_from(game, source, &source_name, response);
    }
    Ok(())
}

/// Puts everyone in the default mode while `force-gamemode` is on.
pub(super) fn apply_forced_mode(game: &mut Game) {
    if !game.shared.config.force_game_mode.get() {
        return;
    }
    let mode = game.world.default_game_mode();
    let original = game.dimension();
    let targets: Vec<_> = game.all_players().map(|p| p.conn).collect();
    for conn in targets {
        if let Some(index) = game.locate(conn) {
            game.set_game_mode(index, mode);
        }
    }
    game.enter(original);
}

fn default_gamemode(
    game: &mut Game,
    source: Sender,
    context: &Context<'_>,
) -> Result<(), CommandError> {
    let Some(&Argument::GameMode(mode)) = context.get("gamemode") else {
        unreachable!("the parser requires a game mode");
    };
    game.world.set_default_game_mode(mode);
    apply_forced_mode(game);
    feedback(
        game,
        source,
        Text::translate(
            "commands.defaultgamemode.success",
            [Text::translate(format!("gameMode.{}", mode.name()), []).into()],
        ),
    );
    Ok(())
}

fn gamemode(game: &mut Game, source: Sender, context: &Context<'_>) -> Result<(), CommandError> {
    let Some(&Argument::GameMode(mode)) = context.get("gamemode") else {
        unreachable!("the parser requires a game mode");
    };
    let targets: Vec<_> = select(game, source, context, "target")?
        .into_iter()
        .map(|index| game.players[index].conn)
        .collect();
    change_game_mode(game, source, mode, targets);
    Ok(())
}

pub(in crate::game) fn change_game_mode(
    game: &mut Game,
    source: Sender,
    mode: play::GameMode,
    targets: impl IntoIterator<Item = ConnId>,
) {
    let source_conn = source.conn(game);
    let key = match mode {
        play::GameMode::Survival => "gameMode.survival",
        play::GameMode::Creative => "gameMode.creative",
        play::GameMode::Adventure => "gameMode.adventure",
        play::GameMode::Spectator => "gameMode.spectator",
    };
    let mode_name = || Text::translate(key, []);
    for conn in targets {
        let Some(index) = game.players.iter().position(|p| p.conn == conn) else {
            continue;
        };
        // Players already in the mode are left out of the feedback.
        if !game.set_game_mode(index, mode) {
            continue;
        }
        let target = &game.players[index];
        if Some(conn) == source_conn {
            feedback(
                game,
                source,
                Text::translate("commands.gamemode.success.self", [mode_name().into()]),
            );
        } else {
            system(
                target,
                Text::translate("gameMode.changed", [mode_name().into()]),
            );
            let text = Text::translate(
                "commands.gamemode.success.other",
                [
                    display_name(game.world.board(), target).into(),
                    mode_name().into(),
                ],
            );
            feedback(game, source, text);
        }
    }
}

fn help(game: &mut Game, source: Sender, context: &Context<'_>) -> Result<(), CommandError> {
    let level = context.permission;
    let dispatcher = &game.commands.dispatcher;
    let (node, prefix) = if let Some(Argument::String(input)) = context.get("command") {
        let parsed = dispatcher.parse(input, 0, level);
        if parsed.help_node == 0 {
            return Err(CommandError::new("commands.help.failed"));
        }
        (parsed.help_node, format!("/{input} "))
    } else {
        (0, "/".to_owned())
    };
    let usage = dispatcher.smart_usage(node, level);
    context.result.set(Some(usage.len() as i32));
    for line in usage {
        source.reply(game, Text::plain(format!("{prefix}{line}")));
    }
    Ok(())
}

fn list(game: &mut Game, source: Sender, _: &Context<'_>) -> Result<(), CommandError> {
    list_players(game, source, |p| display_name(game.world.board(), p));
    Ok(())
}

fn list_uuids(game: &mut Game, source: Sender, _: &Context<'_>) -> Result<(), CommandError> {
    list_players(game, source, |player| {
        Text::translate(
            "commands.list.nameAndId",
            [
                Text::plain(player.name.clone()).into(),
                player.uuid.to_string().into(),
            ],
        )
    });
    Ok(())
}

fn list_players(game: &Game, source: Sender, format: impl Fn(&Player) -> Text) {
    let names = list_text(game.all_players().map(format));
    source.reply(
        game,
        Text::translate(
            "commands.list.players",
            [
                (game.online() as i32).into(),
                (game.shared.config.max_players.get() as i32).into(),
                names.into(),
            ],
        ),
    );
}

fn select(
    game: &Game,
    source: Sender,
    context: &Context<'_>,
    name: &str,
) -> Result<Vec<usize>, CommandError> {
    let Some(Argument::Entity(selector, players_only)) = context.get(name) else {
        return Ok(vec![source.player()?]);
    };
    let targets = selector.select(game, source);
    if targets.is_empty() {
        let key = if *players_only {
            "argument.entity.notfound.player"
        } else {
            "argument.entity.notfound.entity"
        };
        return Err(CommandError::new(key));
    }
    Ok(targets)
}

fn say(game: &mut Game, source: Sender, context: &Context<'_>) -> Result<(), CommandError> {
    broadcast_command(game, source, context, "message", "minecraft:say_command")
}

fn emote(game: &mut Game, source: Sender, context: &Context<'_>) -> Result<(), CommandError> {
    broadcast_command(game, source, context, "action", "minecraft:emote_command")
}

fn broadcast_command(
    game: &mut Game,
    source: Sender,
    context: &Context<'_>,
    argument: &str,
    kind: &str,
) -> Result<(), CommandError> {
    let Some(Argument::Message(message)) = context.get(argument) else {
        unreachable!()
    };
    if source.player().is_err() {
        let body = message
            .decorated(game, source)
            .unwrap_or_else(|| Text::plain(message.raw.to_owned()));
        let key = if argument == "action" {
            "chat.type.emote"
        } else {
            "chat.type.announcement"
        };
        let sender = source.name(game);
        let packet = encode(&play::DisguisedChat {
            content: &body,
            chat_type: chat_type(kind),
            sender_name: &sender,
        });
        let text = Text::translate(key, [sender.into(), body.into()]);
        log_chat("[Not Secure]", &text);
        for p in game
            .all_players()
            .filter(|p| p.client.visibility == Visibility::Full)
        {
            p.send_bytes(packet.clone());
        }
        return Ok(());
    }
    game.deliver(
        source.player()?,
        message.raw,
        message.decorated(game, source),
        chat_type(kind),
        None,
        None,
    );
    Ok(())
}

fn message(game: &mut Game, source: Sender, context: &Context<'_>) -> Result<(), CommandError> {
    let Some(Argument::Entity(selector, _)) = context.get("targets") else {
        unreachable!()
    };
    let targets = selector.select_players(game, source);
    if targets.is_empty() {
        return Err(CommandError::new("argument.entity.notfound.player"));
    }
    let Some(Argument::Message(message)) = context.get("message") else {
        unreachable!()
    };
    if source.player().is_err() {
        let body = message
            .decorated(game, source)
            .unwrap_or_else(|| Text::plain(message.raw.to_owned()));
        let packet = encode(&play::DisguisedChat {
            content: &body,
            chat_type: chat_type("minecraft:msg_command_incoming"),
            sender_name: &source.name(game),
        });
        for p in game.all_players().filter(|p| targets.contains(&p.conn)) {
            remote::console_reply(
                game,
                &Text::translate(
                    "commands.message.display.outgoing",
                    [
                        display_name(game.world.board(), p).into(),
                        body.clone().into(),
                    ],
                ),
            );
            if p.client.visibility == Visibility::Full {
                p.send_bytes(packet.clone());
            }
        }
        return Ok(());
    }
    game.deliver(
        source.player()?,
        message.raw,
        message.decorated(game, source),
        chat_type("minecraft:msg_command_incoming"),
        Some((targets, chat_type("minecraft:msg_command_outgoing"))),
        None,
    );
    Ok(())
}

pub(super) fn chat_type(kind: &str) -> i32 {
    SyncedRegistry::get("minecraft:chat_type")
        .and_then(|registry| registry.id_of(kind))
        .expect("vanilla command chat type") as i32
}

fn kick(game: &mut Game, source: Sender, context: &Context<'_>) -> Result<(), CommandError> {
    let reason = match context.get("reason") {
        Some(Argument::Message(message)) => message
            .decorated(game, source)
            .unwrap_or_else(|| Text::plain(message.raw.to_owned())),
        _ => Text::translate("multiplayer.disconnect.kicked", []),
    };
    let source = source.pinned(game);
    let sender = source.name(game);
    let Some(Argument::Entity(selector, _)) = context.get("targets") else {
        unreachable!()
    };
    let targets = selector.select_players(game, source);
    if targets.is_empty() {
        return Err(CommandError::new("argument.entity.notfound.player"));
    }
    let home = game.dimension();
    for conn in targets {
        let Some(i) = game.locate(conn) else {
            continue;
        };
        let player = &game.players[i];
        let name = display_name(game.world.board(), player);
        player.send(&play::Disconnect(&reason));
        game.leave(conn, None);
        game.enter(home);
        let text = Text::translate(
            "commands.kick.success",
            [name.into(), reason.clone().into()],
        );
        feedback_from(game, source, &sender, text);
    }
    Ok(())
}

fn teleport(game: &mut Game, source: Sender, context: &Context<'_>) -> Result<(), CommandError> {
    let targets = if let Some(Argument::Entity(selector, _)) = context.get("targets") {
        selector.select_players(game, source)
    } else {
        let actor = match source {
            Sender::Branch(branch) => game
                .all_players()
                .find(|p| Some(p.entity_id) == branch.actor)
                .map(|p| p.conn),
            _ => source.conn(game),
        };
        vec![actor.ok_or_else(|| CommandError::new("permissions.requires.entity"))?]
    };
    if targets.is_empty() {
        return Err(CommandError::new("argument.entity.notfound.entity"));
    }
    let (origin, yaw, pitch) = source.location(game);
    let dimension = game.dimension();
    let source = source.pinned(game);
    let sender_name = source.name(game);
    let (position, rotation, relative, location) =
        if let Some(Argument::Position(location)) = context.get("location") {
            let (rotation, angles) = match context.get("rotation") {
                Some(Argument::Rotation(rotation)) => {
                    (Some(rotation.rotation([yaw, pitch])), rotation.relative())
                }
                _ => (None, [true; 2]),
            };
            let [x, y, z] = location.relative();
            (
                location.position(origin, yaw, pitch),
                rotation,
                [x, y, z, angles[0], angles[1]],
                None,
            )
        } else {
            let destination = select(game, source, context, "destination")?[0];
            let player = &game.players[destination];
            (
                player.position,
                Some([player.yaw, player.pitch]),
                [false; 5],
                Some(display_name(game.world.board(), player)),
            )
        };
    if !valid_teleport_position(position) {
        return Err(CommandError::new("commands.teleport.invalidPosition"));
    }

    let facing = if let Some(Argument::Position(location)) = context.get("facingLocation") {
        Some(Facing::Position(location.position(origin, yaw, pitch)))
    } else if context.get("facingEntity").is_some() {
        let entity = select(game, source, context, "facingEntity")?[0];
        Some(Facing::Entity {
            index: entity,
            eyes: matches!(context.get("facingAnchor"), Some(Argument::Eyes(true))),
        })
    } else {
        None
    };

    let single = targets.len() == 1;
    let who = if single {
        let player = game.all_players().find(|p| p.conn == targets[0]).unwrap();
        display_name(game.world.board(), player).into()
    } else {
        TranslationArg::Number(targets.len() as i32)
    };
    context.result.set(Some(targets.len() as i32));
    for conn in targets {
        let Some(target) = game.locate(conn) else {
            continue;
        };
        let player = &game.players[target];
        let angles = rotation.unwrap_or([player.yaw, player.pitch]);
        let target = if game.dimension() == dimension {
            game.teleport_player(target, position, angles, relative);
            target
        } else {
            game.change_dimension(target, dimension, position, angles, false)
        };
        if let Some(facing) = &facing {
            facing.apply(game, target);
        }
    }
    game.enter(dimension);
    let response = if let Some(name) = location {
        let key = if single {
            "commands.teleport.success.entity.single"
        } else {
            "commands.teleport.success.entity.multiple"
        };
        Text::translate(key, [who, name.into()])
    } else {
        teleport_location_response(single, who, position)
    };
    feedback_from(game, source, &sender_name, response);
    Ok(())
}

pub(in crate::game) fn valid_teleport_position([x, y, z]: [f64; 3]) -> bool {
    (-30_000_000.0..30_000_000.0).contains(&x)
        && (-20_000_000.0..20_000_000.0).contains(&y)
        && (-30_000_000.0..30_000_000.0).contains(&z)
}

pub(in crate::game) fn teleport_location_response(
    single: bool,
    who: TranslationArg,
    [x, y, z]: [f64; 3],
) -> Text {
    let key = if single {
        "commands.teleport.success.location.single"
    } else {
        "commands.teleport.success.location.multiple"
    };
    Text::translate(
        key,
        [
            who,
            format!("{x:.6}").into(),
            format!("{y:.6}").into(),
            format!("{z:.6}").into(),
        ],
    )
}

enum Facing {
    Position([f64; 3]),
    Entity { index: usize, eyes: bool },
}

impl Facing {
    fn apply(&self, game: &mut Game, target: usize) {
        let (position, entity) = match *self {
            Self::Position(position) => (position, None),
            Self::Entity { index, eyes } => {
                let player = &game.players[index];
                let mut position = player.position;
                if eyes {
                    position[1] += f64::from(1.62_f32);
                }
                (position, Some((player.entity_id, eyes)))
            }
        };
        let player = &mut game.players[target];
        let [dx, dy, dz] = std::array::from_fn(|axis| position[axis] - player.position[axis]);
        player.yaw = wrap_degrees(dz.atan2(dx).to_degrees() as f32 - 90.0);
        player.pitch = wrap_degrees(-dy.atan2(dx.hypot(dz)).to_degrees() as f32);
        player.send(&play::PlayerLookAt { position, entity });
    }
}

#[cfg(test)]
mod tests;
