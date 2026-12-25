//! Views over the deferred loot section of the data image.

use std::{fmt, sync::OnceLock};

use glowberry_bake::{Image, Pod, Span, Str, View};

pub use crate::bake::loot::{
    ConditionRecord, EntryRecord, FunctionRecord, LevelRecord, NamedNumber, PoolRecord,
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
    /// Wall forms share the standing block's table and random sequence.
    pub fn loot_owner(self) -> Option<Self> {
        let root = loot();
        let [owner, index] = *root.slice(root.by_block).get(usize::from(self.0))?;
        (index != 0).then_some(Self(owner))
    }

    pub fn loot_table(self) -> Option<LootTable> {
        let root = loot();
        let [_, index] = *root.slice(root.by_block).get(usize::from(self.0))?;
        Some(root.slice(root.blocks)[usize::from(index.checked_sub(1)?)].decode(root.image()))
    }
}

pub fn uses_sequence(id: &str) -> bool {
    let root = loot();
    !root
        .slice(root.unnamed)
        .iter()
        .any(|&name| root.str(name) == id)
}

/// Resolve a full id or a path in the default namespace.
pub fn named_table(id: &str) -> Option<LootTable> {
    let loot = loot();
    let (namespace, path) = id.split_once(':').unwrap_or(("minecraft", id));
    if let Some(path) = path.strip_prefix("blocks/") {
        let block = if namespace == "minecraft" {
            BlockId::from_name(path)
        } else {
            BlockId::from_name(&format!("{namespace}:{path}"))
        };
        if let Some(block) = block
            && block.loot_owner() == Some(block)
        {
            return block.loot_table();
        }
    }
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

/// The full name of every table.
pub(crate) fn names() -> Vec<String> {
    let loot = loot();
    let blocks = (0..loot.by_block.len()).filter_map(|id| {
        let block = BlockId(id as u16);
        let (namespace, path) = block.name().split_once(':')?;
        (block.loot_owner() == Some(block)).then(|| format!("{namespace}:blocks/{path}"))
    });
    let named = loot.slice(loot.named).iter();
    let mut names: Vec<_> = blocks
        .chain(named.map(|table| loot.str(table.name).to_owned()))
        .collect();
    names.sort_unstable();
    names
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
    Tag {
        tag: TagKey,
        conditions: LootList<ConditionRecord>,
        modifiers: LootList<FunctionRecord>,
    },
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
        inline: Option<LootTable>,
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
    Vehicle(&'static str, bool),
    Subject(&'static str),
    Sheep(&'static str),
    Chicken(&'static str),
    Mooshroom(&'static str),
    SmallCube(bool),
    Captain,
    SkeletonKiller,
    Smelts,
    Frog(&'static str),
    Lightning,
    Fireball,
    OnFire,
    LootingChance {
        unenchanted: f32,
        base: f32,
        step: f32,
    },
    SurvivesExplosion,
    Named(NamedCondition),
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
}

/// A predicate by its name.
pub struct NamedCondition {
    pub(crate) name: Str,
    /// What vanilla has under it.
    pub stock: LootList<ConditionRecord>,
}

impl NamedCondition {
    /// Read only when asked for, as nobody does without packs.
    pub fn name(&self) -> &'static str {
        self.stock.image.str(self.name)
    }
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
    LootingIncrease(LootNumber, i64),
    Trim(&'static str),
    Instrument(TagKey),
    Amplifier(LootNumber),
    Enchantments(LootList<NamedNumber>),
    Stew(LootList<NamedNumber>),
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
        options: LootEnchantments,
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
    CopyBlockEntityComponents(LootList<Str>),
}

/// The enchantments a random one is picked from.
#[derive(Clone, Copy, Debug)]
pub enum LootEnchantments {
    Tag(TagKey),
    Listed(&'static [u16]),
}

impl LootEnchantments {
    pub fn ids(self) -> &'static [u16] {
        match self {
            Self::Tag(tag) => tag.ids(),
            Self::Listed(ids) => ids,
        }
    }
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

impl fmt::Debug for NamedCondition {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {:?}", self.name(), self.stock)
    }
}

impl fmt::Debug for InvertedCondition {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.term().fmt(f)
    }
}

#[test]
fn all_loot_tables() {
    let loot = loot();
    assert_eq!(loot.named.len() + loot.blocks.len(), 1473);
    for entry in loot.slice(loot.named) {
        assert!(named_table(loot.str(entry.name)).is_some());
    }
}
