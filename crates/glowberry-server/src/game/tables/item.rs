//! Tests of an item, and of the data components anything else has.

use glowberry_data::SyncedRegistry;
use glowberry_nbt::Tag;
use glowberry_protocol::item::{ComponentType, ItemStack};

use super::{
    Ran, all,
    decode::{Bounds, Decoded, Map, Names, list, many, plain, shown, text, unknown_type},
};
use crate::game::{commands, storage::lock};

pub(super) struct ItemTest {
    items: Option<Names>,
    count: Option<Bounds>,
    components: ComponentTest,
    /// What asking it of one stack takes, going by its size.
    steps: u32,
}

impl ItemTest {
    pub fn read(tag: &Tag) -> Decoded<Self> {
        let map = Map::of(tag)?;
        Ok(Self {
            items: map.maybe("items", |tag| Names::read("minecraft:item", tag))?,
            count: map.maybe("count", Bounds::whole)?,
            components: ComponentTest::read(map)?,
            steps: super::steps(super::bytes(tag) / super::STEP),
        })
    }

    pub fn passes(&self, stack: &ItemStack) -> Ran<bool> {
        super::spend(self.steps)?;
        let items = self.items.as_ref();
        Ok(
            items.is_none_or(|items| !stack.is_empty() && items.has(u32::from(stack.item().0)))
                && self
                    .count
                    .is_none_or(|count| count.hold(stack.count().into()))
                && self
                    .components
                    .passes(|id| component(stack, id), Some(stack))?,
        )
    }
}

/// A stack's own component, or its item's.
pub(super) fn component(stack: &ItemStack, id: &str) -> Option<Tag> {
    let mut found = None;
    if !stack.is_empty() {
        lock::component(stack, id, |tag| {
            found = Some(tag.clone());
            true
        });
    }
    found
}

/// What `components` and `predicates` ask.
pub(super) struct ComponentTest {
    exact: Vec<(ComponentType, Tag)>,
    /// Each with its size in bytes.
    loose: Vec<(Box<str>, Tag, usize)>,
}

impl ComponentTest {
    pub fn read(map: Map<'_>) -> Decoded<Self> {
        let mut test = Self {
            exact: Vec::new(),
            loose: Vec::new(),
        };
        if let Some(components) = map.get("components") {
            for (name, value) in Map::of(components)?.fields.iter() {
                let kind = component_type(name)?;
                let value = kind.canonical_nbt(value).unwrap_or_else(|| value.clone());
                test.exact.push((kind, value));
            }
        }
        if let Some(tests) = map.get("predicates") {
            for (name, value) in Map::of(tests)?.fields.iter() {
                let id = commands::normalise_id(name);
                if !lock::TESTS.contains(&plain(&id)) {
                    component_type(name)?;
                }
                check(plain(&id), value)?;
                test.loose
                    .push((id.into(), value.clone(), super::bytes(value)));
            }
        }
        Ok(test)
    }

    /// Gives a variant that is written without a namespace vanilla's own.
    pub fn name_variants(&mut self) {
        for (kind, value) in &mut self.exact {
            let registry = kind.name().replace("/variant", "_variant");
            if let Tag::String(name) = value
                && SyncedRegistry::get(&registry).is_some()
            {
                *value = Tag::string(commands::normalise_id(name));
            }
        }
    }

    pub fn is_empty(&self) -> bool {
        self.exact.is_empty() && self.loose.is_empty()
    }

    /// The names it asks about.
    pub fn names(&self) -> impl Iterator<Item = &str> {
        let exact = self.exact.iter().map(|(kind, _)| kind.name());
        exact.chain(self.loose.iter().map(|(name, ..)| &**name))
    }

    pub fn passes(
        &self,
        component: impl Fn(&str) -> Option<Tag>,
        stack: Option<&ItemStack>,
    ) -> Ran<bool> {
        let exact = all(&self.exact, |(kind, value)| {
            let Some(actual) = component(kind.name()) else {
                return Ok(false);
            };
            super::spend_search(0, &actual)?;
            Ok(actual == *value)
        })?;
        if !exact {
            return Ok(false);
        }
        all(&self.loose, |(id, test, size)| match component(id) {
            Some(actual) => {
                super::spend_search(*size, &actual)?;
                let stack = stack.unwrap_or(&ItemStack::EMPTY);
                Ok(lock::predicate(id, test, stack, &actual))
            }
            // Without any it is as good as empty.
            None if &**id == "minecraft:custom_data" => {
                let none = Tag::compound(Default::default());
                Ok(lock::predicate(id, test, &ItemStack::EMPTY, &none))
            }
            None => Ok(false),
        })
    }
}

pub(super) fn component_type(name: &str) -> Decoded<ComponentType> {
    let id = commands::normalise_id(name);
    ComponentType::from_name(&id).ok_or_else(|| unknown_type("minecraft:data_component_type", &id))
}

/// Refuses a test vanilla wouldn't read. `lock::predicate` takes it from
/// there.
fn check(id: &str, test: &Tag) -> Decoded<()> {
    let names = |map: Map<'_>, key: &str, registry| {
        map.maybe(key, |tag| Names::read(registry, tag)).map(drop)
    };
    match id {
        "custom_data" => {
            custom_data(test)?;
        }
        "enchantments" | "stored_enchantments" => {
            for test in many(test) {
                let test = Map::of(test)?;
                names(test, "enchantments", "minecraft:enchantment")?;
                test.maybe("levels", Bounds::whole)?;
            }
        }
        "villager/variant" => {
            Names::read("minecraft:villager_type", test)?;
        }
        "potion_contents" => names(Map::of(test)?, "potions", "minecraft:potion")?,
        "jukebox_playable" => names(Map::of(test)?, "song", "minecraft:jukebox_song")?,
        "trim" => {
            let map = Map::of(test)?;
            names(map, "material", "minecraft:trim_material")?;
            names(map, "pattern", "minecraft:trim_pattern")?;
        }
        "damage" => {
            let map = Map::of(test)?;
            map.maybe("damage", Bounds::whole)?;
            map.maybe("durability", Bounds::whole)?;
        }
        "container" | "bundle_contents" => {
            if let Some(items) = Map::of(test)?.get("items") {
                let items = Map::of(items)?;
                items.maybe("size", Bounds::whole)?;
                for test in items.maybe("contains", list)?.unwrap_or_default() {
                    ItemTest::read(test)?;
                }
                for clause in items.maybe("count", list)?.unwrap_or_default() {
                    let clause = Map::of(clause)?;
                    ItemTest::read(clause.need("test")?)?;
                    Bounds::whole(clause.need("count")?)?;
                }
            }
        }
        _ => {
            Map::of(test)?;
        }
    }
    Ok(())
}

/// Custom data, which can be written as text too.
pub(super) fn custom_data(tag: &Tag) -> Decoded<Tag> {
    match tag {
        Tag::Compound(_) => Ok(tag.clone()),
        _ => commands::saved_compound(text(tag)?)
            .map(Tag::compound)
            .ok_or_else(|| format!("Not a map: {}", shown(tag))),
    }
}
