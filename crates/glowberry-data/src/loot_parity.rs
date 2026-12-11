#[allow(dead_code)]
mod legacy {
    use crate::{BlockId, ItemId};

    include!(concat!(env!("OUT_DIR"), "/loot.rs"));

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
        /// A kind Glowberry can't evaluate yet. It drops nothing.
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
        /// A kind Glowberry can't evaluate yet. It never passes.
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
        Tag(crate::TagKey),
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
        /// Copies data from the block entity, which Glowberry doesn't keep yet.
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
}

use crate::{
    BlockId,
    loot::{chest_table, loot, piglin_bartering},
};

#[test]
fn every_loot_entry_matches_the_static_tables() {
    let root = loot();
    assert_eq!(root.by_block.len(), legacy::BLOCK_LOOT.len());
    for (index, expected) in legacy::BLOCK_LOOT.iter().enumerate() {
        assert_eq!(
            format!("{:?}", BlockId(index as u16).loot_table()),
            format!("{expected:?}"),
            "block {index}"
        );
    }
    assert_eq!(root.chests.len(), legacy::CHEST_LOOT.len());
    for &(name, expected) in legacy::CHEST_LOOT {
        assert_eq!(
            format!("{:?}", chest_table(name).unwrap()),
            format!("{expected:?}"),
            "{name}"
        );
    }
    assert_eq!(
        format!("{:?}", piglin_bartering()),
        format!("{:?}", legacy::PIGLIN_BARTERING)
    );
}
