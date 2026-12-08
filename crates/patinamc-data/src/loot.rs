//! Vanilla's block and chest loot tables as static data. The build script compiles
//! each JSON table into these types, so a table is a tree of slices in
//! rodata and evaluating it allocates nothing but the drops. The server
//! evaluates them; this crate only describes them.

use crate::{BlockId, ItemId};

include!(concat!(env!("OUT_DIR"), "/loot.rs"));

impl BlockId {
    /// What the block drops when broken, if it drops anything at all.
    pub fn loot_table(self) -> Option<&'static LootTable> {
        BLOCK_LOOT.get(usize::from(self.0)).copied().flatten()
    }
}

/// Loot tables used by chests and barrels.
pub fn chest_table(id: &str) -> Option<&'static LootTable> {
    let namespaced;
    let id = if id.contains(':') {
        id
    } else {
        namespaced = format!("minecraft:{id}");
        &namespaced
    };
    CHEST_LOOT
        .binary_search_by_key(&id, |(name, _)| *name)
        .ok()
        .map(|index| CHEST_LOOT[index].1)
}

#[derive(Debug)]
pub struct LootTable {
    pub pools: &'static [LootPool],
    /// Applied to everything any pool drops.
    pub modifiers: &'static [LootFunction],
}

#[derive(Debug)]
pub struct LootPool {
    pub rolls: LootNumber,
    pub bonus: LootNumber,
    pub conditions: &'static [LootCondition],
    pub entries: &'static [LootEntry],
    pub modifiers: &'static [LootFunction],
}

#[derive(Debug)]
pub enum LootEntry {
    Item {
        item: ItemId,
        weight: u32,
        quality: i32,
        conditions: &'static [LootCondition],
        modifiers: &'static [LootFunction],
    },
    /// An empty result or another named table, picked like an item entry.
    Table {
        table: Option<&'static str>,
        weight: u32,
        quality: i32,
        conditions: &'static [LootCondition],
        modifiers: &'static [LootFunction],
    },
    /// The first child whose conditions pass.
    Alternatives {
        children: &'static [LootEntry],
        conditions: &'static [LootCondition],
    },
    /// The block entity's contents, such as a decorated pot's.
    Dynamic {
        conditions: &'static [LootCondition],
    },
    /// A kind PatinaMC can't evaluate yet. It drops nothing.
    Unsupported,
}

/// A number drawn per use.
#[derive(Clone, Copy, Debug)]
pub enum LootNumber {
    Constant(f32),
    /// Between the two, inclusive.
    Uniform(f32, f32),
    /// Successes in `n` trials of chance `p`.
    Binomial(i64, f32),
}

#[derive(Debug)]
pub enum LootCondition {
    /// An item survives blast decay with probability 1 / radius.
    SurvivesExplosion,
    AnyOf(&'static [LootCondition]),
    AllOf(&'static [LootCondition]),
    Inverted(&'static LootCondition),
    RandomChance(f32),
    /// The chance at the tool's level of `enchantment`, capped at the last.
    TableBonus {
        enchantment: &'static str,
        chances: &'static [f32],
    },
    /// The broken block matches.
    MatchBlock(BlockMatch),
    /// The block this far from the broken one matches.
    LocationCheck {
        offset: [i64; 3],
        block: BlockMatch,
    },
    /// Something broke the block, rather than an explosion or a piston.
    EntityPresent,
    MatchTool(ToolMatch),
    /// A kind PatinaMC can't evaluate yet. It never passes.
    Unsupported,
}

#[derive(Debug)]
pub struct BlockMatch {
    pub block: BlockId,
    /// Properties that must have exactly these values.
    pub state: &'static [(&'static str, &'static str)],
}

#[derive(Debug)]
pub struct ToolMatch {
    pub items: ItemSet,
    /// Enchantments the tool needs, with their lowest level.
    pub enchantments: &'static [(&'static str, u8)],
}

#[derive(Debug)]
pub enum ItemSet {
    Any,
    Items(&'static [ItemId]),
    /// An item tag, without its `#`.
    Tag(&'static str),
}

#[derive(Debug)]
pub struct LootFunction {
    pub conditions: &'static [LootCondition],
    pub kind: LootFunctionKind,
}

#[derive(Debug)]
pub enum LootFunctionKind {
    EnchantRandomly {
        options: &'static [LootEnchantment],
        only_compatible: bool,
    },
    SetPotion(&'static str),
    SetCount {
        count: LootNumber,
        add: bool,
    },
    /// Loses items to an explosion; a no-op otherwise.
    ExplosionDecay,
    LimitCount {
        min: Option<i64>,
        max: Option<i64>,
    },
    ApplyBonus {
        enchantment: &'static str,
        formula: BonusFormula,
    },
    /// Copies these properties of the broken block into the stack's
    /// `block_state` component.
    CopyState {
        block: BlockId,
        properties: &'static [&'static str],
    },
    /// Copies data from the block entity, which PatinaMC doesn't keep yet.
    CopyBlockEntityComponents,
    Unsupported,
}

#[derive(Debug)]
pub struct LootEnchantment {
    pub name: &'static str,
    pub max_level: u8,
    pub supported: ItemSet,
}

#[derive(Clone, Copy, Debug)]
pub enum BonusFormula {
    /// Fortune on ores: multiplies the count.
    OreDrops,
    UniformBonusCount {
        multiplier: i64,
    },
    BinomialWithBonusCount {
        extra: i64,
        probability: f32,
    },
}
