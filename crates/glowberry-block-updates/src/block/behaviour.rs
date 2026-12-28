use glowberry_data::{Aabb, BlockId, BlockState, property::Direction};
use glowberry_protocol::{
    item::ItemStack,
    packets::block::{BlockHit, BlockPos, Hand},
};

use super::{
    BlockWorld, Host, Placing,
    interact::{Actor, UseResult},
};

/// Broad category of a projectile striking a block.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProjectileKind {
    Arrow,
    Trident,
    Other,
}

/// Context passed to [`Behaviour::projectile_hit`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ProjectileHit {
    /// The face it struck, and where.
    pub face: Direction,
    pub point: [f64; 3],
    pub entity_type: Option<glowberry_data::EntityTypeId>,
    pub kind: ProjectileKind,
    /// Whether the shooter's permissions (`mob_griefing`, game mode, spawn
    /// protection) allow breaking a block at the hit position.
    pub may_break: bool,
    pub burning: bool,
    /// The entity id of the shooter, if still present.
    pub shooter: Option<i32>,
}

impl ProjectileHit {
    /// Whether this projectile belongs to `#minecraft:impact_projectiles`.
    pub fn is_impact(self) -> bool {
        self.entity_type
            .is_some_and(|id| glowberry_data::tags::entity_type::IMPACT_PROJECTILES.contains(id.0))
    }
}

/// What a family of blocks does beyond its static data, as plain
/// functions. A family fills in what it changes and takes the rest from
/// [`Behaviour::DEFAULT`].
pub struct Behaviour<W: Host> {
    /// Family identity for connections and interactions, independent of code generation.
    pub family: super::vanilla::Family,
    /// The placement shape permits entities inside the block.
    pub place_through_entities: bool,
    /// Queue this block's water in shape order as each bubble rises.
    pub wakes_beside_bubble: bool,
    /// The state a player places. `None` means the block can't go here.
    pub placement: fn(&Placing<'_, '_, W>, BlockId) -> Option<BlockState>,
    /// While placing: may the new block take this one's place?
    pub replaceable: fn(&Placing<'_, '_, W>, BlockState) -> bool,
    /// Whether the block can stay where it is.
    pub supported: fn(&BlockWorld<'_, W>, BlockPos, BlockState) -> bool,
    /// The state after a neighbour changed. Air breaks the block.
    pub reshape: fn(&BlockWorld<'_, W>, NeighbourChange) -> BlockState,
    /// Decoration can keep its existing rules, including when marked fluids
    /// run before the normal shape pass.
    pub generation: Option<&'static Behaviour<W>>,
    /// Runs once a player has placed the block, for the other half of doors,
    /// beds and tall plants.
    pub after_place: fn(&mut BlockWorld<'_, W>, BlockPos, BlockState),
    /// Runs once somebody has poured water into the block.
    pub waterlogged: fn(&mut BlockWorld<'_, W>, BlockPos),
    /// A player right clicked the block. Returns whether the block used the
    /// click, as doors do by opening; if not, the held item gets it.
    pub interact: fn(&mut BlockWorld<'_, W>, BlockPos, BlockState, &Actor<'_>) -> bool,
    /// The held item is offered to the clicked block before ordinary interaction.
    pub interact_item: InteractItem<W>,
    /// Handles the item's own use on this block after block interaction passes.
    /// It can still run when sneaking bypasses block interaction.
    pub use_item: fn(&mut BlockWorld<'_, W>, BlockPos, BlockState, &ItemStack) -> Option<UseResult>,
    /// A player hit the block, before any digging.
    pub attack: fn(&mut BlockWorld<'_, W>, BlockPos, BlockState),
    /// Runs when a player breaks the block, before its break effect.
    pub before_break: fn(&mut BlockWorld<'_, W>, BlockPos, BlockState, &Actor<'_>),
    /// Runs after a non-creative player has successfully removed the block.
    pub after_break: fn(&mut BlockWorld<'_, W>, BlockPos, BlockState, &Actor<'_>),
    /// A block state was written by the world, including non-player edits.
    pub on_write: fn(&mut BlockWorld<'_, W>, BlockPos, BlockState, BlockState),
    /// A direct neighbour notification, before the shape updates.
    pub neighbour_changed: fn(&mut BlockWorld<'_, W>, BlockPos, BlockState),
    /// Asks for ticks in response to a neighbour shape update.
    pub schedule_neighbour_ticks: fn(&mut BlockWorld<'_, W>, NeighbourChange),
    /// A tick the block scheduled for itself came due.
    pub scheduled_tick: fn(&mut BlockWorld<'_, W>, BlockPos, BlockState),
    /// A random position selected this block during the chunk tick.
    pub random_tick: fn(&mut BlockWorld<'_, W>, BlockPos, BlockState, &mut <W as Host>::Random),
    /// Rain or snow has reached the top block of a sampled column.
    pub precipitation: Option<Precipitate<W>>,
    /// A living entity landed here. Arguments are fall distance and hitbox volume.
    pub landed: Option<Landing<W>>,
    /// A grounded entity has its feet in this block, at this height above the base.
    pub stood_on: Option<Standing<W>>,
    /// Some of an arrow or a trident is in this block, on its own turn.
    pub arrow_inside: Option<ArrowInside<W>>,
    /// Ticks a button stays in once pressed. Zero for anything else.
    pub press_ticks: u32,
    /// A projectile struck this block's collision shape.
    pub projectile_hit: Option<ProjectileImpact<W>>,
    /// An effect entities get from touching a block's interior.
    pub interior_effect: Option<InteriorEffect<W>>,
    /// Another block took this one's place, given the state that went and
    /// whether a piston moved it. Only writes that notify neighbours, or a
    /// piston's, get here.
    pub after_replacement: fn(&mut BlockWorld<'_, W>, BlockPos, BlockState, bool),
    /// This block has gone, whatever took its place and whoever wrote it.
    pub gone: fn(&mut BlockWorld<'_, W>, BlockPos),
    /// The old block must notify its support even when a command defers
    /// the neighbours of the edited position.
    pub notify_support_on_edit: bool,
    /// Lets blocks that connect diagonally reshape, as redstone wire does up
    /// and down steps. Takes the write's flags and remaining ripple budget.
    pub reshape_diagonals: fn(&mut BlockWorld<'_, W>, BlockPos, BlockState, u32, u32),
    /// The redstone power the block offers the neighbour in this direction.
    pub power: fn(&BlockWorld<'_, W>, BlockPos, BlockState, Direction) -> u8,
    /// The part of that power which passes on through a conductor there.
    pub strong_power: fn(&BlockWorld<'_, W>, BlockPos, BlockState, Direction) -> u8,
    /// What a comparator reads, given the direction from the comparator to the block.
    pub comparator_output: fn(&BlockWorld<'_, W>, BlockPos, BlockState, Direction) -> u8,
    /// A block event the block queued came up, with its type and data.
    /// Returns whether clients should hear of it.
    pub block_event: fn(&mut BlockWorld<'_, W>, BlockPos, BlockState, u8, u8) -> bool,
}

pub struct InsideEffect<W: Host> {
    pub shape: Aabb,
    pub action: InsideAction<W>,
}

impl<W: Host> InsideEffect<W> {
    pub fn damage(kind: glowberry_data::DamageKind, amount: f32) -> Self {
        Self {
            shape: Aabb {
                min: [0.; 3],
                max: [1.; 3],
            },
            action: InsideAction::Damage(kind, amount),
        }
    }
}

pub enum InsideAction<W: Host> {
    Damage(glowberry_data::DamageKind, f32),
    BerryBush { prickly: bool },
    Wither,
    MeltOnShot(fn(&mut BlockWorld<'_, W>, BlockPos)),
    Extinguish(fn(&mut BlockWorld<'_, W>, BlockPos)),
    Lava,
}

pub type ArrowInside<W> = fn(&mut BlockWorld<'_, W>, BlockPos, BlockState);

pub type ProjectileImpact<W> = fn(&mut BlockWorld<'_, W>, BlockPos, BlockState, ProjectileHit);

pub type Precipitate<W> =
    fn(&mut BlockWorld<'_, W>, BlockPos, BlockState, Precipitation, &mut <W as Host>::Random);

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Precipitation {
    Rain,
    Snow,
}

pub type Landing<W> = fn(&mut BlockWorld<'_, W>, BlockPos, f64, f64);
pub type Standing<W> = fn(&mut BlockWorld<'_, W>, BlockPos, BlockState, f64);
pub type InteriorEffect<W> = fn(BlockState) -> Option<InsideEffect<W>>;

/// What a right click on a block does, if not the family's own reaction.
pub type Interact<W> = fn(&mut BlockWorld<'_, W>, BlockPos, BlockState, &Actor<'_>) -> bool;

pub type InteractItem<W> =
    fn(&mut BlockWorld<'_, W>, BlockHit, BlockState, &Actor<'_>, Hand, &ItemStack) -> bool;

/// A neighbour of `pos` changed.
#[derive(Clone, Copy, Debug)]
pub struct NeighbourChange {
    pub pos: BlockPos,
    pub state: BlockState,
    /// From this block towards the neighbour that changed.
    pub direction: Direction,
    pub neighbour: BlockState,
}

/// The shape other blocks rest on.
#[derive(Clone, Copy, Debug)]
pub enum SupportShape {
    /// The collision shape, as for most blocks.
    Collision,
    /// Nothing rests on it, like leaves.
    Empty,
    /// A whole block, whatever it collides with, like soul sand.
    Full,
    /// Worked out from the state.
    Custom(fn(BlockState) -> Vec<Aabb>),
}

impl<W: Host> Behaviour<W> {
    /// Places its default state, survives anywhere and ignores its neighbours.
    pub const DEFAULT: Self = Self {
        family: super::vanilla::Family::Plain,
        place_through_entities: false,
        wakes_beside_bubble: false,
        placement: default_placement,
        replaceable: default_replaceable,
        supported: |_, _, _| true,
        reshape: |_, update| update.state,
        generation: None,
        after_place: |_, _, _| {},
        waterlogged: |_, _| {},
        interact: |_, _, _, _| false,
        interact_item: |_, _, _, _, _, _| false,
        use_item: |_, _, _, _| None,
        attack: |_, _, _| {},
        before_break: |_, _, _, _| {},
        after_break: |_, _, _, _| {},
        on_write: |_, _, _, _| {},
        neighbour_changed: |_, _, _| {},
        schedule_neighbour_ticks: |_, _| {},
        scheduled_tick: |_, _, _| {},
        after_replacement: |_, _, _, _| {},
        gone: |_, _| {},
        notify_support_on_edit: false,
        reshape_diagonals: |_, _, _, _, _| {},
        power: |_, _, _, _| 0,
        strong_power: |_, _, _, _| 0,
        comparator_output: super::vanilla::redstone::read_analog,
        block_event: |_, _, _, _, _| false,
        random_tick: W::random_tick,
        precipitation: None,
        landed: None,
        stood_on: None,
        arrow_inside: None,
        press_ticks: 0,
        projectile_hit: None,
        interior_effect: None,
    };
}

fn default_placement<W: Host>(_: &Placing<'_, '_, W>, block: BlockId) -> Option<BlockState> {
    Some(block.default_state())
}

/// Replaceable blocks give way, except to more of themselves.
pub fn default_replaceable<W: Host>(context: &Placing<'_, '_, W>, state: BlockState) -> bool {
    state.data().is_replaceable()
        && (context.item.is_empty() || context.item.item() != state.block().as_item())
}

/// Targeted actions handled by the game thread.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ItemAction {
    KnowledgeBook,
    DebugStick,
    Horn,
    Spyglass,
    SpawnEgg,
    /// Applies the stack’s custom name to a mob.
    NameTag,
    ToggleGrowth,
    /// Refreshes water breathing while the wearer’s eyes are in air.
    StoreBreath,
    /// Hangs the entity with the item’s name on the clicked face.
    Hang,
    /// Lays a cushion where the click landed.
    Cushion,
    /// Stands an End crystal on obsidian or bedrock.
    Crystal,
}

/// Placement and targeted item actions registered by item id.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ItemPlacement {
    Action(ItemAction),
    /// Not a block item.
    None,
    /// Lily pads and frogspawn use the eye ray to find the water surface.
    OnWater(BlockId),
    /// Places its block.
    Block(BlockId),
    /// Places a block or acts on a targeted entity.
    BlockAction(BlockId, ItemAction),
    /// Torches, signs, banners, heads and coral fans: upright on the floor
    /// (or hanging, for hanging signs), or the wall form against a wall.
    UprightOrWall {
        upright: BlockId,
        wall: BlockId,
        /// Towards what holds the upright form: down, or up for hanging signs.
        attachment: Direction,
    },
    /// Doors and tall plants clear the space above first.
    TwoTall(BlockId),
    /// Command and structure blocks, for operators only.
    OperatorOnly(BlockId),
}
