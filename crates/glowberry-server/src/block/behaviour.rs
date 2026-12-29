use super::{CauldronExchange, vanilla};
use crate::{block_entity::transfer::ContainerRules, world::World};
use glowberry_block_updates::block::Table;
use glowberry_data::{BlockId, BlockState, ItemId};
use std::collections::HashMap;

#[derive(Clone, Copy)]
pub struct MiningExperience {
    pub range: [u8; 2],
    pub affected_by_enchantments: bool,
}

/// How a landing block affects fall damage and vertical speed.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum LandingRule {
    /// Ordinary fall damage with no rebound.
    #[default]
    Normal,
    /// Reduce damage to a fifth after the safe fall allowance.
    Cushioned,
    /// The same, and nothing springs back off it.
    Sticky,
    /// Cancel damage and rebound at full speed unless sneaking.
    Slime,
    /// Halve the fall distance and rebound at three quarters speed unless sneaking.
    Bed,
    /// Cancel damage.
    Powder,
    /// Catches a moving body on its next move.
    Web,
    /// Breaks a fall and slows living bodies.
    Bush,
    /// Add 2.5 blocks to the fall and double the damage.
    Stalagmite,
}

impl LandingRule {
    pub fn bounce_scale(self) -> f64 {
        match self {
            Self::Slime => 1.,
            Self::Bed => 0.75,
            _ => 0.,
        }
    }

    /// Speed before the usual end-of-tick gravity and drag. Contact can
    /// happen part way through the requested downward move.
    pub fn rebound(self, down: f64, dy: f64, gravity: f64) -> f64 {
        self.spring(down, dy, gravity, 0., f64::from(0.98_f32))
    }

    /// The same for a body with a `bounce` of its own, which counts where it
    /// beats the block's. Each tick it `keeps` this share of its speed.
    pub fn spring(self, down: f64, dy: f64, gravity: f64, bounce: f64, keeps: f64) -> f64 {
        // The resting fall speed (-0.0784) must not start another bounce.
        if down >= -gravity || self == Self::Sticky {
            return 0.;
        }
        let fraction = dy / down;
        let impact = (gravity * fraction - down) * (1. - (1. - keeps) * fraction);
        impact * self.bounce_scale().max(bounce)
    }
}

pub struct Rules {
    pub(crate) placement: Box<[Option<vanilla::placed::Placement>]>,
    pub(crate) listeners: Vec<(BlockId, Vec<crate::world::vibrations::Listener>)>,
    pub(crate) frequencies: Box<[u8]>,
    /// Blocks that take in the experience of a death nearby.
    pub(crate) catalysts: Vec<BlockId>,
    /// Blocks that erupt and give off gas under water.
    pub(crate) springs: Vec<BlockId>,
    /// The experience in a block mined by hand, from least to most.
    experience: Vec<(BlockId, MiningExperience)>,
    /// One for each block, since whatever falls or slides asks every tick.
    landings: Box<[LandingRule]>,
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
            placement: Box::default(),
            listeners: Vec::new(),
            frequencies: vec![
                0;
                glowberry_data::StaticRegistry::get("minecraft:game_event")
                    .unwrap()
                    .entries
                    .len()
            ]
            .into_boxed_slice(),
            catalysts: Vec::new(),
            springs: Vec::new(),
            experience: Vec::new(),
            landings: vec![LandingRule::Normal; glowberry_data::BLOCKS.len()].into(),
            table: Table::vanilla(vanilla::extend),
            dispensers: Vec::new(),
            cauldron_exchanges: HashMap::new(),
            containers: Vec::new(),
        }
    }
    /// Has the block bloom for a death nearby and spread sculk with its
    /// experience. Its block entity has to be a sculk catalyst's.
    pub fn register_catalyst(&mut self, block: BlockId) {
        if !self.catalysts.contains(&block) {
            self.catalysts.push(block);
        }
    }

    /// Has the block sicken and lift whoever is over it, as its
    /// `potent_sulfur_state` says. Its block entity has to be potent
    /// sulphur's.
    pub fn register_spring(&mut self, block: BlockId) {
        if !self.springs.contains(&block) {
            self.springs.push(block);
        }
    }

    pub fn register_experience(&mut self, block: BlockId, range: MiningExperience) {
        match self
            .experience
            .binary_search_by_key(&block.0, |(id, _)| id.0)
        {
            Ok(i) => self.experience[i].1 = range,
            Err(i) => self.experience.insert(i, (block, range)),
        }
    }

    pub fn experience(&self, block: BlockId) -> Option<MiningExperience> {
        let index = self
            .experience
            .binary_search_by_key(&block.0, |(id, _)| id.0)
            .ok()?;
        Some(self.experience[index].1)
    }

    pub fn register_landing(&mut self, block: BlockId, rule: LandingRule) {
        self.landings[usize::from(block.0)] = rule;
    }

    pub fn landing(&self, state: BlockState) -> LandingRule {
        if super::upwards_icicle_tip(state) {
            return LandingRule::Stalagmite;
        }
        self.landings[usize::from(state.block().0)]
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
