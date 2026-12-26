//! Commands given by command blocks and command minecarts. Neither has a
//! chat to answer in: they keep the last thing their command said, and count
//! how often it succeeded.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use super::{later::Job, *};
use crate::world::chunk::ChunkPos;

/// The level their commands run at.
const LEVEL: u8 = 2;

/// What a command block or cart hears while its command runs. A command
/// that has to wait keeps hold of this until it has finished.
pub(in crate::game) struct Voice {
    name: Text,
    cart: Option<i32>,
    track: bool,
    successes: Cell<i32>,
    output: RefCell<Option<glowberry_nbt::Tag>>,
}

impl Voice {
    fn new(name: Text, cart: Option<i32>, track: bool) -> Rc<Self> {
        Rc::new(Self {
            name,
            cart,
            track,
            successes: Cell::new(0),
            output: RefCell::new(None),
        })
    }

    pub(super) fn name(&self) -> &Text {
        &self.name
    }

    pub(super) fn is_tracked(&self) -> bool {
        self.track
    }

    pub(super) fn count(&self, outcome: Option<i32>) {
        if outcome.is_some() {
            self.successes.set(self.successes.get() + 1);
        }
    }

    /// Only the last message is kept.
    pub(super) fn hear(&self, text: Text) {
        if self.track {
            let said = Text::plain(clock()).append(text);
            self.output.replace(Some(said.to_nbt()));
        }
    }

    pub(in crate::game) fn successes(&self) -> i32 {
        self.successes.get()
    }

    /// What the cart with this id has been told so far, if this is its voice.
    pub(in crate::game) fn told(&self, cart: i32) -> Option<glowberry_nbt::Tag> {
        let own = self.cart == Some(cart);
        own.then(|| self.output.borrow().clone()).flatten()
    }

    pub(in crate::game) fn take_output(&self) -> Option<glowberry_nbt::Tag> {
        self.output.take()
    }

    /// Whether a command still has to finish.
    pub(in crate::game) fn is_waiting(self: &Rc<Self>) -> bool {
        Rc::strong_count(self) > 1
    }
}

/// The time of day in UTC, as a message is stamped.
fn clock() -> String {
    let seconds = crate::host::system_time()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let [hour, minute, second] = [seconds / 3600 % 24, seconds / 60 % 60, seconds % 60];
    format!("[{hour:02}:{minute:02}:{second:02}] ")
}

/// Who gives a command, and where.
pub(in crate::game) struct Post {
    pub(in crate::game) name: Text,
    pub(in crate::game) track: bool,
    pub(in crate::game) pos: [f64; 3],
    pub(in crate::game) rot: [f32; 2],
    /// A cart is also `@s`.
    pub(in crate::game) entity_id: Option<i32>,
}

/// Runs a command for a block or a cart.
pub(in crate::game) fn perform(game: &mut Game, post: Post, command: &str) -> Rc<Voice> {
    #[cfg(test)]
    if let Some(trace) = &mut game.world.trace {
        trace.push(crate::world::Traced::Command(post.pos, command.into()));
    }
    let voice = Voice::new(post.name, post.entity_id, post.track);
    game.voice = Some(Rc::clone(&voice));
    let source = Sender::Branch(chain::Source::at_post(
        game,
        post.pos,
        post.rot,
        post.entity_id,
    ));
    let input = command.strip_prefix('/').unwrap_or(command);
    let parsed = game.commands.dispatcher.parse(input, 0, LEVEL);
    match parsed.execute {
        Some(execute) if parsed.cursor == input.len() => {
            run::line(game, source, input, &parsed.context, execute, |outcome| {
                voice.count(outcome)
            });
        }
        _ => parsed.error(input).send(game, source, input),
    }
    game.voice = None;
    voice
}

/// Has a chunk loaded for a chain that runs into it. Returns nothing when
/// too much is waiting already.
pub(in crate::game) fn wait_for_chunk(game: &mut Game, pos: ChunkPos) -> Option<Rc<Voice>> {
    later::room(game).ok()?;
    let voice = Voice::new(Text::default(), None, false);
    game.voice = Some(Rc::clone(&voice));
    let held = later::Held {
        source: chain::Source::at_post(game, [0.; 3], [0.; 2], None),
        input: String::new(),
        quiet: true,
        stores: None,
        job: Job::Load(pos),
        then: None,
    };
    later::hold(game, held);
    game.voice = None;
    Some(voice)
}

/// Tells an operator what became of their edit.
pub(in crate::game) fn confirm_edit(game: &Game, index: usize, command: &str) {
    if command.is_empty() {
        return;
    }
    let works = game
        .world
        .game_rules()
        .get_bool("minecraft:command_blocks_work", true);
    let key = if works {
        "advMode.setCommand.success"
    } else {
        "advMode.setCommand.disabled"
    };
    let command = Text::plain(command.to_owned());
    system(&game.players[index], Text::translate(key, [command.into()]));
}

pub(in crate::game) fn refuse_edit(game: &Game, index: usize) {
    system(
        &game.players[index],
        Text::translate("advMode.notAllowed", []),
    );
}
