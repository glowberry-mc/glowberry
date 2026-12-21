//! Commands that can't answer on the tick they are given, because a worker
//! has yet to find something or a chunk has yet to load. The reply, the
//! result and any `execute store` follow when they finish.

use std::{rc::Rc, task::Poll};

use super::{chain::Store, *};
use crate::world::View;

/// A finished command's result, or why it failed.
pub(super) type Outcome = Result<i32, CommandError>;

pub(super) enum Job {
    Locate(locate::Search),
    Spread(spread::Spread),
}

impl Job {
    fn poll(&mut self, game: &mut Game, source: Sender) -> Poll<Outcome> {
        match self {
            Self::Locate(search) => search.poll(game, source),
            Self::Spread(spread) => spread.poll(game, source),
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
    match job.poll(game, source) {
        Poll::Ready(outcome) => ctx.result.set(Some(outcome?)),
        Poll::Pending => ctx.later.set(Some(job)),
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
    });
    true
}

impl Game {
    /// Moves every waiting command on, in the order they were given.
    pub(in crate::game) fn run_later(&mut self) {
        if self.later.is_empty() {
            return;
        }
        for mut command in std::mem::take(&mut self.later) {
            let source = command.source.enter(self);
            let outcome = match command.job.poll(self, source) {
                Poll::Pending => {
                    let dimension = command.source.dimension();
                    self.enter(dimension);
                    self.views_changed |= command.views(dimension).next().is_some();
                    self.later.push(command);
                    continue;
                }
                Poll::Ready(outcome) => outcome,
            };
            self.enter(command.source.dimension());
            self.views_changed = true;
            if let Some(store) = command.stores {
                store.write(self, outcome.as_ref().ok().copied());
            }
            if let Err(error) = outcome
                && !command.quiet
            {
                error.send(self, source, &command.input);
            }
        }
    }
}
