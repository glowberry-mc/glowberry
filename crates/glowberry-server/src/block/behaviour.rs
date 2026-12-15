use super::{
    Behaviour, CauldronExchange, Interact, ItemPlacement, Support, shape, vanilla::Vanilla,
};
use crate::block_entity::transfer::ContainerRules;
pub use glowberry_block_updates::block::{SupportShape, default_replaceable};
use glowberry_data::{BlockId, BlockState, ItemId, property::Direction};
use std::collections::HashMap;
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
