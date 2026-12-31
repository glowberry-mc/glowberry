//! Commands that can't answer on the tick they are given, because a worker
//! has yet to find something or a chunk has yet to load. The reply, the
//! result and any `execute store` follow when they finish.

use std::{rc::Rc, task::Poll};

use super::{chain::Store, voice::Voice, *};
use crate::game::Event;
use crate::world::{View, chunk::ChunkPos};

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
    /// A chunk that a command block's chain runs into.
    Load(ChunkPos),
    Locate(locate::Search),
    Loot(Box<loot::Search>),
    Spread(spread::Spread),
    /// A request to the data packs, by its number.
    Packs(u32),
    Edit(edit::Edit),
    Place(place::Place),
    Structures(structures::Work),
    /// A placement and the sender's subsequent chat packets, with their admission permits.
    Template(Box<structures::Work>, Vec<Event>),
}

impl Job {
    /// `reads` is how many more chunks may be asked for.
    fn poll(&mut self, game: &mut Game, source: Sender, reads: &mut usize) -> Poll<Outcome> {
        match self {
            Self::Load(pos) if game.world.loaded(*pos).is_some() => Poll::Ready(Ok(1)),
            Self::Load(pos) => {
                game.world.chunk(*pos);
                Poll::Pending
            }
            Self::Loot(search) => search.poll(game, source),
            Self::Locate(search) => search.poll(game, source, reads),
            Self::Spread(spread) => spread.poll(game, source, reads),
            Self::Packs(id) => datapacks::poll(game, source, *id),
            Self::Edit(edit) => edit.poll(game, source, reads),
            Self::Place(place) => place.poll(game, source, reads),
            Self::Template(work, _) => work.poll(game, source, reads),
            Self::Structures(work) => work.poll(game, source, reads),
        }
    }

    /// The chunks this has asked for and not yet looked at.
    fn reading(&self) -> usize {
        match self {
            Self::Load(_) | Self::Packs(_) | Self::Loot(_) => 0,
            Self::Locate(search) => search.reading(),
            Self::Spread(spread) => spread.reading(),
            Self::Edit(_) | Self::Place(_) | Self::Structures(_) | Self::Template(..) => {
                self.edit().map_or(0, edit::Edit::reading)
            }
        }
    }

    /// The chunks it needs beyond those round one place.
    fn edit(&self) -> Option<&edit::Edit> {
        match self {
            Self::Edit(edit) => Some(edit),
            Self::Place(place) => place.edit(),
            Self::Structures(work) => work.edit(),
            Self::Template(work, _) => work.edit(),
            _ => None,
        }
    }
}

/// A command that has to wait, and what it leaves waiting.
pub(super) struct Held {
    pub(super) source: chain::Source,
    pub(super) input: String,
    /// A failed branch of a fork says nothing.
    pub(super) quiet: bool,
    pub(super) stores: Option<Rc<Store>>,
    pub(super) job: Job,
    /// The rest of its function, and whether the outcome is what that
    /// returns.
    pub(super) then: Option<(Box<run::Run>, bool)>,
}

/// A command under way.
pub(in crate::game) struct Later {
    held: Held,
    /// The chunks last kept loaded for it.
    kept: Vec<View>,
    /// Where the replies go if it came over RCON.
    capture: Option<remote::Capture>,
    /// The command block or cart that gave it.
    voice: Option<Rc<Voice>>,
}

impl Later {
    pub(in crate::game) fn waiting_for_template(
        &mut self,
        conn: ConnId,
    ) -> Option<&mut Vec<Event>> {
        match &mut self.held.job {
            Job::Template(_, packets) if self.held.source.reply == Some(conn) => Some(packets),
            _ => None,
        }
    }

    fn release_chat(&mut self, following: &mut Vec<Event>) {
        if let Job::Template(_, packets) = &mut self.held.job {
            following.append(packets);
        }
    }

    /// The chunks this command needs loaded in `dimension`.
    pub(in crate::game) fn views(&self, dimension: Dimension) -> impl Iterator<Item = View> {
        let (one, many) = match &self.held.job {
            _ if self.held.source.dimension() != dimension => (None, None),
            &Job::Load(center) => (Some(View { center, radius: 1 }), None),
            Job::Packs(_) => (None, None),
            Job::Loot(search) => (search.load_view(), None),
            Job::Locate(search) => (search.load_view(), None),
            Job::Spread(spread) => (None, Some(spread.views())),
            Job::Edit(_) | Job::Place(_) | Job::Structures(_) | Job::Template(..) => (None, None),
        };
        // An edit can reach into other dimensions.
        let edit = self.held.job.edit().map(|edit| edit.views(dimension));
        one.into_iter()
            .chain(many.into_iter().flatten())
            .chain(edit.into_iter().flatten())
    }

    pub(in crate::game) fn is_in(&self, dimension: Dimension) -> bool {
        self.held.source.dimension() == dimension || self.views(dimension).next().is_some()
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
    let reading = waiting
        .iter()
        .map(|command| command.held.job.reading())
        .sum();
    READS.saturating_sub(reading)
}

/// Runs a job as far as it goes now. What is left waits in the context for
/// whoever ran the command to [`queue`].
pub(super) fn start(
    game: &mut Game,
    source: Sender,
    ctx: &Context<'_>,
    mut job: Job,
) -> Result<i32, CommandError> {
    // Moving a player can renumber the list a plain sender indexes.
    let source = Sender::Branch(chain::Source::new(game, source));
    let room = room(game);
    // Asks for nothing it won't be here to look at.
    let mut reads = room.as_ref().map_or(0, |()| reads_left(&game.later));
    match job.poll(game, source, &mut reads) {
        Poll::Ready(outcome) => return outcome,
        Poll::Pending => {
            room?;
            ctx.later.set(Some(job));
        }
    }
    Ok(0)
}

/// Takes on a command that `ctx` was left waiting for.
pub(super) fn queue(game: &mut Game, source: chain::Source, ctx: &Context<'_>, input: &str) {
    if let Some(job) = ctx.later.take() {
        let held = Held {
            source,
            input: input.to_owned(),
            quiet: false,
            stores: None,
            job,
            then: None,
        };
        hold(game, held);
    }
}

/// Runs a job that no command line asked for, and has what is left wait. It
/// runs even without [`room`] for that, so one that can't take back what it
/// does before it waits has to ask first.
pub(super) fn begin(game: &mut Game, source: chain::Source, mut job: Job) {
    let room = room(game);
    let mut reads = room.as_ref().map_or(0, |()| reads_left(&game.later));
    let sender = Sender::Branch(source);
    let failed = match (job.poll(game, sender, &mut reads), room) {
        (Poll::Ready(outcome), _) => outcome.err(),
        (Poll::Pending, Err(full)) => Some(full),
        (Poll::Pending, Ok(())) => {
            let held = Held {
                source,
                input: String::new(),
                quiet: false,
                stores: None,
                job,
                then: None,
            };
            return hold(game, held);
        }
    };
    if let Some(error) = failed {
        error.send(game, sender, "");
    }
}

pub(super) fn hold(game: &mut Game, held: Held) {
    game.later.push(Later {
        held,
        kept: Vec::new(),
        capture: game.capture.borrow().clone(),
        voice: game.voice.clone(),
    });
}

impl Game {
    /// Moves every waiting command on, in the order they were given.
    pub(in crate::game) fn run_later(&mut self) {
        if self.reloads.is_some() {
            datapacks::advance(self);
        }
        self.run_waiting();
        if self.reloads.is_some() {
            datapacks::settle(self, |game, id| {
                let jobs = game.later.iter().map(|command| &command.held.job);
                jobs.into_iter()
                    .any(|job| matches!(job, Job::Packs(asked) if *asked == id))
            });
        }
    }

    fn run_waiting(&mut self) {
        if self.later.is_empty() {
            return;
        }
        let mut following = Vec::new();
        let mut reads = reads_left(&self.later);
        for mut command in std::mem::take(&mut self.later) {
            let dimension = command.held.source.dimension();
            // A disconnected player cannot receive the loot. Drop their
            // continuation too, before polling can reserve another map.
            let gone = matches!(command.held.job, Job::Loot(_))
                && command
                    .held
                    .source
                    .reply
                    .is_some_and(|conn| !self.all_players().any(|p| p.conn == conn));
            if gone || !command.held.source.may_go_on(self) {
                command.release_chat(&mut following);
                // As a waiting profile lookup, it goes without a word.
                self.enter(dimension);
                if let Job::Loot(search) = &mut command.held.job {
                    search.release(self);
                }
                self.views_changed |= !command.kept.is_empty();
                if let Some(edit) = command.held.job.edit() {
                    edit.views_changed(self);
                }
                continue;
            }
            let source = command.held.source.enter(self);
            self.capture.get_mut().clone_from(&command.capture);
            self.voice.clone_from(&command.voice);
            let outcome = command.held.job.poll(self, source, &mut reads);
            self.enter(dimension);
            let Poll::Ready(outcome) = outcome else {
                if !command.views(dimension).eq(command.kept.iter().copied()) {
                    command.kept = command.views(dimension).collect();
                    self.views_changed = true;
                }
                self.capture.take();
                self.voice = None;
                self.later.push(command);
                continue;
            };
            self.views_changed |= !command.kept.is_empty();
            #[cfg(not(target_arch = "wasm32"))]
            self.note_command();
            command.release_chat(&mut following);
            let mut held = command.held;
            if let Job::Loot(search) = &mut held.job {
                search.release(self);
            }
            if let Some((run, _)) = &mut held.then {
                run.trace_result(&outcome);
            }
            let value = outcome.as_ref().ok().copied();
            if let Some(store) = held.stores
                && let Err(error) = store.write(self, value)
            {
                if let Some((mut run, _)) = held.then {
                    run.abort(self, error);
                } else {
                    error.send(self, source, &held.input);
                }
                self.capture.take();
                self.voice = None;
                continue;
            }
            if let Err(error) = outcome
                && !held.quiet
            {
                error.send(self, source, &held.input);
            }
            let count = |outcome| {
                if let Some(voice) = &command.voice {
                    voice.count(outcome);
                }
            };
            if let Some((run, returning)) = held.then {
                run.resume(self, value, returning, &mut { count });
                self.enter(dimension);
            } else {
                count(value);
            }
            self.capture.take();
            self.voice = None;
        }
        self.resume_posts();
        for event in following {
            self.handle(event);
        }
    }
}

#[cfg(test)]
mod tests;
