//! `/setblock`, `/fill` and `/clone`, built to the recordings of
//! `tools/admin-probe/world_edit.py` and the `edits.txt` layouts of
//! `tools/redstone-probe`.
//!
//! Vanilla only needs the corners of a box to be loaded and reads whatever
//! lies between them while its tick waits. Here the command waits instead.

use std::task::Poll;

use glowberry_block_updates::scheduled::TickStorage;
use glowberry_data::{BlockId, BlockState, FluidId, property::WATERLOGGED};
use glowberry_nbt::Compound;
use glowberry_protocol::packets::block::BlockPos;

use super::{
    later::{Job, Outcome},
    world::{bounding_box, box_volume, check_pos_loaded, resolve_block_pos, store_data},
    *,
};
use crate::{
    block::{self, BlockWorld, Effect, flags, redstone},
    block_entity::BlockEntityData,
    world::{View, World, chunk::ChunkPos, palette::Blocks, scheduled::Kind},
};

/// Chunks one edit may read before it starts. All of them stay loaded until
/// the last one is in.
const CHUNKS: usize = 512;
const TOO_FAR: &str = "Too much of that area isn't loaded. Load some of it first.";
/// A chunk that failed to load stands in as air and is never saved, so what
/// an edit put there would be lost.
const UNREADABLE: &str = "Part of that area can't be read from disk, so nothing was changed.";

pub(super) fn register(commands: &mut Dispatcher) {
    let literal = Builder::literal;
    let argument = Builder::argument;

    commands.register(
        literal("setblock").requires(2).then(
            argument("pos", CommandArgument::BlockPos).then(
                argument("block", CommandArgument::BlockState)
                    .executes(setblock)
                    .then(literal("destroy").executes(setblock))
                    .then(literal("keep").executes(setblock))
                    .then(literal("replace").executes(setblock))
                    .then(literal("strict").executes(setblock)),
            ),
        ),
    );

    let modes = |branch: Builder| {
        ["outline", "hollow", "destroy", "strict"]
            .into_iter()
            .fold(branch.executes(fill), |branch, mode| {
                branch.then(literal(mode).executes(fill))
            })
    };
    commands.register(
        literal("fill").requires(2).then(
            argument("from", CommandArgument::BlockPos).then(
                argument("to", CommandArgument::BlockPos).then(
                    modes(argument("block", CommandArgument::BlockState))
                        .then(
                            literal("replace")
                                .executes(fill)
                                .then(modes(argument("filter", CommandArgument::BlockPredicate))),
                        )
                        .then(literal("keep").executes(fill)),
                ),
            ),
        ),
    );

    let moves = |branch: Builder| {
        ["force", "move", "normal"]
            .into_iter()
            .fold(branch.executes(clone), |branch, mode| {
                branch.then(literal(mode).executes(clone))
            })
    };
    let picks = |branch: Builder| {
        branch
            .executes(clone)
            .then(moves(literal("replace")))
            .then(moves(literal("masked")))
            .then(
                literal("filtered")
                    .then(moves(argument("filter", CommandArgument::BlockPredicate))),
            )
    };
    let destination =
        || picks(argument("destination", CommandArgument::BlockPos)).then(picks(literal("strict")));
    let corners = || {
        argument("begin", CommandArgument::BlockPos).then(
            argument("end", CommandArgument::BlockPos)
                .then(destination())
                .then(literal("to").then(
                    argument("targetDimension", CommandArgument::Dimension).then(destination()),
                )),
        )
    };
    commands.register(
        literal("clone").requires(2).then(corners()).then(
            literal("from")
                .then(argument("sourceDimension", CommandArgument::Dimension).then(corners())),
        ),
    );
}

/// A box of blocks, both corners included.
#[derive(Clone, Copy)]
pub(super) struct Area {
    pub min: BlockPos,
    pub max: BlockPos,
}

impl Area {
    pub fn new(a: BlockPos, b: BlockPos) -> Self {
        let (min, max) = bounding_box(a, b);
        Self { min, max }
    }

    pub fn volume(&self) -> i64 {
        box_volume(self.min, self.max)
    }

    fn size(&self) -> [usize; 3] {
        [
            self.max.x - self.min.x,
            self.max.y - self.min.y,
            self.max.z - self.min.z,
        ]
        .map(|n| n as usize + 1)
    }

    /// The block with this number in vanilla's order: along x, then y, then z.
    fn at(&self, index: usize) -> BlockPos {
        let [w, h, _] = self.size();
        BlockPos::new(
            self.min.x + (index % w) as i32,
            self.min.y + (index / w % h) as i32,
            self.min.z + (index / w / h) as i32,
        )
    }

    pub(super) fn cells(self) -> impl DoubleEndedIterator<Item = (usize, BlockPos)> {
        (0..self.volume() as usize).map(move |index| (index, self.at(index)))
    }

    /// The smallest box around both.
    pub(super) fn around(self, other: Self) -> Self {
        let (min, _) = bounding_box(self.min, other.min);
        let (_, max) = bounding_box(self.max, other.max);
        Self { min, max }
    }

    pub(super) fn contains(&self, pos: BlockPos) -> bool {
        (self.min.x..=self.max.x).contains(&pos.x)
            && (self.min.y..=self.max.y).contains(&pos.y)
            && (self.min.z..=self.max.z).contains(&pos.z)
    }

    fn surrounds(&self, pos: BlockPos) -> bool {
        (self.min.x + 1..self.max.x).contains(&pos.x)
            && (self.min.y + 1..self.max.y).contains(&pos.y)
            && (self.min.z + 1..self.max.z).contains(&pos.z)
    }

    pub(super) fn overlaps(&self, other: &Self) -> bool {
        self.min.x <= other.max.x
            && other.min.x <= self.max.x
            && self.min.y <= other.max.y
            && other.min.y <= self.max.y
            && self.min.z <= other.max.z
            && other.min.z <= self.max.z
    }

    fn reaches(&self, at: ChunkPos) -> bool {
        (self.min.x >> 4..=self.max.x >> 4).contains(&at.x)
            && (self.min.z >> 4..=self.max.z >> 4).contains(&at.z)
    }

    pub fn chunks(self) -> impl Iterator<Item = ChunkPos> {
        (self.min.x >> 4..=self.max.x >> 4)
            .flat_map(move |x| (self.min.z >> 4..=self.max.z >> 4).map(move |z| ChunkPos { x, z }))
    }
}

/// The chunks under these boxes, each of them once however many share it.
fn footprint(areas: &[(Dimension, Area)]) -> impl Iterator<Item = (Dimension, ChunkPos)> {
    let each = areas.iter().enumerate();
    each.flat_map(move |(index, &(dimension, area))| {
        let seen = move |at: ChunkPos| {
            let mut earlier = areas[..index].iter();
            earlier.any(|(there, area)| *there == dimension && area.reaches(at))
        };
        let fresh = area.chunks().filter(move |&at| !seen(at));
        fresh.map(move |at| (dimension, at))
    })
}

/// Refuses a box that holds more blocks than one command may change.
pub(super) fn check_volume(
    game: &Game,
    area: &Area,
    key: &'static str,
) -> Result<(), CommandError> {
    let limit = game.world.game_rules().max_block_modifications();
    let volume = area.volume();
    if volume > i64::from(limit) {
        return Err(CommandError::with_args(
            key,
            [limit.into(), volume.into()],
            None,
        ));
    }
    Ok(())
}

type Work = Box<dyn FnOnce(&mut Game, Sender) -> Outcome>;

/// An edit waiting for the chunks it reads and writes.
pub(super) struct Edit {
    /// Everything it touches, kept loaded until it runs. Empty if it never
    /// had to wait.
    chunks: Vec<(Dimension, ChunkPos)>,
    reading: usize,
    waiting: bool,
    work: Option<Work>,
}

/// Runs `work` once every chunk under `areas` is loaded, which is at once
/// unless a box has a gap in it. The work can enter other dimensions.
pub(super) fn when_loaded(
    game: &mut Game,
    source: Sender,
    ctx: &Context<'_>,
    areas: &[(Dimension, Area)],
    work: impl FnOnce(&mut Game, Sender) -> Outcome + 'static,
) -> Result<i32, CommandError> {
    let edit = Edit::new(game, areas, work)?;
    later::start(game, source, ctx, Job::Edit(edit))
}

impl Edit {
    /// Refuses boxes with more missing chunks than may be read for them, or
    /// with one that can't be read.
    pub fn new(
        game: &mut Game,
        areas: &[(Dimension, Area)],
        work: impl FnOnce(&mut Game, Sender) -> Outcome + 'static,
    ) -> Result<Self, CommandError> {
        let home = game.dimension();
        let mut missing = 0;
        let refusal = footprint(areas).find_map(|(dimension, at)| {
            game.enter(dimension);
            missing += usize::from(game.world.loaded(at).is_none());
            let unreadable = game.world.failed_to_load(at).then_some(UNREADABLE);
            unreadable.or((missing > CHUNKS).then_some(TOO_FAR))
        });
        game.enter(home);
        if let Some(refusal) = refusal {
            return Err(CommandError::new(refusal));
        }
        let chunks = match missing {
            0 => Vec::new(),
            _ => footprint(areas).collect(),
        };
        Ok(Self {
            chunks,
            reading: 0,
            waiting: false,
            work: Some(Box::new(work)),
        })
    }

    /// Test boxes already passed the edit budget. Each can add at most
    /// one chunk on every side, bounded by the batch size and box dimensions.
    /// Poll still checks every read for failure and limits concurrent IO.
    pub(super) fn with_test_neighbours(mut self, loads: &[(Dimension, Area)]) -> Self {
        self.chunks = footprint(loads).collect();
        self
    }

    pub fn poll(&mut self, game: &mut Game, source: Sender, reads: &mut usize) -> Poll<Outcome> {
        let home = game.dimension();
        // Reads it has already asked for are its own to use again.
        let room = *reads + self.reading;
        self.reading = 0;
        let mut ready = true;
        for &(dimension, at) in &self.chunks {
            game.enter(dimension);
            if game.world.failed_to_load(at) {
                *reads = room;
                self.views_changed(game);
                game.enter(home);
                return Poll::Ready(Err(CommandError::new(UNREADABLE)));
            }
            if game.world.loaded(at).is_some() {
                continue;
            }
            ready = false;
            if self.reading == room {
                break;
            }
            game.world.chunk(at);
            self.reading += 1;
        }
        *reads = room - self.reading;
        if !ready {
            if !std::mem::replace(&mut self.waiting, true) {
                self.views_changed(game);
            }
            game.enter(home);
            return Poll::Pending;
        }
        if self.waiting {
            self.views_changed(game);
        }
        let work = self.work.take().expect("an edit runs once");
        let outcome = work(game, source);
        game.enter(home);
        Poll::Ready(outcome)
    }

    /// Has every dimension it reads look again at what to keep loaded.
    pub fn views_changed(&self, game: &mut Game) {
        let home = game.dimension();
        for &dimension in Dimension::registered() {
            if self.chunks.iter().any(|&(there, _)| there == dimension) {
                game.enter(dimension);
                game.views_changed = true;
            }
        }
        game.enter(home);
    }

    pub fn reading(&self) -> usize {
        self.reading
    }

    pub fn views(&self, dimension: Dimension) -> impl Iterator<Item = View> {
        self.chunks
            .iter()
            .filter(move |(there, _)| *there == dimension)
            .map(|&(_, center)| View { center, radius: 1 })
    }
}

/// A bit for each block of a box, with nothing kept until one is set.
#[derive(Default)]
struct Marks(Vec<u64>);

impl Marks {
    fn set(&mut self, index: usize) {
        let word = index / 64;
        if self.0.len() <= word {
            self.0.resize(word + 1, 0);
        }
        self.0[word] |= 1 << (index % 64);
    }

    fn get(&self, index: usize) -> bool {
        self.0
            .get(index / 64)
            .is_some_and(|word| word & 1 << (index % 64) != 0)
    }
}

/// Which of the blocks already there an edit touches.
enum Pick {
    All,
    Air,
    Solid,
    Fits(BlockPredicate),
}

impl Pick {
    fn takes(&self, world: &World, pos: BlockPos) -> bool {
        match self {
            Self::All => true,
            Self::Air => world.block(pos).data().is_air(),
            Self::Solid => !world.block(pos).data().is_air(),
            Self::Fits(predicate) => predicate.matches(world, pos),
        }
    }

    fn filter(ctx: &Context<'_>) -> Option<Self> {
        match ctx.get("filter") {
            Some(Argument::BlockPredicate(predicate)) => Some(Self::Fits(predicate.clone())),
            _ => None,
        }
    }
}

/// What the block at `pos` would save, or `None` if its kind keeps no data.
/// One that has yet to be used counts as empty.
pub(super) fn contents(world: &World, pos: BlockPos) -> Option<Compound> {
    let kind = world.block(pos).block().data().block_entity_type()?;
    Some(match world.block_entity(pos) {
        Some(entity) => entity.data.save_nbt(pos, world.game_time()),
        None => {
            let blank = Box::new(Compound::new().with("id", kind.name()));
            BlockEntityData::from_nbt(blank).save_nbt(pos, world.game_time())
        }
    })
}

/// Edits blocks and delivers what that set off. Items a block at `emptied`
/// would have returned are lost with it.
fn act<R>(
    game: &mut Game,
    emptied: Option<BlockPos>,
    act: impl FnOnce(&mut BlockWorld<'_>) -> R,
) -> R {
    game.edit_blocks(|level| {
        let result = act(level);
        if emptied.is_some() {
            level.effects.retain(
                |effect| !matches!(effect, Effect::DropItem { pos, .. } if Some(*pos) == emptied),
            );
        }
        result
    })
}

/// Gives the block at `pos` the data a command says it holds. Returns
/// whether that changed anything.
fn load(game: &mut Game, pos: BlockPos, data: &Compound) -> bool {
    game.world.running_commands.retain(|(at, _)| *at != pos);
    let changed = store_data(game, pos, Box::new(data.clone()), &Compound::new());
    if changed {
        act(game, None, |level| {
            level.sync_block_entity(pos);
            if level.block(pos).block().data().has_analog_output() {
                redstone::notify_comparators(level, pos);
            }
        });
    }
    changed
}

/// Puts a block down with the data it should hold. Unless `flags` are the
/// strict ones it takes its shape from what is around it, and asks for the
/// ticks that calls for.
fn put(
    game: &mut Game,
    pos: BlockPos,
    state: BlockState,
    data: Option<&Compound>,
    given: &[(String, String)],
    flags: u32,
) -> bool {
    let old = game.world.block(pos);
    let changed = act(game, Some(pos), |level| {
        let shaped = match flags {
            flags::STRICT => state,
            _ => level.settled_by_neighbours(pos, state),
        };
        let state = if shaped.data().is_air() {
            state
        } else {
            shaped
        };
        // What was written out holds, whatever the neighbours say.
        let state = given.iter().fold(state, |state, (name, value)| {
            state.with_str(name, value).unwrap_or(state)
        });
        let changed = level.set_block(pos, state, flags);
        if flags != flags::STRICT && state.get(WATERLOGGED) == Some(true) {
            level.schedule_fluid(pos, FluidId::WATER, 5);
        }
        changed
    });
    let changed = changed | data.is_some_and(|data| load(game, pos, data));
    if changed
        && flags != flags::STRICT
        && game.rules.behaviour(old).notify_support_on_edit
        && old.block() != game.world.block(pos).block()
    {
        act(game, None, |level| {
            (level.behaviour(old).after_replacement)(level, pos, old, false);
        });
    }
    changed
}

/// Tells the blocks around `pos` about the one there now.
fn announce(game: &mut Game, pos: BlockPos) {
    act(game, None, |level| {
        let block: BlockId = level.block(pos).block();
        level.notify_neighbours(pos, block);
        if block.data().has_analog_output() {
            redstone::notify_comparators(level, pos);
        }
    });
}

fn block_argument(ctx: &Context<'_>) -> arguments::BlockInput {
    match ctx.get("block") {
        Some(Argument::BlockState(block)) => {
            let mut block = block.clone();
            if let Some(data) = &mut block.data {
                arguments::item_names(data);
            }
            block
        }
        _ => unreachable!(),
    }
}

fn setblock(game: &mut Game, source: Sender, ctx: &Context<'_>) -> Result<i32, CommandError> {
    let pos = resolve_block_pos(game, source, ctx, "pos").expect("pos argument");
    let block = block_argument(ctx);
    check_pos_loaded(game, pos)?;
    if game.world.failed_to_load(ChunkPos::of_block(pos)) {
        return Err(CommandError::new(UNREADABLE));
    }
    let failed = || CommandError::new("commands.setblock.failed");
    if ctx.has_literal("keep") && !Pick::Air.takes(&game.world, pos) {
        return Err(failed());
    }
    let destroy = ctx.has_literal("destroy");
    if destroy {
        game.demolish(pos);
    }
    let strict = ctx.has_literal("strict");
    let flags = if strict { flags::STRICT } else { flags::SEND };
    if !put(
        game,
        pos,
        block.state,
        block.data.as_deref(),
        &block.given,
        flags,
    ) && !destroy
    {
        return Err(failed());
    }
    if !strict {
        announce(game, pos);
    }
    feedback(
        game,
        source,
        Text::translate(
            "commands.setblock.success",
            [pos.x.into(), pos.y.into(), pos.z.into()],
        ),
    );
    Ok(1)
}

/// What a fill does with the blocks that aren't on the outside of its box.
#[derive(Clone, Copy, PartialEq)]
enum Inside {
    Same,
    Hollow,
    Untouched,
}

struct Fill {
    area: Area,
    state: BlockState,
    data: Option<Box<Compound>>,
    given: Vec<(String, String)>,
    pick: Pick,
    inside: Inside,
    destroy: bool,
    strict: bool,
}

fn in_fill_border(game: &Game, pos: BlockPos) -> bool {
    let chunk = ChunkPos::of_block(pos);
    let radius = u32::from(game.shared.config.view_distance.get()) + 2;
    (game.world.min_y()..=game.world.max_y()).contains(&pos.y)
        && game.players.iter().any(|player| {
            let centre = player.view.center;
            chunk.x.abs_diff(centre.x).max(chunk.z.abs_diff(centre.z)) <= radius
        })
}

fn fill(game: &mut Game, source: Sender, ctx: &Context<'_>) -> Result<i32, CommandError> {
    let from = resolve_block_pos(game, source, ctx, "from").expect("from argument");
    let to = resolve_block_pos(game, source, ctx, "to").expect("to argument");
    let area = Area::new(from, to);
    let volume = check_volume(game, &area, "commands.fill.toobig");
    for corner in [from, to] {
        // Vanilla keeps a square border two chunks beyond the server view.
        // Account for it when choosing the error, without loading extra chunks
        // or allowing any write to bypass the loaded-position check.
        if volume.is_err() && in_fill_border(game, corner) {
            continue;
        }
        check_pos_loaded(game, corner)?;
    }
    volume?;
    let block = block_argument(ctx);
    let work = Fill {
        area,
        state: block.state,
        data: block.data,
        given: block.given,
        pick: if ctx.has_literal("keep") {
            Pick::Air
        } else {
            Pick::filter(ctx).unwrap_or(Pick::All)
        },
        inside: if ctx.has_literal("hollow") {
            Inside::Hollow
        } else if ctx.has_literal("outline") {
            Inside::Untouched
        } else {
            Inside::Same
        },
        destroy: ctx.has_literal("destroy"),
        strict: ctx.has_literal("strict"),
    };
    let areas = [(game.dimension(), area)];
    when_loaded(game, source, ctx, &areas, move |game, source| {
        let count = work.run(game);
        if count == 0 {
            return Err(CommandError::new("commands.fill.failed"));
        }
        let text = Text::translate("commands.fill.success", [count.into()]);
        feedback(game, source, text);
        Ok(count)
    })
}

impl Fill {
    fn run(&self, game: &mut Game) -> i32 {
        let flags = if self.strict {
            flags::STRICT
        } else {
            flags::SEND
        };
        let mut count = 0;
        let mut unheard = Marks::default();
        for (index, pos) in self.area.cells() {
            let within = self.inside != Inside::Same && self.area.surrounds(pos);
            if within && self.inside == Inside::Untouched || !self.pick.takes(&game.world, pos) {
                continue;
            }
            let (state, data) = match within {
                true => (BlockState::AIR, None),
                false => (self.state, self.data.as_deref()),
            };
            let broke = self.destroy && game.demolish(pos);
            if put(game, pos, state, data, &self.given, flags) || broke {
                count += 1;
                if !self.strict {
                    unheard.set(index);
                }
            }
        }
        // Neighbours only hear once the whole box is in place.
        for (index, pos) in self.area.cells() {
            if unheard.get(index) {
                announce(game, pos);
            }
        }
        count
    }
}

/// The states of a box, as compact as a chunk's own sections.
struct Snapshot(Vec<Blocks>);

const PART: usize = 4096;

impl Snapshot {
    fn take(world: &World, area: Area) -> Self {
        let mut cells = area.cells().map(|(_, pos)| world.block(pos));
        let parts = (area.volume() as usize).div_ceil(PART);
        let mut buffer = [BlockState::AIR; PART];
        Self(
            (0..parts)
                .map(|_| {
                    buffer.fill_with(|| cells.next().unwrap_or(BlockState::AIR));
                    Blocks::from_entries(&buffer)
                })
                .collect(),
        )
    }

    fn get(&self, index: usize) -> BlockState {
        self.0[index / PART].get(index % PART)
    }
}

/// The order a clone puts blocks down in, so that what hangs on others
/// arrives after them.
#[derive(Clone, Copy, PartialEq)]
enum Turn {
    Full,
    Data,
    Rest,
}

impl Turn {
    fn of(state: BlockState) -> Self {
        if state.block().data().block_entity_type().is_some() {
            Self::Data
        } else if [state.data().collision, state.data().occlusion]
            .iter()
            .any(|shape| block::shape::is_full_block(shape.boxes()))
        {
            Self::Full
        } else {
            Self::Rest
        }
    }
}

struct Copy {
    from: (Dimension, Area),
    to: (Dimension, Area),
    pick: Pick,
    moves: bool,
    strict: bool,
}

fn clone(game: &mut Game, source: Sender, ctx: &Context<'_>) -> Result<i32, CommandError> {
    let home = game.dimension();
    let named = |key| Ok(ctx.dimension(key)?.unwrap_or(home));
    let (there, here) = (named("sourceDimension")?, named("targetDimension")?);
    let pos = |key| resolve_block_pos(game, source, ctx, key).expect("a position");
    let (begin, end, destination) = (pos("begin"), pos("end"), pos("destination"));
    let check = |game: &mut Game, dimension, pos| {
        if !game.is_open(dimension) {
            return Err(CommandError::new("argument.pos.unloaded"));
        }
        game.enter(dimension);
        let checked = check_pos_loaded(game, pos);
        game.enter(home);
        checked
    };
    check(game, there, begin)?;
    check(game, there, end)?;
    check(game, here, destination)?;
    let from = Area::new(begin, end);
    let [w, h, d] = from.size().map(|n| n as i32 - 1);
    let to = Area {
        min: destination,
        max: BlockPos::new(
            destination.x.saturating_add(w),
            destination.y.saturating_add(h),
            destination.z.saturating_add(d),
        ),
    };
    let moves = ctx.has_literal("move");
    if there == here && !moves && !ctx.has_literal("force") && from.overlaps(&to) {
        return Err(CommandError::new("commands.clone.overlap"));
    }
    check_volume(game, &from, "commands.clone.toobig")?;
    let work = Copy {
        from: (there, from),
        to: (here, to),
        pick: if ctx.has_literal("masked") {
            Pick::Solid
        } else {
            Pick::filter(ctx).unwrap_or(Pick::All)
        },
        moves,
        strict: ctx.has_literal("strict"),
    };
    let areas = [work.from, work.to];
    when_loaded(game, source, ctx, &areas, move |game, source| {
        let count = work.run(game);
        game.enter(home);
        if count == 0 {
            return Err(CommandError::new("commands.clone.failed"));
        }
        let text = Text::translate("commands.clone.success", [count.into()]);
        feedback(game, source, text);
        Ok(count)
    })
}

impl Copy {
    fn run(&self, game: &mut Game) -> i32 {
        let (there, from) = self.from;
        let (here, to) = self.to;
        game.enter(there);
        let states = Snapshot::take(&game.world, from);
        let mut skipped = Marks::default();
        if !matches!(self.pick, Pick::All) {
            for (index, pos) in from.cells() {
                if !self.pick.takes(&game.world, pos) {
                    skipped.set(index);
                }
            }
        }
        let picked = |index: &usize| !skipped.get(*index);
        // The data is read as each block goes in, unless the original will
        // have gone by then.
        let mut held: Vec<(usize, Compound)> = Vec::new();
        if self.moves || there == here && from.overlaps(&to) {
            for (index, pos) in from.cells().filter(|(index, _)| picked(index)) {
                held.extend(contents(&game.world, pos).map(|data| (index, data)));
            }
        }
        let ticks = pending_ticks(game, from);
        if self.moves {
            let last = |index: &usize| Turn::of(states.get(*index)) == Turn::Rest;
            let order = || {
                let loose = from.cells().rev().filter(|(index, _)| last(index));
                loose
                    .chain(from.cells().filter(|(index, _)| !last(index)))
                    .filter(|(index, _)| picked(index))
            };
            for (_, pos) in order() {
                set_aside(game, pos);
            }
            let flags = if self.strict {
                flags::STRICT
            } else {
                flags::DEFAULT
            };
            for (_, pos) in order() {
                act(game, Some(pos), |level| {
                    level.set_block(pos, BlockState::AIR, flags)
                });
            }
        }

        game.enter(here);
        let heights = game.world.min_y()..=game.world.max_y();
        let cells = || {
            to.cells()
                .filter(|(index, pos)| picked(index) && heights.contains(&pos.y))
        };
        let states = &states;
        let turn = |turn| cells().filter(move |(index, _)| Turn::of(states.get(*index)) == turn);
        let order = || {
            turn(Turn::Full)
                .chain(turn(Turn::Data))
                .chain(turn(Turn::Rest))
        };
        // Blocks that aren't there yet neither react nor let go of others.
        for (_, pos) in order().rev() {
            set_aside(game, pos);
        }
        let flags = if self.strict {
            flags::STRICT
        } else {
            flags::SEND
        };
        let mut count = 0;
        for (index, pos) in order() {
            count += 1;
            act(game, Some(pos), |level| {
                level.set_block(pos, states.get(index), flags)
            });
        }
        let mut held = held.into_iter().peekable();
        for (index, pos) in turn(Turn::Data) {
            let data = if self.moves || there == here && from.overlaps(&to) {
                while held.next_if(|(at, _)| *at < index).is_some() {}
                held.next_if(|(at, _)| *at == index).map(|(_, data)| data)
            } else {
                game.enter(there);
                let data = contents(&game.world, from.at(index));
                game.enter(here);
                data
            };
            if let Some(data) = data {
                load(game, pos, &data);
            }
        }
        if !self.strict {
            for (_, pos) in cells() {
                announce(game, pos);
            }
        }
        for (at, id, delay, priority) in ticks {
            let pos = BlockPos::new(
                at.x - from.min.x + to.min.x,
                at.y - from.min.y + to.min.y,
                at.z - from.min.z + to.min.z,
            );
            game.world
                .schedule_tick(Kind::Block, pos, id, delay, priority);
        }
        count
    }
}

/// Clears the way for a block that is about to go in.
fn set_aside(game: &mut Game, pos: BlockPos) {
    act(game, Some(pos), |level| level.set_aside(pos));
}

/// The block ticks waiting inside a box, which a clone takes along, in the
/// order they were asked for. Fluids start afresh where they land.
fn pending_ticks(game: &Game, area: Area) -> Vec<(BlockPos, u16, u32, i8)> {
    let now = game.world.game_time();
    let mut found = Vec::new();
    for at in area.chunks() {
        let Some(ticks) = game.world.ticks(at) else {
            continue;
        };
        ticks.for_each_pending(Kind::Block, at, now, |id, pos, delay, priority| {
            if area.contains(pos) {
                found.push((pos, id, delay.max(0) as u32, priority));
            }
        });
    }
    found
}

#[cfg(test)]
mod recorded;
#[cfg(test)]
mod tests;
