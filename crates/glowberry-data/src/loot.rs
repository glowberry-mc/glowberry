//! Views over block drops, interaction, chest, fishing and bartering loot in the data image.

use std::{fmt, sync::OnceLock};

use glowberry_bake::{Image, Pod, Span, Str, View};

pub use crate::bake::loot::{
    ConditionRecord, EnchantmentRecord, EntryRecord, FunctionRecord, LevelRecord, PoolRecord,
    PropertyRecord,
};
use crate::{
    BlockId, ItemId, TagKey,
    bake::{content, loot::LootRoot},
};

pub(crate) fn loot() -> View<LootRoot> {
    static LOOT: OnceLock<View<LootRoot>> = OnceLock::new();
    *LOOT.get_or_init(|| {
        let root = content();
        root.image().section(root.loot)
    })
}

impl BlockId {
    /// What the block drops when broken, if it drops anything at all.
    pub fn loot_table(self) -> Option<LootTable> {
        let loot = loot();
        let index = *loot.slice(loot.by_block).get(usize::from(self.0))?;
        let table = &loot.slice(loot.blocks)[usize::from(index.checked_sub(1)?)];
        Some(table.decode(loot.image()))
    }
}

/// Named chest, interaction and fishing loot tables, including nested entries.
pub fn named_table(id: &str) -> Option<LootTable> {
    let loot = loot();
    let named = loot.slice(loot.named);
    let index = named
        .binary_search_by(|table| {
            let name = loot.str(table.name);
            if id.contains(':') {
                name.cmp(id)
            } else {
                name.bytes()
                    .cmp(b"minecraft:".iter().copied().chain(id.bytes()))
            }
        })
        .ok()?;
    Some(named[index].table.decode(loot.image()))
}

pub fn piglin_bartering() -> LootTable {
    let loot = loot();
    loot.piglin.decode(loot.image())
}

/// A list of loot records. Decode each child only when evaluation visits it.
pub struct LootList<T: 'static> {
    image: &'static Image,
    records: &'static [T],
}

impl<T> Clone for LootList<T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T> Copy for LootList<T> {}

pub trait LootRecord: Pod {
    type Value;

    fn decode(&self, image: &'static Image) -> Self::Value;
}

impl<T: LootRecord> LootList<T> {
    pub(crate) fn new(image: &'static Image, span: Span<T>) -> Self {
        Self {
            image,
            records: image.slice(span),
        }
    }

    pub fn iter(self) -> impl ExactSizeIterator<Item = T::Value> + Clone {
        self.records
            .iter()
            .map(move |record| record.decode(self.image))
    }
}

impl LootList<EntryRecord> {
    pub fn entries(self) -> impl Iterator<Item = View<EntryRecord>> {
        self.records
            .iter()
            .map(move |record| self.image.view(record))
    }
}

#[derive(Debug)]
pub struct LootTable {
    pub pools: LootList<PoolRecord>,
    /// Applied to everything any pool drops.
    pub modifiers: LootList<FunctionRecord>,
}

#[derive(Debug)]
pub struct LootPool {
    pub rolls: LootNumber,
    pub bonus: LootNumber,
    pub conditions: LootList<ConditionRecord>,
    pub entries: LootList<EntryRecord>,
    pub modifiers: LootList<FunctionRecord>,
}

#[derive(Debug)]
pub enum LootEntry {
    Item {
        item: ItemId,
        weight: u32,
        quality: i32,
        conditions: LootList<ConditionRecord>,
        modifiers: LootList<FunctionRecord>,
    },
    /// An empty result or another named table, picked like an item entry.
    Table {
        table: Option<&'static str>,
        weight: u32,
        quality: i32,
        conditions: LootList<ConditionRecord>,
        modifiers: LootList<FunctionRecord>,
    },
    /// The first child whose conditions pass.
    Alternatives {
        children: LootList<EntryRecord>,
        conditions: LootList<ConditionRecord>,
    },
    Dynamic {
        conditions: LootList<ConditionRecord>,
    },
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
    KilledByPlayer,
    Vehicle(&'static str),
    OnFire,
    LootingChance {
        unenchanted: f32,
        base: f32,
        step: f32,
    },
    SurvivesExplosion,
    AnyOf(LootList<ConditionRecord>),
    AllOf(LootList<ConditionRecord>),
    Inverted(InvertedCondition),
    RandomChance(f32),
    TableBonus {
        enchantment: &'static str,
        chances: &'static [f32],
    },
    MatchBlock(BlockMatch),
    LocationCheck {
        offset: [i64; 3],
        block: BlockMatch,
    },
    OpenWater(bool),
    Biome(&'static str),
    EntityPresent,
    MatchTool(ToolMatch),
    Unsupported,
}

pub struct InvertedCondition(pub(crate) LootList<ConditionRecord>);

impl InvertedCondition {
    pub fn term(&self) -> LootCondition {
        self.0
            .iter()
            .next()
            .expect("inverted loot condition has a term")
    }
}

#[derive(Debug)]
pub struct BlockMatch {
    pub block: BlockId,
    /// Properties that must have exactly these values.
    pub state: LootList<PropertyRecord>,
}

#[derive(Debug)]
pub struct ToolMatch {
    pub items: ItemSet,
    /// Enchantments the tool needs, with their lowest level.
    pub enchantments: LootList<LevelRecord>,
}

#[derive(Debug)]
pub enum ItemSet {
    Any,
    Items(&'static [ItemId]),
    Tag(TagKey),
}

#[derive(Debug)]
pub struct LootFunction {
    pub conditions: LootList<ConditionRecord>,
    pub kind: LootFunctionKind,
}

#[derive(Debug)]
pub enum LootFunctionKind {
    LootingIncrease(LootNumber),
    Smelt,
    ExplorationMap(crate::villagers::MapTarget),
    MapName(&'static str),
    DiscardUnlocated,
    SetDamage {
        fraction: LootNumber,
        add: bool,
    },
    EnchantWithLevels {
        levels: LootNumber,
        options: TagKey,
    },
    EnchantRandomly {
        options: LootList<EnchantmentRecord>,
        only_compatible: bool,
    },
    SetPotion(&'static str),
    SetCount {
        count: LootNumber,
        add: bool,
    },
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
        properties: LootList<Str>,
    },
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
    OreDrops,
    UniformBonusCount { multiplier: i64 },
    BinomialWithBonusCount { extra: i64, probability: f32 },
}

impl<T: LootRecord<Value: fmt::Debug>> fmt::Debug for LootList<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(self.iter()).finish()
    }
}

impl fmt::Debug for InvertedCondition {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.term().fmt(f)
    }
}
