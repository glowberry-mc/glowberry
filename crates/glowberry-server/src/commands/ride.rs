//! `/ride`. Built to the datapack probe's `ride` recordings.
use super::{
    chain::{Body, Source},
    teleport::{name_of, pick},
    vanilla::ENTITY,
    *,
};

pub(super) fn register(commands: &mut Dispatcher) {
    let literal = Builder::literal;
    let entity = |name| Builder::argument(name, ENTITY);
    commands.register(
        literal("ride").requires(2).then(
            entity("target")
                .then(literal("mount").then(entity("vehicle").executes(mount)))
                .then(literal("dismount").executes(dismount)),
        ),
    );
}

/// The player or entity that something rides, wherever they are.
fn seat_of(game: &Game, id: i32) -> Option<i32> {
    game.entity_sets()
        .find_map(|(_, _, pool)| pool.links.vehicle(id))
}

fn mount(game: &mut Game, sender: Sender, context: &Context<'_>) -> Result<(), CommandError> {
    let source = Source::new(game, sender);
    let rider = pick(game, source, context.get("target"))?[0];
    let vehicle = pick(game, source, context.get("vehicle"))?[0];
    let who = name_of(game, rider);
    if let Some(seat) = seat_of(game, rider) {
        let seat = name_of(game, seat);
        return Err(CommandError::with_args(
            "commands.ride.already_riding",
            [who.into(), seat.into()],
            None,
        ));
    }
    let on = Body::find(game, vehicle).expect("just picked");
    if game.all_players().any(|player| player.entity_id == vehicle) {
        return Err(CommandError::new(
            "commands.ride.mount.failure.cant_ride_players",
        ));
    }
    let mut below = Some(vehicle);
    while let Some(id) = below {
        if id == rider {
            return Err(CommandError::new("commands.ride.mount.failure.loop"));
        }
        below = seat_of(game, id);
    }
    if Body::find(game, rider).map(|body| body.dim) != Some(on.dim) {
        return Err(CommandError::new(
            "commands.ride.mount.failure.wrong_dimension",
        ));
    }
    let names = [who.into(), name_of(game, vehicle).into()];
    game.enter(on.dim);
    let seated = game.ride(rider, vehicle);
    game.enter(source.dimension());
    if !seated {
        return Err(CommandError::with_args(
            "commands.ride.mount.failure.generic",
            names,
            None,
        ));
    }
    context.result.set(Some(1));
    feedback(
        game,
        sender,
        Text::translate("commands.ride.mount.success", names),
    );
    Ok(())
}

fn dismount(game: &mut Game, sender: Sender, context: &Context<'_>) -> Result<(), CommandError> {
    let source = Source::new(game, sender);
    let rider = pick(game, source, context.get("target"))?[0];
    let who = name_of(game, rider);
    let Some(vehicle) = seat_of(game, rider) else {
        return Err(CommandError::with_args(
            "commands.ride.not_riding",
            [who.into()],
            None,
        ));
    };
    let names = [who.into(), name_of(game, vehicle).into()];
    if let Some(body) = Body::find(game, rider) {
        game.enter(body.dim);
        game.get_off(rider);
        game.enter(source.dimension());
    }
    context.result.set(Some(1));
    feedback(
        game,
        sender,
        Text::translate("commands.ride.dismount.success", names),
    );
    Ok(())
}
