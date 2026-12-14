use std::collections::HashMap;

use glowberry_data::{Aabb, BlockId, BlockState, ItemId, property::Direction};
use glowberry_protocol::{
    item::ItemStack,
    packets::block::{BlockHit, BlockPos, Hand},
};

use super::{
    BlockWorld, CauldronExchange, Placing, Support,
    interact::{Actor, UseResult},
    shape,
    vanilla::Vanilla,
};
use crate::{block_entity::transfer::ContainerRules, rng::Rng};

/// What a family of blocks does beyond its static data, as plain
/// functions. A family fills in what it changes and takes the rest from
/// [`Behaviour::DEFAULT`].
pub struct Behaviour {
    /// The state a player places. `None` means the block can't go here.
    pub placement: fn(&Placing<'_, '_>, BlockId) -> Option<BlockState>,
    /// While placing: may the new block take this one's place?
    pub replaceable: fn(&Placing<'_, '_>, BlockState) -> bool,
    /// Whether the block can stay where it is.
    pub supported: fn(&BlockWorld<'_>, BlockPos, BlockState) -> bool,
    /// The state after a neighbour changed. Air breaks the block.
    pub reshape: fn(&BlockWorld<'_>, NeighbourChange) -> BlockState,
    /// Decoration can keep its existing rules, including when marked fluids
    /// run before the normal shape pass.
    pub generation: Option<&'static Behaviour>,
    /// Runs once a player has placed the block, for the other half of doors,
    /// beds and tall plants.
    pub after_place: fn(&mut BlockWorld<'_>, BlockPos, BlockState),
    /// A player right clicked the block. Returns whether the block used the
    /// click, as doors do by opening; if not, the held item gets it.
    pub interact: fn(&mut BlockWorld<'_>, BlockPos, BlockState, &Actor<'_>) -> bool,
    /// The held item is offered to the clicked block before ordinary interaction.
    pub interact_item: InteractItem,
    /// Handles the item's own use on this block after block interaction passes.
    /// It can still run when sneaking bypasses block interaction.
    pub use_item: fn(&mut BlockWorld<'_>, BlockPos, BlockState, &ItemStack) -> Option<UseResult>,
    /// A player hit the block, before any digging.
    pub attack: fn(&mut BlockWorld<'_>, BlockPos, BlockState),
    /// Runs when a player breaks the block, before its break effect.
    pub before_break: fn(&mut BlockWorld<'_>, BlockPos, BlockState, &Actor<'_>),
    /// Runs after a non-creative player has successfully removed the block.
    pub after_break: fn(&mut BlockWorld<'_>, BlockPos, BlockState, &Actor<'_>),
    /// A block state was written by the world, including non-player edits.
    pub on_write: fn(&mut BlockWorld<'_>, BlockPos, BlockState, BlockState),
    /// A direct neighbour notification, before the shape updates.
    pub neighbour_changed: fn(&mut BlockWorld<'_>, BlockPos, BlockState),
    /// Asks for ticks in response to a neighbour shape update.
    pub schedule_neighbour_ticks: fn(&mut BlockWorld<'_>, NeighbourChange),
    /// A tick the block scheduled for itself came due.
    pub scheduled_tick: fn(&mut BlockWorld<'_>, BlockPos, BlockState),
    /// A random position selected this block during the chunk tick.
    pub random_tick: fn(&mut BlockWorld<'_>, BlockPos, BlockState, &mut Rng),
    /// Rain or snow has reached the top block of a sampled column.
    pub precipitation: Option<Precipitate>,
    /// A living entity landed here. Arguments are fall distance and hitbox volume.
    pub landed: Option<fn(&mut BlockWorld<'_>, BlockPos, f64, f64)>,
    /// A grounded entity has its feet in this block, at this height above the base.
    pub stood_on: Option<fn(&mut BlockWorld<'_>, BlockPos, BlockState, f64)>,
    /// A projectile struck this block's collision shape.
    pub projectile_hit: Option<fn(&mut BlockWorld<'_>, BlockPos, BlockState)>,
    /// An effect entities get from touching a block's interior.
    pub interior_effect: Option<fn(BlockState) -> Option<InsideEffect>>,
    /// Another block took this one's place, given the state that went and
    /// whether a piston moved it. Only writes that notify neighbours, or a
    /// piston's, get here.
    pub after_replacement: fn(&mut BlockWorld<'_>, BlockPos, BlockState, bool),
    /// Lets blocks that connect diagonally reshape, as redstone wire does up
    /// and down steps. Takes the write's flags and remaining ripple budget.
    pub reshape_diagonals: fn(&mut BlockWorld<'_>, BlockPos, BlockState, u32, u32),
    /// The redstone power the block offers the neighbour in this direction.
    pub power: fn(&BlockWorld<'_>, BlockPos, BlockState, Direction) -> u8,
    /// The part of that power which passes on through a conductor there.
    pub strong_power: fn(&BlockWorld<'_>, BlockPos, BlockState, Direction) -> u8,
    /// What a comparator behind the block reads.
    pub comparator_output: fn(&BlockWorld<'_>, BlockPos, BlockState) -> u8,
    /// A block event the block queued came up, with its type and data.
    /// Returns whether clients should hear of it.
    pub block_event: fn(&mut BlockWorld<'_>, BlockPos, BlockState, u8, u8) -> bool,
}

pub struct InsideEffect {
    pub shape: Aabb,
    pub action: InsideAction,
}

impl InsideEffect {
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

#[derive(Clone, Copy)]
pub enum InsideAction {
    Damage(glowberry_data::DamageKind, f32),
    BerryBush { prickly: bool },
    Extinguish(fn(&mut BlockWorld<'_>, BlockPos)),
    Lava,
}

pub type Precipitate = fn(&mut BlockWorld<'_>, BlockPos, BlockState, Precipitation, &mut Rng);

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Precipitation {
    Rain,
    Snow,
}

/// What a right click on a block does, if not the family's own reaction.
pub type Interact = fn(&mut BlockWorld<'_>, BlockPos, BlockState, &Actor<'_>) -> bool;

pub type InteractItem =
    fn(&mut BlockWorld<'_>, BlockHit, BlockState, &Actor<'_>, Hand, &ItemStack) -> bool;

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

/// Per-block facts beyond the generated data.
#[derive(Clone, Copy)]
struct BlockRules {
    behaviour: &'static Behaviour,
    support: SupportShape,
    /// Whether the block counts as solid, where its shape doesn't decide it.
    solid: Option<bool>,
    bubble_drag: Option<bool>,
    /// Replaces the family's reaction to a right click.
    interact: Option<Interact>,
}

impl Behaviour {
    /// Places its default state, survives anywhere and ignores its neighbours.
    pub const DEFAULT: Self = Self {
        placement: default_placement,
        replaceable: default_replaceable,
        supported: |_, _, _| true,
        reshape: |_, update| update.state,
        generation: None,
        after_place: |_, _, _| {},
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
        reshape_diagonals: |_, _, _, _, _| {},
        power: |_, _, _, _| 0,
        strong_power: |_, _, _, _| 0,
        comparator_output: super::vanilla::redstone::read_analog,
        block_event: |_, _, _, _, _| false,
        random_tick: super::vanilla::copper::tick,
        precipitation: None,
        landed: None,
        stood_on: None,
        projectile_hit: None,
        interior_effect: None,
    };
}

fn default_placement(_: &Placing<'_, '_>, block: BlockId) -> Option<BlockState> {
    Some(block.default_state())
}

/// Replaceable blocks give way, except to more of themselves.
pub fn default_replaceable(context: &Placing<'_, '_>, state: BlockState) -> bool {
    state.data().is_replaceable()
        && (context.item.is_empty() || context.item.item() != state.block().as_item())
}

/// How an item puts a block in the world.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ItemPlacement {
    /// Not a block item.
    None,
    /// Lily pads and frogspawn use the eye ray to find the water surface.
    OnWater(BlockId),
    /// Places its block.
    Block(BlockId),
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

/// Behaviour for every block and item, indexed by id. Built once at startup.
pub struct Rules {
    blocks: Vec<BlockRules>,
    items: Vec<ItemPlacement>,
    pub(super) dispensers: Vec<(ItemId, super::dispenser::Handler)>,
    cauldron_exchanges: HashMap<(BlockState, ItemId), CauldronExchange>,
    containers: Vec<(BlockId, &'static ContainerRules)>,
    pub vanilla: Vanilla,
}

/// Blocks nothing registered for. A static, so its address is its identity.
static PLAIN: Behaviour = Behaviour::DEFAULT;

impl Rules {
    pub fn new(vanilla: Vanilla, block_count: usize, item_count: usize) -> Self {
        Self {
            blocks: vec![
                BlockRules {
                    behaviour: &PLAIN,
                    support: SupportShape::Collision,
                    solid: None,
                    bubble_drag: None,
                    interact: None,
                };
                block_count
            ],
            items: vec![ItemPlacement::None; item_count],
            dispensers: Vec::new(),
            cauldron_exchanges: HashMap::new(),
            containers: Vec::new(),
            vanilla,
        }
    }

    /// Gives `block` a behaviour, replacing whatever it had.
    pub fn register(&mut self, block: BlockId, behaviour: &'static Behaviour) {
        self.blocks[usize::from(block.0)].behaviour = behaviour;
    }

    /// Registers the inventory that machines can access on this block.
    pub fn register_container(&mut self, block: BlockId, rules: &'static ContainerRules) {
        match self
            .containers
            .binary_search_by_key(&block.0, |(id, _)| id.0)
        {
            Ok(index) => self.containers[index].1 = rules,
            Err(index) => self.containers.insert(index, (block, rules)),
        }
    }

    pub fn container(&self, block: BlockId) -> Option<&'static ContainerRules> {
        let index = self
            .containers
            .binary_search_by_key(&block.0, |(id, _)| id.0)
            .ok()?;
        Some(self.containers[index].1)
    }

    /// Sets the shape other blocks rest on, if it isn't the collision shape.
    pub fn set_support(&mut self, block: BlockId, support: SupportShape) {
        self.blocks[usize::from(block.0)].support = support;
    }

    /// Makes `block` count as solid, or not, whatever its shape.
    pub fn set_solid(&mut self, block: BlockId, solid: bool) {
        self.blocks[usize::from(block.0)].solid = Some(solid);
    }

    /// Allows this block to start a bubble column, with the given drag direction.
    pub fn set_bubble_base(&mut self, block: BlockId, drag: bool) {
        self.blocks[usize::from(block.0)].bubble_drag = Some(drag);
    }

    pub fn bubble_base(&self, state: BlockState) -> Option<bool> {
        self.blocks[usize::from(state.block().0)].bubble_drag
    }

    /// Gives one block its own reaction to right clicks, whatever its family does.
    pub fn set_interact(&mut self, block: BlockId, interact: Interact) {
        self.blocks[usize::from(block.0)].interact = Some(interact);
    }

    /// What a right click on `state` does.
    pub fn interact(&self, state: BlockState) -> Interact {
        let rules = &self.blocks[usize::from(state.block().0)];
        rules.interact.unwrap_or(rules.behaviour.interact)
    }

    pub fn register_item(&mut self, item: ItemId, placement: ItemPlacement) {
        self.items[usize::from(item.0)] = placement;
    }

    /// Override an item's dispenser action. Vanilla defaults live in a shared table.
    pub fn register_dispenser(&mut self, item: ItemId, handler: super::dispenser::Handler) {
        match self
            .dispensers
            .binary_search_by_key(&item.0, |(id, _)| id.0)
        {
            Ok(i) => self.dispensers[i].1 = handler,
            Err(i) => self.dispensers.insert(i, (item, handler)),
        }
    }

    /// Adds or replaces an exchange for a particular cauldron state and held item.
    /// Register the block with the cauldron behaviour to dispatch these exchanges.
    pub fn register_cauldron_exchange(
        &mut self,
        state: BlockState,
        item: ItemId,
        exchange: CauldronExchange,
    ) {
        self.cauldron_exchanges.insert((state, item), exchange);
    }

    pub(super) fn cauldron_exchange(
        &self,
        state: BlockState,
        item: ItemId,
    ) -> Option<&CauldronExchange> {
        self.cauldron_exchanges.get(&(state, item))
    }

    pub fn behaviour(&self, state: BlockState) -> &'static Behaviour {
        self.blocks[usize::from(state.block().0)].behaviour
    }

    /// Whether `state` belongs to the family with this behaviour.
    pub fn is(&self, state: BlockState, behaviour: &'static Behaviour) -> bool {
        std::ptr::eq(self.behaviour(state), behaviour)
    }

    pub fn item(&self, item: ItemId) -> ItemPlacement {
        self.items[usize::from(item.0)]
    }

    /// Whether `face` of `state` can hold something up.
    pub fn face_supports(&self, state: BlockState, face: Direction, support: Support) -> bool {
        match self.blocks[usize::from(state.block().0)].support {
            SupportShape::Collision => {
                shape::face_supports(state.data().collision.boxes(), face, support)
            }
            SupportShape::Empty => false,
            SupportShape::Full => true,
            SupportShape::Custom(boxes) => shape::face_supports(&boxes(state), face, support),
        }
    }

    pub fn is_fire(&self, state: BlockState) -> bool {
        self.vanilla.fire.contains(&state.block())
    }

    /// Command, structure, jigsaw and test blocks.
    pub fn needs_operator(&self, state: BlockState) -> bool {
        self.vanilla.game_master.contains(&state.block())
    }

    /// Vanilla's older notion of a solid block, which signs and banners use.
    pub fn counts_as_solid(&self, state: BlockState) -> bool {
        self.blocks[usize::from(state.block().0)]
            .solid
            .unwrap_or_else(|| shape::solid_by_shape(state))
    }
}
