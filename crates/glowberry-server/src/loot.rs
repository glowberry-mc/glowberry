//! Roll the baked table tree with a single random stream, including nested entries.

use crate::world::World;
use glowberry_nbt::Tag;
use glowberry_terrain::random::Xoroshiro;
use std::sync::Arc;

use glowberry_bake::View;
use glowberry_data::{
    BlockState, ItemId, SyncedRegistry,
    loot::{
        BlockMatch, BonusFormula, ConditionRecord, EntryRecord, FunctionRecord, ItemSet,
        LootCondition, LootEntry, LootFunctionKind, LootList, LootNumber, LootPool, LootRecord,
        LootTable, ToolMatch, named_table,
    },
};
use glowberry_features::random::CarverRandom;
use glowberry_nbt::Compound;
use glowberry_protocol::{
    item::{BlockStateProperty, Component, ComponentPatch, ComponentType, Enchantment, ItemStack},
    packets::block::BlockPos,
};

use smallvec::SmallVec;

use crate::{
    container::enchanting::{EnchantRandom, enchant_with_levels},
    entity::mob::Mob,
    rng::Rng,
};

pub(crate) trait LootRandom: EnchantRandom {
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

impl LootRandom for Rng {}
impl LootRandom for Xoroshiro {}

/// Keep a tentative stream until any pending map search has completed.
pub(crate) enum Draw {
    Named(Xoroshiro, [i64; 2]),
    Level(Rng),
}

impl Draw {
    pub fn new(world: &World, id: &str) -> Self {
        if glowberry_data::loot::uses_sequence(id) {
            let rng = world.sequence(id);
            let before = rng.state();
            Self::Named(rng, before)
        } else {
            Self::Level(world.rng.clone())
        }
    }

    pub fn commit(self, world: &mut World, id: &str) {
        match self {
            Self::Named(rng, before) if rng.state() != before => world.store_sequence(id, rng),
            Self::Named(..) => {}
            Self::Level(rng) => world.rng = rng,
        }
    }
}

impl EnchantRandom for Draw {
    fn below(&mut self, bound: u32) -> u32 {
        match self {
            Self::Named(rng, _) => rng.below(bound),
            Self::Level(rng) => rng.below(bound),
        }
    }
    fn fraction(&mut self) -> f32 {
        match self {
            Self::Named(rng, _) => rng.fraction(),
            Self::Level(rng) => rng.fraction(),
        }
    }
}
impl LootRandom for Draw {}

pub(crate) fn sequence<T>(
    world: &mut World,
    id: &str,
    roll: impl FnOnce(&World, &mut Draw) -> T,
) -> T {
    let mut rng = Draw::new(world, id);
    let result = roll(world, &mut rng);
    rng.commit(world, id);
    result
}

pub(crate) fn block_sequence<T>(
    world: &mut World,
    owner: glowberry_data::BlockId,
    roll: impl FnOnce(&World, &mut Draw) -> T,
) -> T {
    let (namespace, path) = owner.name().split_once(':').unwrap();
    let mut id = SmallVec::<[u8; 64]>::new();
    id.extend_from_slice(namespace.as_bytes());
    id.extend_from_slice(b":blocks/");
    id.extend_from_slice(path.as_bytes());
    sequence(world, std::str::from_utf8(&id).unwrap(), roll)
}

impl EnchantRandom for CarverRandom {
    fn below(&mut self, bound: u32) -> u32 {
        CarverRandom::below(self, bound as i32) as u32
    }

    fn fraction(&mut self) -> f32 {
        self.next_f32()
    }
}

impl LootRandom for CarverRandom {}

/// What a loot table can ask about the block being broken.
pub struct Breaking<'a> {
    pub state: BlockState,
    pub pos: BlockPos,
    /// The breaker's main hand, or an empty stack.
    pub tool: &'a ItemStack,
    /// Whether something broke the block, as a player does.
    pub breaker: bool,
    pub metadata: Option<&'a Compound>,
    pub luck: f32,
    /// Set only for explosions whose game rule decays drops.
    pub explosion_radius: Option<f32>,
    /// Reads nearby blocks for `location_check`.
    pub block_at: &'a dyn Fn(BlockPos) -> BlockState,
}

/// What breaking the block drops, split into stacks no bigger than the item
/// allows, as vanilla splits them.
pub fn block_drops(context: &Breaking<'_>, rng: &mut impl LootRandom) -> Vec<ItemStack> {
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
    let air = |_| glowberry_data::block::AIR;
    block_drops(
        &Breaking {
            state,
            pos,
            tool: &tool,
            metadata: None,
            breaker: false,
            luck: 0.0,
            explosion_radius: None,
            block_at: &air,
        },
        rng,
    )
}

pub fn for_block_drop(
    context: &Breaking<'_>,
    rng: &mut impl LootRandom,
    mut drop: impl FnMut(ItemStack),
) {
    if let Some(table) = context.state.block().loot_table() {
        roll_table(table, &Context::block(context), rng, &mut |stack| {
            split(stack, &mut drop)
        });
    }
}

pub fn interaction_drops(
    table: &str,
    context: &Breaking<'_>,
    rng: &mut impl LootRandom,
) -> SmallVec<[ItemStack; 2]> {
    let mut drops = SmallVec::new();
    if let Some(table) = named_table(table) {
        roll_table(table, &Context::block(context), rng, &mut |stack| {
            split(stack, &mut |item| drops.push(item))
        });
    }
    drops
}

/// Answers from the structure worker.
#[derive(Default)]
pub struct ChestMaps {
    pub biome: Option<&'static str>,
    /// The sequence can move on during a search, and the roll with it, so
    /// an answer only counts for the target it was found for.
    pub answers: Vec<(glowberry_data::villagers::MapTarget, Option<Compound>)>,
    pub waiting: Option<glowberry_data::villagers::MapTarget>,
    pub search: bool,
}

/// Fills free slots using the loot seed and vanilla's stack splitting and slot order.
pub fn fill_container(
    table: &str,
    seed: i64,
    context: &Breaking<'_>,
    fallback: &mut impl LootRandom,
    items: &mut [ItemStack],
    maps: &mut ChestMaps,
) {
    let Some(table) = named_table(table) else {
        return;
    };
    if seed == 0 {
        fill(table, context, fallback, items, maps);
    } else {
        fill(table, context, &mut CarverRandom::new(seed), items, maps);
    }
}

#[derive(Default, Clone, Copy)]
pub(crate) struct Killer {
    pub skeleton: bool,
    pub frog: Option<&'static str>,
    pub fireball: bool,
    pub lightning: bool,
    pub player: bool,
    pub luck: f32,
}

enum Origin<'a> {
    Block(&'a Breaking<'a>),
    Fishing {
        open: bool,
    },
    Mob {
        victim: &'a Mob,
        vehicle: Option<&'static str>,
        looting: u8,
        killer: Killer,
    },
    Reward,
}

struct Context<'a> {
    tool: &'a ItemStack,
    luck: f32,
    origin: Origin<'a>,
    biome: Option<&'static str>,
}

impl<'a> Context<'a> {
    fn block(block: &'a Breaking<'a>) -> Self {
        Self {
            tool: block.tool,
            luck: block.luck,
            origin: Origin::Block(block),
            biome: None,
        }
    }

    fn explosion_radius(&self) -> Option<f32> {
        match self.origin {
            Origin::Block(block) => block.explosion_radius,
            _ => None,
        }
    }
}

#[cfg(test)]
pub fn fishing(
    rod: &ItemStack,
    luck: f32,
    open: bool,
    biome: u16,
    seed: i64,
) -> SmallVec<[ItemStack; 1]> {
    let table = named_table("minecraft:gameplay/fishing").expect("baked fishing table");
    let biome = SyncedRegistry::get("minecraft:worldgen/biome")
        .expect("biome registry")
        .entries[usize::from(biome)];
    let context = Context {
        tool: rod,
        luck,
        origin: Origin::Fishing { open },
        biome: Some(biome),
    };
    let mut stacks = SmallVec::new();
    roll_table(table, &context, &mut CarverRandom::new(seed), &mut |drop| {
        split(drop, &mut |stack| stacks.push(stack))
    });
    stacks
}

pub(crate) fn catch(
    world: &mut World,
    rod: &ItemStack,
    luck: f32,
    open: bool,
    biome: u16,
) -> Vec<ItemStack> {
    let biome = SyncedRegistry::get("minecraft:worldgen/biome")
        .unwrap()
        .entries[usize::from(biome)];
    named_roll(
        world,
        "minecraft:gameplay/fishing",
        &Context {
            tool: rod,
            luck,
            biome: Some(biome),
            origin: Origin::Fishing { open },
        },
    )
}

pub(crate) fn mine(
    world: &mut World,
    pos: BlockPos,
    tool: &ItemStack,
    luck: f32,
) -> Vec<ItemStack> {
    let state = world.block(pos);
    let Some(id) = state.block().loot_owner() else {
        return Vec::new();
    };
    block_sequence(world, id, |world, rng| {
        let entity = world.block_entity(pos);
        let context = Breaking {
            pos,
            state,
            metadata: entity.and_then(|e| e.metadata()),
            tool,
            breaker: true,
            luck,
            explosion_radius: None,
            block_at: &|at| world.block(at),
        };
        let mut stacks = block_drops(&context, rng);
        if let Some(storage) = entity
            .and_then(|e| e.as_storage())
            .filter(|s| s.kind == crate::block_entity::StorageKind::ShulkerBox)
        {
            for stack in &mut stacks {
                *stack = storage.pack_shulker(stack.clone());
            }
        }
        stacks
    })
}

fn shuffle<T>(values: &mut [T], rng: &mut impl LootRandom) {
    for end in (1..values.len()).rev() {
        values.swap(end, rng.below(end as u32 + 1) as usize);
    }
}

fn fill(
    table: LootTable,
    context: &Breaking<'_>,
    rng: &mut impl LootRandom,
    items: &mut [ItemStack],
    maps: &mut ChestMaps,
) {
    let mut rolled = Vec::new();
    let mut context = Context::block(context);
    context.biome = maps.biome;
    let mut answers: Vec<_> = maps.answers.iter().collect();
    roll_table(table, &context, rng, &mut |drop| {
        if let Some(target) = drop.map {
            let answer = answers.iter().position(|(sought, _)| *sought == target);
            match answer.map(|index| &answers.remove(index).1) {
                Some(Some(components)) => {
                    let mut components = components.clone();
                    if let Some(name) = drop.name {
                        components.insert(
                            "minecraft:item_name",
                            Compound::new().with("translate", name),
                        );
                    }
                    let tag = Compound::new()
                        .with("id", drop.item.name())
                        .with("components", components);
                    if let Ok(stack) = ItemStack::from_nbt(&tag) {
                        rolled.push(stack);
                    }
                    return;
                }
                None if maps.search => {
                    maps.waiting.get_or_insert(target);
                    return;
                }
                _ if drop.discard_unlocated => return,
                _ => {}
            }
        }
        split(drop, &mut |stack| rolled.push(stack))
    });
    if maps.waiting.is_some() {
        return;
    }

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
    enchantments: Option<Box<[Enchantment]>>,
    damage: Option<i32>,
    potion: Option<&'static str>,
    map: Option<glowberry_data::villagers::MapTarget>,
    name: Option<&'static str>,
    discard_unlocated: bool,
    components: Compound,
}

impl Drop {
    fn new(item: ItemId) -> Self {
        Self {
            item,
            count: 1,
            block_state: None,
            enchantments: None,
            damage: None,
            potion: None,
            map: None,
            name: None,
            discard_unlocated: false,
            components: Compound::new(),
        }
    }
}

fn split(drop: Drop, out: &mut impl FnMut(ItemStack)) {
    let state = drop.block_state.map(|properties| {
        let kind = ComponentType::from_name("minecraft:block_state").unwrap();
        (kind, Some(Component::BlockState(properties.into())))
    });
    let enchantment = drop.enchantments.map(|values| {
        let key = if drop.item.name() == "minecraft:enchanted_book" {
            "minecraft:stored_enchantments"
        } else {
            "minecraft:enchantments"
        };
        let kind = ComponentType::from_name(key).unwrap();
        (kind, Some(Component::Enchantments(values)))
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
    let damage = drop.damage.map(|damage| {
        (
            ComponentType::from_name("minecraft:damage").unwrap(),
            Some(Component::Integer(damage)),
        )
    });
    let patch = ComponentPatch::from_changes(
        state
            .into_iter()
            .chain(enchantment)
            .chain(potion)
            .chain(damage),
    )
    .ok()
    .flatten();
    let patch = if drop.components.is_empty() {
        patch
    } else {
        let stack = ItemStack::new(drop.item, 1, patch);
        let mut nbt = stack.to_nbt(|_| {}).unwrap_or_default();
        let mut components: Compound = drop
            .components
            .into_iter()
            .map(|(key, value)| {
                let canonical =
                    ComponentType::from_name(&key).and_then(|kind| kind.canonical_nbt(&value));
                (key, canonical.unwrap_or(value))
            })
            .filter(|(key, value)| {
                drop.item
                    .default_component(key)
                    .is_none_or(|default| crate::game::json_to_nbt(&default) != *value)
            })
            .collect();
        if let Some(old) = nbt.compound("components") {
            for (key, value) in old.iter() {
                components.insert(key, value.clone());
            }
        }
        nbt.insert("components", components);
        ItemStack::from_nbt(&nbt)
            .ok()
            .and_then(|stack| stack.patch().cloned())
    };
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
    table: LootTable,
    context: &Context<'_>,
    rng: &mut R,
    out: &mut dyn FnMut(Drop),
) {
    let mut apply_table = |mut drop: Drop, rng: &mut R| {
        modify(&mut drop, table.modifiers, context, rng);
        out(drop);
    };
    for pool in table.pools.iter() {
        roll_pool(pool, context, rng, &mut apply_table);
    }
}

fn roll_pool<R: LootRandom>(
    pool: LootPool,
    context: &Context<'_>,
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
        let mut candidates = SmallVec::<[Candidate; 8]>::new();
        for entry in pool.entries.entries() {
            expand(entry, context, rng, &mut candidates);
        }
        let weight = |entry: &Candidate| weight(&entry.0, context.luck);
        candidates.retain(|entry| weight(entry) > 0);
        let total: u32 = candidates.iter().map(&weight).sum();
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
                        chosen = *candidate;
                        break;
                    }
                }
                chosen
            }
        };
        let (chosen, member) = chosen;
        match chosen.decode(chosen.image()) {
            LootEntry::Tag { modifiers, .. } => {
                let mut drop = Drop::new(member.unwrap());
                modify(&mut drop, modifiers, context, rng);
                modify(&mut drop, pool.modifiers, context, rng);
                out(drop, rng);
            }
            LootEntry::Item {
                item, modifiers, ..
            } => {
                let mut drop = Drop::new(item);
                modify(&mut drop, modifiers, context, rng);
                modify(&mut drop, pool.modifiers, context, rng);
                out(drop, rng);
            }
            LootEntry::Table {
                table: name,
                inline,
                modifiers,
                ..
            } => {
                if let Some(table) = inline.or_else(|| name.and_then(named_table)) {
                    for nested_pool in table.pools.iter() {
                        roll_pool(nested_pool, context, rng, &mut |mut drop, rng| {
                            modify(&mut drop, table.modifiers, context, rng);
                            modify(&mut drop, modifiers, context, rng);
                            modify(&mut drop, pool.modifiers, context, rng);
                            out(drop, rng);
                        });
                    }
                }
            }
            LootEntry::Dynamic { .. } => {
                if let Origin::Block(block) = context.origin
                    && let Some(sherds) = block.metadata.and_then(|m| m.compound("sherds"))
                {
                    for face in ["back", "left", "right", "front"] {
                        let Some(template) = sherds.compound(face) else {
                            continue;
                        };
                        let id = template.str("id").unwrap_or("minecraft:brick");
                        if let Some(item) = ItemId::from_name(id) {
                            let mut drop = Drop::new(item);
                            if let Some(patch) = template.compound("components") {
                                drop.components = patch.clone();
                            }
                            modify(&mut drop, pool.modifiers, context, rng);
                            out(drop, rng);
                        }
                    }
                }
            }
            _ => {}
        }
    }
}

fn weight(entry: &EntryRecord, luck: f32) -> u32 {
    if luck == 0.0 {
        entry.weight
    } else {
        (entry.weight as f32 + entry.quality as f32 * luck).floor() as u32
    }
}

type Candidate = (View<EntryRecord>, Option<ItemId>);

/// Adds the entries this one stands for to `candidates`. Returns whether
/// its conditions passed, which alternatives use to pick the first.
fn expand<R: LootRandom>(
    entry: View<EntryRecord>,
    context: &Context<'_>,
    rng: &mut R,
    candidates: &mut SmallVec<[Candidate; 8]>,
) -> bool {
    match entry.decode(entry.image()) {
        LootEntry::Tag {
            tag, conditions, ..
        } => {
            if !all(conditions, context, rng) {
                return false;
            }
            candidates.extend(tag.ids().iter().map(|&id| (entry, Some(ItemId(id)))));
            true
        }
        LootEntry::Item { conditions, .. }
        | LootEntry::Table { conditions, .. }
        | LootEntry::Dynamic { conditions } => {
            let passed = all(conditions, context, rng);
            if passed {
                candidates.push((entry, None));
            }
            passed
        }
        LootEntry::Alternatives {
            children,
            conditions,
        } => {
            all(conditions, context, rng)
                && children
                    .entries()
                    .any(|child| expand(child, context, rng, candidates))
        }
    }
}

fn all<R: LootRandom>(
    conditions: LootList<ConditionRecord>,
    context: &Context<'_>,
    rng: &mut R,
) -> bool {
    conditions.iter().all(|c| test(c, context, rng))
}

fn test<R: LootRandom>(condition: LootCondition, context: &Context<'_>, rng: &mut R) -> bool {
    match condition {
        LootCondition::KilledByPlayer => {
            matches!(context.origin, Origin::Mob { victim, killer, .. }
                if killer.player || victim.player_damage_ticks > 0)
        }
        LootCondition::Vehicle(name, baby) => {
            matches!(context.origin, Origin::Mob { vehicle: Some(id), victim, .. }
                if id == name && (!baby || victim.age < 0))
        }
        LootCondition::Subject(id) => {
            matches!(context.origin, Origin::Mob { victim, .. } if victim.type_id.name() == id)
        }
        LootCondition::Sheep(colour) => {
            matches!(context.origin, Origin::Mob { victim, .. }
                if victim.type_id.name() == "minecraft:sheep"
                    && !crate::entity::mob::vanilla::sheared(victim)
                    && wool_colour(victim.state[0]) == colour)
        }
        LootCondition::Chicken(id) => {
            matches!(context.origin, Origin::Mob { victim, .. }
                if victim.type_id.name() == "minecraft:chicken"
                    && victim.ty.variant_name(victim.variant, false) == Some(id))
        }
        LootCondition::Mooshroom(id) => {
            matches!(context.origin, Origin::Mob { victim, .. }
                if victim.type_id.name() == "minecraft:mooshroom" && (victim.variant == 0) == (id == "red"))
        }
        LootCondition::SmallCube(small) => {
            matches!(context.origin, Origin::Mob { victim, .. }
                if matches!(victim.type_id.name(), "minecraft:slime" | "minecraft:magma_cube")
                    && (crate::entity::mob::vanilla::cube::size(victim) == 1) == small)
        }
        LootCondition::Captain => {
            matches!(context.origin, Origin::Mob { victim, .. }
                if victim.extra.as_ref().and_then(|nbt| nbt.bool("PatrolLeader")) == Some(true))
        }
        LootCondition::SkeletonKiller => {
            matches!(context.origin, Origin::Mob { killer, .. } if killer.skeleton)
        }
        LootCondition::Frog(id) => {
            matches!(context.origin, Origin::Mob { killer, .. }
                if killer.frog.is_some_and(|variant| id.is_empty() || id == variant))
        }
        LootCondition::Fireball => {
            matches!(context.origin, Origin::Mob { killer, .. } if killer.fireball)
        }
        LootCondition::Lightning => {
            matches!(context.origin, Origin::Mob { killer, .. } if killer.lightning)
        }
        LootCondition::Smelts => crate::enchantments::list(context.tool, false)
            .iter()
            .any(|e| glowberry_data::tags::enchantment::SMELTS_LOOT.contains(e.id as u16)),
        LootCondition::OnFire => {
            matches!(context.origin, Origin::Mob { victim, .. } if victim.fire > 0)
        }
        LootCondition::LootingChance {
            unenchanted,
            base,
            step,
        } => {
            let Origin::Mob { looting, .. } = context.origin else {
                return false;
            };
            rng.fraction()
                < if looting == 0 {
                    unenchanted
                } else {
                    base + step * f32::from(looting - 1)
                }
        }
        LootCondition::SurvivesExplosion => context
            .explosion_radius()
            .is_none_or(|radius| rng.fraction() <= radius.recip()),
        LootCondition::AnyOf(terms) => terms.iter().any(|c| test(c, context, rng)),
        LootCondition::AllOf(terms) => all(terms, context, rng),
        LootCondition::Inverted(term) => !test(term.term(), context, rng),
        LootCondition::RandomChance(chance) => rng.fraction() < chance,
        LootCondition::TableBonus {
            enchantment,
            chances,
        } => {
            let level = usize::from(enchantment_level(context.tool, enchantment));
            let chance = chances[level.min(chances.len() - 1)];
            rng.fraction() < chance
        }
        LootCondition::OpenWater(wanted) => {
            matches!(context.origin, Origin::Fishing { open, .. } if open == wanted)
        }
        LootCondition::Biome(name) => context.biome == Some(name),
        LootCondition::MatchBlock(matcher) => {
            matches!(context.origin, Origin::Block(b) if matches_block(&matcher, b.state))
        }
        LootCondition::LocationCheck { offset, block } => {
            let Origin::Block(context) = context.origin else {
                return false;
            };
            let [dx, dy, dz] = offset.map(|d| d as i32);
            let pos = BlockPos::new(context.pos.x + dx, context.pos.y + dy, context.pos.z + dz);
            matches_block(&block, (context.block_at)(pos))
        }
        LootCondition::EntityPresent => match context.origin {
            Origin::Block(b) => b.breaker,
            Origin::Mob { .. } | Origin::Fishing { .. } | Origin::Reward => true,
        },
        LootCondition::MatchTool(matcher) => matches_tool(&matcher, context.tool),
    }
}

fn matches_block(matcher: &BlockMatch, state: BlockState) -> bool {
    state.block() == matcher.block
        && matcher
            .state
            .iter()
            .all(|(name, value)| state.get_str(name) == Some(value))
}

fn matches_tool(matcher: &ToolMatch, tool: &ItemStack) -> bool {
    (matches!(matcher.items, ItemSet::Any)
        || (!tool.is_empty() && matches_item(&matcher.items, tool.item())))
        && matcher
            .enchantments
            .iter()
            .all(|(name, min)| enchantment_level(tool, name) >= min)
}

fn matches_item(set: &ItemSet, item: ItemId) -> bool {
    match set {
        ItemSet::Any => true,
        ItemSet::Items(items) => items.contains(&item),
        ItemSet::Tag(tag) => tag.contains(item.0),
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
    functions: LootList<FunctionRecord>,
    context: &Context<'_>,
    rng: &mut R,
) {
    for function in functions.iter() {
        if !all(function.conditions, context, rng) {
            continue;
        }
        match function.kind {
            LootFunctionKind::LootingIncrease(count, limit) => {
                if let Origin::Mob { looting, .. } = context.origin
                    && looting > 0
                {
                    drop.count = (drop.count
                        + (float(count, rng) * f32::from(looting)).round() as i64)
                        .min(limit);
                }
            }
            LootFunctionKind::Smelt => {
                use glowberry_data::recipes::{CookingKind, find_cooking_recipe};
                if let Some(recipe) = find_cooking_recipe(CookingKind::Smelting, drop.item) {
                    drop.item = recipe.result;
                    drop.count *= i64::from(recipe.count);
                }
            }
            LootFunctionKind::ExplorationMap(target) => drop.map = Some(target),
            LootFunctionKind::MapName(key) => drop.name = Some(key),
            LootFunctionKind::DiscardUnlocated => drop.discard_unlocated = true,
            LootFunctionKind::SetDamage { fraction, add } => {
                if let Some(max) = drop.item.max_damage() {
                    let max = f32::from(max);
                    // The modifier works in fractions of durability left.
                    let mut remaining = float(fraction, rng);
                    if add {
                        remaining += 1.0 - drop.damage.unwrap_or(0) as f32 / max;
                    }
                    drop.damage = Some(((1.0 - remaining.clamp(0.0, 1.0)) * max).floor() as i32);
                }
            }
            LootFunctionKind::EnchantWithLevels { levels, options } => {
                let ids: SmallVec<[u32; 64]> =
                    options.ids().iter().copied().map(u32::from).collect();
                let stack = ItemStack::new(drop.item, 1, None);
                let cost = int(levels, rng) as i32;
                let enchanted = enchant_with_levels(rng, &stack, cost, &ids);
                if enchanted.item() != drop.item {
                    drop.item = enchanted.item();
                    drop.count = i64::from(enchanted.count());
                }
                let stored = drop.item.name() == "minecraft:enchanted_book";
                let values = crate::enchantments::list(&enchanted, stored);
                if !values.is_empty() {
                    drop.enchantments = Some(values.into());
                }
            }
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
                    let selected = &options[rng.below(options.len() as u32) as usize];
                    let id = SyncedRegistry::get("minecraft:enchantment")
                        .unwrap()
                        .id_of(selected.name)
                        .unwrap();
                    let level = rng.between(1, i64::from(selected.max_level)) as u8;
                    drop.enchantments = Some(Box::new([Enchantment {
                        id: id as i32,
                        level,
                    }]));
                    if book {
                        drop.item = ItemId::from_name("minecraft:enchanted_book").unwrap();
                        drop.count = 1;
                    }
                }
            }
            LootFunctionKind::SetPotion(name) => drop.potion = Some(name),
            LootFunctionKind::SetCount { count, add } => {
                let value = int(count, rng);
                // An empty stack contributes zero to a later Looting increase.
                drop.count = (if add { drop.count + value } else { value }).max(0);
            }
            LootFunctionKind::LimitCount { min, max } => {
                if let Some(min) = min {
                    drop.count = drop.count.max(min);
                }
                if let Some(max) = max {
                    drop.count = drop.count.min(max);
                }
            }
            LootFunctionKind::ApplyBonus {
                enchantment,
                formula,
            } => {
                let level = i64::from(enchantment_level(context.tool, enchantment));
                drop.count = bonus(formula, drop.count, level, rng);
            }
            LootFunctionKind::CopyState { block, properties } => {
                if let Origin::Block(context) = context.origin
                    && context.state.block() == block
                {
                    for name in properties.iter() {
                        let value = context.state.get_str(name);
                        if value != block.default_state().get_str(name)
                            && let Some(value) = value
                        {
                            drop.block_state.get_or_insert_with(Vec::new).push(
                                BlockStateProperty {
                                    name: name.into(),
                                    value: value.into(),
                                },
                            );
                        }
                    }
                }
            }
            LootFunctionKind::ExplosionDecay => {
                if let Some(radius) = context.explosion_radius() {
                    let chance = radius.recip();
                    drop.count =
                        (0..drop.count).filter(|_| rng.fraction() <= chance).count() as i64;
                }
            }
            LootFunctionKind::Trim(pattern) => {
                drop.components.insert(
                    "minecraft:trim",
                    Compound::new()
                        .with("material", "minecraft:copper")
                        .with("pattern", pattern),
                );
            }
            LootFunctionKind::Amplifier(value) => {
                let level = int(value, rng) as i32;
                drop.components
                    .insert("minecraft:ominous_bottle_amplifier", level);
            }
            LootFunctionKind::Instrument(tag) => {
                let options = tag.ids();
                if !options.is_empty() {
                    let index = options[rng.below(options.len() as u32) as usize];
                    let id = SyncedRegistry::get("minecraft:instrument").unwrap().entries
                        [usize::from(index)];
                    drop.components.insert("minecraft:instrument", id);
                }
            }
            LootFunctionKind::Stew(effects) => {
                let mut effects = effects.iter();
                if let Some((id, duration)) = effects.nth(rng.below(effects.len() as u32) as usize)
                {
                    let duration = int(duration, rng) as i32
                        * if id == "minecraft:saturation" { 1 } else { 20 };
                    let effect = Compound::new().with("id", id).with("duration", duration);
                    drop.components.insert(
                        "minecraft:suspicious_stew_effects",
                        Tag::list([Tag::compound(effect)]),
                    );
                }
            }
            LootFunctionKind::Enchantments(values) => {
                if drop.item.name() == "minecraft:book" {
                    drop.item = ItemId::from_name("minecraft:enchanted_book").unwrap();
                }
                let registry = SyncedRegistry::get("minecraft:enchantment").unwrap();
                drop.enchantments = Some(
                    values
                        .iter()
                        .map(|(name, level)| Enchantment {
                            id: registry.id_of(name).unwrap() as i32,
                            level: int(level, rng) as u8,
                        })
                        .collect(),
                );
            }
            LootFunctionKind::CopyBlockEntityComponents(fields) => {
                if let Origin::Block(b) = context.origin
                    && let Some(nbt) = b.metadata
                {
                    for key in fields.iter() {
                        let field = match key {
                            "minecraft:custom_name" => name_field(b.state),
                            "minecraft:banner_patterns" => "patterns",
                            "minecraft:pot_decorations" => "sherds",
                            _ => key.strip_prefix("minecraft:").unwrap_or(key),
                        };
                        if let Some(value) = nbt
                            .compound("components")
                            .and_then(|c| c.get(key))
                            .or_else(|| nbt.get(field))
                        {
                            drop.components.insert(key, value.clone());
                        }
                    }
                }
            }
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
                    .filter(|_| rng.fraction() < probability)
                    .count() as i64
        }
    }
}

fn float<R: LootRandom>(number: LootNumber, rng: &mut R) -> f32 {
    match number {
        LootNumber::Constant(value) => value,
        LootNumber::Uniform(min, max) => min + rng.fraction() * (max - min),
        LootNumber::Binomial(n, p) => (0..n).filter(|_| rng.fraction() < p).count() as f32,
    }
}

fn int<R: LootRandom>(number: LootNumber, rng: &mut R) -> i64 {
    match number {
        LootNumber::Constant(value) => value.round() as i64,
        LootNumber::Uniform(min, max) => rng.between(min.round() as i64, max.round() as i64),
        LootNumber::Binomial(n, p) => (0..n).filter(|_| rng.fraction() < p).count() as i64,
    }
}

#[cfg(test)]
pub fn mob_drops(mob: &Mob, looting: u8, rng: &mut Rng) -> impl Iterator<Item = ItemStack> + use<> {
    death_drops(mob, None, looting, rng)
}

#[cfg(test)]
pub fn death_drops(
    mob: &Mob,
    vehicle: Option<&'static str>,
    looting: u8,
    rng: &mut Rng,
) -> impl Iterator<Item = ItemStack> + use<> {
    let id = mob_table(mob);
    let context = mob_context(mob, vehicle, looting, Killer::default(), &ItemStack::EMPTY);
    let mut drops = Vec::new();
    if !(mob.age < 0 && mob.ty.hostile.is_none())
        && let Some(table) = named_table(&id)
    {
        roll_table(table, &context, rng, &mut |d| {
            split(d, &mut |stack| drops.push(stack))
        });
    }
    drops.into_iter()
}

pub(crate) fn mob_table(mob: &Mob) -> String {
    if let Some(name) = mob.ty.hooks.loot_table {
        return name.into();
    }
    let (namespace, path) = mob.type_id.name().split_once(':').unwrap();
    format!("{namespace}:entities/{path}")
}

fn mob_context<'a>(
    mob: &'a Mob,
    vehicle: Option<&'static str>,
    looting: u8,
    killer: Killer,
    tool: &'a ItemStack,
) -> Context<'a> {
    Context {
        tool,
        luck: killer.luck,
        biome: None,
        origin: Origin::Mob {
            victim: mob,
            vehicle,
            looting,
            killer,
        },
    }
}

fn named_roll(world: &mut World, id: &str, context: &Context<'_>) -> Vec<ItemStack> {
    let mut drops = Vec::new();
    if let Some(table) = named_table(id) {
        sequence(world, id, |_, rng| {
            roll_table(table, context, rng, &mut |d| {
                if !d.discard_unlocated {
                    split(d, &mut |stack| drops.push(stack));
                }
            })
        });
    }
    drops
}

pub(crate) fn kill(
    world: &mut World,
    mob: &Mob,
    vehicle: Option<&'static str>,
    looting: u8,
    killer: Killer,
    tool: &ItemStack,
) -> Vec<ItemStack> {
    if mob.age < 0 && mob.ty.hostile.is_none() {
        return Vec::new();
    }
    named_roll(
        world,
        &mob_table(mob),
        &mob_context(mob, vehicle, looting, killer, tool),
    )
}

pub(crate) trait InteractionRandom: EnchantRandom {
    fn shear(&mut self, mob: &Mob) -> SmallVec<[ItemStack; 5]>;
}

impl<R: LootRandom> InteractionRandom for R {
    fn shear(&mut self, mob: &Mob) -> SmallVec<[ItemStack; 5]> {
        let id = shearing_id(mob).expect("a shearable mob has a table");
        let table = named_table(id).expect("registered shearing table");
        let context = mob_context(mob, None, 0, Killer::default(), &ItemStack::EMPTY);
        let mut stacks = SmallVec::new();
        roll_table(table, &context, self, &mut |d| {
            split(d, &mut |stack| stacks.push(stack))
        });
        stacks
    }
}

fn shearing_id(mob: &Mob) -> Option<&'static str> {
    Some(match mob.type_id.name() {
        "minecraft:sheep" => "minecraft:shearing/sheep",
        "minecraft:mooshroom" => "minecraft:shearing/mooshroom",
        "minecraft:bogged" => "minecraft:shearing/bogged",
        _ => return None,
    })
}

pub(crate) fn interact(
    world: &mut World,
    mob: &mut Mob,
    item: ItemId,
    rng: &mut Rng,
) -> Option<crate::entity::mob::MobInteraction> {
    let interact = mob.ty.hooks.interact?;
    if item.name() == "minecraft:shears"
        && let Some(id) = shearing_id(mob)
    {
        sequence(world, id, |_, rng| interact(mob, item, rng))
    } else {
        interact(mob, item, rng)
    }
}

pub(crate) fn entity_roll(world: &mut World, id: &str, mob: &Mob) -> Vec<ItemStack> {
    named_roll(
        world,
        id,
        &mob_context(mob, None, 0, Killer::default(), &ItemStack::EMPTY),
    )
}

/// Archaeology and trial chamber pots both draw one stack from a saved table.
pub(crate) fn single_stack(world: &mut World, id: &str, seed: i64, luck: f32) -> ItemStack {
    if seed == 0 {
        return command_roll(world, id, &ItemStack::EMPTY, None, luck)
            .into_iter()
            .next()
            .unwrap_or_default();
    }
    let mut result = ItemStack::EMPTY;
    if let Some(table) = named_table(id) {
        let context = Context {
            tool: &ItemStack::EMPTY,
            luck,
            biome: None,
            origin: Origin::Reward,
        };
        roll_table(table, &context, &mut CarverRandom::new(seed), &mut |drop| {
            split(drop, &mut |stack| {
                if result.is_empty() {
                    result = stack
                }
            });
        });
    }
    result
}

/// A roll from the given random, leaving the named sequences alone.
pub(crate) fn random_roll(id: &str, random: &mut CarverRandom) -> Vec<ItemStack> {
    let mut stacks = Vec::new();
    if let Some(table) = named_table(id) {
        let context = Context {
            tool: &ItemStack::EMPTY,
            luck: 0.,
            biome: None,
            origin: Origin::Reward,
        };
        roll_table(table, &context, random, &mut |drop| {
            split(drop, &mut |stack| stacks.push(stack));
        });
    }
    stacks
}

pub(crate) fn command_roll(
    world: &mut World,
    id: &str,
    tool: &ItemStack,
    biome: Option<&'static str>,
    luck: f32,
) -> Vec<ItemStack> {
    named_roll(
        world,
        id,
        &Context {
            tool,
            luck,
            biome,
            origin: Origin::Reward,
        },
    )
}

pub fn mob_experience(mob: &Mob, rng: &mut Rng) -> i32 {
    if mob.player_damage_ticks == 0 {
        return 0;
    }
    let Some(hostile) = &mob.ty.hostile else {
        if let Some(experience) = mob.ty.hooks.experience {
            return experience(mob, rng);
        }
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
        .map_or(hostile.experience, |experience| experience(mob, rng));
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

/// Cursed to go with whoever wears it.
pub(crate) fn vanishes(stack: &ItemStack) -> bool {
    crate::enchantments::enabled(
        stack,
        crate::enchantments::ANY,
        glowberry_data::enchantments::Action::Vanishing,
    )
}

pub fn mob_equipment_drops(mob: &Mob, bonus: f32, rng: &mut Rng) -> SmallVec<[ItemStack; 8]> {
    let mut drops = SmallVec::new();
    let hostile = mob.ty.hostile.is_some();
    let strider = mob.type_id.name() == crate::entity::mob::vanilla::strider::NAME;
    let copper = mob.type_id.name() == crate::entity::mob::vanilla::copper::NAME;
    if !hostile && !strider && !copper && mob.ty.hooks.mount.is_none() {
        return drops;
    }
    for (_, slot, mut stack) in mob.equipped() {
        if strider && slot != "saddle" {
            continue;
        }
        let chance = mob.equipment_drop_chance(slot);
        let preserved = chance > 1.0;
        if chance <= 0.0
            || (!preserved && (mob.player_damage_ticks == 0 || rng.next_f32() >= chance + bonus))
            || vanishes(&stack)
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

fn wool_colour(colour: u8) -> &'static str {
    let colours = [
        "white",
        "orange",
        "magenta",
        "light_blue",
        "yellow",
        "lime",
        "pink",
        "gray",
        "light_gray",
        "cyan",
        "purple",
        "blue",
        "brown",
        "green",
        "red",
        "black",
    ];
    colours[usize::from(colour & 15)]
}

#[cfg(test)]
mod tests {
    use glowberry_data::BlockId;

    use super::*;

    #[test]
    fn baby_zombie_loot_and_experience_follow_vanilla_rules() {
        use crate::entity::mob::{BABY_AGE, test_type};
        use glowberry_nbt::Compound;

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

    pub(super) fn enchanted(name: &str, enchantment: &str, level: u8) -> ItemStack {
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
        let air = |_| glowberry_data::block::AIR;
        let context = Breaking {
            state,
            pos: BlockPos::new(0, 64, 0),
            tool,
            metadata: None,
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

#[cfg(test)]
pub(crate) mod recording {
    use super::*;
    // Map iteration order differs between Java and Rust.
    pub fn canonical(stack: ItemStack) -> ItemStack {
        let Some(patch) = stack.patch() else {
            return stack;
        };
        let mut changes = patch
            .added()
            .iter()
            .cloned()
            .map(|(k, mut value)| {
                if let Component::Enchantments(entries) = &mut value {
                    entries.sort_by_key(|entry| entry.id);
                }
                (k, Some(value))
            })
            .chain(patch.removed().iter().map(|k| (*k, None)))
            .collect::<Vec<_>>();
        changes.sort_by_key(|(key, _)| *key);
        ItemStack::new(
            stack.item(),
            stack.count(),
            ComponentPatch::from_changes(changes).unwrap(),
        )
    }

    pub fn decode(field: &str) -> ItemStack {
        let (_, hex) = field.rsplit_once(':').unwrap();
        let bytes = (0..hex.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
            .collect::<Vec<_>>();
        let mut reader = glowberry_protocol::Reader::new(&bytes);
        let stack =
            ItemStack::decode_optional(&mut reader, glowberry_protocol::item::StackCodec::Trusted)
                .unwrap();
        assert_eq!(reader.remaining(), 0);
        canonical(stack)
    }

    pub fn check_slots<'a>(slots: &[ItemStack], fields: impl Iterator<Item = &'a str>, row: &str) {
        let mut expected = vec![ItemStack::EMPTY; 27];
        for field in fields {
            let (slot, _) = field.split_once(':').unwrap();
            expected[slot.parse::<usize>().unwrap()] = decode(field);
        }
        for (index, stack) in expected.iter().enumerate() {
            let actual = canonical(slots[index].clone());
            // Compound equality ignores key order, including a shulker's loot seed.
            assert_eq!(
                stack.to_nbt(|key| panic!("missing codec for {key:?}")),
                actual.to_nbt(|key| panic!("missing codec for {key:?}")),
                "{row} slot {index}"
            );
        }
    }
}

#[test]
fn replay_vanilla_loot() {
    use crate::entity::mob::test_type;
    use recording::{canonical, decode};
    let Some(path) = std::env::var_os("GLOWBERRY_LOOT_TRACE") else {
        return;
    };
    let trace =
        std::fs::read_to_string(std::path::PathBuf::from(path).join("vanilla.tsv")).unwrap();
    let sheep = Mob::new(test_type("sheep"), 1, [0.; 3]);
    let zombie = Mob::new(test_type("zombie"), 2, [0.; 3]);
    let tools = [
        ItemStack::EMPTY,
        farm_stack("shears", 1),
        tests::enchanted("minecraft:diamond_pickaxe", "minecraft:fortune", 3),
        tests::enchanted("minecraft:diamond_pickaxe", "minecraft:silk_touch", 1),
    ];
    let chest = Compound::new().with("CustomName", "Loot");
    let mut errors = Vec::new();
    let mut ids = std::collections::BTreeSet::new();
    for row in trace.lines() {
        let mut fields = row.split('\t');
        let id = fields.next().unwrap();
        ids.insert(id);
        let trial = fields.next().unwrap().parse::<i64>().unwrap();
        let state = BlockState(fields.next().unwrap().parse().unwrap());
        let tool = &tools[trial as usize];
        let player = matches!(trial, 1 | 2);
        let block = Breaking {
            pos: BlockPos::new(0, 140, 0),
            state,
            metadata: (id == "minecraft:blocks/chest").then_some(&chest),
            tool,
            breaker: true,
            luck: if player { 2. } else { 0. },
            explosion_radius: (trial == 1).then_some(3.),
            block_at: &|_| glowberry_data::block::AIR,
        };
        let victim = if id.contains(":charged_creeper/") {
            &zombie
        } else {
            &sheep
        };
        let context = if id.contains(":blocks/") {
            Context::block(&block)
        } else {
            mob_context(
                victim,
                None,
                if trial == 2 { 3 } else { 0 },
                Killer {
                    player,
                    luck: block.luck,
                    ..Default::default()
                },
                tool,
            )
        };

        let mut actual = Vec::new();
        let mut collect = |drop: Drop| {
            if !drop.discard_unlocated {
                split(drop, &mut |stack| actual.push(canonical(stack)));
            }
        };
        let table = named_table(id).unwrap();
        if trial == 3 {
            roll_table(
                table,
                &context,
                &mut Xoroshiro::named(42, Some(id)),
                &mut collect,
            );
        } else {
            roll_table(
                table,
                &context,
                &mut CarverRandom::new(42 + trial),
                &mut collect,
            );
        }
        let expected = fields.map(decode).collect::<Vec<_>>();
        if expected.len() != actual.len()
            || expected
                .iter()
                .zip(&actual)
                .any(|(a, b)| !crate::inventory::same_stack(a, b))
        {
            errors.push(format!("{row} got {actual:?}"));
        }
    }
    assert_eq!(ids.len(), 1473);
    assert_eq!(trace.lines().count(), 1473 * 4);
    assert!(
        errors.is_empty(),
        "{} differences\n{}",
        errors.len(),
        errors.join("\n")
    );
}

#[test]
fn replay_vanilla_loot_entities() {
    use crate::entity::mob::test_type;
    let Some(dir) = std::env::var_os("GLOWBERRY_LOOT_TRACE") else {
        return;
    };
    let trace = std::fs::read_to_string(std::path::PathBuf::from(dir).join("extra.tsv")).unwrap();
    let fire = tests::enchanted("minecraft:diamond_sword", "minecraft:fire_aspect", 1);
    let rod = farm_stack("fishing_rod", 1);
    let registry = crate::entity::mob::MobRegistry::vanilla();
    let fallback = test_type("sheep");
    for row in trace.lines() {
        let mut fields = row.split('\t');
        let case = fields.next().unwrap();
        let table = fields.next().unwrap();
        let seed = fields.next().unwrap().parse().unwrap();
        let kind = case.strip_prefix("charged_").unwrap_or_else(|| match case {
            "lay_cold" | "lay_warm" | "lay_temperate" => "chicken",
            _ => table.split_once('/').unwrap().1,
        });
        // A table can exist before the server simulates that species.
        let id = glowberry_data::EntityTypeId::from_name(if kind == "fishing" {
            "fishing_bobber"
        } else {
            kind
        })
        .unwrap();
        let mut victim = Mob::new(registry.get(id).unwrap_or(fallback), 1, [0.; 3]);
        victim.type_id = id;
        victim.fire = i16::from(matches!(case, "zombie_fire_loot3" | "chicken_fire"));
        victim.age = if case == "baby_on_chicken" { -1 } else { 0 };
        victim.state[0] = match kind {
            "slime" | "magma_cube" => {
                if case.contains('2') {
                    2
                } else {
                    1
                }
            }
            "sheep" => {
                (if case.ends_with("red") { 14 } else { 15 })
                    | (if case.starts_with("sheared") { 16 } else { 0 })
            }
            _ => 0,
        };
        victim.variant = if let Some(name) = case.strip_prefix("lay_") {
            victim
                .ty
                .variant_id(&format!("minecraft:{name}"), false)
                .unwrap()
        } else {
            u8::from(case == "mooshroom_brown")
        };
        let vehicle = match case {
            "baby_on_chicken" => Some("minecraft:chicken"),
            "zombie_horse_loot3" => Some("minecraft:zombie_horse"),
            _ => None,
        };
        let killer = Killer {
            skeleton: case == "creeper_by_skeleton",
            fireball: case == "ghast_fireball",
            player: case.ends_with("loot3")
                || case.starts_with("slime")
                || case.starts_with("magma")
                || matches!(
                    case,
                    "baby_on_chicken" | "pig_fire_aspect" | "ghast_fireball"
                ),
            ..Default::default()
        };
        let context = if let Some(open) = case.strip_prefix("fish_open_") {
            Context {
                tool: &rod,
                luck: if open == "true" { 3. } else { 0. },
                biome: None,
                origin: Origin::Fishing {
                    open: open == "true",
                },
            }
        } else {
            mob_context(
                &victim,
                vehicle,
                if case.ends_with("loot3") { 3 } else { 0 },
                killer,
                if case == "pig_fire_aspect" {
                    &fire
                } else {
                    &ItemStack::EMPTY
                },
            )
        };
        let mut actual = Vec::new();
        roll_table(
            named_table(table).unwrap(),
            &context,
            &mut CarverRandom::new(seed),
            &mut |d| split(d, &mut |s| actual.push(recording::canonical(s))),
        );
        let expected = fields.map(recording::decode).collect::<Vec<_>>();
        assert!(
            expected.len() == actual.len()
                && expected
                    .iter()
                    .zip(&actual)
                    .all(|(a, b)| crate::inventory::same_stack(a, b)),
            "{row}: {actual:?}"
        );
    }
    assert_eq!(trace.lines().count(), 2048);
}

#[test]
fn replay_vanilla_loot_fill() {
    let Some(dir) = std::env::var_os("GLOWBERRY_LOOT_TRACE") else {
        return;
    };
    let trace = std::fs::read_to_string(std::path::PathBuf::from(dir).join("fill.tsv")).unwrap();
    for row in trace.lines() {
        let mut fields = row.split('\t');
        let id = fields.next().unwrap();
        let seed = fields.next().unwrap().parse().unwrap();
        let mut items = vec![ItemStack::EMPTY; 27];
        fill_container(
            id,
            seed,
            &Breaking {
                state: glowberry_data::block::CHEST,
                pos: BlockPos::new(0, 140, 0),
                tool: &ItemStack::EMPTY,
                breaker: false,
                metadata: None,
                luck: 0.,
                explosion_radius: None,
                block_at: &|_| glowberry_data::block::AIR,
            },
            &mut Rng::seeded(0),
            &mut items,
            &mut ChestMaps::default(),
        );
        recording::check_slots(&items, fields, row);
    }
    assert_eq!(trace.lines().count(), 32);
}

/// Something can draw from the table's sequence during a map search.
#[test]
fn an_answer_only_fills_the_map_it_was_sought_for() {
    let fill = |seed, maps: &mut ChestMaps| {
        let mut items = vec![ItemStack::EMPTY; 27];
        fill_container(
            "minecraft:chests/abandoned_camp_common_chest",
            seed,
            &Breaking {
                state: glowberry_data::block::CHEST,
                pos: BlockPos::new(0, 140, 0),
                tool: &ItemStack::EMPTY,
                breaker: false,
                metadata: None,
                luck: 0.,
                explosion_radius: None,
                block_at: &|_| glowberry_data::block::AIR,
            },
            &mut Rng::seeded(0),
            &mut items,
            maps,
        );
        let mut names = items.iter().map(|item| item.item().name());
        names.any(|name| name == "minecraft:abandoned_camp_map")
    };
    let mut maps = ChestMaps {
        search: true,
        ..Default::default()
    };
    let mut seeds = (1..).filter_map(|seed| {
        let mut maps = ChestMaps {
            search: true,
            ..Default::default()
        };
        fill(seed, &mut maps);
        Some((seed, maps.waiting?))
    });
    let (_, first) = seeds.next().unwrap();
    let (seed, second) = seeds.find(|&(_, target)| target != first).unwrap();
    for target in [first, second] {
        assert!(!fill(seed, &mut maps));
        assert_eq!(maps.waiting.take(), Some(second));
        let map = Compound::new().with("minecraft:map_id", 0);
        maps.answers.push((target, Some(map)));
    }
    assert!(fill(seed, &mut maps));
    assert_eq!(maps.waiting, None);
}

/// Where a block entity keeps the name `copy_components` reads: skulls under
/// the component's own key, the rest as `CustomName`.
fn name_field(state: BlockState) -> &'static str {
    match state.block().data().block_entity_type().map(|t| t.name()) {
        Some("minecraft:skull") => "custom_name",
        _ => "CustomName",
    }
}
