//! Commands that can't answer on the tick they are given, because a worker
//! has yet to find something or a chunk has yet to load. The reply, the
//! result and any `execute store` follow when they finish.

use std::{rc::Rc, task::Poll};

use super::{chain::Store, *};
use crate::world::View;

/// The level every command here asks for, checked again before it goes on.
pub(super) const LEVEL: u8 = 2;
/// Commands that can wait at once. Vanilla holds its tick up for each one,
/// so nothing there can pile up.
const WAITING: usize = 16;
/// Chunks they can be waiting to read between them. Players' own chunks go
/// through the same queue.
const READS: usize = 16;
/// Said even by a fork, whose errors are otherwise dropped.
pub(super) const FULL: &str = "Too many commands are waiting. Try again shortly.";

/// A finished command's result, or why it failed.
pub(super) type Outcome = Result<i32, CommandError>;

pub(super) enum Job {
    Locate(locate::Search),
    Spread(spread::Spread),
}

impl Job {
    /// `reads` is how many more chunks may be asked for.
    fn poll(&mut self, game: &mut Game, source: Sender, reads: &mut usize) -> Poll<Outcome> {
        match self {
            Self::Locate(search) => search.poll(game, source, reads),
            Self::Spread(spread) => spread.poll(game, source, reads),
        }
    }

    /// The chunks this has asked for and not yet looked at.
    fn reading(&self) -> usize {
        match self {
            Self::Locate(search) => search.reading(),
            Self::Spread(spread) => spread.reading(),
        }
    }
}

/// A command under way.
pub(in crate::game) struct Later {
    source: chain::Source,
    input: String,
    /// A failed branch of a fork says nothing.
    quiet: bool,
    stores: Option<Rc<Store>>,
    job: Job,
    /// The chunks last kept loaded for it.
    kept: Vec<View>,
    /// Where the replies go if it came over RCON.
    capture: Option<remote::Capture>,
}

impl Later {
    /// The chunks this command needs loaded in `dimension`.
    pub(in crate::game) fn views(&self, dimension: Dimension) -> impl Iterator<Item = View> {
        let (one, many) = match &self.job {
            _ if self.source.dimension() != dimension => (None, None),
            Job::Locate(search) => (search.load_view(), None),
            Job::Spread(spread) => (None, Some(spread.views())),
        };
        one.into_iter().chain(many.into_iter().flatten())
    }

    pub(in crate::game) fn is_in(&self, dimension: Dimension) -> bool {
        self.source.dimension() == dimension
    }
}

/// Refuses a command that may have to wait when too many already are.
pub(super) fn room(game: &Game) -> Result<(), CommandError> {
    if game.later.len() < WAITING {
        Ok(())
    } else {
        Err(CommandError::new(FULL))
    }
}

fn reads_left(waiting: &[Later]) -> usize {
    let reading = waiting.iter().map(|command| command.job.reading()).sum();
    READS.saturating_sub(reading)
}

/// Runs a job as far as it goes now. What is left waits in the context for
/// whoever ran the command to [`queue`].
pub(super) fn start(
    game: &mut Game,
    source: Sender,
    ctx: &Context<'_>,
    mut job: Job,
) -> Result<(), CommandError> {
    // Moving a player can renumber the list a plain sender indexes.
    let source = Sender::Branch(chain::Source::new(game, source, ctx));
    let room = room(game);
    // Asks for nothing it won't be here to look at.
    let mut reads = room.as_ref().map_or(0, |()| reads_left(&game.later));
    match job.poll(game, source, &mut reads) {
        Poll::Ready(outcome) => ctx.result.set(Some(outcome?)),
        Poll::Pending => {
            room?;
            ctx.later.set(Some(job));
        }
    }
    Ok(())
}

/// Takes on a command that `ctx` was left waiting for.
pub(super) fn queue(
    game: &mut Game,
    source: chain::Source,
    ctx: &Context<'_>,
    input: &str,
    quiet: bool,
    stores: Option<Rc<Store>>,
) -> bool {
    let Some(job) = ctx.later.take() else {
        return false;
    };
    game.later.push(Later {
        source,
        input: input.to_owned(),
        quiet,
        stores,
        job,
        kept: Vec::new(),
        capture: game.capture.borrow().clone(),
    });
    true
}

impl Game {
    /// Moves every waiting command on, in the order they were given.
    pub(in crate::game) fn run_later(&mut self) {
        if self.later.is_empty() {
            return;
        }
        let mut reads = reads_left(&self.later);
        for mut command in std::mem::take(&mut self.later) {
            let dimension = command.source.dimension();
            if !command.source.may_go_on(self) {
                // As a waiting profile lookup, it goes without a word.
                self.enter(dimension);
                self.views_changed |= !command.kept.is_empty();
                continue;
            }
            let source = command.source.enter(self);
            self.capture.get_mut().clone_from(&command.capture);
            let outcome = command.job.poll(self, source, &mut reads);
            self.enter(dimension);
            let Poll::Ready(outcome) = outcome else {
                if !command.views(dimension).eq(command.kept.iter().copied()) {
                    command.kept = command.views(dimension).collect();
                    self.views_changed = true;
                }
                self.capture.take();
                self.later.push(command);
                continue;
            };
            self.views_changed |= !command.kept.is_empty();
            if let Some(store) = command.stores {
                store.write(self, outcome.as_ref().ok().copied());
            }
            if let Err(error) = outcome
                && !command.quiet
            {
                error.send(self, source, &command.input);
            }
            self.capture.take();
        }
    }
}

#[cfg(test)]
mod tests;
