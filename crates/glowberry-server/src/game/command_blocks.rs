//! Runs command blocks and the chains behind them, and lets operators edit,
//! place and copy them.
//!
//! The engine decides when a block is due (`block::command`) and the command
//! runner carries its command out (`commands::voice`). This was written
//! against the `command_*` layouts of `tools/redstone-probe` and
//! `tools/admin-probe/command_blocks.py`.
//!
//! Vanilla holds its tick up for a command that needs a chunk, and for a
//! chain that runs into one that isn't loaded. Here the rest of the chain
//! waits instead and goes on when the command or the chunk is done.

use std::rc::Rc;

use glowberry_data::{
    block as blocks,
    property::{CONDITIONAL, FACING},
};
use glowberry_protocol::{
    item::{Component, ComponentType, CompoundData, EntityData as ItemData},
    packets::block::{CommandMode, SetCommandBlock},
};

use super::{commands::voice, redstone::Present, *};
use crate::{
    block::{
        command::{self, CommandSwitch, Trigger},
        flags, redstone, relative,
    },
    block_entity::{
        BlockEntityData,
        command::{CommandBlock, ID, Start},
    },
};

/// How far a chain has got.
#[derive(Clone, Copy)]
struct Walk {
    head: BlockPos,
    /// The tick it set off on. All its blocks count as having run then.
    started: i64,
    at: BlockPos,
    /// Where the block at `at` pointed before its command ran.
    way: Direction,
    /// How many more blocks it may visit.
    left: i32,
}

/// A command block or cart whose command, or the rest of whose chain, waits.
pub(super) struct Waiting {
    dimension: Dimension,
    voice: Rc<voice::Voice>,
    then: Then,
}

enum Then {
    /// The block at `at` finishes the run with this number and passes the
    /// chain on, unless it was replaced.
    Finish(Walk, u32),
    /// The chunk at `at` is in, so the chain visits it.
    Visit(Walk),
    /// The cart with this id finishes the command it was given at a tick.
    Cart(i32, i64),
}

/// What a chain does after a block.
enum Next {
    On,
    Stop,
    /// It waits in `Game::posts`.
    Wait,
}

/// The way a command block looks. One that points up or down looks east.
fn rotation(facing: Direction) -> [f32; 2] {
    let yaw = match facing {
        Direction::South => 0.,
        Direction::West => 90.,
        Direction::North => 180.,
        _ => -90.,
    };
    [yaw, 0.]
}

impl Game {
    pub(super) fn edit_blocks<T>(&mut self, edit: impl FnOnce(&mut BlockWorld<'_>) -> T) -> T {
        let view = Present {
            entities: &self.entities,
            players: &self.players,
        };
        let mut level =
            BlockWorld::new(&mut self.world, &self.rules, &mut self.changes).with_entities(&view);
        let done = edit(&mut level);
        let effects = level.effects;
        self.apply_effects(effects);
        done
    }

    /// Runs the command block at `pos`, whose scheduled tick came due.
    pub(super) fn run_command_block(&mut self, pos: BlockPos) {
        let state = self.world.block(pos);
        let level = BlockWorld::new(&mut self.world, &self.rules, &mut self.changes);
        let trigger = Trigger::of(&level, state);
        let met = command::condition(&level, pos, state);
        let Some(block) = self.world.command_block(pos) else {
            return;
        };
        let switch = block.switch();
        let empty = block.orders.command.is_empty();
        match trigger {
            None | Some(Trigger::Chain) => return,
            Some(Trigger::Impulse) => {}
            Some(Trigger::Repeat) => {
                let dimension = self.dimension();
                if self.posts.iter().any(|post| {
                    let head = match &post.then {
                        Then::Finish(walk, run) if self.is_running(*run) => walk.head,
                        Then::Visit(walk) => walk.head,
                        _ => return false,
                    };
                    post.dimension == dimension && head == pos
                }) {
                    self.repeat(pos, state, switch);
                    return;
                }
                // It goes by what the condition was a tick ago.
                self.set_met(pos, switch, met);
            }
        }
        if switch.met {
            let walk = Walk {
                head: pos,
                started: self.world.game_time(),
                at: pos,
                way: command::facing(state),
                left: self
                    .world
                    .game_rules()
                    .get_int("minecraft:max_command_sequence_length", 65536),
            };
            let next = if empty {
                self.set_successes(pos, 0);
                Next::On
            } else {
                self.give_command(walk, state)
            };
            if matches!(next, Next::On) {
                self.walk_chain(walk);
            }
        } else if command::is_conditional(state) {
            self.set_successes(pos, 0);
        }
        self.repeat(pos, state, switch);
        self.edit_blocks(|level| redstone::notify_comparators(level, pos));
    }

    fn set_met(&mut self, pos: BlockPos, switch: CommandSwitch, met: bool) {
        if switch.met != met
            && let Some(block) = self.world.command_block_mut(pos)
        {
            block.met = met;
        }
    }

    fn set_successes(&mut self, pos: BlockPos, successes: i32) {
        if self
            .world
            .command_block(pos)
            .is_some_and(|block| block.orders.successes != successes)
            && let Some(block) = self.world.command_block_mut(pos)
        {
            block.orders.successes = successes;
        }
    }

    /// Asks for a repeating block's next tick. `state` and `switch` are what
    /// it was before its command. A block that replaced itself still asks for
    /// one under its old id, as in vanilla.
    fn repeat(&mut self, pos: BlockPos, state: BlockState, switch: CommandSwitch) {
        self.edit_blocks(|level| {
            if Trigger::of(level, state) != Some(Trigger::Repeat) {
                return;
            }
            let now = level.world().and_then(|world| world.command_block(pos));
            let switch = match now {
                Some(block) if level.block(pos).block() == state.block() => block.switch(),
                _ => switch,
            };
            if switch.active() {
                level.schedule_tick_as(pos, state.block(), 1, 0);
            }
        });
    }

    /// Visits the blocks after `walk.at` in turn.
    fn walk_chain(&mut self, mut walk: Walk) {
        while walk.left > 0 {
            walk.left -= 1;
            walk.at = relative(walk.at, walk.way);
            match self.visit(&mut walk) {
                Next::On => {}
                Next::Stop | Next::Wait => return,
            }
        }
        tracing::warn!(
            head = ?walk.head,
            "a command block chain stopped at max_command_sequence_length"
        );
    }

    fn visit(&mut self, walk: &mut Walk) -> Next {
        let pos = walk.at;
        let chunk = ChunkPos::of_block(pos);
        if self.world.loaded(chunk).is_none() {
            let Some(voice) = voice::wait_for_chunk(self, chunk) else {
                return Next::Stop;
            };
            return self.hold_chain(Then::Visit(*walk), voice);
        }
        let state = self.world.block(pos);
        let level = BlockWorld::new(&mut self.world, &self.rules, &mut self.changes);
        if Trigger::of(&level, state) != Some(Trigger::Chain) {
            return Next::Stop;
        }
        let met = command::condition(&level, pos, state);
        let Some(switch) = self.world.command_block(pos).map(CommandBlock::switch) else {
            return Next::Stop;
        };
        walk.way = command::facing(state);
        if !switch.active() {
            return Next::On;
        }
        self.set_met(pos, switch, met);
        if met {
            match self.give_command(*walk, state) {
                Next::On => {}
                next => return next,
            }
        } else {
            self.set_successes(pos, 0);
        }
        self.edit_blocks(|level| redstone::notify_comparators(level, pos));
        Next::On
    }

    /// Runs the command of the block at `walk.at`, unless it has already run
    /// this tick.
    fn give_command(&mut self, walk: Walk, state: BlockState) -> Next {
        let works = self
            .world
            .game_rules()
            .get_bool("minecraft:command_blocks_work", true);
        let pos = walk.at;
        let Some(block) = self.world.command_block_mut(pos) else {
            return Next::Stop;
        };
        let command = match block.orders.start(walk.started, works) {
            Start::Already => return Next::Stop,
            Start::Nothing => return Next::On,
            Start::Run(command) => command,
        };
        let name = block.name.clone();
        let post = voice::Post {
            name: name.map_or_else(|| Text::plain("@"), Text::from_nbt),
            track: block.orders.track,
            pos: [pos.x, pos.y, pos.z].map(|n| f64::from(n) + 0.5),
            rot: rotation(command::facing(state)),
            entity_id: None,
        };
        self.command_runs = self.command_runs.wrapping_add(1);
        let run = self.command_runs;
        self.world.running_commands.push((pos, run));
        let voice = voice::perform(self, post, &command);
        if voice.is_waiting() {
            return self.hold_chain(Then::Finish(walk, run), voice);
        }
        self.end_run(run);
        // Whatever the command did, the same kind of block takes its result.
        if self.world.block(pos).block() == state.block() {
            self.finish_command(pos, walk.started, &voice);
        }
        Next::On
    }

    /// Whether the block that began a run is still there.
    fn is_running(&self, run: u32) -> bool {
        self.world.running_commands.iter().any(|&(_, id)| id == run)
    }

    /// Ends a run and says whether its block was still there.
    fn end_run(&mut self, run: u32) -> bool {
        let there = self.is_running(run);
        self.world.running_commands.retain(|&(_, id)| id != run);
        there
    }

    /// Notes how the command of the block at `pos` went.
    fn finish_command(&mut self, pos: BlockPos, at: i64, voice: &voice::Voice) {
        if let Some(block) = self.world.command_block_mut(pos) {
            block
                .orders
                .finish(at, voice.successes(), voice.take_output());
        }
    }

    fn hold_chain(&mut self, then: Then, voice: Rc<voice::Voice>) -> Next {
        self.posts.push(Waiting {
            dimension: self.dimension(),
            voice,
            then,
        });
        Next::Wait
    }

    pub(super) fn hold_cart(&mut self, id: i32, at: i64, voice: Rc<voice::Voice>) {
        self.hold_chain(Then::Cart(id, at), voice);
    }

    pub(super) fn is_cart_waiting(&self, id: i32) -> bool {
        self.posts
            .iter()
            .any(|post| matches!(post.then, Then::Cart(cart, _) if cart == id))
    }

    /// Goes on with the blocks and carts whose command or chunk is ready.
    pub(super) fn resume_posts(&mut self) {
        if self.posts.is_empty() {
            return;
        }
        let here = self.dimension();
        for post in std::mem::take(&mut self.posts) {
            if post.voice.is_waiting() {
                self.posts.push(post);
                continue;
            }
            if !self.is_open(post.dimension) {
                continue;
            }
            self.enter(post.dimension);
            let walk = match post.then {
                Then::Cart(id, at) => {
                    self.finish_cart_command(id, at, &post.voice);
                    continue;
                }
                Then::Finish(walk, run) => {
                    if !self.end_run(run) {
                        continue;
                    }
                    self.finish_command(walk.at, walk.started, &post.voice);
                    self.edit_blocks(|level| redstone::notify_comparators(level, walk.at));
                    walk
                }
                Then::Visit(mut walk) => match self.visit(&mut walk) {
                    Next::On => walk,
                    Next::Stop | Next::Wait => continue,
                },
            };
            self.walk_chain(walk);
        }
        self.enter(here);
    }

    /// Whether a player may see, place, break and edit command blocks.
    pub(super) fn is_builder(&self, index: usize) -> bool {
        let player = &self.players[index];
        player.game_mode == GameMode::Creative
            && self.commands.permission(&self.shared, player.uuid) >= 2
    }

    /// Fills in the editor on the screen of whoever clicked a command block.
    pub(super) fn show_command_block(&self, index: usize, pos: BlockPos) {
        if !self.is_builder(index) {
            return;
        }
        let Some(block) = self.world.command_block(pos) else {
            return;
        };
        self.players[index].send(&play::BlockEntityUpdate {
            pos,
            kind: kind(),
            tag: &glowberry_nbt::Tag::compound(block.editor()),
        });
    }

    /// Takes an edit from the editor. As in vanilla, the block can be any
    /// distance away.
    pub(super) fn edit_command_block(&mut self, index: usize, edit: SetCommandBlock) {
        if !self.is_builder(index) {
            voice::refuse_edit(self, index);
            return;
        }
        let pos = edit.pos;
        let old = self.world.block(pos);
        let Some(BlockEntityData::Command(mut block)) = self
            .world
            .command_block(pos)
            .is_some()
            .then(|| self.world.remove_block_entity(pos))
            .flatten()
        else {
            return;
        };
        let was_auto = std::mem::replace(&mut block.auto, edit.always_active);
        block.orders.replace(&edit.command, edit.track_output);
        let state = match edit.mode {
            CommandMode::Chain => blocks::CHAIN_COMMAND_BLOCK,
            CommandMode::Repeat => blocks::REPEATING_COMMAND_BLOCK,
            CommandMode::Impulse => blocks::COMMAND_BLOCK,
        }
        .with(FACING, command::facing(old))
        .and_then(|state| state.with(CONDITIONAL, edit.conditional))
        .expect("command blocks have both");
        let starts = edit.mode == CommandMode::Repeat && state.block() != old.block();
        self.edit_blocks(|level| {
            level.set_block(pos, state, flags::DEFAULT);
            let world = level.world_mut().expect("the world is live");
            let active = block.switch().active();
            world.set_block_entity(pos, BlockEntityData::Command(block));
            if starts && active {
                command::set_off(level, pos, state);
            } else {
                command::data_changed(level, pos, was_auto);
            }
        });
        voice::confirm_edit(self, index, &edit.command);
    }

    /// Gives a command block that was just placed what its item holds.
    /// Only operators get as far as placing one.
    pub(super) fn furnish_command_block(&mut self, pos: BlockPos, stack: Option<&ItemStack>) {
        let new = CommandBlock::new(self.world.block(pos).block());
        let mut block = match stack
            .and_then(|stack| crate::enchantments::component(stack, "minecraft:block_entity_data"))
        {
            Some(Some(Component::EntityData(saved))) if saved.kind == kind() => {
                let data = saved.data.as_compound();
                let mut block = CommandBlock::load(data.clone());
                block.auto |= new.auto && !data.contains("auto");
                block
            }
            _ => {
                let mut block = new;
                block.orders.track = self.world.game_rules().send_command_feedback();
                block
            }
        };
        if let Some(Some(Component::Text(name))) =
            stack.and_then(|stack| crate::enchantments::component(stack, "minecraft:custom_name"))
        {
            block.name = Some(name.clone());
        }
        self.edit_blocks(|level| {
            let state = level.block(pos);
            let world = level.world_mut().expect("the world is live");
            world.set_block_entity(pos, BlockEntityData::Command(Box::new(block)));
            command::data_changed(level, pos, false);
            command::power_changed(level, pos, state);
        });
    }

    /// A command block's item with the block's data on it, for an operator.
    pub(super) fn copy_command_block(&self, pos: BlockPos, stack: ItemStack) -> ItemStack {
        let Some(block) = self.world.command_block(pos) else {
            return stack;
        };
        let mut data = block.editor();
        for key in ["powered", "conditionMet"] {
            data.remove(key);
        }
        let component = |name| ComponentType::from_name(name).expect("a known component");
        let stack = match data.remove("CustomName") {
            Some(name) => stack.with_component(
                component("minecraft:custom_name"),
                Some(Component::Text(name)),
            ),
            None => stack,
        };
        let data = ItemData {
            kind: kind(),
            data: CompoundData::new(data),
        };
        stack.with_component(
            component("minecraft:block_entity_data"),
            Some(Component::EntityData(data)),
        )
    }

    /// Tells a command block that `/data`, `/setblock` or a clone has
    /// rewritten what it holds.
    pub(super) fn command_block_rewritten(&mut self, pos: BlockPos, was_auto: bool) {
        self.edit_blocks(|level| command::data_changed(level, pos, was_auto));
    }

    /// Whether the block at `pos` is a command block that needs no power.
    pub(super) fn is_always_active(&self, pos: BlockPos) -> bool {
        self.world
            .command_block(pos)
            .is_some_and(|block| block.auto)
    }
}

fn kind() -> i32 {
    glowberry_data::StaticRegistry::get("minecraft:block_entity_type")
        .and_then(|types| types.id_of(ID))
        .expect("command blocks have a type") as i32
}
