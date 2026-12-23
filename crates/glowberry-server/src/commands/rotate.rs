//! `/rotate`. Built to the datapack probe's `rotate` recordings.
use super::{
    chain::{Body, Source, look},
    teleport::{Facing, eyes_or_feet, name_of, pick, place},
    vanilla::ENTITY,
    *,
};

pub(super) fn register(commands: &mut Dispatcher) {
    let literal = Builder::literal;
    let argument = Builder::argument;
    let entity = |name| argument(name, ENTITY);
    commands.register(
        literal("rotate").requires(2).then(
            entity("target")
                .then(argument("rotation", CommandArgument::Rotation).executes(rotate))
                .then(
                    literal("facing")
                        .then(
                            literal("entity").then(
                                entity("facingEntity").executes(rotate).then(
                                    argument("facingAnchor", CommandArgument::EntityAnchor)
                                        .executes(rotate),
                                ),
                            ),
                        )
                        .then(
                            argument(
                                "facingLocation",
                                CommandArgument::Vec3 { auto_center: true },
                            )
                            .executes(rotate),
                        ),
                ),
        ),
    );
}

fn rotate(game: &mut Game, sender: Sender, context: &Context<'_>) -> Result<(), CommandError> {
    let source = Source::new(game, sender);
    let target = pick(game, source, context.get("target"))?[0];
    let facing = match (context.get("facingLocation"), context.get("facingEntity")) {
        (Some(Argument::Position(at)), _) => Some(Facing::Position(place(game, source, at))),
        (_, Some(entity)) => Some(Facing::Entity {
            id: pick(game, source, Some(entity))?[0],
            eyes: matches!(context.get("facingAnchor"), Some(Argument::Eyes(true))),
        }),
        _ => None,
    };
    let body = Body::find(game, target).expect("just picked");
    let from = eyes_or_feet(game, target, source);
    let at = facing.as_ref().and_then(|facing| facing.position(game));
    let mut relative = [false; 2];
    let [yaw, pitch] = match (at, context.get("rotation")) {
        (Some(at), _) => look(from, at),
        (_, Some(Argument::Rotation(rotation))) => {
            relative = rotation.relative();
            rotation.rotation(source.rot)
        }
        _ => unreachable!(),
    };
    // An angle that isn't a number leaves the old one.
    let yaw = if yaw.is_finite() { yaw } else { body.rot[0] };
    let pitch = match pitch {
        _ if pitch.is_nan() => body.rot[1],
        _ if pitch.is_infinite() => 90_f32.copysign(pitch),
        _ => pitch,
    };
    game.enter(body.dim);
    match game.players.iter_mut().find(|p| p.entity_id == target) {
        // The client of a dead player has nothing left to turn.
        Some(player) if player.vitals.is_dead() => {
            player.yaw = yaw % 360.;
            player.pitch = pitch.clamp(-90., 90.);
        }
        Some(player) => {
            player.yaw = yaw % 360.;
            player.pitch = pitch.clamp(-90., 90.);
            player.moved = true;
            match facing.zip(at) {
                Some((facing, position)) => player.send(&play::PlayerLookAt {
                    from_eyes: source.sees_from_eyes(),
                    position,
                    entity: match facing {
                        Facing::Position(_) => None,
                        Facing::Entity { id, eyes } => Some((id, eyes)),
                    },
                }),
                None => {
                    let was = |angle: usize| if relative[angle] { body.rot[angle] } else { 0. };
                    player.send(&play::PlayerRotation {
                        angles: [yaw - was(0), pitch - was(1)],
                        relative,
                    });
                }
            }
        }
        None => {
            if let Some(slot) = game.entities.by_id(target) {
                game.face_entity(slot, [yaw, pitch.clamp(-90., 90.)]);
            }
        }
    }
    game.enter(source.dimension());
    context.result.set(Some(1));
    let who = name_of(game, target);
    feedback(
        game,
        sender,
        Text::translate("commands.rotate.success", [who.into()]),
    );
    Ok(())
}
