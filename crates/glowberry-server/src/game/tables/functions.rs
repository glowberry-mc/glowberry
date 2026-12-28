//! Item modifiers: what tables do to what they give, and what `/item modify`
//! does to a stack.

use std::sync::Arc;

use glowberry_data::{
    BlockId, ItemId, SyncedRegistry,
    definitions::{self, Kind},
    loot::BonusFormula,
    recipes::{CookingKind, find_cooking_recipe},
    villagers::MapTarget,
};
use glowberry_nbt::{Compound, Tag};
use glowberry_protocol::item::{
    Component, ComponentPatch, ComponentType, ComponentValue, Enchantment, ItemStack,
};
use smallvec::SmallVec;

use super::{
    Definition, Ran, Roll,
    conditions::{Test, clear, level, wielded},
    decode::{
        Decoded, Decoder, Map, Names, Needs, choice, double, entry, flag, identifier, integer,
        list, many, not_number, plain, registry, shown, text, unknown, unknown_type,
    },
    entity::Person,
    entries::Entry,
    item::{ItemTest, component, component_type, custom_data},
    numbers::{Limits, Number, read_path},
    words::Words,
};
use crate::{
    container::enchanting::{EnchantRandom, enchant_with_levels, trade_cost},
    dyes,
    game::{
        commands::data::{Copying, copy, merge_into},
        json_to_nbt,
    },
    inventory::bundle,
    loot::{self, LootRandom},
};

/// A stack on its way out of a table. Its count can go past what a stack
/// holds, or below nothing, before it gets there.
#[derive(Clone)]
pub(crate) struct Stack {
    /// One of the item.
    stack: ItemStack,
    count: i64,
}

impl Stack {
    pub fn new(stack: &ItemStack) -> Self {
        Self {
            stack: stack.with_count(1),
            count: stack.count().into(),
        }
    }

    pub fn of(item: ItemId, count: i64, patch: Option<Arc<ComponentPatch>>) -> Self {
        Self {
            stack: ItemStack::new(item, 1, patch),
            count,
        }
    }

    /// One of it.
    pub fn one(&self) -> &ItemStack {
        &self.stack
    }

    pub fn count(&self) -> i64 {
        self.count
    }

    /// Puts components on it.
    pub fn add(&mut self, components: &Compound) -> Ran {
        self.change(
            components
                .iter()
                .map(|(id, value)| (id, Some(value.clone()))),
        )
    }

    fn is_empty(&self) -> bool {
        self.count <= 0 || self.stack.is_empty()
    }

    fn is(&self, item: &str) -> bool {
        self.stack.item().name() == item
    }

    fn most(&self) -> i64 {
        self.stack.max_stack_size().max(1).into()
    }

    /// As one stack, without what is over its limit.
    pub fn whole(&self) -> ItemStack {
        if self.is_empty() {
            return ItemStack::EMPTY;
        }
        self.stack.with_count(self.count.min(self.most()) as i32)
    }

    /// As many full stacks as it takes, or one empty one.
    pub fn split(&self, out: &mut dyn FnMut(ItemStack)) -> Ran {
        if self.is_empty() {
            out(ItemStack::EMPTY);
            return Ok(());
        }
        let saved = self.stack.patch().and_then(|_| self.stack.to_nbt(|_| {}));
        let mut left = self.count;
        while left > 0 {
            super::spend_stack()?;
            saved.as_ref().map_or(Ok(()), super::spend_data)?;
            let count = left.min(self.most());
            out(self.stack.with_count(count as i32));
            left -= count;
        }
        Ok(())
    }

    fn set_count(&mut self, count: i64) {
        self.count = count.clamp(0, i32::MAX.into());
    }

    fn get(&self, id: &str) -> Option<Tag> {
        component(&self.stack, id)
    }

    /// A list or a map in one of its components, or an empty one.
    fn map(&self, id: &str) -> Compound {
        let found = self.get(id).and_then(Tag::into_compound);
        found.unwrap_or_default()
    }

    fn list(&self, id: &str) -> Vec<Tag> {
        let found = self.get(id).and_then(Tag::into_list);
        found.map(<[_]>::into_vec).unwrap_or_default()
    }

    fn set(&mut self, id: &str, value: impl Into<Tag>) -> Ran {
        self.change([(id, Some(value.into()))])
    }

    /// Sets components or, with `None`, takes them away. One that can't be
    /// right leaves the stack as it was.
    fn change<'a>(&mut self, changes: impl IntoIterator<Item = (&'a str, Option<Tag>)>) -> Ran {
        let Some(mut nbt) = self.stack.to_nbt(|_| {}) else {
            return Ok(());
        };
        super::spend_data(&nbt)?;
        let own = nbt.remove("components").and_then(Tag::into_compound);
        let mut own = own.unwrap_or_default();
        for (id, value) in changes {
            let Some(kind) = ComponentType::from_name(id) else {
                return Ok(());
            };
            kind.forget(&mut own);
            let usual = self.stack.item().default_component(id);
            let usual = usual.map(|value| json_to_nbt(&value));
            match value {
                Some(value) => {
                    let Some(value) = kind.canonical_nbt(&value) else {
                        return Ok(());
                    };
                    if usual.and_then(|tag| kind.canonical_nbt(&tag)).as_ref() != Some(&value) {
                        own.insert(id, value);
                    }
                }
                None if usual.is_some() => {
                    own.insert(format!("!{id}"), Compound::new());
                }
                None => {}
            }
        }
        if !own.is_empty() {
            nbt.insert("components", own);
        }
        super::spend_data(&nbt)?;
        if let Ok(changed) = ItemStack::from_nbt(&nbt) {
            // The saved form drops the temporary price between modifiers.
            let cost = self.extra_cost();
            self.stack = changed;
            if let Some(cost) = cost {
                self.price(cost)?;
            }
        }
        Ok(())
    }

    fn price(&mut self, cost: i32) -> Ran {
        self.charge_patch()?;
        let value = Component::Other(ComponentValue::VarInt(cost));
        self.stack = self.stack.with_component(price_component(), Some(value));
        Ok(())
    }

    fn charge_patch(&self) -> Ran {
        if let Some(patch) = self.stack.patch() {
            super::spend(super::steps(patch.added().len() + patch.removed().len()))?;
            super::spend_data(patch.kept())?;
        }
        Ok(())
    }

    fn extra_cost(&self) -> Option<i32> {
        match self.stack.patch()?.get(price_component())? {
            Some(Component::Other(ComponentValue::VarInt(cost))) => Some(*cost),
            _ => None,
        }
    }

    pub(super) fn take_cost(&mut self) -> Ran<i32> {
        let Some(cost) = self.extra_cost() else {
            return Ok(0);
        };
        self.charge_patch()?;
        self.stack = self.stack.with_component(price_component(), None);
        Ok(cost)
    }

    /// Books keep what they hold where using them can't reach it.
    fn stored(&self) -> bool {
        self.is("minecraft:enchanted_book")
    }

    fn bind(&mut self) {
        if self.is("minecraft:book") {
            self.become_item(
                ItemId::from_name("minecraft:enchanted_book").expect("a vanilla item"),
            );
        }
    }

    fn become_item(&mut self, item: ItemId) {
        if !self.stack.is_empty() {
            self.stack = ItemStack::new(item, 1, self.stack.patch().cloned());
        }
    }
}

type Change = Box<dyn Fn(&mut Stack, &mut Roll<'_>) -> Ran>;

/// Any number of modifiers, one after the other, each with the steps it
/// takes besides those of the parts in it.
pub(crate) struct Changes(Box<[(Change, u32)]>);

impl Definition for Changes {
    const KIND: Kind = Kind::ItemModifier;

    fn read(decoder: &mut Decoder, tag: &Tag) -> Decoded<Self> {
        let changes = many(tag).iter();
        let changes = changes.map(|tag| decoder.weigh(tag, |decoder| one(decoder, tag)));
        changes.collect::<Decoded<_>>().map(Self)
    }

    fn written(decoder: &mut Decoder, tag: &Tag) -> Decoded<Self> {
        Self::read(decoder, tag)
    }
}

impl Changes {
    /// The `modifier` of a table, a pool or an entry.
    pub(super) fn of(decoder: &mut Decoder, map: Map<'_>) -> Decoded<Self> {
        let changes = map.maybe("modifier", |tag| Self::read(decoder, tag))?;
        Ok(changes.unwrap_or(Self(Box::default())))
    }

    pub fn apply(&self, stack: &mut Stack, roll: &mut Roll<'_>) -> Ran {
        for (change, steps) in &self.0 {
            roll.spend(*steps)?;
            change(stack, roll)?;
        }
        Ok(())
    }
}

fn one(decoder: &mut Decoder, tag: &Tag) -> Decoded<Change> {
    if let Some(name) = tag.as_str() {
        let named = decoder.refer::<Changes>(name)?;
        return on(move |stack, roll| match named.get() {
            Some(changes) => changes.apply(stack, roll),
            None => Ok(()),
        });
    }
    let map = Map::of(tag)?;
    let id = map.kind()?;
    decoder.nest(|decoder| {
        let test = Test::of(decoder, map)?;
        let change = read(decoder, &id, map)?;
        if test.is_none() {
            return Ok(change);
        }
        on(move |stack, roll| {
            if clear(&test, roll)? {
                change(stack, roll)?;
            }
            Ok(())
        })
    })
}

fn on(change: impl Fn(&mut Stack, &mut Roll<'_>) -> Ran + 'static) -> Decoded<Change> {
    Ok(Box::new(change))
}

/// One that takes no more steps than it is counted for.
fn plainly(change: impl Fn(&mut Stack, &mut Roll<'_>) + 'static) -> Decoded<Change> {
    on(move |stack, roll| {
        change(stack, roll);
        Ok(())
    })
}

/// Where new parts of a list go among the old.
#[derive(Clone, Copy)]
enum Way {
    All,
    Append,
    Insert(usize),
    /// Over some of the old, or as many as there are new.
    Over(usize, Option<usize>),
}

impl Way {
    fn read(map: Map<'_>) -> Decoded<Self> {
        let place = |key| {
            let size = map.maybe(key, integer)?;
            size.map(|n| usize::try_from(n).map_err(|_| format!("Value must be non-negative: {n}")))
                .transpose()
        };
        let offset = place("offset")?.unwrap_or(0);
        let size = place("size")?;
        choice(
            map.need("mode")?,
            &[
                ("replace_all", Self::All),
                ("append", Self::Append),
                ("insert", Self::Insert(offset)),
                ("replace_section", Self::Over(offset, size)),
            ],
        )
    }

    fn put(self, old: &mut Vec<Tag>, new: Vec<Tag>) {
        match self {
            Self::All => *old = new,
            Self::Append => old.extend(new),
            Self::Insert(at) if at <= old.len() => {
                old.splice(at..at, new);
            }
            Self::Over(at, size) if at <= old.len() => {
                let end = at.saturating_add(size.unwrap_or(new.len())).min(old.len());
                old.splice(at..end, new);
            }
            _ => {}
        }
    }
}

/// A list that says itself how it goes in: `{values, mode, ..}`.
fn parts<T>(
    map: Map<'_>,
    key: &str,
    mut read: impl FnMut(&Tag) -> Decoded<T>,
) -> Decoded<Option<(Vec<T>, Way)>> {
    map.maybe(key, |tag| {
        let map = Map::of(tag)?;
        let values = list(map.need("values")?)?.iter().map(&mut read);
        Ok((values.collect::<Decoded<_>>()?, Way::read(map)?))
    })
}

/// Checks a value as the component it is for, and writes it as that would.
fn fitting(id: &str, value: &Tag) -> Decoded<Tag> {
    component_type(id)?
        .canonical_nbt(value)
        .ok_or_else(|| format!("Not a valid {id}: {}", shown(value)))
}

/// The same for one of a list.
fn fitting_one(id: &str, value: &Tag) -> Decoded<Tag> {
    let whole = fitting(id, &Tag::list([value.clone()]))?;
    let one = whole.into_list().and_then(|list| list.into_iter().next());
    one.ok_or_else(|| format!("Not a valid part of {id}: {}", shown(value)))
}

/// What a modifier picks from: its `options`, or any of a registry.
fn options(map: Map<'_>, registry: &str) -> Decoded<Names> {
    let options = map.maybe("options", |tag| Names::read(registry, tag))?;
    Ok(options.unwrap_or_else(|| {
        let known = entries_of(registry).map_or(0, <[_]>::len);
        Names::Ids((0..known as u16).collect())
    }))
}

fn price_component() -> ComponentType {
    ComponentType::from_name("minecraft:additional_trade_cost").expect("trade cost component")
}

const ENCHANTMENT: &str = "minecraft:enchantment";

fn pick<T: Copy>(options: &[T], roll: &mut Roll<'_>) -> Option<T> {
    match options.len() {
        0 => None,
        len => Some(options[roll.below(len as u32) as usize]),
    }
}

fn read(decoder: &mut Decoder, id: &str, map: Map<'_>) -> Decoded<Change> {
    match plain(id) {
        "set_count" => {
            let count = Number::<i32>::read(decoder, map.need("count")?)?;
            let add = map.flag("add", false)?;
            on(move |stack, roll| {
                let count = i64::from(count.or_zero(roll)?);
                stack.set_count(if add { stack.count + count } else { count });
                Ok(())
            })
        }
        "limit_count" => {
            let limit = Limits::<i32>::ends(decoder, Map::of(map.need("limit")?)?)?;
            on(move |stack, roll| {
                let count = stack.count.min(i32::MAX.into()) as i32;
                stack.set_count(limit.clamp(count, roll)?.into());
                Ok(())
            })
        }
        "discard" => plainly(|stack, _| *stack = Stack::new(&ItemStack::EMPTY)),
        "sequence" => {
            let changes = Changes::read(decoder, map.need("functions")?)?;
            on(move |stack, roll| changes.apply(stack, roll))
        }
        "filtered" => {
            let test = ItemTest::read(map.need("item_filter")?)?;
            let mut part = |key| map.maybe(key, |tag| Changes::read(decoder, tag));
            let (pass, fail) = (part("on_pass")?, part("on_fail")?);
            on(move |stack, roll| {
                let passed = test.passes(&stack.whole())?;
                match if passed { &pass } else { &fail } {
                    Some(changes) => changes.apply(stack, roll),
                    None => Ok(()),
                }
            })
        }
        "set_item" => {
            let item = item(map.need("item")?)?;
            plainly(move |stack, _| stack.become_item(item))
        }
        "furnace_smelt" => {
            let keep = map.flag("use_input_count", true)?;
            plainly(move |stack, _| {
                let item = stack.stack.item();
                if let Some(recipe) = find_cooking_recipe(CookingKind::Smelting, item)
                    && !stack.is_empty()
                {
                    let times = if keep { stack.count } else { 1 };
                    *stack = Stack::of(recipe.result, 0, None);
                    let count = times * i64::from(recipe.count);
                    stack.set_count(count.min(stack.stack.max_stack_size().into()));
                }
            })
        }
        "explosion_decay" => on(|stack, roll| {
            if let Some(radius) = roll.scene.explosion {
                let count = stack.count.clamp(0, u32::MAX.into());
                roll.spend(count as u32)?;
                let left = (0..count).filter(|_| roll.fraction() <= radius.recip());
                let left = left.count();
                stack.set_count(left as i64);
            }
            Ok(())
        }),
        "apply_bonus" => bonus(decoder, map),
        "enchanted_count_increase" => {
            decoder.need(Needs::ATTACKER);
            let enchantment = entry(ENCHANTMENT, map.need("enchantment")?)?;
            let count = Number::<f32>::read(decoder, map.need("count")?)?;
            let limit = map.maybe("limit", integer)?.filter(|&limit| limit > 0);
            on(move |stack, roll| {
                let attacker = roll.scene.cast.attacker;
                let level = attacker.map_or(0, |who| wielded(who, enchantment));
                if level > 0 {
                    let more = (count.or_zero(roll)? * f32::from(level)).round() as i64;
                    let limit = limit.map_or(i64::MAX, i64::from);
                    stack.set_count(stack.count.saturating_add(more).min(limit));
                }
                Ok(())
            })
        }
        "set_name" => {
            let person = map.maybe("entity", |tag| Person::read(decoder, tag))?;
            let name = map.maybe("name", |tag| Words::read(tag, person))?;
            let targets = ["custom_name", "item_name"].map(|name| (name, name));
            let target = map.maybe("target", |tag| choice(tag, &targets))?;
            let id = format!("minecraft:{}", target.unwrap_or("custom_name"));
            on(move |stack, roll| match &name {
                Some(name) => stack.set(&id, name.shown(roll)?),
                None => Ok(()),
            })
        }
        "set_lore" => {
            let person = map.maybe("entity", |tag| Person::read(decoder, tag))?;
            let lines = list(map.need("lore")?)?.iter();
            let lines = lines.map(|tag| Words::read(tag, person));
            let lines = lines.collect::<Decoded<Vec<_>>>()?;
            let way = Way::read(map)?;
            on(move |stack, roll| {
                let mut lore = stack.list(LORE);
                let lines = lines
                    .iter()
                    .map(|line| line.shown(roll))
                    .collect::<Ran<_>>()?;
                way.put(&mut lore, lines);
                stack.set(LORE, lore)
            })
        }
        "set_attributes" => attributes(decoder, map),
        "set_custom_data" => {
            let data = custom_data(map.need("tag")?)?;
            on(move |stack, _| {
                let mut own = stack.map(CUSTOM_DATA);
                merge_into(&mut own, data.as_compound().expect("custom data is a map"));
                stack.set(CUSTOM_DATA, own)
            })
        }
        "set_custom_model_data" => model_data(decoder, map),
        "set_components" => {
            let mut patch = Vec::new();
            for (name, value) in Map::of(map.need("components")?)?.fields.iter() {
                let (id, value) = match name.strip_prefix('!') {
                    Some(id) => (component_type(id)?, None),
                    None => (component_type(name)?, Some(fitting(name, value)?)),
                };
                if id == price_component() {
                    return Err(format!("{name} is not a persistent component"));
                }
                patch.push((id.name(), value));
            }
            on(move |stack, _| {
                let before = stack.stack.clone();
                stack.change(patch.iter().map(|(id, value)| (*id, value.clone())))?;
                // Nothing that wears out can pile up.
                if stack.most() > 1 && durability(&stack.stack).is_some() {
                    stack.stack = before;
                }
                Ok(())
            })
        }
        "toggle_tooltips" => {
            let mut toggles = Vec::new();
            for (name, on) in Map::of(map.need("toggles")?)?.fields.iter() {
                toggles.push((component_type(name)?.name(), flag(on)?));
            }
            on(move |stack, _| {
                let mut display = stack.map(TOOLTIPS);
                let hidden = display.remove("hidden_components");
                let hidden = hidden.and_then(Tag::into_list).unwrap_or_default();
                let mut hidden: Vec<_> = hidden
                    .iter()
                    .filter_map(Tag::as_str)
                    .filter_map(ComponentType::from_name)
                    .map(ComponentType::name)
                    .filter(|name| toggles.iter().all(|(toggled, _)| toggled != name))
                    .collect();
                let hide = toggles.iter().filter(|(_, shown)| !shown);
                hidden.extend(hide.map(|(name, _)| *name));
                hidden.sort_by_key(|name| super::decode::id_of(COMPONENTS, name));
                let hidden: Vec<_> = hidden.into_iter().map(Tag::string).collect();
                display.insert("hidden_components", hidden);
                stack.set(TOOLTIPS, display)
            })
        }
        "set_damage" => {
            let damage = Number::<f32>::read(decoder, map.need("damage")?)?;
            let add = map.flag("add", false)?;
            on(move |stack, roll| {
                let Some(most) = durability(&stack.stack) else {
                    return Ok(());
                };
                if stack.stack.has_unit_component("minecraft:unbreakable") {
                    return Ok(());
                }
                let most = most as f32;
                // It works in fractions of what is left.
                let mut left = damage.or_zero(roll)?;
                if add {
                    let worn = stack.stack.integer_component(DAMAGE, None).unwrap_or(0);
                    left += 1.0 - worn as f32 / most;
                }
                let worn = ((1.0 - left.clamp(0.0, 1.0)) * most).floor() as i32;
                stack.set(DAMAGE, worn)
            })
        }
        "set_enchantments" => {
            let mut levels = Vec::new();
            if let Some(tag) = map.get("enchantments") {
                for (name, level) in Map::of(tag)?.fields.iter() {
                    let id = entry(ENCHANTMENT, &Tag::string(name))?;
                    levels.push((id as i32, Number::<i32>::read(decoder, level)?));
                }
            }
            let add = map.flag("add", false)?;
            on(move |stack, roll| {
                stack.bind();
                let stored = stack.stored();
                let mut own = crate::enchantments::list(&stack.stack, stored).to_vec();
                for (id, level) in &levels {
                    let known = own.iter().position(|e| e.id == *id);
                    let level = i64::from(level.or_zero(roll)?);
                    let before = known.filter(|_| add).map_or(0, |at| own[at].level.into());
                    let level = (before + level).clamp(0, 255) as u8;
                    match known {
                        Some(at) if level == 0 => {
                            own.remove(at);
                        }
                        Some(at) => own[at].level = level,
                        None if level > 0 => own.push(Enchantment { id: *id, level }),
                        None => {}
                    }
                }
                enchant(stack, stored, &own)
            })
        }
        "enchant_randomly" => {
            let price = map.flag("include_additional_cost_component", false)?;
            let options = options(map, ENCHANTMENT)?;
            let picky = map.flag("only_compatible", true)?;
            on(move |stack, roll| {
                let book = stack.is("minecraft:book");
                let options: SmallVec<[_; 64]> = options
                    .members(roll)?
                    .iter()
                    .filter_map(|&id| {
                        Some((id, glowberry_data::enchantments::definition(id.into())?))
                    })
                    .filter(|(_, known)| {
                        book || !picky || known.supported.contains_item(stack.stack.item())
                    })
                    .collect();
                let Some((id, known)) = pick(&options, roll) else {
                    return Ok(());
                };
                let level = roll.between(1, known.max_level.into()) as u8;
                let id = i32::from(id);
                if book {
                    stack.bind();
                    stack.count = 1;
                }
                let stored = stack.stored();
                let mut own = crate::enchantments::list(&stack.stack, stored).to_vec();
                match own.iter_mut().find(|e| e.id == id) {
                    Some(known) => known.level = known.level.max(level),
                    None => own.push(Enchantment { id, level }),
                }
                enchant(stack, stored, &own)?;
                if price {
                    stack.price(trade_cost(roll, level))?;
                }
                Ok(())
            })
        }
        "enchant_with_levels" => {
            let price = map.flag("include_additional_cost_component", false)?;
            let levels = Number::<i32>::read(decoder, map.need("levels")?)?;
            let options = options(map, ENCHANTMENT)?;
            on(move |stack, roll| {
                let levels = levels.or_zero(roll)?;
                let options = options.members(roll)?;
                let own = crate::enchantments::list(&stack.stack, false).to_vec();
                let book = stack.is("minecraft:book");
                let new = enchant_with_levels(roll, &stack.stack, levels, options);
                stack.stack = new;
                if book {
                    stack.count = 1;
                } else if !own.is_empty() {
                    let mut all = own;
                    for new in crate::enchantments::list(&stack.stack, false) {
                        match all.iter_mut().find(|e| e.id == new.id) {
                            Some(known) => known.level = known.level.max(new.level),
                            None => all.push(*new),
                        }
                    }
                    enchant(stack, false, &all)?;
                }
                if price && levels > 0 {
                    stack.price(levels)?;
                }
                Ok(())
            })
        }
        "copy_name" => {
            let source = Source::read(decoder, map.need("source")?, false)?;
            on(
                move |stack, roll| match source.component(roll, "minecraft:custom_name")? {
                    Some(name) => stack.set("minecraft:custom_name", name),
                    None => Ok(()),
                },
            )
        }
        "copy_custom_data" => copy_data(decoder, map),
        "copy_components" => copy_components(decoder, map),
        "copy_state" => {
            decoder.need(Needs::STATE);
            let block = entry("minecraft:block", map.need("block")?)? as u16;
            let default = BlockId(block).default_state();
            let mut names = Vec::new();
            for name in list(map.need("properties")?)? {
                let name = text(name)?;
                if default.get_str(name).is_none() {
                    let block = BlockId(block).name();
                    return Err(format!("Block {block} has no property {name}"));
                }
                names.push(Box::<str>::from(name));
            }
            on(move |stack, roll| {
                // Any block with such a property will do.
                let Some(state) = roll.scene.state else {
                    return Ok(());
                };
                let mut own = stack.map(STATE);
                for name in &names {
                    if let Some(value) = state.get_str(name) {
                        own.insert(name.clone(), value);
                    }
                }
                stack.set(STATE, own)
            })
        }
        "set_potion" => {
            let id = entry(POTION, map.need("id")?)?;
            on(move |stack, _| brew(stack, id as u16))
        }
        "set_random_potion" => {
            let options = options(map, POTION)?;
            on(
                move |stack, roll| match pick(options.members(roll)?, roll) {
                    Some(id) => brew(stack, id),
                    None => Ok(()),
                },
            )
        }
        "set_stew_effect" => {
            let mut effects = Vec::<(&str, _)>::new();
            for effect in map.maybe("effects", list)?.unwrap_or_default() {
                let effect = Map::of(effect)?;
                let name = name_in("minecraft:mob_effect", effect.need("type")?)?;
                if effects.iter().any(|(known, _)| *known == name) {
                    return Err(format!("Encountered duplicate mob effect: '{name}'"));
                }
                let duration = Number::<i32>::read(decoder, effect.need("duration")?)?;
                effects.push((name, duration));
            }
            on(move |stack, roll| {
                if !stack.is("minecraft:suspicious_stew") || effects.is_empty() {
                    return Ok(());
                }
                let (name, duration) = &effects[roll.below(effects.len() as u32) as usize];
                let duration = duration.or_zero(roll)?;
                let ticks = match *name {
                    "minecraft:saturation" => duration,
                    _ => duration.saturating_mul(20),
                };
                let mut own = stack.list(STEW);
                let effect = Compound::new().with("id", *name).with("duration", ticks);
                own.push(effect.into());
                stack.set(STEW, own)
            })
        }
        "set_ominous_bottle_amplifier" => {
            let amplifier = Number::<i32>::read(decoder, map.need("amplifier")?)?;
            on(move |stack, roll| {
                let amplifier = amplifier.or_zero(roll)?.clamp(0, 4);
                stack.set("minecraft:ominous_bottle_amplifier", amplifier)
            })
        }
        "set_random_dyes" => {
            let count = Number::<i32>::read(decoder, map.need("number_of_dyes")?)?;
            on(move |stack, roll| {
                let count = count.or_zero(roll)?.clamp(0, 1024) as usize;
                if count == 0 {
                    return Ok(());
                }
                roll.spend(count as u32)?;
                let own = stack.stack.integer_component(DYE, None);
                let own = own.or_else(|| stack.get(DYE)?.as_int());
                let mut colours: Vec<_> = own.map(|colour| colour as u32).into_iter().collect();
                colours.extend((0..count).map(|_| dyes::DYES[roll.below(16) as usize]));
                stack.set(DYE, dyes::mix(&colours))
            })
        }
        "set_instrument" => {
            let options = Names::read(INSTRUMENT, map.need("options")?)?;
            on(move |stack, roll| {
                if let Some(id) = pick(options.members(roll)?, roll)
                    && let Some(known) = SyncedRegistry::get(INSTRUMENT)
                {
                    stack.set(INSTRUMENT, known.entries[usize::from(id)])?;
                }
                Ok(())
            })
        }
        "set_loot_table" => {
            let name = identifier(text(map.need("loot_table_id")?)?)?.into_owned();
            // It is only opened later, so it can be the table this is in.
            if !definitions::find(Kind::LootTable, &name, |found| found.is_some()) {
                return Err(unknown(registry(Kind::LootTable), &name));
            }
            let seed = map.maybe("seed", |tag| tag.as_long().ok_or_else(not_number))?;
            let mut loot = Compound::new().with("loot_table", name);
            if let Some(seed) = seed.filter(|&seed| seed != 0) {
                loot.insert("seed", seed);
            }
            on(move |stack, _| stack.set("minecraft:container_loot", loot.clone()))
        }
        "set_banner_pattern" => {
            let layers = list(map.need("patterns")?)?.iter();
            let layers = layers.map(|layer| fitting_one(PATTERNS, layer));
            let layers = layers.collect::<Decoded<Vec<_>>>()?;
            let add = flag(map.need("append")?)?;
            on(move |stack, _| {
                let mut own = if add {
                    stack.list(PATTERNS)
                } else {
                    Vec::new()
                };
                own.extend(layers.iter().cloned());
                stack.set(PATTERNS, own)
            })
        }
        "set_fireworks" | "set_firework_explosion" => fireworks(id, map),
        "set_book_cover" | "set_written_book_pages" | "set_writable_book_pages" => books(id, map),
        "fill_player_head" => {
            let person = Person::read(decoder, map.need("entity")?)?;
            on(move |stack, roll| {
                let who = person.of(&roll.scene.cast);
                if let Some(player) = who.and_then(super::Who::player)
                    && stack.is("minecraft:player_head")
                {
                    stack.set("minecraft:profile", player.saved_profile())?;
                }
                Ok(())
            })
        }
        "exploration_map" => exploration_map(decoder, map),
        "modify_contents" => {
            let kind = Contents::read(map.need("component")?)?;
            let changes = Changes::read(decoder, map.need("modifier")?)?;
            on(move |stack, roll| {
                let Some(own) = kind.stacks(&stack.stack)? else {
                    return Ok(());
                };
                let mut changed = Vec::new();
                for (slot, item) in own {
                    let mut item = Stack::new(&item);
                    changes.apply(&mut item, roll)?;
                    changed.push((slot, item.whole()));
                }
                kind.fill(stack, changed)
            })
        }
        "set_contents" => {
            let kind = Contents::read(map.need("component")?)?;
            let entries = list(map.need("entries")?)?.iter();
            let entries = entries.map(|tag| Entry::read(decoder, tag));
            let entries = entries.collect::<Decoded<Vec<_>>>()?;
            on(move |stack, roll| {
                let mut stacks = Vec::new();
                for entry in &entries {
                    entry.each(roll, &mut |item, _| {
                        item.split(&mut |item| {
                            stacks.push((stacks.len(), item));
                        })
                    })?;
                }
                kind.fill(stack, stacks)
            })
        }
        _ => Err(unknown_type("minecraft:loot_function_type", id)),
    }
}

const COMPONENTS: &str = "minecraft:data_component_type";
const CUSTOM_DATA: &str = "minecraft:custom_data";
const DAMAGE: &str = "minecraft:damage";
const DYE: &str = "minecraft:dyed_color";
const INSTRUMENT: &str = "minecraft:instrument";
const LORE: &str = "minecraft:lore";
const PATTERNS: &str = "minecraft:banner_patterns";
const POTION: &str = "minecraft:potion";
const STATE: &str = "minecraft:block_state";
const STEW: &str = "minecraft:suspicious_stew_effects";
const TOOLTIPS: &str = "minecraft:tooltip_display";

pub(super) fn item(tag: &Tag) -> Decoded<ItemId> {
    match entry("minecraft:item", tag)? {
        0 => Err("Item must not be minecraft:air".into()),
        id => Ok(ItemId(id as u16)),
    }
}

/// The name of one entry of a registry, as the registry spells it.
fn name_in(registry: &str, tag: &Tag) -> Decoded<&'static str> {
    let id = entry(registry, tag)? as usize;
    entries_of(registry)
        .and_then(|entries| entries.get(id).copied())
        .ok_or_else(|| unknown(registry, &shown(tag)))
}

fn entries_of(registry: &str) -> Option<&'static [&'static str]> {
    let fixed = glowberry_data::StaticRegistry::get(registry).map(|all| all.entries);
    fixed.or_else(|| SyncedRegistry::get(registry).map(|all| all.entries))
}

fn durability(stack: &ItemStack) -> Option<i32> {
    let usual = stack.item().max_damage().map(i32::from);
    stack.integer_component("minecraft:max_damage", usual)
}

fn enchant(stack: &mut Stack, stored: bool, levels: &[Enchantment]) -> Ran {
    if levels.is_empty() {
        let id = if stored {
            "minecraft:stored_enchantments"
        } else {
            "minecraft:enchantments"
        };
        return stack.set(id, Compound::new());
    }
    stack.stack = crate::enchantments::with_list(&stack.stack, stored, levels);
    Ok(())
}

fn brew(stack: &mut Stack, potion: u16) -> Ran {
    let known = glowberry_data::StaticRegistry::get(POTION).expect("the potions");
    let mut contents = stack.map("minecraft:potion_contents");
    contents.insert("potion", known.entries[usize::from(potion)]);
    stack.set("minecraft:potion_contents", contents)
}

fn bonus(decoder: &mut Decoder, map: Map<'_>) -> Decoded<Change> {
    decoder.need(Needs::TOOL);
    let enchantment = entry(ENCHANTMENT, map.need("enchantment")?)?;
    let id = identifier(text(map.need("formula")?)?)?;
    let part = |key| double(Map::of(map.need("parameters")?)?.need(key)?);
    let formula = match plain(&id) {
        "ore_drops" => BonusFormula::OreDrops,
        "uniform_bonus_count" => BonusFormula::UniformBonusCount {
            multiplier: (part("bonusMultiplier")? as i64).clamp(0, 1 << 23),
        },
        "binomial_with_bonus_count" => BonusFormula::BinomialWithBonusCount {
            extra: (part("extra")? as i32).into(),
            probability: part("probability")? as f32,
        },
        _ => return Err(unknown_type("minecraft:loot_bonus_formula", &id)),
    };
    on(move |stack, roll| {
        let Some(tool) = roll.scene.tool else {
            return Ok(());
        };
        let level = i64::from(level(tool, enchantment));
        if let BonusFormula::BinomialWithBonusCount { extra, .. } = formula {
            roll.spend((level + extra).max(0) as u32)?;
        }
        let count = loot::bonus(formula, stack.count, level, roll);
        stack.set_count(count);
        Ok(())
    })
}

fn attributes(decoder: &mut Decoder, map: Map<'_>) -> Decoded<Change> {
    const ATTRIBUTES: &str = "minecraft:attribute_modifiers";
    struct Added {
        entry: Compound,
        amount: Number<f32>,
        slots: Vec<Tag>,
    }
    let mut added = Vec::new();
    for tag in list(map.need("modifiers")?)? {
        let one = Map::of(tag)?;
        let slots = many(one.need("slot")?).to_vec();
        if slots.is_empty() {
            return Err("List must have contents".into());
        }
        let id = identifier(text(one.need("id")?)?)?.into_owned();
        let attribute = name_in("minecraft:attribute", one.need("attribute")?)?;
        let entry = Compound::new()
            .with("type", attribute)
            .with("id", id)
            .with("operation", one.need("operation")?.clone());
        for slot in &slots {
            let whole = entry.clone().with("amount", 0.0).with("slot", slot.clone());
            fitting_one(ATTRIBUTES, &whole.into())?;
        }
        added.push(Added {
            entry,
            amount: Number::read(decoder, one.need("amount")?)?,
            slots,
        });
    }
    let replace = map.flag("replace", true)?;
    on(move |stack, roll| {
        let mut all = if replace {
            Vec::new()
        } else {
            stack.list(ATTRIBUTES)
        };
        for one in &added {
            let slot = roll.below(one.slots.len() as u32) as usize;
            let amount = f64::from(one.amount.or_zero(roll)?);
            let entry = one.entry.clone().with("amount", amount);
            all.push(entry.with("slot", one.slots[slot].clone()).into());
        }
        stack.set(ATTRIBUTES, all)
    })
}

fn model_data(decoder: &mut Decoder, map: Map<'_>) -> Decoded<Change> {
    const MODEL: &str = "minecraft:custom_model_data";
    let floats = parts(map, "floats", |tag| Number::<f32>::read(decoder, tag))?;
    let flags = parts(map, "flags", flag)?;
    let strings = parts(map, "strings", |tag| text(tag).map(Tag::string))?;
    let colours = parts(map, "colors", |tag| match tag.as_list() {
        Some([red, green, blue]) => {
            let mut colour = 0xff;
            for part in [red, green, blue] {
                colour = colour << 8 | (double(part)? as f32 * 255.0).floor() as i32 & 0xff;
            }
            Ok(Number::Fixed(colour))
        }
        _ => Number::<i32>::read(decoder, tag),
    })?;
    on(move |stack, roll| {
        let mut data = stack.map(MODEL);
        let mut put = |key, (values, way): (Vec<Tag>, Way)| {
            let old = data.remove(key).and_then(Tag::into_list);
            let mut old = old.map(<[_]>::into_vec).unwrap_or_default();
            way.put(&mut old, values);
            data.insert(key, old);
        };
        if let Some((values, way)) = &floats {
            let values = values.iter().map(|n| Ok(n.or_zero(roll)?.into()));
            put("floats", (values.collect::<Ran<_>>()?, *way));
        }
        if let Some((values, way)) = &flags {
            put(
                "flags",
                (values.iter().map(|&on| on.into()).collect(), *way),
            );
        }
        if let Some((values, way)) = &strings {
            put("strings", (values.clone(), *way));
        }
        if let Some((values, way)) = &colours {
            let values = values.iter().map(|n| Ok(n.or_zero(roll)?.into()));
            put("colors", (values.collect::<Ran<_>>()?, *way));
        }
        stack.set(MODEL, data)
    })
}

/// Where a copy is taken from.
enum Source {
    Person(Person),
    BlockEntity,
    Tool,
    Storage(Box<str>),
}

impl Source {
    fn read(decoder: &mut Decoder, tag: &Tag, tools: bool) -> Decoded<Self> {
        match tag.as_str() {
            Some("block_entity") => {
                decoder.need(Needs::BLOCK_ENTITY);
                Ok(Self::BlockEntity)
            }
            Some("tool") if tools => {
                decoder.need(Needs::TOOL);
                Ok(Self::Tool)
            }
            _ => Person::read(decoder, tag).map(Self::Person),
        }
    }

    /// Any source of data, not only of components.
    fn data(decoder: &mut Decoder, tag: &Tag) -> Decoded<Self> {
        if tag.as_str().is_some() {
            return Self::read(decoder, tag, false);
        }
        let map = Map::of(tag)?;
        let id = map.kind()?;
        match plain(&id) {
            "context" => Self::read(decoder, map.need("target")?, false),
            "storage" => {
                let name = identifier(text(map.need("source")?)?)?;
                Ok(Self::Storage(name.into()))
            }
            _ => Err(unknown_type("minecraft:loot_nbt_provider_type", &id)),
        }
    }

    fn component(&self, roll: &Roll<'_>, id: &str) -> Ran<Option<Tag>> {
        let scene = roll.scene;
        let found = match self {
            Self::Person(person) => person.of(&scene.cast).and_then(|who| match id {
                // It always has some, if only empty.
                CUSTOM_DATA => Some(who.component(id).unwrap_or(Compound::new().into())),
                _ => who.component(id),
            }),
            Self::BlockEntity => match (scene.state, scene.block) {
                (Some(state), Some(block)) => loot::block_component(state, block, id),
                _ => None,
            },
            Self::Tool => scene.tool.and_then(|tool| component(tool, id)),
            Self::Storage(_) => None,
        };
        let read = |found| super::spend_search(0, found);
        found.as_ref().map_or(Ok(()), read)?;
        Ok(found)
    }

    /// All it saves. This is counted before a copy is made, where there is
    /// something to count.
    fn nbt(&self, roll: &Roll<'_>) -> Ran<Option<Tag>> {
        let scene = roll.scene;
        // Reading all of an entity is slow.
        roll.spend(50)?;
        Ok(match self {
            Self::Person(person) => {
                let saved = person.of(&scene.cast).and_then(|who| who.nbt(scene));
                saved.as_ref().map_or(Ok(()), super::spend_data)?;
                saved.map(Tag::compound)
            }
            Self::BlockEntity => {
                scene.block.map_or(Ok(()), super::spend_data)?;
                scene.block.cloned().map(Tag::compound)
            }
            Self::Tool => None,
            Self::Storage(name) => {
                let whole = scene.level.command_storage_tag(name);
                whole.map_or(Ok(()), |whole| super::spend_search(0, whole))?;
                whole.cloned()
            }
        })
    }
}

fn copy_data(decoder: &mut Decoder, map: Map<'_>) -> Decoded<Change> {
    let source = Source::data(decoder, map.need("source")?)?;
    let mut copies = Vec::new();
    for tag in list(map.need("ops")?)? {
        let one = Map::of(tag)?;
        copies.push((
            read_path(text(one.need("source")?)?)?,
            read_path(text(one.need("target")?)?)?,
            choice(
                one.need("op")?,
                &[
                    ("replace", Copying::Replace),
                    ("append", Copying::Append),
                    ("merge", Copying::Merge),
                ],
            )?,
        ));
    }
    on(move |stack, roll| {
        let Some(source) = source.nbt(roll)? else {
            return Ok(());
        };
        let mut data = Tag::compound(stack.map(CUSTOM_DATA));
        let mut changed = false;
        for (from, to, how) in &copies {
            super::spend_search(0, &source)?;
            if copy(from, &source, to, &mut data, *how) {
                changed = true;
                // Each can add to what the last one made.
                data.as_compound().map_or(Ok(()), super::spend_data)?;
            }
        }
        if changed {
            stack.set(CUSTOM_DATA, data)?;
        }
        Ok(())
    })
}

fn copy_components(decoder: &mut Decoder, map: Map<'_>) -> Decoded<Change> {
    let source = Source::read(decoder, map.need("source")?, true)?;
    let names = |key| {
        map.maybe(key, |tag| {
            let names = list(tag)?.iter();
            let names = names.map(|name| Ok(component_type(text(name)?)?.name()));
            names.collect::<Decoded<Vec<_>>>()
        })
    };
    let (include, exclude) = (names("include")?, names("exclude")?.unwrap_or_default());
    let all = || {
        let known = glowberry_data::StaticRegistry::get(COMPONENTS);
        known.map_or(Vec::new(), |known| known.entries.to_vec())
    };
    let mut wanted = include.unwrap_or_else(all);
    wanted.retain(|name| !exclude.contains(name));
    on(move |stack, roll| {
        roll.spend(wanted.len() as u32)?;
        let mut found = Vec::new();
        for &id in &wanted {
            if let Some(value) = source.component(roll, id)? {
                found.push((id, Some(value)));
            }
        }
        stack.change(found)
    })
}

fn fireworks(id: &str, map: Map<'_>) -> Decoded<Change> {
    const ROCKET: &str = "minecraft:fireworks";
    const STAR: &str = "minecraft:firework_explosion";
    if plain(id) == "set_fireworks" {
        let stars = parts(map, "explosions", |tag| fitting(STAR, tag))?;
        let flight = map.maybe("flight_duration", integer)?;
        return on(move |stack, _| {
            let mut rocket = stack.map(ROCKET);
            if let Some(flight) = flight {
                rocket.insert("flight_duration", flight as i8);
            }
            if let Some((stars, way)) = &stars {
                let old = rocket.remove("explosions").and_then(Tag::into_list);
                let mut old = old.map(<[_]>::into_vec).unwrap_or_default();
                way.put(&mut old, stars.clone());
                rocket.insert("explosions", old);
            }
            stack.set(ROCKET, rocket)
        });
    }
    let mut changes = Compound::new();
    for (key, field) in [
        ("shape", "shape"),
        ("colors", "colors"),
        ("fade_colors", "fade_colors"),
        ("trail", "has_trail"),
        ("twinkle", "has_twinkle"),
    ] {
        if let Some(value) = map.get(key) {
            changes.insert(field, value.clone());
        }
    }
    let plain = || Compound::new().with("shape", "small_ball");
    let mut whole = plain();
    merge_into(&mut whole, &changes);
    fitting(STAR, &whole.into())?;
    on(move |stack, _| {
        let mut star = stack
            .get(STAR)
            .and_then(Tag::into_compound)
            .unwrap_or_else(plain);
        for (key, value) in changes.iter() {
            star.insert(key, value.clone());
        }
        stack.set(STAR, star)
    })
}

fn books(id: &str, map: Map<'_>) -> Decoded<Change> {
    const WRITTEN: &str = "minecraft:written_book_content";
    const WRITABLE: &str = "minecraft:writable_book_content";
    let blank = || {
        let title = Compound::new().with("raw", "");
        Compound::new().with("title", title).with("author", "")
    };
    if plain(id) == "set_book_cover" {
        let mut cover = Compound::new();
        for key in ["title", "author", "generation"] {
            if let Some(value) = map.get(key) {
                cover.insert(key, value.clone());
            }
        }
        let mut whole = blank();
        for (key, value) in cover.iter() {
            whole.insert(key, value.clone());
        }
        fitting(WRITTEN, &whole.into())?;
        return on(move |stack, _| {
            let own = stack.get(WRITTEN).and_then(Tag::into_compound);
            let mut own = own.unwrap_or_else(|| blank().with("resolved", true));
            for (key, value) in cover.iter() {
                own.insert(key, value.clone());
            }
            stack.set(WRITTEN, own)
        });
    }
    let (kind, blank) = match plain(id) {
        "set_written_book_pages" => (WRITTEN, blank()),
        _ => (WRITABLE, Compound::new()),
    };
    let pages = list(map.need("pages")?)?.to_vec();
    fitting(kind, &blank.clone().with("pages", pages.clone()).into())?;
    let way = Way::read(map)?;
    on(move |stack, _| {
        let own = stack.get(kind).and_then(Tag::into_compound);
        let mut own = own.unwrap_or_else(|| blank.clone());
        let old = own.remove("pages").and_then(Tag::into_list);
        let mut old = old.map(<[_]>::into_vec).unwrap_or_default();
        way.put(&mut old, pages.clone());
        own.insert("pages", old);
        stack.set(kind, own)
    })
}

fn exploration_map(decoder: &mut Decoder, map: Map<'_>) -> Decoded<Change> {
    decoder.need(Needs::ORIGIN);
    let written = map.maybe("destination", text)?;
    let written = written.unwrap_or("#minecraft:on_treasure_maps");
    let name = match written.strip_prefix('#') {
        Some(name) => format!("#{}", identifier(name)?),
        None => identifier(written)?.into_owned(),
    };
    let structures = glowberry_structures::named(&name)
        .ok_or_else(|| unknown("minecraft:worldgen/structure", &name))?;
    let decoration = map.maybe("decoration", |tag| {
        name_in("minecraft:map_decoration_type", tag)
    })?;
    let number = |key, default| Ok::<_, String>(map.maybe(key, integer)?.unwrap_or(default));
    let target = MapTarget {
        structures,
        decoration: decoration.unwrap_or("minecraft:mansion"),
        radius: number("search_radius", 50)?.clamp(0, 100),
        zoom: (number("zoom", 2)? as i8).clamp(0, 4) as u8,
        skip_known: map.flag("skip_existing_chunks", true)?,
    };
    on(move |stack, roll| {
        let Some(maps) = roll.scene.maps.filter(|_| !stack.is_empty()) else {
            return Ok(());
        };
        match maps.answer(target) {
            Some(found) => stack.add(found),
            None => Ok(()),
        }
    })
}

/// The components that hold other stacks.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Contents {
    Container,
    Bundle,
    Crossbow,
}

impl Contents {
    pub fn read(tag: &Tag) -> Decoded<Self> {
        let name = identifier(text(tag)?)?;
        match plain(&name) {
            "container" => Ok(Self::Container),
            "bundle_contents" => Ok(Self::Bundle),
            "charged_projectiles" => Ok(Self::Crossbow),
            _ => Err(format!("No items in component {name}")),
        }
    }

    fn id(self) -> &'static str {
        match self {
            Self::Container => "minecraft:container",
            Self::Bundle => "minecraft:bundle_contents",
            Self::Crossbow => "minecraft:charged_projectiles",
        }
    }

    /// What is in there, and in which slot. `None` for a stack that holds
    /// nothing of the kind.
    pub fn stacks(self, stack: &ItemStack) -> Ran<Option<Vec<(usize, ItemStack)>>> {
        let Some(held) = component(stack, self.id()) else {
            return Ok(None);
        };
        super::spend_search(0, &held)?;
        let Some(held) = held.into_list() else {
            return Ok(None);
        };
        let held = held.iter().enumerate().filter_map(|(i, tag)| {
            let tag = tag.as_compound()?;
            let (slot, item) = match self {
                Self::Container => (tag.int("slot")? as usize, tag.compound("item")?),
                _ => (i, tag),
            };
            Some((slot, ItemStack::from_nbt(item).ok()?))
        });
        Ok(Some(held.collect()))
    }

    fn fill(self, stack: &mut Stack, items: Vec<(usize, ItemStack)>) -> Ran {
        let items = items.into_iter().filter(|(_, item)| !item.is_empty());
        let saved = |item: &ItemStack| {
            let saved = item.to_nbt(|_| {}).unwrap_or_default();
            super::spend_data(&saved)?;
            Ok(saved)
        };
        let value = match self {
            Self::Bundle => bundle::packed(items.map(|(_, item)| item)),
            Self::Crossbow => items
                .map(|(_, item)| Ok(saved(&item)?.into()))
                .collect::<Ran<_>>()?,
            Self::Container => items
                .filter(|(slot, _)| *slot < 256)
                .map(|(slot, item)| {
                    let item = saved(&item)?;
                    let slot = slot as i32;
                    Ok(Compound::new().with("slot", slot).with("item", item).into())
                })
                .collect::<Ran<Vec<Tag>>>()?,
        };
        // Empty is as good as none, on something not made to hold any.
        if value.is_empty() && stack.stack.item().default_component(self.id()).is_none() {
            stack.change([(self.id(), None)])
        } else {
            stack.set(self.id(), value)
        }
    }
}
