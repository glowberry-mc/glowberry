use super::{CauldronExchange, vanilla};
use crate::{block_entity::transfer::ContainerRules, world::World};
use glowberry_block_updates::block::Table;
use glowberry_data::{BlockId, BlockState, ItemId};
use std::collections::HashMap;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum LandingRule {
    #[default]
    Normal,
    Cushioned,
    Slime,
    Bed,
    Stalagmite,
}

impl LandingRule {
    /// Speed before the usual end-of-tick gravity and drag. Contact can
    /// happen part way through the requested downward move.
    pub fn rebound(self, down: f64, dy: f64) -> f64 {
        let scale = match self {
            Self::Slime => 1.,
            Self::Bed => 0.75,
            _ => return 0.,
        };
        if down > -0.08 {
            return 0.;
        }
        let fraction = dy / down;
        scale * (0.08 * fraction - down) * (1. - (1. - f64::from(0.98_f32)) * fraction)
    }
}

pub struct Rules {
    landings: Vec<(BlockId, LandingRule)>,
    table: Table<World>,
    pub(super) dispensers: Vec<(ItemId, super::dispenser::Handler)>,
    cauldron_exchanges: HashMap<(BlockState, ItemId), CauldronExchange>,
    containers: Vec<(BlockId, &'static ContainerRules)>,
}
impl std::ops::Deref for Rules {
    type Target = Table<World>;
    fn deref(&self) -> &Self::Target {
        &self.table
    }
}
impl std::ops::DerefMut for Rules {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.table
    }
}
impl Rules {
    pub fn new() -> Self {
        Self {
            landings: Vec::new(),
            table: Table::vanilla(vanilla::extend),
            dispensers: Vec::new(),
            cauldron_exchanges: HashMap::new(),
            containers: Vec::new(),
        }
    }
    pub fn register_landing(&mut self, block: BlockId, rule: LandingRule) {
        match self.landings.binary_search_by_key(&block.0, |(id, _)| id.0) {
            Ok(i) => self.landings[i].1 = rule,
            Err(i) => self.landings.insert(i, (block, rule)),
        }
    }

    pub fn landing(&self, state: BlockState) -> LandingRule {
        if super::upwards_icicle_tip(state) {
            return LandingRule::Stalagmite;
        }
        self.landings
            .binary_search_by_key(&state.block().0, |(id, _)| id.0)
            .map_or(LandingRule::Normal, |i| self.landings[i].1)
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
}
