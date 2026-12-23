//! `/swing`. Built to the datapack probe's `swing` and `swing_turns`
//! recordings.
use super::{
    chain::{Body, Source},
    teleport::{name_of, pick},
    vanilla::ENTITIES,
    *,
};
use crate::game::effects::Living;
use glowberry_protocol::packets::block::Hand;

pub(super) const ANIMATIONS: [&str; 3] = ["none", "whack", "stab"];

/// A swing a command started. Nobody else keeps track of one.
pub(in crate::game) struct Swing {
    /// On the swinger's own clock.
    start: u64,
    duration: i32,
    player: bool,
}

pub(super) fn register(commands: &mut Dispatcher) {
    let literal = Builder::literal;
    let argument = Builder::argument;
    let mut targets = argument("targets", ENTITIES).executes(swing);
    for hand in ["mainhand", "offhand"] {
        let duration = argument("duration", CommandArgument::Time { min: 1 }).executes(swing);
        let animation = argument("animation", CommandArgument::SwingAnimation)
            .executes(swing)
            .then(duration);
        targets = targets.then(literal(hand).executes(swing).then(animation));
    }
    commands.register(literal("swing").requires(2).executes(swing).then(targets));
}

fn swing(game: &mut Game, sender: Sender, context: &Context<'_>) -> Result<(), CommandError> {
    let source = Source::new(game, sender);
    let targets = match context.get("targets") {
        targets @ Some(_) => pick(game, source, targets)?,
        None => {
            let own = Selector::parse(&mut Cursor::new("@s", 0), true, false, false)?;
            pick(game, source, Some(&Argument::Entity(own, true)))
                .map_err(|_| CommandError::new("permissions.requires.entity"))?
        }
    };
    let hand = if context.has_literal("offhand") {
        Hand::Off
    } else {
        Hand::Main
    };
    let animation = match context.get("animation") {
        Some(&Argument::Int(animation)) => animation,
        _ => 1,
    };
    let duration = match context.get("duration") {
        Some(&Argument::Int(duration)) => duration,
        _ => 6,
    };
    let clocks = game.swing_clocks();
    game.swings.retain(|_, swing| swing.under_way(clocks));
    let mut swung = Vec::new();
    for id in targets {
        if let Some(who) = Living::enter(game, id) {
            game.ordered_swing(who, hand, animation, duration);
            swung.push(id);
        }
    }
    game.enter(source.dimension());
    let text = match swung[..] {
        [] => return Err(CommandError::new("commands.swing.failed.notliving")),
        [one] => Text::translate("commands.swing.success.single", [name_of(game, one).into()]),
        _ => Text::translate(
            "commands.swing.success.multiple",
            [(swung.len() as i32).into()],
        ),
    };
    context.result.set(Some(swung.len() as i32));
    feedback(game, sender, text);
    Ok(())
}

impl Swing {
    fn under_way(&self, clocks: [u64; 2]) -> bool {
        clocks[usize::from(self.player)].wrapping_sub(self.start) <= self.duration as u64 / 2
    }
}

impl Game {
    /// A mob's and a player's, who swings on while the world is frozen.
    fn swing_clocks(&self) -> [u64; 2] {
        [self.world.game_time() as u64, self.ticks]
    }

    /// Starts a swing unless one from another tick has yet to get half way.
    fn ordered_swing(&mut self, who: Living, hand: Hand, animation: i32, duration: i32) {
        let id = who.id(self);
        let player = matches!(who, Living::Player(_));
        let clocks = self.swing_clocks();
        let now = clocks[usize::from(player)];
        // One from this very tick stands in nobody's way.
        if let Some(last) = self.swings.get(&id)
            && last.start != now
            && last.under_way(clocks)
        {
            return;
        }
        if self.swings.len() == self.swings.capacity() {
            // The longest take years, which few entities last.
            let mut swings = std::mem::take(&mut self.swings);
            swings.retain(|&id, _| Body::find(self, id).is_some());
            self.swings = swings;
        }
        let swing = Swing {
            start: now,
            duration,
            player,
        };
        self.swings.insert(id, swing);
        let swing = encode(&play::HandSwing {
            entity_id: id,
            hand,
            animation,
            duration,
        });
        match who {
            Living::Player(_) => {
                for other in self.players.iter().filter(|p| p.entity_id != id) {
                    other.send_bytes(swing.clone());
                }
            }
            _ => self.broadcast_entity(id, swing),
        }
    }
}
