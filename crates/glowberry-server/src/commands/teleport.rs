//! `/teleport` and `/tp`, for players and every other entity.

use super::{
    chain::{Body, Source, look},
    vanilla::{ENTITIES, ENTITY},
    *,
};

#[cfg(test)]
mod recorded;
#[cfg(test)]
mod tests;

pub(super) fn register(commands: &mut Dispatcher) {
    let literal = Builder::literal;
    let argument = Builder::argument;
    let player = CommandArgument::Entity {
        single: true,
        players_only: true,
    };
    commands.register(
        literal("spectate").requires(2).executes(spectate).then(
            argument("target", ENTITY)
                .executes(spectate)
                .then(argument("player", player).executes(spectate)),
        ),
    );
    let teleport_node = commands.register(
        literal("teleport")
            .requires(2)
            .then(
                argument("location", CommandArgument::Vec3 { auto_center: true })
                    .executes(teleport),
            )
            .then(argument("destination", ENTITY).executes(teleport))
            .then(
                argument("targets", ENTITIES)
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
                                            argument("facingEntity", ENTITY)
                                                .executes(teleport)
                                                .then(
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
                    .then(argument("destination", ENTITY).executes(teleport)),
            ),
    );
    commands.register(literal("tp").requires(2).redirect(teleport_node));
}

fn spectate(game: &mut Game, sender: Sender, context: &Context<'_>) -> Result<i32, CommandError> {
    let source = Source::new(game, sender);
    let viewer = match context.get("player") {
        Some(arg) => pick(game, source, Some(arg))?[0],
        None => source
            .actor
            .ok_or_else(|| CommandError::new("permissions.requires.player"))?,
    };
    let target = context
        .get("target")
        .map(|arg| pick(game, source, Some(arg)).map(|ids| ids[0]))
        .transpose()?;
    if target == Some(viewer) {
        return Err(CommandError::new("commands.spectate.self"));
    }
    let Some((dim, index, mode)) = game.entity_sets().find_map(|(dim, players, _)| {
        let index = players.iter().position(|p| p.entity_id == viewer)?;
        Some((dim, index, players[index].game_mode))
    }) else {
        return Err(CommandError::new("permissions.requires.player"));
    };
    if mode != play::GameMode::Spectator {
        return Err(CommandError::with_args(
            "commands.spectate.not_spectator",
            [name_of(game, viewer).into()],
            None,
        ));
    }
    game.enter(dim);
    let result = if let Some(id) = target {
        let name = name_of(game, id);
        let attached = if game.players[index].vitals.is_dead() {
            false
        } else if let Some(body) = Body::find(game, id)
            && body.dim != dim
        {
            game.enter(body.dim);
            let pose = game.camera_pose(id);
            game.enter(dim);
            pose.is_some_and(|(pos, rot)| {
                let viewer = game.change_dimension(index, body.dim, pos, rot, false);
                game.attach_camera(viewer, id)
            })
        } else {
            game.attach_camera(index, id)
        };
        if attached {
            Ok(Text::translate(
                "commands.spectate.success.started",
                [name.into()],
            ))
        } else {
            Err(CommandError::with_args(
                "commands.spectate.cannot_spectate",
                [name.into()],
                None,
            ))
        }
    } else {
        game.release_camera(index);
        Ok(Text::translate("commands.spectate.success.stopped", []))
    };
    game.enter(source.dimension());
    feedback(game, Sender::Branch(source), result?);
    Ok(1)
}

/// The ids of what an argument selects, players included. They outlast the
/// moves, which can change every index and slot.
pub(super) fn pick(
    game: &Game,
    source: Source,
    argument: Option<&Argument>,
) -> Result<Vec<i32>, CommandError> {
    let Some(Argument::Entity(selector, _)) = argument else {
        unreachable!()
    };
    let picked: Vec<_> = selector
        .select_entities(game, Sender::Branch(source).origin(game))
        .into_iter()
        .filter_map(|target| Some(Body::target(game, target)?.id))
        .collect();
    if picked.is_empty() {
        return Err(CommandError::new("argument.entity.notfound.entity"));
    }
    Ok(picked)
}

pub(super) fn name_of(game: &Game, id: i32) -> Text {
    let board = game.world.board();
    game.entity_sets()
        .find_map(|(_, players, pool)| {
            let player = players.iter().find(|p| p.entity_id == id);
            player.map(|p| display_name(board, p)).or_else(|| {
                let slot = pool.by_id(id)?;
                Some(names::entity_display_name(board, pool, slot))
            })
        })
        .unwrap_or_default()
}

/// What to look at once there.
pub(super) enum Facing {
    Position([f64; 3]),
    Entity { id: i32, eyes: bool },
}

impl Facing {
    /// Where that is by now. An entity can be one that has just moved.
    pub(super) fn position(&self, game: &Game) -> Option<[f64; 3]> {
        match *self {
            Self::Position(position) => Some(position),
            Self::Entity { id, eyes } => {
                let Body {
                    mut pos, height, ..
                } = Body::find(game, id)?;
                if eyes {
                    pos[1] += height;
                }
                Some(pos)
            }
        }
    }
}

struct Destination {
    dimension: Dimension,
    position: [f64; 3],
    /// Without one, a target keeps its own.
    rotation: Option<[f32; 2]>,
    /// Which of the five a player is sent as a change.
    relative: [bool; 5],
}

fn teleport(game: &mut Game, source: Sender, context: &Context<'_>) -> Result<i32, CommandError> {
    let source = Source::new(game, source);
    let targets = match context.get("targets") {
        None => vec![
            source
                .actor
                .ok_or_else(|| CommandError::new("permissions.requires.entity"))?,
        ],
        targets => pick(game, source, targets)?,
    };
    let going_to = match context.get("location") {
        None => Some(pick(game, source, context.get("destination"))?[0]),
        _ => None,
    };
    let facing = match context.get("facingLocation") {
        Some(Argument::Position(at)) => Some(Facing::Position(place(game, source, at))),
        _ => match context.get("facingEntity") {
            None => None,
            entity => Some(Facing::Entity {
                id: pick(game, source, entity)?[0],
                eyes: matches!(context.get("facingAnchor"), Some(Argument::Eyes(true))),
            }),
        },
    };
    let mut to = Destination {
        dimension: source.dimension(),
        position: source.pos,
        rotation: None,
        relative: [false; 5],
    };
    if let Some(Argument::Position(at)) = context.get("location") {
        to.position = place(game, source, at);
        to.relative[..3].copy_from_slice(&at.relative());
        if !valid_teleport_position(to.position) {
            return Err(CommandError::new("commands.teleport.invalidPosition"));
        }
        to.relative[3..].fill(true);
        if let Some(Argument::Rotation(rotation)) = context.get("rotation") {
            let [yaw, pitch] = rotation.rotation(source.rot);
            to.rotation = Some([wrap_degrees(yaw), pitch.clamp(-90., 90.)]);
            to.relative[3..].copy_from_slice(&rotation.relative());
        }
    }

    let who = match targets[..] {
        [only] => name_of(game, only).into(),
        _ => TranslationArg::Number(targets.len() as i32),
    };
    let there = going_to.map(|id| name_of(game, id));
    let sender_name = Sender::Branch(source).name(game);
    let output = targets.len() as i32;
    // What crosses on its mount has made its trip, even if it was picked too.
    let mut carried = Vec::new();
    for &target in &targets {
        // Moving the entity they are going to moves it for everyone after.
        if let Some(body) = going_to.and_then(|id| Body::find(game, id)) {
            to.dimension = body.dim;
            to.position = body.pos;
            to.rotation = Some(body.rot);
        }
        if !carried.contains(&target) {
            carried.extend(send(game, target, &to, facing.as_ref(), source));
        }
    }
    game.enter(source.dimension());
    let single = targets.len() == 1;
    let response = match there {
        Some(name) if single => Text::translate(
            "commands.teleport.success.entity.single",
            [who, name.into()],
        ),
        Some(name) => Text::translate(
            "commands.teleport.success.entity.multiple",
            [who, name.into()],
        ),
        None => teleport_location_response(single, who, to.position),
    };
    feedback_from(game, Sender::Branch(source), &sender_name, response);
    Ok(output)
}

/// Moves one target. Returns the entities that crossed dimensions on it.
fn send(
    game: &mut Game,
    id: i32,
    to: &Destination,
    facing: Option<&Facing>,
    source: Source,
) -> Vec<i32> {
    let Some(body) = Body::find(game, id) else {
        return Vec::new();
    };
    game.enter(body.dim);
    let crossing = body.dim != to.dimension;
    let Some(index) = game.players.iter().position(|p| p.entity_id == id) else {
        let mut aboard = Vec::new();
        if crossing {
            game.entities.aboard(id, &mut aboard);
        }
        let Some(slot) = game.move_entity(id, to.dimension, to.position) else {
            return Vec::new();
        };
        game.settle_entity(slot, to.rotation);
        // Whoever hears of the move at once is told how it stood before.
        if !(crossing || slot.is_mob() && game.entities.mob(slot).gliding()) {
            game.entities.ground(slot);
        }
        if let Some(at) = facing.and_then(|facing| facing.position(game)) {
            let id = game.entities.identity(slot).0;
            game.face_entity(slot, look(eyes_or_feet(game, id, source), at));
        }
        return aboard;
    };
    if !crossing && game.players[index].body_gone() {
        return Vec::new();
    }
    let angles = to.rotation.unwrap_or(body.rot);
    let index = if crossing {
        game.change_dimension(index, to.dimension, to.position, to.rotation, false)
    } else {
        let from = game.players[index].position;
        game.teleport_player(index, to.position, angles, to.relative);
        game.teleport_boots(index, from);
        index
    };
    if let Some(facing) = facing
        && let Some(position) = facing.position(game)
    {
        let from = eyes_or_feet(game, id, source);
        let player = &mut game.players[index];
        [player.yaw, player.pitch] = look(from, position);
        player.send(&play::PlayerLookAt {
            from_eyes: source.sees_from_eyes(),
            position,
            entity: match *facing {
                Facing::Position(_) => None,
                Facing::Entity { id, eyes } => Some((id, eyes)),
            },
        });
    }
    Vec::new()
}

/// The part of a target that ends up looking at something, which `execute
/// anchored` picks.
pub(super) fn eyes_or_feet(game: &Game, id: i32, source: Source) -> [f64; 3] {
    let body = Body::find(game, id).expect("it was only just moved");
    let [x, y, z] = body.pos;
    [
        x,
        if source.sees_from_eyes() {
            y + body.height
        } else {
            y
        },
        z,
    ]
}

/// Where a position argument is. `^` starts from the eyes if the command does.
pub(super) fn place(game: &Game, source: Source, at: &arguments::Coordinates<3>) -> [f64; 3] {
    let origin = if at.local {
        source.anchor(game)
    } else {
        source.pos
    };
    let [yaw, pitch] = source.rot;
    at.position(origin, yaw, pitch)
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
