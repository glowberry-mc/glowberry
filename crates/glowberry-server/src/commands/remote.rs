//! Commands sent over RCON. They run as the console does, except that the
//! replies go back to the client and the log and operators see them as `Rcon`.
use std::{cell::RefCell, rc::Rc};

use super::*;
use tokio::sync::oneshot;

/// The most reply text kept for one command.
const MAX_REPLY: usize = 1024 * 1024;

/// Collects the replies to one command. Whatever still waits for a profile
/// lookup, chunks or a search holds on to it, and the client gets the text
/// when the last of them is done.
pub(in crate::game) type Capture = Rc<RefCell<Replies>>;

pub(in crate::game) struct Replies {
    client: Option<oneshot::Sender<String>>,
    text: String,
}

impl Drop for Replies {
    fn drop(&mut self) {
        if let Some(client) = self.client.take() {
            let _ = client.send(std::mem::take(&mut self.text));
        }
    }
}

/// Takes what the remote services have asked for since the last tick.
#[cfg(not(target_arch = "wasm32"))]
pub(in crate::game) fn poll(game: &mut Game, requests: &mut crate::remote::Requests) {
    use crate::remote::Request;
    report(game);
    // Only what is waiting now: new requests can't hold up the tick.
    for _ in 0..requests.len() {
        match requests.try_recv() {
            Ok(Request::Command { line, reply }) => run(game, &line, reply),
            Ok(Request::Management {
                calls,
                profiles,
                reply,
            }) => {
                let _ = reply.send(manage(game, calls, profiles));
            }
            Ok(Request::Players(reply)) => {
                let _ = reply.send(game.all_players().map(|p| p.name.clone()).collect());
            }
            Err(_) => return,
        }
    }
}

/// How long until the next report to management clients, if ever.
#[cfg(not(target_arch = "wasm32"))]
fn next_report(game: &Game) -> Option<std::time::Duration> {
    let interval = game.shared.config.status_heartbeat_interval.get();
    let interval = std::time::Duration::from_secs(interval.into());
    (!interval.is_zero()).then(|| interval.saturating_sub(game.heartbeat_at.elapsed()))
}

/// As [`next_report`], but `None` too while no client is there to read it.
#[cfg(not(target_arch = "wasm32"))]
pub(in crate::game) fn wanted_report(game: &Game) -> Option<std::time::Duration> {
    next_report(game).filter(|_| game.notices.are_heard())
}

/// Sends management clients the notices that no single change sets off.
#[cfg(not(target_arch = "wasm32"))]
fn report(game: &mut Game) {
    if next_report(game).is_some_and(|wait| wait.is_zero()) {
        game.heartbeat_at = crate::host::Instant::now();
        game.notices
            .send_with("server/status", || super::management::status(game));
    }
    if game.saving && !game.is_saving() {
        game.saving = false;
        game.notices.send("server/saved");
    }
}

/// The most players looked up for one message.
#[cfg(not(target_arch = "wasm32"))]
const MAX_LOOKUPS: usize = 64;

/// Runs a batch of management calls. `looked_up` holds the players an earlier
/// attempt asked for.
#[cfg(not(target_arch = "wasm32"))]
fn manage(
    game: &mut Game,
    calls: Vec<crate::remote::Call>,
    looked_up: Option<(u64, Vec<profiles::Profile>)>,
) -> crate::remote::Outcome {
    use super::management::{Action, lists, unknown_profiles};
    use crate::remote::Outcome;
    game.note_command();
    game.enter(Dimension::Overworld);
    if let Some((joins, found)) = looked_up {
        for profile in found {
            profiles::remember_lookup(game, joins, profile);
        }
    } else {
        let unknown = calls.iter();
        let unknown = unknown.flat_map(|call| unknown_profiles(game, call.method, &call.param));
        let unknown: Vec<_> = unknown.take(MAX_LOOKUPS).collect();
        if !unknown.is_empty() {
            return Outcome::Unknown(calls, unknown, game.profiles.joins);
        }
    }
    lists(game, |admin| admin.batch(true));
    let run = |call: &crate::remote::Call| match call.method.action {
        Action::Call(run) | Action::CallWithProfiles(run) => run(game, &call.param),
        Action::Notice => unreachable!("refused before it got here"),
    };
    let results = calls.iter().map(run).collect();
    lists(game, |admin| admin.batch(false));
    Outcome::Done(results)
}

#[cfg(not(target_arch = "wasm32"))]
fn run(game: &mut Game, line: &str, reply: oneshot::Sender<String>) {
    let replies = Replies {
        client: Some(reply),
        text: String::new(),
    };
    *game.capture.get_mut() = Some(Rc::new(RefCell::new(replies)));
    game.note_command();
    game.enter(Dimension::Overworld);
    let input = line.strip_prefix('/').unwrap_or(line);
    dispatch(game, Sender::Console, input, 4);
    finish(game);
}

#[cfg(test)]
pub(super) fn answer(game: &mut Game, line: &str) -> String {
    let (reply, mut answer) = oneshot::channel();
    run(game, line, reply);
    answer.try_recv().unwrap()
}

/// Sends the collected text, unless the command is still waiting.
pub(super) fn finish(game: &mut Game) {
    game.capture.take();
}

/// Answers the console, or the RCON client whose command is running.
pub(super) fn console_reply(game: &Game, message: &Text) {
    let capture = game.capture.borrow();
    let Some(capture) = capture.as_ref() else {
        return log_message(message);
    };
    let text = &mut capture.borrow_mut().text;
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
