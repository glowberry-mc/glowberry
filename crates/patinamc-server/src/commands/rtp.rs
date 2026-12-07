//! `/rtp`, which isn't vanilla: a jump to a random spot in the sky for
//! looking over fresh terrain while flying.

use super::*;

/// How far from the origin a jump can land, on each horizontal axis.
const REACH: f64 = 10_000.0;
/// Above the overworld's tallest terrain, so a flying player lands in the open.
const HEIGHT: f64 = 150.0;

pub(super) fn register(commands: &mut Dispatcher) {
    commands.register(
        Builder::literal("rtp")
            .requires(|level| level >= 2)
            .executes(rtp),
    );
}

fn rtp(game: &mut Game, source: usize, _: &Context<'_>) -> Result<(), CommandError> {
    let x = game.rng.between_f64(-REACH, REACH).floor() + 0.5;
    let z = game.rng.between_f64(-REACH, REACH).floor() + 0.5;
    let player = &game.players[source];
    let rotation = [player.yaw, player.pitch];
    game.teleport_player(
        source,
        [x, HEIGHT, z],
        rotation,
        [false, false, false, true, true],
    );
    feedback(
        game,
        source,
        Text::translate(
            "commands.teleport.success.location.single",
            [
                display_name(&game.players[source]).into(),
                format!("{x:.6}").into(),
                format!("{HEIGHT:.6}").into(),
                format!("{z:.6}").into(),
            ],
        ),
    );
    Ok(())
}
