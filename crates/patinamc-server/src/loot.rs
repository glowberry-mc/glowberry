//! Evaluates the block and chest loot tables `patinamc-data` compiles in.
//!
//! Covered: item, alternatives and dynamic entries (dynamic drops nothing
//! until block entities exist); conditions `survives_explosion`, `any_of`,
//! `all_of`, `inverted`, `random_chance`, `table_bonus`, `match_block`,
//! `location_check` on a block, `entity_properties` asking only for a
//! breaker, and `match_tool` on items, item tags and enchantment levels;
//! functions `set_count`, `limit_count`, `apply_bonus` (all three formulas),
//! `copy_state` and `explosion_decay`.
//! `copy_components` is still ignored. Chest tables also support empty and
//! nested entries and random enchantments. Unsupported entries and conditions
//! report a build warning, as do modifiers the evaluator skips.

use std::sync::Arc;

use patinamc_data::{
    BlockState, ItemId, SyncedRegistry,
    loot::{
        BlockMatch, BonusFormula, ItemSet, LootCondition, LootEntry, LootFunction,
        LootFunctionKind, LootNumber, LootPool, LootTable, PIGLIN_BARTERING, ToolMatch,
        chest_table,
    },
};
use patinamc_features::random::CarverRandom;
use patinamc_nbt::Compound;
use patinamc_protocol::{
    item::{BlockStateProperty, Component, ComponentPatch, ComponentType, Enchantment, ItemStack},
    packets::block::BlockPos,
};

use smallvec::SmallVec;

use crate::{entity::mob::Mob, rng::Rng};

trait LootRandom {
    fn below(&mut self, bound: u32) -> u32;
    fn next_f32(&mut self) -> f32;

    fn between(&mut self, min: i64, max: i64) -> i64 {
        if max <= min {
            return min;
        }
        min + i64::from(self.below((max - min + 1).min(i64::from(u32::MAX)) as u32))
    }

    fn coin(&mut self) -> bool {
        self.below(2) != 0
    }
}

impl LootRandom for Rng {
    fn below(&mut self, bound: u32) -> u32 {
        Rng::below(self, bound)
    }

    fn between(&mut self, min: i64, max: i64) -> i64 {
        Rng::between(self, min, max)
    }

    fn next_f32(&mut self) -> f32 {
        Rng::next_f32(self)
    }
}

impl LootRandom for CarverRandom {
    fn below(&mut self, bound: u32) -> u32 {
        CarverRandom::below(self, bound as i32) as u32
    }

    fn next_f32(&mut self) -> f32 {
        CarverRandom::next_f32(self)
    }
}

/// What a loot table can ask about the block being broken.
pub struct Breaking<'a> {
    pub state: BlockState,
    pub pos: BlockPos,
    /// The breaker's main hand, or an empty stack.
    pub tool: &'a ItemStack,
    /// Whether something broke the block, as a player does.
    pub breaker: bool,
    pub luck: f32,
    /// Set only for explosions whose game rule decays drops.
    pub explosion_radius: Option<f32>,
    /// Reads nearby blocks for `location_check`.
    pub block_at: &'a dyn Fn(BlockPos) -> BlockState,
}

/// What breaking the block drops, split into stacks no bigger than the item
/// allows, as vanilla splits them.
pub fn block_drops(context: &Breaking<'_>, rng: &mut Rng) -> Vec<ItemStack> {
    let mut drops = Vec::new();
    for_block_drop(context, rng, |stack| drops.push(stack));
    drops
}

/// What a block an enderman was carrying drops when it dies: its loot
/// with the silk touch diamond axe vanilla's `enderman_loot_drop` provider
/// enchants.
pub fn carried_block_drops(state: BlockState, pos: BlockPos, rng: &mut Rng) -> Vec<ItemStack> {
    let enchantment = SyncedRegistry::get("minecraft:enchantment")
        .and_then(|registry| registry.id_of("minecraft:silk_touch"))
        .map(|id| Enchantment {
            id: id as i32,
            level: 1,
        });
    let patch = ComponentPatch::from_changes(enchantment.map(|enchantment| {
        (
            ComponentType::from_name("minecraft:enchantments").unwrap(),
            Some(Component::Enchantments([enchantment].into())),
        )
    }))
    .unwrap_or_default();
    let axe = ItemId::from_name("minecraft:diamond_axe").expect("vanilla has diamond axes");
    let tool = ItemStack::new(axe, 1, patch);
    let air = |_| patinamc_data::block::AIR;
    block_drops(
        &Breaking {
            state,
            pos,
            tool: &tool,
            breaker: false,
            luck: 0.0,
            explosion_radius: None,
            block_at: &air,
        },
        rng,
    )
}

pub fn for_block_drop(context: &Breaking<'_>, rng: &mut Rng, mut drop: impl FnMut(ItemStack)) {
    if let Some(table) = context.state.block().loot_table() {
        roll_table(table, context, rng, &mut |stack| split(stack, &mut drop));
    }
}

/// Fills the free slots using the loot seed and vanilla's stack splitting and slot order.
pub fn fill_container(
    table: &str,
    seed: i64,
    context: &Breaking<'_>,
    fallback: &mut Rng,
    items: &mut [ItemStack],
) {
    let Some(table) = chest_table(table) else {
        return;
    };
    if seed == 0 {
        // Use gameplay randomness until we store vanilla's named random sequences.
        fill(table, context, fallback, items);
    } else {
        fill(table, context, &mut CarverRandom::new(seed), items);
    }
}

pub fn piglin_barter(rng: &mut Rng) -> SmallVec<[ItemStack; 1]> {
    let state = patinamc_data::block::AIR;
    let context = Breaking {
        state,
        pos: BlockPos::new(0, 0, 0),
        tool: &ItemStack::EMPTY,
        breaker: false,
        luck: 0.0,
        explosion_radius: None,
        block_at: &|_| state,
    };
    let mut stacks = SmallVec::new();
    roll_table(&PIGLIN_BARTERING, &context, rng, &mut |drop| {
        split(drop, &mut |stack| stacks.push(stack))
    });
    stacks
}

fn shuffle<T>(values: &mut [T], rng: &mut impl LootRandom) {
    for end in (1..values.len()).rev() {
        values.swap(end, rng.below(end as u32 + 1) as usize);
    }
}

fn fill(
    table: &LootTable,
    context: &Breaking<'_>,
    rng: &mut impl LootRandom,
    items: &mut [ItemStack],
) {
    let mut rolled = Vec::new();
    roll_table(table, context, rng, &mut |drop| {
        split(drop, &mut |stack| rolled.push(stack))
    });

    let mut free: Vec<_> = items
        .iter()
        .enumerate()
        .filter_map(|(i, item)| item.is_empty().then_some(i))
        .collect();
    shuffle(&mut free, rng);

    let mut stacks: Vec<_> = rolled.extract_if(.., |stack| stack.count() > 1).collect();
    while rolled.len() + stacks.len() < free.len() && !stacks.is_empty() {
        let index = rng.between(0, stacks.len() as i64 - 1) as usize;
        let stack = stacks.remove(index);
        let split = rng.between(1, i64::from(stack.count() / 2)) as i32;
        for count in [stack.count() - split, split] {
            let part = stack.with_count(count);
            if count > 1 && rng.coin() {
                stacks.push(part);
            } else {
                rolled.push(part);
            }
        }
    }
    rolled.append(&mut stacks);
    shuffle(&mut rolled, rng);
    for (slot, stack) in free.into_iter().rev().zip(rolled) {
        items[slot] = stack;
    }
}

/// A stack being built, before it becomes an `ItemStack`. Counts can go
/// negative or past the stack limit along the way.
struct Drop {
    item: ItemId,
    count: i64,
    block_state: Option<Vec<BlockStateProperty>>,
    enchantment: Option<Enchantment>,
    potion: Option<&'static str>,
}

fn split(drop: Drop, out: &mut impl FnMut(ItemStack)) {
    let state = drop.block_state.map(|properties| {
        let kind = ComponentType::from_name("minecraft:block_state").unwrap();
        (kind, Some(Component::BlockState(properties.into())))
    });
    let enchantment = drop.enchantment.map(|enchantment| {
        let key = if drop.item.name() == "minecraft:enchanted_book" {
            "minecraft:stored_enchantments"
        } else {
            "minecraft:enchantments"
        };
        let kind = ComponentType::from_name(key).unwrap();
        (
            kind,
            Some(Component::Enchantments(vec![enchantment].into())),
        )
    });
    // The protocol codec resolves the named potion in the vanilla registry.
    let potion = drop.potion.and_then(|name| {
        let kind = ComponentType::from_name("minecraft:potion_contents").unwrap();
        let stack = ItemStack::from_nbt(
            &Compound::new()
                .with("id", drop.item.name())
                .with("count", 1_i32)
                .with(
                    "components",
                    Compound::new().with(kind.name(), Compound::new().with("potion", name)),
                ),
        )
        .ok()?;
        Some((kind, stack.patch()?.get(kind)?.cloned()))
    });
    let patch = ComponentPatch::from_changes(state.into_iter().chain(enchantment).chain(potion))
        .ok()
        .flatten();
    let max = i64::from(drop.item.max_stack_size().max(1));
    let mut left = drop.count;
    while left > 0 {
        let count = left.min(max);
        let stack = ItemStack::new(drop.item, count as i32, patch.as_ref().map(Arc::clone));
        if !stack.is_empty() {
            out(stack);
        }
        left -= count;
    }
}

fn roll_table<R: LootRandom>(
    table: &LootTable,
    context: &Breaking<'_>,
    rng: &mut R,
    out: &mut dyn FnMut(Drop),
) {
    let mut apply_table = |mut drop: Drop, rng: &mut R| {
        modify(&mut drop, table.modifiers, context, rng);
        out(drop);
    };
    for pool in table.pools {
        roll_pool(pool, context, rng, &mut apply_table);
    }
}

fn roll_pool<R: LootRandom>(
    pool: &LootPool,
    context: &Breaking<'_>,
    rng: &mut R,
    out: &mut dyn FnMut(Drop, &mut R),
) {
    if !all(pool.conditions, context, rng) {
        return;
    }
    let rolls = int(pool.rolls, rng)
        + if context.luck == 0.0 {
            0
        } else {
            (float(pool.bonus, rng) * context.luck).floor() as i64
        };
    for _ in 0..rolls {
        let mut candidates = SmallVec::<[&LootEntry; 8]>::new();
        for entry in pool.entries {
            expand(entry, context, rng, &mut candidates);
        }
        let weight = |entry: &LootEntry| weight(entry, context.luck);
        candidates.retain(|entry| weight(entry) > 0);
        let total: u32 = candidates.iter().map(|e| weight(e)).sum();
        let chosen = match candidates.len() {
            0 => continue,
            1 => candidates[0],
            _ if total == 0 => continue,
            _ => {
                let mut index = rng.below(total) as i64;
                let mut chosen = candidates[0];
                for candidate in &candidates {
                    index -= i64::from(weight(candidate));
                    if index < 0 {
                        chosen = candidate;
                        break;
                    }
                }
                chosen
            }
        };
        match chosen {
            LootEntry::Item {
                item, modifiers, ..
            } => {
                let mut drop = Drop {
                    item: *item,
                    count: 1,
                    block_state: None,
                    enchantment: None,
                    potion: None,
                };
                modify(&mut drop, modifiers, context, rng);
                modify(&mut drop, pool.modifiers, context, rng);
                out(drop, rng);
            }
            LootEntry::Table {
                table: Some(name),
                modifiers,
                ..
            } => {
                if let Some(table) = chest_table(name) {
                    for nested_pool in table.pools {
                        roll_pool(nested_pool, context, rng, &mut |mut drop, rng| {
                            modify(&mut drop, table.modifiers, context, rng);
                            modify(&mut drop, modifiers, context, rng);
                            modify(&mut drop, pool.modifiers, context, rng);
                            out(drop, rng);
                        });
                    }
                }
            }
            _ => {}
        }
    }
}

fn weight(entry: &LootEntry, luck: f32) -> u32 {
    match entry {
        LootEntry::Item {
            weight, quality, ..
        }
        | LootEntry::Table {
            weight, quality, ..
        } => {
            if luck == 0.0 {
                *weight
            } else {
                (*weight as f32 + *quality as f32 * luck).floor() as u32
            }
        }
        _ => 1,
    }
}

/// Adds the entries this one stands for to `candidates`. Returns whether
/// its conditions passed, which alternatives use to pick the first.
fn expand<'t, R: LootRandom>(
    entry: &'t LootEntry,
    context: &Breaking<'_>,
    rng: &mut R,
    candidates: &mut SmallVec<[&'t LootEntry; 8]>,
) -> bool {
    match entry {
        LootEntry::Item { conditions, .. }
        | LootEntry::Table { conditions, .. }
        | LootEntry::Dynamic { conditions } => {
            let passed = all(conditions, context, rng);
            if passed {
                candidates.push(entry);
            }
            passed
        }
        LootEntry::Alternatives {
            children,
            conditions,
        } => {
            all(conditions, context, rng)
                && children
                    .iter()
                    .any(|child| expand(child, context, rng, candidates))
        }
        LootEntry::Unsupported => false,
    }
}

fn all<R: LootRandom>(conditions: &[LootCondition], context: &Breaking<'_>, rng: &mut R) -> bool {
    conditions.iter().all(|c| test(c, context, rng))
}

fn test<R: LootRandom>(condition: &LootCondition, context: &Breaking<'_>, rng: &mut R) -> bool {
    match condition {
        LootCondition::SurvivesExplosion => context
            .explosion_radius
            .is_none_or(|radius| rng.next_f32() <= radius.recip()),
        LootCondition::AnyOf(terms) => terms.iter().any(|c| test(c, context, rng)),
        LootCondition::AllOf(terms) => all(terms, context, rng),
        LootCondition::Inverted(term) => !test(term, context, rng),
        LootCondition::RandomChance(chance) => rng.next_f32() < *chance,
        LootCondition::TableBonus {
            enchantment,
            chances,
        } => {
            let level = usize::from(enchantment_level(context.tool, enchantment));
            let chance = chances[level.min(chances.len() - 1)];
            rng.next_f32() < chance
        }
        LootCondition::MatchBlock(matcher) => matches_block(matcher, context.state),
        LootCondition::LocationCheck { offset, block } => {
            let [dx, dy, dz] = offset.map(|d| d as i32);
            let pos = BlockPos::new(context.pos.x + dx, context.pos.y + dy, context.pos.z + dz);
            matches_block(block, (context.block_at)(pos))
        }
        LootCondition::EntityPresent => context.breaker,
        LootCondition::MatchTool(matcher) => matches_tool(matcher, context.tool),
        LootCondition::Unsupported => false,
    }
}

fn matches_block(matcher: &BlockMatch, state: BlockState) -> bool {
    state.block() == matcher.block
        && matcher
            .state
            .iter()
            .all(|&(name, value)| state.get_str(name) == Some(value))
}

fn matches_tool(matcher: &ToolMatch, tool: &ItemStack) -> bool {
    (matches!(matcher.items, ItemSet::Any)
        || (!tool.is_empty() && matches_item(&matcher.items, tool.item())))
        && matcher
            .enchantments
            .iter()
            .all(|&(name, min)| enchantment_level(tool, name) >= min)
}

fn matches_item(set: &ItemSet, item: ItemId) -> bool {
    match set {
        ItemSet::Any => true,
        ItemSet::Items(items) => items.contains(&item),
        ItemSet::Tag(tag) => patinamc_data::tag("minecraft:item", tag)
            .is_some_and(|ids| ids.binary_search(&u32::from(item.0)).is_ok()),
    }
}

/// The level of an enchantment on a stack, 0 without it.
pub fn enchantment_level(stack: &ItemStack, name: &str) -> u8 {
    let Some(kind) = ComponentType::from_name("minecraft:enchantments") else {
        return 0;
    };
    let Some(Some(Component::Enchantments(list))) = stack.patch().and_then(|p| p.get(kind)) else {
        return 0;
    };
    let Some(id) = SyncedRegistry::get("minecraft:enchantment").and_then(|r| r.id_of(name)) else {
        return 0;
    };
    list.iter()
        .find(|e| e.id == id as i32)
        .map_or(0, |e| e.level)
}

fn modify<R: LootRandom>(
    drop: &mut Drop,
    functions: &[LootFunction],
    context: &Breaking<'_>,
    rng: &mut R,
) {
    for function in functions {
        if !all(function.conditions, context, rng) {
            continue;
        }
        match &function.kind {
            LootFunctionKind::EnchantRandomly {
                options,
                only_compatible,
            } => {
                let book = drop.item.name() == "minecraft:book";
                let options: Vec<_> = options
                    .iter()
                    .filter(|option| {
                        book || !only_compatible || matches_item(&option.supported, drop.item)
                    })
                    .collect();
                if !options.is_empty() {
                    let selected = options[rng.below(options.len() as u32) as usize];
                    let id = SyncedRegistry::get("minecraft:enchantment")
                        .unwrap()
                        .id_of(selected.name)
                        .unwrap();
                    let level = rng.between(1, i64::from(selected.max_level)) as u8;
                    drop.enchantment = Some(Enchantment {
                        id: id as i32,
                        level,
                    });
                    if book {
                        drop.item = ItemId::from_name("minecraft:enchanted_book").unwrap();
                        drop.count = 1;
                    }
                }
            }
            LootFunctionKind::SetPotion(name) => drop.potion = Some(name),
            LootFunctionKind::SetCount { count, add } => {
                let value = int(*count, rng);
                drop.count = if *add { drop.count + value } else { value };
            }
            LootFunctionKind::LimitCount { min, max } => {
                if let Some(min) = min {
                    drop.count = drop.count.max(*min);
                }
                if let Some(max) = max {
                    drop.count = drop.count.min(*max);
                }
            }
            LootFunctionKind::ApplyBonus {
                enchantment,
                formula,
            } => {
                let level = i64::from(enchantment_level(context.tool, enchantment));
                drop.count = bonus(*formula, drop.count, level, rng);
            }
            LootFunctionKind::CopyState { block, properties } => {
                if context.state.block() == *block {
                    let copied = properties.iter().filter_map(|&name| {
                        Some(BlockStateProperty {
                            name: name.into(),
                            value: context.state.get_str(name)?.into(),
                        })
                    });
                    drop.block_state.get_or_insert_with(Vec::new).extend(copied);
                }
            }
            LootFunctionKind::ExplosionDecay => {
                if let Some(radius) = context.explosion_radius {
                    let chance = radius.recip();
                    drop.count =
                        (0..drop.count).filter(|_| rng.next_f32() <= chance).count() as i64;
                }
            }
            LootFunctionKind::CopyBlockEntityComponents | LootFunctionKind::Unsupported => {}
        }
    }
}

fn bonus<R: LootRandom>(formula: BonusFormula, count: i64, level: i64, rng: &mut R) -> i64 {
    match formula {
        BonusFormula::OreDrops if level > 0 => {
            // A random multiplier from 1 to level + 1, with 1 twice as likely.
            let extra = (i64::from(rng.below(level as u32 + 2)) - 1).max(0);
            count * (extra + 1)
        }
        BonusFormula::OreDrops => count,
        BonusFormula::UniformBonusCount { multiplier } => {
            count + i64::from(rng.below((multiplier * level + 1) as u32))
        }
        BonusFormula::BinomialWithBonusCount { extra, probability } => {
            count
                + (0..level + extra)
                    .filter(|_| rng.next_f32() < probability)
                    .count() as i64
        }
    }
}

/// A number as a whole count, as vanilla's int providers give it.
fn float<R: LootRandom>(number: LootNumber, rng: &mut R) -> f32 {
    match number {
        LootNumber::Constant(value) => value,
        LootNumber::Uniform(min, max) => min + rng.next_f32() * (max - min),
        LootNumber::Binomial(n, p) => (0..n).filter(|_| rng.next_f32() < p).count() as f32,
    }
}

fn int<R: LootRandom>(number: LootNumber, rng: &mut R) -> i64 {
    match number {
        LootNumber::Constant(value) => value.round() as i64,
        LootNumber::Uniform(min, max) => rng.between(min.round() as i64, max.round() as i64),
        LootNumber::Binomial(n, p) => (0..n).filter(|_| rng.next_f32() < p).count() as i64,
    }
}

/// The farm animal loot table's independent pools, with one roll each.
pub struct MobLoot {
    pub raw: &'static str,
    pub cooked: &'static str,
    pub meat_count: (i64, i64),
    pub byproduct: Option<(&'static str, u32)>,
    pub extra: Option<fn(&Mob) -> Option<ItemStack>>,
}

pub fn mob_drops(mob: &Mob, looting: u8, rng: &mut Rng) -> impl Iterator<Item = ItemStack> + use<> {
    let stacks = if let Some(drops) = mob.ty.hooks.drops {
        let mut stacks = drops(mob, looting, rng).into_iter();
        [stacks.next(), stacks.next(), stacks.next(), stacks.next()]
    } else if let Some(loot) = mob
        .ty
        .hostile
        .as_ref()
        .and_then(|hostile| hostile.loot.as_ref())
    {
        let (min, max) = loot.count;
        let count = |rng: &mut Rng| {
            min + rng.below((max - min + 1) as u32) as i32
                + (rng.next_f32() * f32::from(looting)).round() as i32
        };
        let common = count(rng);
        let rare = (mob.player_damage_ticks > 0
            && !loot.rare.is_empty()
            && rng.next_f32() < 0.025 + f32::from(looting) * 0.01)
            .then(|| {
                let mut name = loot.rare[rng.below(loot.rare.len() as u32) as usize];
                if mob.fire > 0
                    && let Some((raw, cooked)) = loot.cooked
                    && name == raw
                {
                    name = cooked;
                }
                farm_stack(name, 1)
            });
        let secondary = loot.secondary.map(|item| farm_stack(item, count(rng)));
        let player_bonus = loot
            .player_bonus
            .filter(|_| mob.player_damage_ticks > 0)
            .map(|drop| drop(looting, rng));
        [
            Some(farm_stack(loot.common, common)),
            secondary,
            rare,
            player_bonus,
        ]
    } else {
        mob.ty
            .loot
            .filter(|_| mob.age >= 0)
            .map_or([None, None, None, None], |loot| {
                let bonus = |rng: &mut Rng| (rng.next_f32() * f32::from(looting)).round() as i32;
                let other = loot.byproduct.map(|(item, max)| {
                    let count = rng.below(max + 1) as i32 + bonus(rng);
                    farm_stack(item, count)
                });
                let (min, max) = loot.meat_count;
                let count = rng.between(min, max) as i32 + bonus(rng);
                let meat = farm_stack(if mob.fire > 0 { loot.cooked } else { loot.raw }, count);
                let extra = loot.extra.and_then(|extra| extra(mob));
                [other, Some(meat), extra, None]
            })
    };
    stacks
        .into_iter()
        .flatten()
        .filter(|stack| !stack.is_empty())
}

pub fn mob_experience(mob: &Mob, rng: &mut Rng) -> i32 {
    if mob.player_damage_ticks == 0 {
        return 0;
    }
    let Some(hostile) = &mob.ty.hostile else {
        return if mob.age >= 0 {
            1 + rng.below(3) as i32
        } else {
            0
        };
    };
    let mut xp = mob
        .ty
        .hooks
        .experience
        .map_or(hostile.experience, |experience| experience(mob));
    if mob.age < 0
        && let Some(baby) = hostile.baby
    {
        xp = (xp as f32 * baby.experience_multiplier) as i32;
    }
    if xp > 0 {
        for (_, slot, _) in mob.equipped() {
            if slot != "saddle" && mob.equipment_drop_chance(slot) <= 1.0 {
                xp += 1 + rng.below(3) as i32;
            }
        }
    }
    xp
}

pub fn mob_equipment_drops(mob: &Mob, bonus: f32, rng: &mut Rng) -> SmallVec<[ItemStack; 8]> {
    let mut drops = SmallVec::new();
    let hostile = mob.ty.hostile.is_some();
    let strider = mob.type_id.name() == crate::entity::mob::vanilla::strider::NAME;
    if !hostile && !strider {
        return drops;
    }
    for (_, slot, mut stack) in mob.equipped() {
        if !hostile && slot != "saddle" {
            continue;
        }
        let chance = mob.equipment_drop_chance(slot);
        let preserved = chance > 1.0;
        if chance <= 0.0
            || (!preserved && (mob.player_damage_ticks == 0 || rng.next_f32() >= chance + bonus))
            || crate::enchantments::enabled(
                &stack,
                crate::enchantments::ANY,
                patinamc_data::enchantments::Action::Vanishing,
            )
        {
            continue;
        }
        if !preserved
            && !stack.has_unit_component("minecraft:unbreakable")
            && let Some(max) = stack.integer_component(
                "minecraft:max_damage",
                stack.item().max_damage().map(i32::from),
            )
        {
            let remaining = rng.below((max - 3).max(1) as u32);
            let damage = max - rng.below(1 + remaining) as i32;
            let key = ComponentType::from_name("minecraft:damage").unwrap();
            stack = stack.with_component(key, Some(Component::Integer(damage)));
        }
        drops.push(stack);
    }
    drops
}

pub fn farm_stack(path: &str, count: i32) -> ItemStack {
    let id = ItemId::from_name(&format!("minecraft:{path}")).expect("vanilla farm drop");
    ItemStack::new(id, count, None)
}

pub fn sheep_wool(colour: u8, count: i32) -> ItemStack {
    let colours = [
        "white_wool",
        "orange_wool",
        "magenta_wool",
        "light_blue_wool",
        "yellow_wool",
        "lime_wool",
        "pink_wool",
        "gray_wool",
        "light_gray_wool",
        "cyan_wool",
        "purple_wool",
        "blue_wool",
        "brown_wool",
        "green_wool",
        "red_wool",
        "black_wool",
    ];
    farm_stack(colours[usize::from(colour & 15)], count)
}

#[cfg(test)]
mod tests {
    use patinamc_data::BlockId;

    use super::*;

    #[test]
    fn baby_zombie_loot_and_experience_follow_vanilla_rules() {
        use crate::entity::mob::{BABY_AGE, test_type};
        use patinamc_nbt::Compound;

        let mut mob = Mob::new(test_type("zombie"), 0, [0.0; 3]);
        mob.age = BABY_AGE;
        mob.fire = 160;
        let mut rng = Rng::seeded(42);
        assert_eq!(mob_experience(&mob, &mut rng), 0);
        for _ in 0..100 {
            assert!(
                mob_drops(&mob, 0, &mut rng)
                    .all(|stack| stack.item().name() == "minecraft:rotten_flesh")
            );
        }
        mob.player_damage_ticks = 100;
        assert_eq!(mob_experience(&mob, &mut rng), 12);
        let mut drops = std::collections::BTreeSet::new();
        for _ in 0..1000 {
            drops.extend(mob_drops(&mob, 3, &mut rng).map(|stack| stack.item().name()));
        }
        assert_eq!(
            drops,
            [
                "minecraft:baked_potato",
                "minecraft:carrot",
                "minecraft:iron_ingot",
                "minecraft:rotten_flesh"
            ]
            .into(),
        );
        mob.extra = Some(Arc::new(
            Compound::new().with(
                "equipment",
                Compound::new().with(
                    "head",
                    Compound::new()
                        .with("id", "minecraft:iron_helmet")
                        .with("count", 1),
                ),
            ),
        ));
        assert!((13..=15).contains(&mob_experience(&mob, &mut rng)));
        Arc::make_mut(mob.extra.as_mut().unwrap())
            .insert("drop_chances", Compound::new().with("head", 2.0_f32));
        assert_eq!(mob_experience(&mob, &mut rng), 12);
    }

    fn item(name: &str) -> ItemId {
        ItemId::from_name(name).unwrap()
    }

    fn enchanted(name: &str, enchantment: &str, level: u8) -> ItemStack {
        let id = SyncedRegistry::get("minecraft:enchantment")
            .and_then(|r| r.id_of(enchantment))
            .unwrap() as i32;
        let kind = ComponentType::from_name("minecraft:enchantments").unwrap();
        let patch = ComponentPatch::from_changes([(
            kind,
            Some(Component::Enchantments([Enchantment { id, level }].into())),
        )])
        .unwrap();
        ItemStack::new(item(name), 1, patch)
    }

    /// Drops as (item name, count) pairs.
    fn drops(state: BlockState, tool: &ItemStack, rng: &mut Rng) -> Vec<(&'static str, i32)> {
        let air = |_| patinamc_data::block::AIR;
        let context = Breaking {
            state,
            pos: BlockPos::new(0, 64, 0),
            tool,
            breaker: true,
            luck: 0.0,
            explosion_radius: None,
            block_at: &air,
        };
        block_drops(&context, rng)
            .iter()
            .map(|s| (s.item().name(), s.count()))
            .collect()
    }

    fn block(name: &str) -> BlockState {
        BlockId::from_name(name).unwrap().default_state()
    }

    #[test]
    fn plain_and_silk_touch_drops_match_vanilla() {
        let mut rng = Rng::seeded(1);
        let pickaxe = ItemStack::new(item("minecraft:iron_pickaxe"), 1, None);
        let silk = enchanted("minecraft:iron_pickaxe", "minecraft:silk_touch", 1);
        assert_eq!(
            drops(block("minecraft:stone"), &pickaxe, &mut rng),
            [("minecraft:cobblestone", 1)]
        );
        assert_eq!(
            drops(block("minecraft:stone"), &silk, &mut rng),
            [("minecraft:stone", 1)]
        );
        assert_eq!(
            drops(block("minecraft:grass_block"), &ItemStack::EMPTY, &mut rng),
            [("minecraft:dirt", 1)]
        );
        // Wall torches drop torches; bedrock and air drop nothing.
        assert_eq!(
            drops(block("minecraft:wall_torch"), &ItemStack::EMPTY, &mut rng),
            [("minecraft:torch", 1)]
        );
        assert!(drops(block("minecraft:bedrock"), &pickaxe, &mut rng).is_empty());
        assert!(drops(block("minecraft:air"), &pickaxe, &mut rng).is_empty());
    }

    #[test]
    fn block_state_conditions_match_vanilla() {
        let mut rng = Rng::seeded(2);
        let slab = block("minecraft:oak_slab");
        let double = slab.with_str("type", "double").unwrap();
        assert_eq!(
            drops(slab, &ItemStack::EMPTY, &mut rng),
            [("minecraft:oak_slab", 1)]
        );
        assert_eq!(
            drops(double, &ItemStack::EMPTY, &mut rng),
            [("minecraft:oak_slab", 2)]
        );
        // Unripe wheat gives back one seed; ripe wheat gives wheat and 1 to 4 seeds.
        let wheat = block("minecraft:wheat");
        assert_eq!(
            drops(wheat, &ItemStack::EMPTY, &mut rng),
            [("minecraft:wheat_seeds", 1)]
        );
        let ripe = wheat.with_str("age", "7").unwrap();
        for _ in 0..50 {
            let got = drops(ripe, &ItemStack::EMPTY, &mut rng);
            assert_eq!(got[0], ("minecraft:wheat", 1));
            assert!(
                got[1..]
                    .iter()
                    .all(|&(name, n)| name == "minecraft:wheat_seeds" && (1..=4).contains(&n))
            );
        }
    }

    #[test]
    fn fortune_follows_vanilla_formulas() {
        let mut rng = Rng::seeded(3);
        let plain = ItemStack::new(item("minecraft:iron_pickaxe"), 1, None);
        let fortune = enchanted("minecraft:iron_pickaxe", "minecraft:fortune", 3);
        let coal = block("minecraft:coal_ore");
        assert_eq!(drops(coal, &plain, &mut rng), [("minecraft:coal", 1)]);
        // Ore drops with Fortune III: 1 to 4 coal, 1 with chance 2 in 5.
        let mut counts = [0; 5];
        for _ in 0..10_000 {
            let got = drops(coal, &fortune, &mut rng);
            counts[got[0].1 as usize] += 1;
        }
        assert_eq!(counts[0], 0);
        assert!((3700..4300).contains(&counts[1]), "{counts:?}");
        assert!(
            counts[2..].iter().all(|&n| (1700..2300).contains(&n)),
            "{counts:?}"
        );

        // Redstone ore: 4 or 5, plus 0 to 3 with Fortune III (uniform bonus).
        let redstone = block("minecraft:redstone_ore");
        for _ in 0..200 {
            let n = drops(redstone, &fortune, &mut rng)[0].1;
            assert!((4..=8).contains(&n), "{n}");
        }
        for _ in 0..200 {
            let n = drops(redstone, &plain, &mut rng)[0].1;
            assert!((4..=5).contains(&n), "{n}");
        }
    }

    #[test]
    fn leaves_need_shears_and_glowstone_is_capped() {
        let mut rng = Rng::seeded(4);
        let shears = ItemStack::new(item("minecraft:shears"), 1, None);
        assert_eq!(
            drops(block("minecraft:oak_leaves"), &shears, &mut rng),
            [("minecraft:oak_leaves", 1)]
        );
        // Without shears leaves drop saplings, sticks and apples by chance, never themselves.
        for _ in 0..200 {
            let got = drops(block("minecraft:oak_leaves"), &ItemStack::EMPTY, &mut rng);
            assert!(got.iter().all(|(name, _)| *name != "minecraft:oak_leaves"));
        }
        let fortune = enchanted("minecraft:iron_pickaxe", "minecraft:fortune", 3);
        for _ in 0..200 {
            let n = drops(block("minecraft:glowstone"), &fortune, &mut rng)[0].1;
            assert!((2..=4).contains(&n), "{n}");
        }
    }
}

#[cfg(test)]
mod farm_tests {
    use super::*;
    use crate::entity::mob::test_type;

    #[test]
    fn farm_drops_match_vanilla_pool_bounds() {
        let mut rng = Rng::seeded(42);
        let mut pig = Mob::new(test_type("pig"), 1, [0.0; 3]);
        pig.fire = 20;
        let mut counts = [false; 4];
        for _ in 0..100 {
            let drops: Vec<_> = mob_drops(&pig, 0, &mut rng).collect();
            assert_eq!(drops.len(), 1);
            assert_eq!(drops[0].item().name(), "minecraft:cooked_porkchop");
            let count = drops[0].count() as usize;
            assert!((1..=3).contains(&count));
            counts[count] = true;
        }
        assert_eq!(counts, [false, true, true, true]);

        let mut sheep = Mob::new(test_type("sheep"), 2, [0.0; 3]);
        sheep.state[0] = 14;
        let drops: Vec<_> = mob_drops(&sheep, 0, &mut rng).collect();
        assert_eq!(drops[1].item().name(), "minecraft:red_wool");
        assert_eq!(drops[1].count(), 1);
        sheep.state[0] |= 16;
        assert_eq!(mob_drops(&sheep, 0, &mut rng).count(), 1);
        sheep.age = -1;
        assert_eq!(mob_drops(&sheep, 0, &mut rng).count(), 0);
    }
}
