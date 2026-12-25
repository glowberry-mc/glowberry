//! The loot tables, predicates, item modifiers and number providers that data
//! packs hold, and the ones a command writes out in place.
//!
//! Vanilla's own tables stay baked records that `crate::loot` walks. This is
//! for everything else: a definition is read into closures the first time
//! something uses it, and forgotten when the packs change. Loading a pack
//! reads all it holds first (`check`), so nothing here can be broken or go
//! round in circles by the time it runs. Built to the datapack probe's `loot`
//! recordings.

mod check;
mod conditions;
mod decode;
mod entity;
mod entries;
mod functions;
mod item;
mod numbers;
mod slots;
mod words;

use std::{
    any::Any,
    cell::{Cell, OnceCell, RefCell},
    collections::HashMap,
    rc::Rc,
};

use glowberry_data::{
    BlockState,
    definitions::{self, Found, Kind},
};
use glowberry_nbt::{Compound, Tag};
use glowberry_protocol::{item::ItemStack, packets::block::BlockPos};

use super::{Player, commands};
use crate::{
    container::enchanting::EnchantRandom,
    entity::{Entities, Slot, mob::Mob},
    loot::{ChestMaps, Context, LootRandom},
    world::World,
};

#[cfg(not(target_arch = "wasm32"))]
pub(crate) use check::check;
pub(in crate::game) use check::{fits, inline};
pub(crate) use conditions::Test;
pub(crate) use decode::identifier;
pub(in crate::game) use decode::{Decoder, registry};
pub(crate) use entries::{Out, Table};
pub(crate) use functions::{Changes, Stack};
pub(crate) use numbers::{Number, Numeric};

type Point = [f64; 3];

/// Somebody a definition can ask about.
#[derive(Clone, Copy)]
pub(crate) enum Who<'a> {
    Player(&'a Player),
    Slot(&'a Entities, Slot),
    /// A mob that is having its turn, so out of the pool's reach.
    Mob(&'a Mob),
}

/// Everybody involved.
#[derive(Clone, Copy, Default)]
pub(crate) struct Cast<'a> {
    pub this: Option<Who<'a>>,
    pub attacker: Option<Who<'a>>,
    pub direct: Option<Who<'a>>,
    /// The player who last hurt whoever died.
    pub hunter: Option<Who<'a>>,
    pub target: Option<Who<'a>>,
    /// Who used something on a mob or a block.
    pub user: Option<Who<'a>>,
    pub damage: Option<glowberry_data::DamageKind>,
    /// Whether that damage names nobody, though there is an attacker.
    pub unsourced: bool,
    /// The others around them, to look up riders and mounts in.
    pub players: &'a [Player],
    pub entities: Option<&'a Entities>,
}

impl<'a> Cast<'a> {
    pub fn around(players: &'a [Player], entities: &'a Entities) -> Self {
        Self {
            players,
            entities: Some(entities),
            ..Self::default()
        }
    }

    /// Whoever of them has this network id.
    pub fn find(&self, id: i32) -> Option<Who<'a>> {
        if let Some(player) = self.players.iter().find(|player| player.entity_id == id) {
            return Some(Who::Player(player));
        }
        let entities = self.entities?;
        Some(Who::Slot(entities, entities.by_id(id)?))
    }

    pub fn by(self, this: Who<'a>) -> Self {
        Self {
            this: Some(this),
            ..self
        }
    }
}

/// What a pack's table can look at that vanilla's baked ones have no use for.
#[derive(Clone, Copy, Default)]
pub(crate) struct Stage<'a> {
    pub cast: Cast<'a>,
    /// Where it happens, if not where the victim or the block is.
    pub origin: Option<Point>,
    pub tool: Option<&'a ItemStack>,
    /// All the block entity saves.
    pub block: Option<&'a Compound>,
}

impl<'a> Stage<'a> {
    /// Sets one up if packs bring anything that could look at it.
    pub fn when(set: impl FnOnce() -> Self) -> Option<Self> {
        definitions::any().then(set)
    }

    pub fn new(cast: Cast<'a>) -> Self {
        Self {
            cast,
            ..Self::default()
        }
    }

    /// A mob on its own, as when it drops something without dying.
    pub fn mob(players: &'a [Player], entities: &'a Entities, slot: Slot) -> Option<Self> {
        Self::when(|| {
            let cast = Cast::around(players, entities);
            Self::new(cast.by(Who::Slot(entities, slot)))
        })
    }

    /// Nobody, at a block.
    pub fn beside(pos: BlockPos) -> Option<Self> {
        Self::when(|| Self::default().at(super::survival::block_centre(pos)))
    }

    /// A block that goes by itself.
    pub fn block(world: &'a World, saved: Option<&'a Compound>) -> crate::loot::Staged<'a> {
        let stage = Self::when(|| Self {
            block: saved,
            ..Self::default()
        });
        stage.map(|stage| (world, stage))
    }

    pub fn at(self, origin: Point) -> Self {
        Self {
            origin: Some(origin),
            ..self
        }
    }

    pub fn with(self, tool: &'a ItemStack) -> Self {
        Self {
            tool: Some(tool),
            ..self
        }
    }
}

/// Everything a definition can ask about.
pub(crate) struct Scene<'a> {
    /// Where it happens.
    pub world: &'a World,
    /// Whose scores and command storage it reads.
    pub level: &'a World,
    pub cast: Cast<'a>,
    pub origin: Point,
    pub tool: Option<&'a ItemStack>,
    pub state: Option<BlockState>,
    /// The block entity's saved fields.
    pub block: Option<&'a Compound>,
    /// Blocks as they were before an explosion took them.
    pub block_at: Option<&'a dyn Fn(BlockPos) -> BlockState>,
    pub explosion: Option<f32>,
    pub luck: f32,
    /// Whether a fishing hook is in open water.
    pub open: Option<bool>,
    pub maps: Option<&'a ChestMaps>,
    /// What a baked table nested in a pack's needs.
    pub stock: Option<&'a Context<'a>>,
    /// Set by the one test that fails a whole command.
    pub failed: Cell<bool>,
}

impl<'a> Scene<'a> {
    pub fn new(world: &'a World, cast: Cast<'a>, origin: Point) -> Self {
        Self {
            world,
            level: world,
            cast,
            origin,
            tool: None,
            state: None,
            block: None,
            block_at: None,
            explosion: None,
            luck: 0.0,
            open: None,
            maps: None,
            stock: None,
            failed: Cell::new(false),
        }
    }

    /// The same for a baked table inside one from a pack.
    pub fn stage(&self) -> Stage<'a> {
        Stage {
            cast: self.cast,
            origin: Some(self.origin),
            tool: self.tool,
            block: self.block,
        }
    }

    pub fn state_at(&self, pos: BlockPos) -> BlockState {
        match self.block_at {
            Some(read) => read(pos),
            None => self.world.block(pos),
        }
    }

    /// Whether a test passes, for a caller that can't reach the level's
    /// randoms.
    pub fn passes(&self, test: &Test) -> Result<bool, Stopped> {
        // A copy, as one roll can lead to another.
        let mut rng = CHANCE.with_borrow(Clone::clone);
        let passes = self.roll(&mut rng, |roll| test.passes(roll));
        CHANCE.set(rng);
        passes
    }

    /// Runs `with` on this and a stream of randoms.
    pub fn roll<T>(
        &self,
        rng: &mut dyn LootRandom,
        with: impl FnOnce(&mut Roll<'_>) -> T,
    ) -> Result<T, Stopped> {
        limited(|| self.join(rng, with))
    }

    /// The same as part of a roll that has begun, which finds out itself
    /// whether it was stopped.
    pub fn join<T>(&self, rng: &mut dyn LootRandom, with: impl FnOnce(&mut Roll<'_>) -> T) -> T {
        with(&mut Roll { scene: self, rng })
    }
}

/// A definition at work.
pub(crate) struct Roll<'a> {
    pub scene: &'a Scene<'a>,
    rng: &'a mut dyn LootRandom,
}

impl Roll<'_> {
    /// Counts work done. Once a roll has done too much everything in it
    /// fails, and `limited` throws away what came of it.
    fn spend(&self, steps: u32) -> bool {
        spend(steps)
    }
}

impl EnchantRandom for Roll<'_> {
    fn below(&mut self, bound: u32) -> u32 {
        self.rng.below(bound)
    }
    fn fraction(&mut self) -> f32 {
        self.rng.fraction()
    }
}
impl LootRandom for Roll<'_> {}

/// How much one roll can do, and all of them in a tick. Vanilla's baked
/// tables count nothing, so they still work when a tick has none left.
const PER_ROLL: u32 = 200_000;
const PER_TICK: u32 = 1_000_000;
/// How many bytes of a definition can be gone through in one step.
const STEP: usize = 64;
/// The most stacks one roll can come to.
const STACKS: u32 = 8_192;

thread_local! {
    static TICK: Cell<u32> = const { Cell::new(PER_TICK) };
    static NOW: Cell<Budget> = const { Cell::new(Budget::NONE) };
    static CACHE: RefCell<Cache> = RefCell::default();
    static CHANCE: RefCell<crate::rng::Rng> = RefCell::new(crate::rng::new());
    /// The packs, by number of swaps, that the log has a warning about.
    static WARNED: Cell<Option<u32>> = const { Cell::new(None) };
}

/// Lets a new tick's rolls start afresh.
pub(in crate::game) fn refill() {
    TICK.set(PER_TICK);
}

#[derive(Clone, Copy)]
struct Budget {
    /// How many scenes are open, one inside the other.
    open: u32,
    given: u32,
    left: u32,
    stacks: u32,
    stopped: bool,
}

impl Budget {
    const NONE: Self = Self {
        open: 0,
        given: 0,
        left: 0,
        stacks: 0,
        stopped: false,
    };
}

/// A roll asked for too much. What it came to so far means nothing: no item
/// or container may be changed by it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Stopped;

/// Runs a whole roll within what is left of the tick's steps. One inside
/// another shares what that was given, and stops it too.
pub(crate) fn limited<T>(roll: impl FnOnce() -> T) -> Result<T, Stopped> {
    let _allowance = Allowance::new();
    let result = roll();
    if NOW.get().stopped {
        return Err(Stopped);
    }
    Ok(result)
}

struct Allowance(());

impl Allowance {
    fn new() -> Self {
        let mut now = NOW.get();
        if now.open == 0 {
            now.given = TICK.get().min(PER_ROLL);
            now.left = now.given;
            now.stacks = STACKS;
            now.stopped = false;
        }
        now.open += 1;
        NOW.set(now);
        Self(())
    }
}

impl Drop for Allowance {
    fn drop(&mut self) {
        let mut now = NOW.get();
        now.open -= 1;
        NOW.set(now);
        if now.open == 0 {
            let used = now.given - now.left;
            TICK.set(TICK.get().saturating_sub(used));
        }
    }
}

fn spend(steps: u32) -> bool {
    let mut now = NOW.get();
    let left = now.left.checked_sub(steps);
    now.left = left.unwrap_or(0);
    charge(now, left.is_some())
}

/// Notes what has been used, and that the roll is over if it was too much.
fn charge(mut now: Budget, enough: bool) -> bool {
    debug_assert!(now.open > 0, "only a roll has steps to spend");
    if !enough && !now.stopped {
        now.stopped = true;
        // The rest of it has nothing to go on with.
        now.left = 0;
        now.stacks = 0;
        let packs = Some(glowberry_data::swaps());
        if WARNED.replace(packs) != packs {
            tracing::warn!(
                "a data pack's loot table, predicate or item modifier was stopped: it asked for too much"
            );
        }
    }
    NOW.set(now);
    enough
}

/// Counts what it takes to read or write this much saved data, so that a pack
/// can't pile up big items or go through a big entity over and over.
fn spend_data(saved: &Compound) -> bool {
    spend(20 + steps(fields(saved) / 8))
}

/// Counts what it takes to look for `wanted` bytes of data among all of
/// `actual`. Lists are compared each with each.
fn spend_search(wanted: usize, actual: &Tag) -> bool {
    let actual = bytes(actual);
    spend(1 + steps(actual / STEP + wanted.saturating_mul(actual) / (STEP * STEP)))
}

fn steps(count: usize) -> u32 {
    u32::try_from(count).unwrap_or(u32::MAX - 20)
}

/// About how much room some data takes up.
fn bytes(tag: &Tag) -> usize {
    match tag {
        Tag::String(text) => 8 + text.len(),
        Tag::ByteArray(all) => 8 + all.len(),
        Tag::IntArray(all) => 8 + 4 * all.len(),
        Tag::LongArray(all) => 8 + 8 * all.len(),
        Tag::List(all) => 8 + all.iter().map(bytes).sum::<usize>(),
        Tag::Compound(all) => fields(all),
        _ => 8,
    }
}

fn fields(all: &Compound) -> usize {
    let fields = all.iter();
    8 + fields
        .map(|(name, tag)| 8 + name.len() + bytes(tag))
        .sum::<usize>()
}

/// Counts one stack that comes of a roll.
pub(crate) fn spend_stack() -> bool {
    let mut now = NOW.get();
    let left = now.stacks.checked_sub(1);
    now.stacks = left.unwrap_or(0);
    charge(now, left.is_some())
}

/// One of the kinds of file.
pub(crate) trait Definition: Sized + 'static {
    const KIND: Kind;
    fn read(decoder: &mut Decoder, tag: &Tag) -> decode::Decoded<Self>;

    /// One that a command writes out, which mostly has to be a map.
    fn written(decoder: &mut Decoder, tag: &Tag) -> decode::Decoded<Self> {
        decode::Map::of(tag)?;
        Self::read(decoder, tag)
    }
}

/// What has been read since the packs last changed. A server without packs
/// only puts something here when a command names one of vanilla's.
#[derive(Default)]
struct Cache {
    swaps: u32,
    read: HashMap<Kind, HashMap<Box<str>, Rc<dyn Any>>>,
    needs: HashMap<(Kind, Box<str>), decode::Needs>,
}

impl Cache {
    fn renew(&mut self) {
        let swaps = glowberry_data::swaps();
        if self.swaps != swaps {
            *self = Self {
                swaps,
                ..Self::default()
            };
        }
    }
}

/// The definition of a full name, if packs or vanilla's own text hold one.
/// `None` for vanilla's baked tables too.
pub(crate) fn find<T: Definition>(name: &str) -> Option<Rc<T>> {
    let known = CACHE.with_borrow_mut(|cache| {
        cache.renew();
        cache.read.get(&T::KIND)?.get(name).cloned()
    });
    if let Some(known) = known {
        return known.downcast().ok();
    }
    let read = definitions::find(T::KIND, name, |found| match found? {
        Found::Baked => None,
        Found::Text(text) => Some(decode::file::<T>(text).0),
    })?;
    let read = match read {
        Ok(read) => Rc::new(read),
        Err(why) => {
            tracing::error!(name, why, "couldn't read a loaded definition");
            return None;
        }
    };
    let kept: Rc<dyn Any> = read.clone();
    CACHE.with_borrow_mut(|cache| {
        let kind = cache.read.entry(T::KIND).or_default();
        kind.insert(name.into(), kept);
    });
    Some(read)
}

/// Reads a test in place, for advancements, which keep theirs as data.
pub(in crate::game) fn test(tag: &Tag) -> Option<Test> {
    Test::read(&mut Decoder::default(), tag).ok()
}

/// What packs put in place of a table, or `Some(None)` if they hide it.
pub(crate) fn replacement(name: &str) -> Option<Option<Rc<Table>>> {
    let name = commands::normalise_id(name);
    definitions::replaced(Kind::LootTable, &name).then(|| find(&name))
}

/// Another definition by name, looked up once.
pub(crate) struct Ref<T> {
    name: Box<str>,
    found: OnceCell<Option<Rc<T>>>,
}

impl<T: Definition> Ref<T> {
    fn new(name: impl Into<Box<str>>) -> Self {
        Self {
            name: name.into(),
            found: OnceCell::new(),
        }
    }

    fn get(&self) -> Option<&T> {
        self.found.get_or_init(|| find(&self.name)).as_deref()
    }
}
