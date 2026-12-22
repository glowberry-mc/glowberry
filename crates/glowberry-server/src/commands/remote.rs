//! Commands sent over RCON. They run as the console does, except that the
//! replies go back to the client and the log and operators see them as `Rcon`.
use super::*;
use tokio::sync::oneshot;

/// The most reply text kept for one command.
const MAX_REPLY: usize = 1024 * 1024;

/// Collects the replies to one command. A command waiting for a profile
/// lookup keeps it until the lookup ends.
pub(in crate::game) struct Capture {
    reply: oneshot::Sender<String>,
    text: String,
}

/// Takes what the remote services have asked for since the last tick.
#[cfg(not(target_arch = "wasm32"))]
pub(in crate::game) fn poll(game: &mut Game, requests: &mut crate::remote::Requests) {
    use crate::remote::Request;
    // Only what is waiting now: new requests can't hold up the tick.
    for _ in 0..requests.len() {
        match requests.try_recv() {
            Ok(Request::Command { line, reply }) => run(game, &line, reply),
            Ok(Request::Players(reply)) => {
                let _ = reply.send(game.all_players().map(|p| p.name.clone()).collect());
            }
            Err(_) => return,
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn run(game: &mut Game, line: &str, reply: oneshot::Sender<String>) {
    let text = String::new();
    *game.capture.get_mut() = Some(Capture { reply, text });
    game.enter(Dimension::Overworld);
    let input = line.strip_prefix('/').unwrap_or(line);
    dispatch(game, Sender::Console, input, 4, None);
    finish(game);
}

/// Sends the collected text, unless the command is still waiting.
pub(super) fn finish(game: &mut Game) {
    if let Some(Capture { reply, text }) = game.capture.take() {
        let _ = reply.send(text);
    }
}

/// Answers the console, or the RCON client whose command is running.
pub(super) fn console_reply(game: &Game, message: &Text) {
    let mut capture = game.capture.borrow_mut();
    let Some(Capture { text, .. }) = capture.as_mut() else {
        return log_message(message);
    };
    text.push_str(&names::plain(message));
    text.truncate(text.floor_char_boundary(MAX_REPLY));
}

/// What the log and other players call whoever is at the console.
pub(super) fn console_name(game: &Game) -> &'static str {
    if game.capture.borrow().is_some() {
        "Rcon"
    } else {
        "Server"
    }
}
