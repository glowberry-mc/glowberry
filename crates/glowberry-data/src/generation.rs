//! The tables a data pack can change, behind one pointer. It starts out at the
//! baked tables in rodata. A reload builds new ones, keeps them for the life
//! of the process and swaps the pointer, so what a reader borrows is always
//! `'static` and a reader on another thread sees either the old tables or the
//! new ones, whole.

use std::sync::atomic::{AtomicPtr, AtomicU32, Ordering};

use crate::{
    bake::{AdvancementViews, RecipeViews},
    definitions::Definitions,
};

/// Everything a reload replaces. One in use is `'static`. One still being
/// prepared borrows its tags.
pub(crate) struct Generation<'a> {
    pub tags: [RegistryTags<'a>; crate::TAGS.len()],
    /// `None` while the stock image's own sections serve.
    pub recipes: Option<&'static RecipeViews>,
    pub advancements: Option<&'static AdvancementViews>,
    pub trades: Option<&'static crate::villagers::Book>,
    /// What packs say about loot tables, predicates, item modifiers and
    /// number providers. `None` while they say nothing.
    pub definitions: Option<&'static Definitions<'static>>,
}

pub(crate) static BAKED: Generation<'static> = Generation {
    tags: crate::TAGS,
    recipes: None,
    advancements: None,
    trades: None,
    definitions: None,
};

static CURRENT: AtomicPtr<Generation<'static>> = AtomicPtr::new((&raw const BAKED).cast_mut());

/// How many times the tables have been swapped.
static SWAPS: AtomicU32 = AtomicU32::new(0);

#[inline]
#[allow(unsafe_code)]
pub(crate) fn current() -> &'static Generation<'static> {
    // SAFETY: the pointer only ever comes from a `&'static Generation`, in
    // its initialiser or in `install`, and nothing writes through it.
    unsafe { &*CURRENT.load(Ordering::Acquire) }
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn install(next: &'static Generation<'static>) {
    CURRENT.store(std::ptr::from_ref(next).cast_mut(), Ordering::Release);
    // Afterwards, so a count read before the tables never names newer ones.
    SWAPS.fetch_add(1, Ordering::Release);
}

/// Changes on every reload. Anything read from the tables after this was is
/// out of date once it has moved on.
pub fn swaps() -> u32 {
    SWAPS.load(Ordering::Acquire)
}

/// Every tag of one registry, flattened to entry ids. The baked tags come
/// first, sorted by name. A pack's own follow in the order they were first
/// seen and keep their index from then on, so a key outlives a reload.
#[derive(Clone, Copy)]
pub(crate) struct RegistryTags<'a> {
    pub registry: &'static str,
    pub tags: &'a [Tag],
    /// The members of every tag, back to back.
    pub members: &'a [u16],
    /// The names of the tags after the baked ones.
    pub names: &'a str,
    /// The indices of those tags, sorted by name.
    pub by_name: &'a [u16],
}

/// Where a tag's name and members sit in its registry's tables. Offsets, not
/// slices: three slices a tag would be as many relocations, which the loader
/// writes at startup whether or not the tag is ever read.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct Tag {
    pub name: u32,
    pub name_len: u16,
    pub len: u16,
    /// The members in vanilla's order.
    pub ordered: u32,
    /// The same members ascending. The same offset when the orders agree.
    pub sorted: u32,
}

impl Tag {
    /// Set in `name_len` for a tag this generation doesn't have: one a pack
    /// dropped or took away. It has no members.
    pub const ABSENT: u16 = 1 << 15;

    pub fn present(&self) -> bool {
        self.name_len & Self::ABSENT == 0
    }
}

impl<'a> RegistryTags<'a> {
    #[inline]
    pub fn members(&self, tag: &Tag, start: u32) -> &'a [u16] {
        let start = start as usize;
        &self.members[start..start + usize::from(tag.len)]
    }

    pub fn baked(&self) -> usize {
        self.tags.len() - self.by_name.len()
    }

    pub fn name(&self, index: usize) -> &'a str {
        let tag = &self.tags[index];
        let names = if index < self.baked() {
            crate::TAG_NAMES
        } else {
            self.names
        };
        let start = tag.name as usize;
        &names[start..start + usize::from(tag.name_len & !Tag::ABSENT)]
    }

    /// The index of a tag, whether or not this generation has it.
    pub fn find(&self, name: &str) -> Option<usize> {
        let baked = self.baked();
        let at = self.tags[..baked]
            .binary_search_by(|tag| {
                let start = tag.name as usize;
                let len = usize::from(tag.name_len & !Tag::ABSENT);
                crate::TAG_NAMES[start..start + len].cmp(name)
            })
            .ok();
        at.or_else(|| {
            let at = self
                .by_name
                .binary_search_by(|&index| self.name(usize::from(index)).cmp(name))
                .ok()?;
            Some(usize::from(self.by_name[at]))
        })
    }

    pub fn key(&self, registry: usize, name: &str) -> Option<TagKey> {
        let index = self.find(name)?;
        self.tags[index]
            .present()
            .then(|| TagKey::new(registry as u8, index as u16))
    }
}

impl<'a> Generation<'a> {
    pub fn lookup(&self, registry: &str, name: &str) -> Option<TagKey> {
        let (index, tags) = self
            .tags
            .iter()
            .enumerate()
            .find(|(_, tags)| tags.registry == registry)?;
        tags.key(index, name)
    }

    pub fn sorted(&self, key: TagKey) -> &'a [u16] {
        let tags = &self.tags[usize::from(key.registry)];
        let tag = tags.tags.get(usize::from(key.index));
        tag.map_or(&[], |tag| tags.members(tag, tag.sorted))
    }

    /// Members in vanilla's order, empty for a tag only newer tables know.
    pub fn ids(&self, key: TagKey) -> &'a [u16] {
        let tags = &self.tags[usize::from(key.registry)];
        let tag = tags.tags.get(usize::from(key.index));
        tag.map_or(&[], |tag| tags.members(tag, tag.ordered))
    }
}

/// A tag of one registry. Readers hold the key, never the members: what the
/// key leads to is looked up on each read, so nothing is left holding a list
/// that a data pack could replace. Vanilla's tags have consts in
/// [`tags`](crate::tags); [`TagKey::lookup`] is for names that arrive in data
/// or commands. A tag a pack has dropped reads as empty, as does one that only
/// tables not yet in use have.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TagKey {
    pub(crate) registry: u8,
    pub(crate) index: u16,
}

impl TagKey {
    pub(crate) const fn new(registry: u8, index: u16) -> Self {
        Self { registry, index }
    }

    /// Finds a tag by its registry and its name, without the `#`.
    pub fn lookup(registry: &str, name: &str) -> Option<Self> {
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(found) = crate::reload::previewed(registry, name) {
            return found;
        }
        current().lookup(registry, name)
    }

    /// The key a name in baked data stands for, even while a pack has the
    /// tag dropped.
    pub(crate) fn baked(registry: &str, name: &str) -> Option<Self> {
        let mut tables = current().tags.iter().zip(0..);
        let (tags, registry) = tables.find(|(tags, _)| tags.registry == registry)?;
        Some(Self::new(registry, tags.find(name)? as u16))
    }

    /// The name and members of every tag, by registry, for registries that
    /// have any. All of it comes from the tables in use when this is called,
    /// whatever is swapped in meanwhile.
    pub fn registries() -> impl Iterator<
        Item = (
            &'static str,
            impl Iterator<Item = (&'static str, &'static [u16])> + Clone,
        ),
    > + Clone {
        current()
            .tags
            .iter()
            .filter(|tags| tags.tags.iter().any(Tag::present))
            .map(|tags| {
                let present = tags.tags.iter().enumerate();
                let present = present.filter(|(_, tag)| tag.present());
                let each =
                    present.map(|(index, tag)| (tags.name(index), tags.members(tag, tag.ordered)));
                (tags.registry, each)
            })
    }

    /// Empty for a tag that only tables not yet in use have.
    pub fn name(self) -> &'static str {
        let tags = &current().tags[usize::from(self.registry)];
        let index = usize::from(self.index);
        if index < tags.tags.len() {
            tags.name(index)
        } else {
            ""
        }
    }

    /// The indices used by a compiled mod within this build.
    pub fn indices(self) -> (u8, u16) {
        (self.registry, self.index)
    }

    pub fn from_indices(registry: u8, index: u16, expected: &str) -> Option<Self> {
        let tags = current().tags.get(usize::from(registry))?;
        (tags.registry == expected && usize::from(index) < tags.tags.len())
            .then_some(Self::new(registry, index))
    }

    /// The members in vanilla's order: what the client is sent, and what a
    /// pick by index counts through.
    pub fn ids(self) -> &'static [u16] {
        current().ids(self)
    }

    /// Sorted members from one generation for a search spanning several ticks.
    pub fn snapshot<const N: usize>(keys: [Self; N]) -> [&'static [u16]; N] {
        let generation = current();
        keys.map(|key| generation.sorted(key))
    }

    /// Whether the entry with this id is in the tag.
    #[inline]
    pub fn contains(self, id: impl Into<u32>) -> bool {
        let Ok(id) = u16::try_from(id.into()) else {
            return false;
        };
        // Ore targets often match the first member or miss the entire
        // range. Only search the interior when the endpoints leave a gap.
        match current().sorted(self) {
            [] => false,
            [only] => id == *only,
            [first, rest @ .., last] => {
                id == *first
                    || id == *last
                    || (*first < id && id < *last && rest.binary_search(&id).is_ok())
            }
        }
    }
}
