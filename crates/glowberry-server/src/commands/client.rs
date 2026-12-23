//! `/transfer` and `/dialog`, which only ask clients to do something.

use super::*;
use glowberry_data::SyncedRegistry;
use glowberry_protocol::{Clientbound, packets::common::Transfer};

const DIALOGS: &str = "minecraft:dialog";

pub(super) fn register(commands: &mut Dispatcher) {
    let lit = Builder::literal;
    let arg = Builder::argument;
    let players = || {
        arg(
            "targets",
            CommandArgument::Entity {
                single: false,
                players_only: true,
            },
        )
        .suggests(suggest_entities)
    };
    let port = CommandArgument::Integer {
        min: Some(1),
        max: Some(65535),
    };
    commands.register(
        lit("transfer").requires(3).then(
            arg("hostname", CommandArgument::QuotedString)
                .executes(transfer)
                .then(
                    arg("port", port)
                        .executes(transfer)
                        .then(players().executes(transfer)),
                ),
        ),
    );
    commands.register(
        lit("dialog")
            .requires(2)
            .then(
                lit("show").then(
                    players().then(
                        arg("dialog", CommandArgument::Dialog)
                            .suggests(suggest_dialogs)
                            .executes(show_dialog),
                    ),
                ),
            )
            .then(lit("clear").then(players().executes(clear_dialog))),
    );
}

fn suggest_dialogs(_: &Game, _: usize, prefix: &str) -> Vec<Suggestion> {
    let dialogs = SyncedRegistry::get(DIALOGS).expect("vanilla registry");
    functions::complete(dialogs.entries.iter().copied(), prefix)
}

/// Reads the name of a registered dialog. Dialogs written out in the command
/// aren't checked yet, and a client drops its connection over a bad one, so
/// those are refused.
pub(super) fn parse_dialog<'a>(reader: &mut Cursor<'a>) -> Result<Argument<'a>, CommandError> {
    if reader.peek() == Some('{') {
        return Err(CommandError::with_args(
            "argument.resource_or_id.failed_to_parse",
            ["only registered dialogs are supported".into()],
            Some(reader.pos),
        ));
    }
    let id = arguments::normalise_id(arguments::parse_resource_location(reader)?);
    let index = SyncedRegistry::get(DIALOGS).and_then(|dialogs| dialogs.id_of(&id));
    match index {
        Some(index) => Ok(Argument::Int(index as i32)),
        None => Err(CommandError::with_args(
            "argument.resource_or_id.no_such_element",
            [id.into_owned().into(), DIALOGS.into()],
            Some(reader.pos),
        )),
    }
}

/// Sends one packet to the targets and says who got it: the name of the only
/// one, or how many there were.
fn send(
    game: &Game,
    source: Sender,
    ctx: &Context<'_>,
    packet: &impl Clientbound,
) -> Result<(TranslationArg, bool), CommandError> {
    let targets = match ctx.get("targets") {
        Some(Argument::Entity(selector, _)) => selector.select_players(game, source),
        _ => vec![game.players[source.player()?].conn],
    };
    let body = encode(packet);
    let mut last = None;
    for player in game.all_players().filter(|p| targets.contains(&p.conn)) {
        player.send_bytes(body.clone());
        last = Some(player);
    }
    let last = last.ok_or_else(|| CommandError::new("argument.entity.notfound.player"))?;
    ctx.result.set(Some(targets.len() as i32));
    Ok(match targets.len() {
        1 => (display_name(game.world.board(), last).into(), true),
        count => ((count as i32).into(), false),
    })
}

fn transfer(game: &mut Game, source: Sender, ctx: &Context<'_>) -> Result<(), CommandError> {
    let host = ctx.word("hostname");
    let port = match ctx.get("port") {
        Some(&Argument::Int(port)) => port as u16,
        _ => 25565,
    };
    let packet = Transfer {
        host,
        port,
        properties: &[],
    };
    let (who, single) = send(game, source, ctx, &packet)?;
    let key = if single {
        "commands.transfer.success.single"
    } else {
        "commands.transfer.success.multiple"
    };
    let args = [who, host.to_owned().into(), i32::from(port).into()];
    feedback(game, source, Text::translate(key, args));
    Ok(())
}

fn show_dialog(game: &mut Game, source: Sender, ctx: &Context<'_>) -> Result<(), CommandError> {
    let Some(&Argument::Int(dialog)) = ctx.get("dialog") else {
        unreachable!("the parser requires a dialog");
    };
    let (who, single) = send(game, source, ctx, &play::ShowDialog(dialog as u32))?;
    let key = if single {
        "commands.dialog.show.single"
    } else {
        "commands.dialog.show.multiple"
    };
    feedback(game, source, Text::translate(key, [who]));
    Ok(())
}

fn clear_dialog(game: &mut Game, source: Sender, ctx: &Context<'_>) -> Result<(), CommandError> {
    let (who, single) = send(game, source, ctx, &play::ClearDialog)?;
    let key = if single {
        "commands.dialog.clear.single"
    } else {
        "commands.dialog.clear.multiple"
    };
    feedback(game, source, Text::translate(key, [who]));
    Ok(())
}
