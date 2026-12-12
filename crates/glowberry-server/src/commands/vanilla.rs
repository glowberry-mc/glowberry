use std::time::SystemTime;

use glowberry_data::{SoundEventId, SyncedRegistry};
use glowberry_protocol::packets::block::Sound;

use super::*;

const ENTITY: CommandArgument = CommandArgument::Entity {
    single: true,
    players_only: false,
};
const ENTITIES: CommandArgument = CommandArgument::Entity {
    single: false,
    players_only: false,
};
const PLAYERS: CommandArgument = CommandArgument::Entity {
    single: false,
    players_only: true,
};

pub(super) fn register(commands: &mut Dispatcher) {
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
    // The one part of `execute` Glowberry has: running a command in another
    // dimension, which is how a teleport crosses between them.
    commands.register(literal("execute").requires(2).then(literal("in").then(
        argument("dimension", CommandArgument::Dimension).then(literal("run").redirect(ROOT)),
    )));
    admin::register(commands);
    world::register(commands);
    summon::register(commands);
    effects::register(commands);
    feedback::register(commands);
    recipe::register(commands);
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

fn give(game: &mut Game, source: usize, context: &Context<'_>) -> Result<(), CommandError> {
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
                display_name(&game.players[targets[0]]).into(),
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

/// Vanilla's `[Item Name]` display text used in `/give` feedback and errors.
pub(crate) fn item_display_name(stack: &ItemStack) -> Text {
    Text::translate("chat.square_brackets", [item_name(stack).into()])
}

fn item_name(stack: &ItemStack) -> Text {
    let item = stack.item();
    let kind = if item.placed_block().is_some() {
        "block"
    } else {
        "item"
    };
    translated_name(kind, item.name())
}

fn translated_name(kind: &str, id: &str) -> Text {
    let key = format!("{kind}.{}", id.replace(':', "."));
    Text::from_nbt(glowberry_nbt::Tag::compound(
        glowberry_nbt::Compound::new().with("translate", key),
    ))
}

fn entity_name(entities: &crate::entity::Entities, slot: crate::entity::Slot) -> Text {
    use crate::entity::{FALLING_BLOCKS, ITEMS};

    let (kind, custom) = entities.description(slot);
    if let Some(name) = custom {
        return Text::from_nbt(name.clone());
    }
    match slot.pool() {
        ITEMS => item_name(&entities.item(slot).stack),
        FALLING_BLOCKS => {
            let block = entities.falling_block(slot).state.block();
            Text::translate(
                "entity.minecraft.falling_block_type",
                [translated_name("block", block.name()).into()],
            )
        }
        _ if slot.is_mob() => Text::translate(entities.mob(slot).ty.translation, []),
        _ => translated_name("entity", kind),
    }
}

fn kill(game: &mut Game, source: usize, context: &Context<'_>) -> Result<(), CommandError> {
    use crate::vitals::DamageKind;
    use arguments::Target;

    // Take the whole selection before any of the deaths can add drops.
    let sender = game.players[source].conn;
    let targets = match context.get("targets") {
        Some(Argument::Entity(selector, _)) => selector.select_entities(game, source),
        _ => vec![Target::Player(sender)],
    };
    let count = targets.len();
    if count == 0 {
        return Err(CommandError::new("argument.entity.notfound.entity"));
    }

    let mut name = None;
    let mut discard = std::collections::HashSet::new();
    for target in targets {
        match target {
            Target::Player(conn) => {
                if let Some(index) = game.locate(conn) {
                    if count == 1 {
                        name = Some(display_name(&game.players[index]));
                    }
                    game.kill(index);
                }
            }
            Target::Entity(dimension, slot) => {
                game.enter(dimension);
                if count == 1 {
                    name = Some(entity_name(&game.entities, slot));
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
                    discard.insert((dimension, slot));
                }
            }
        }
    }
    // Remove non-living entities in one pass per dimension, before a
    // falling block can land or primed TNT can explode.
    for dimension in Dimension::ALL {
        if !discard.is_empty() && game.is_open(dimension) {
            game.enter(dimension);
            let gone = game
                .entities
                .remove_where(|_, slot| discard.remove(&(dimension, slot)));
            game.untrack_entities(&gone);
        }
    }
    if let Some(source) = game.locate(sender) {
        let response = match name {
            Some(name) => Text::translate("commands.kill.success.single", [name.into()]),
            None => Text::translate("commands.kill.success.multiple", [(count as i32).into()]),
        };
        feedback(game, source, response);
    }
    Ok(())
}

fn gamemode(game: &mut Game, source: usize, context: &Context<'_>) -> Result<(), CommandError> {
    let Some(&Argument::GameMode(mode)) = context.get("gamemode") else {
        unreachable!("the parser requires a game mode");
    };
    let targets: Vec<_> = select(game, source, context, "target")?
        .into_iter()
        .map(|index| game.players[index].conn)
        .collect();
    let source_conn = game.players[source].conn;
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
        if conn == source_conn {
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
                [display_name(target).into(), mode_name().into()],
            );
            feedback(game, source, text);
        }
    }
    Ok(())
}

fn help(game: &mut Game, source: usize, context: &Context<'_>) -> Result<(), CommandError> {
    let player = &game.players[source];
    let level = game.commands.permission(&game.shared, player.uuid);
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
    for line in dispatcher.smart_usage(node, level) {
        system(player, Text::plain(format!("{prefix}{line}")));
    }
    Ok(())
}

fn list(game: &mut Game, source: usize, _: &Context<'_>) -> Result<(), CommandError> {
    list_players(game, source, display_name);
    Ok(())
}

fn list_uuids(game: &mut Game, source: usize, _: &Context<'_>) -> Result<(), CommandError> {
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

fn list_players(game: &Game, source: usize, format: impl Fn(&Player) -> Text) {
    let names = list_text(game.players.iter().map(format));
    system(
        &game.players[source],
        Text::translate(
            "commands.list.players",
            [
                (game.players.len() as i32).into(),
                (game.shared.config.max_players as i32).into(),
                names.into(),
            ],
        ),
    );
}

fn select(
    game: &Game,
    source: usize,
    context: &Context<'_>,
    name: &str,
) -> Result<Vec<usize>, CommandError> {
    let Some(Argument::Entity(selector, players_only)) = context.get(name) else {
        return Ok(vec![source]);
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

fn say(game: &mut Game, source: usize, context: &Context<'_>) -> Result<(), CommandError> {
    broadcast_command(game, source, context, "message", "minecraft:say_command")
}

fn emote(game: &mut Game, source: usize, context: &Context<'_>) -> Result<(), CommandError> {
    broadcast_command(game, source, context, "action", "minecraft:emote_command")
}

fn broadcast_command(
    game: &mut Game,
    source: usize,
    context: &Context<'_>,
    argument: &str,
    kind: &str,
) -> Result<(), CommandError> {
    let Some(Argument::Message(message)) = context.get(argument) else {
        unreachable!()
    };
    let chat = CommandChat::new(game, source, message);
    let kind = chat_type(kind);
    for player in &mut game.players {
        chat.send(player, kind, None);
    }
    Ok(())
}

fn message(game: &mut Game, source: usize, context: &Context<'_>) -> Result<(), CommandError> {
    let targets = select(game, source, context, "targets")?;
    let Some(Argument::Message(message)) = context.get("message") else {
        unreachable!()
    };
    let chat = CommandChat::new(game, source, message);
    let incoming = chat_type("minecraft:msg_command_incoming");
    let outgoing = chat_type("minecraft:msg_command_outgoing");
    for index in targets {
        let name = display_name(&game.players[index]);
        chat.send(&mut game.players[source], outgoing, Some(&name));
        chat.send(&mut game.players[index], incoming, None);
    }
    Ok(())
}

fn chat_type(kind: &str) -> i32 {
    SyncedRegistry::get("minecraft:chat_type")
        .and_then(|registry| registry.id_of(kind))
        .expect("vanilla command chat type") as i32
}

struct CommandChat<'a> {
    uuid: Uuid,
    name: Text,
    raw: &'a str,
    decorated: Option<Text>,
    timestamp: i64,
}

impl<'a> CommandChat<'a> {
    fn new(game: &Game, source: usize, message: &Message<'a>) -> Self {
        let player = &game.players[source];
        Self {
            uuid: player.uuid,
            name: display_name(player),
            raw: message.raw,
            decorated: message.decorated(game, source),
            timestamp: SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .map_or(0, |d| d.as_millis() as i64),
        }
    }

    fn send(&self, player: &mut Player, chat_type: i32, target_name: Option<&Text>) {
        player.send(&play::PlayerChat {
            global_index: player.chat_index,
            sender: self.uuid,
            timestamp: self.timestamp,
            chat_type,
            content: self.raw,
            sender_name: &self.name,
            target_name,
            decorated_content: self.decorated.as_ref(),
        });
        player.chat_index += 1;
    }
}

fn kick(game: &mut Game, source: usize, context: &Context<'_>) -> Result<(), CommandError> {
    let reason = match context.get("reason") {
        Some(Argument::Message(message)) => message
            .decorated(game, source)
            .unwrap_or_else(|| Text::plain(message.raw.to_owned())),
        _ => Text::translate("multiplayer.disconnect.kicked", []),
    };
    let source_conn = game.players[source].conn;
    let sender = display_name(&game.players[source]);
    let targets: Vec<_> = select(game, source, context, "targets")?
        .into_iter()
        .map(|index| game.players[index].conn)
        .collect();
    for conn in targets {
        let player = game
            .players
            .iter()
            .find(|player| player.conn == conn)
            .unwrap();
        let name = display_name(player);
        player.send(&play::Disconnect(&reason));
        game.leave(conn, None);
        let text = Text::translate(
            "commands.kick.success",
            [name.into(), reason.clone().into()],
        );
        send_feedback(game, source_conn, &sender, text);
    }
    Ok(())
}

fn teleport(game: &mut Game, source: usize, context: &Context<'_>) -> Result<(), CommandError> {
    let mut source = source;
    let targets = select(game, source, context, "targets")?;
    let player = &game.players[source];
    let (mut origin, yaw, pitch) = (player.position, player.yaw, player.pitch);
    // `execute in` scales where the command runs from, as a portal would.
    let dimension = match context.get("dimension") {
        Some(Argument::Dimension(dimension)) => *dimension,
        _ => game.dimension(),
    };
    let scale = game.dimension().coordinate_scale() / dimension.coordinate_scale();
    origin[0] *= scale;
    origin[2] *= scale;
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
                Some(display_name(player)),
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

    let (single, who) = if targets.len() == 1 {
        (true, display_name(&game.players[targets[0]]).into())
    } else {
        (false, TranslationArg::Number(targets.len() as i32))
    };
    if dimension == game.dimension() {
        for &target in &targets {
            let player = &game.players[target];
            let angles = rotation.unwrap_or([player.yaw, player.pitch]);
            game.teleport_player(target, position, angles, relative);
            if let Some(facing) = &facing {
                facing.apply(game, target);
            }
        }
    } else {
        // Leaving a dimension renumbers the players left in it.
        let home = game.dimension();
        let sender = game.players[source].conn;
        let conns: Vec<_> = targets.iter().map(|&t| game.players[t].conn).collect();
        for conn in conns {
            game.enter(home);
            let Some(target) = game.players.iter().position(|p| p.conn == conn) else {
                continue;
            };
            let player = &game.players[target];
            let angles = rotation.unwrap_or([player.yaw, player.pitch]);
            let target = game.change_dimension(target, dimension, position, angles, false);
            if let Some(facing @ Facing::Position(_)) = &facing {
                facing.apply(game, target);
            }
        }
        source = game.locate(sender).expect("the sender is still online");
    }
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
    feedback(game, source, response);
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
