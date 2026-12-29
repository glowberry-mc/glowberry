//! Item stacks carry a patch relative to the item type's default components.

mod component;
mod dispense;
mod hashed;
mod persistent;
mod public;
mod saved;
pub(crate) use saved::profile;
pub use saved::readable_patterns;
#[cfg(test)]
mod tests;

use std::{
    collections::HashMap,
    hash::{BuildHasher, RandomState},
    sync::{Arc, Mutex, Weak},
};

use bytes::BufMut;
use glowberry_data::{ItemId, StaticRegistry, SyncedRegistry};

use crate::{
    DecodeError, Reader, WriteExt,
    nbt::{Compound, Tag},
};

use component::same_entries;
pub use component::{
    BlockStateProperty, Component, ComponentValue, CompoundData, Enchantment, EntityData,
};
pub use hashed::{HashedPatchMap, HashedStack, UnsupportedComponentHash};
pub use public::public_data;

pub fn dye_id(colour: &str) -> Option<i32> {
    persistent::DYE_COLOURS
        .iter()
        .position(|&name| name == colour)
        .map(|id| id as i32)
}

pub fn dye_name(id: u8) -> Option<&'static str> {
    persistent::DYE_COLOURS.get(usize::from(id)).copied()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StackCodec {
    /// The usual clientbound format, with inline component payloads.
    Trusted,
    /// Creative slot packets delimit each added component's payload.
    Untrusted,
}

#[derive(Clone, Debug)]
pub struct ItemStack {
    patch: Option<Arc<ComponentPatch>>,
    count: i32,
    item: ItemId,
}

/// Same item, same count, same components. Empty stacks are all alike.
impl PartialEq for ItemStack {
    fn eq(&self, other: &Self) -> bool {
        self.count == other.count && self.same_kind(other)
    }
}

impl Default for ItemStack {
    fn default() -> Self {
        Self::EMPTY
    }
}

impl ItemStack {
    pub const EMPTY: Self = Self {
        patch: None,
        count: 0,
        item: ItemId(0),
    };

    pub fn new(item: ItemId, count: i32, patch: Option<Arc<ComponentPatch>>) -> Self {
        if item.0 == 0 || count <= 0 {
            Self::EMPTY
        } else {
            Self { patch, count, item }
        }
    }

    pub fn item(&self) -> ItemId {
        self.item
    }

    pub fn count(&self) -> i32 {
        self.count
    }

    pub fn is_empty(&self) -> bool {
        self.count <= 0 || self.item.0 == 0
    }

    pub fn patch(&self) -> Option<&Arc<ComponentPatch>> {
        self.patch.as_ref()
    }

    /// Same item and components, whatever the count. Empty stacks are all
    /// alike.
    pub fn same_kind(&self, other: &Self) -> bool {
        if self.is_empty() || other.is_empty() {
            return self.is_empty() && other.is_empty();
        }
        self.item == other.item
            && match (&self.patch, &other.patch) {
                (None, None) => true,
                // Interning mostly settles it. Two orders of the same
                // components are two patches, though.
                (Some(a), Some(b)) => Arc::ptr_eq(a, b) || a == b,
                _ => false,
            }
    }

    /// The same stack with `count` items.
    pub fn with_count(&self, count: i32) -> Self {
        Self::new(self.item, count, self.patch.clone())
    }

    /// The same stack with one component set, or with the patch's entry for
    /// it dropped (`None`) so the item's default applies again.
    pub fn with_component(&self, kind: ComponentType, value: Option<Component>) -> Self {
        // The existing patch is already checked. Re-reading all its values
        // would decode a book's entire custom data just to change its pages.
        let Ok(mut value) = value.map(|v| kind.check(&v)).transpose() else {
            return self.clone();
        };
        let mut added = Vec::new();
        let mut removed = Vec::new();
        let mut kept = Compound::new();
        if let Some(patch) = &self.patch {
            // Keep the position of a replacement. An unchanged value must
            // intern to the same patch even when it isn't the last entry.
            for (ty, old) in &patch.added {
                if *ty != kind {
                    added.push((*ty, old.clone()));
                } else if let Some(new) = value.take() {
                    added.push((kind, new));
                }
            }
            removed.extend(patch.removed.iter().copied().filter(|ty| *ty != kind));
            kept = patch.kept.clone();
            if !kept.is_empty() {
                kind.forget(&mut kept);
            }
        }
        if let Some(value) = value {
            added.push((kind, value));
        }
        let patch = ComponentPatch {
            block_predicates: None,
            added: added.into(),
            removed: removed.into(),
            kept,
        };
        match patch.intern() {
            Ok(patch) => Self::new(self.item, self.count, patch),
            Err(_) => self.clone(),
        }
    }

    /// The value of an integer component: the patch's, else the item's default.
    pub fn integer_component(&self, name: &str, default: Option<i32>) -> Option<i32> {
        let kind = ComponentType::from_name(name)?;
        match self.patch.as_ref().and_then(|patch| patch.get(kind)) {
            Some(Some(Component::Integer(value))) => Some(*value),
            Some(_) => None,
            None => default,
        }
    }

    /// Whether the stack has the component, by patch or by default.
    pub fn has_unit_component(&self, name: &str) -> bool {
        let Some(kind) = ComponentType::from_name(name) else {
            return false;
        };
        matches!(self.patch.as_ref().and_then(|p| p.get(kind)), Some(Some(_)))
    }

    pub fn max_stack_size(&self) -> u8 {
        let ty = ComponentType::from_name("minecraft:max_stack_size").unwrap();
        match self.patch.as_ref().and_then(|patch| patch.get(ty)) {
            Some(Some(Component::Integer(size))) => u8::try_from(*size).unwrap_or(1),
            Some(None) => 1,
            _ => self.item.max_stack_size(),
        }
    }

    pub fn decode_optional(r: &mut Reader<'_>, codec: StackCodec) -> Result<Self, DecodeError> {
        let count = r.varint()?;
        if count <= 0 {
            return Ok(Self::EMPTY);
        }
        check_count(count, codec)?;
        let item = read_item(r)?;
        let patch = ComponentPatch::read(r, codec, &mut ReadContext::new(codec), 0)?;
        Ok(Self::new(item, count, patch))
    }

    pub fn decode(r: &mut Reader<'_>, codec: StackCodec) -> Result<Self, DecodeError> {
        let stack = Self::decode_optional(r, codec)?;
        if stack.is_empty() {
            return Err(DecodeError::Invalid("empty item stack"));
        }
        Ok(stack)
    }

    pub fn encode_optional(&self, out: &mut impl BufMut, codec: StackCodec) {
        if self.is_empty() {
            out.put_varint(0);
        } else {
            out.put_varint(self.count);
            out.put_varint(i32::from(self.item.0));
            ComponentPatch::encode(self.patch.as_deref(), out, codec);
        }
    }

    pub fn encode(&self, out: &mut impl BufMut, codec: StackCodec) -> Result<(), DecodeError> {
        if self.is_empty() {
            return Err(DecodeError::Invalid("empty item stack"));
        }
        self.encode_optional(out, codec);
        Ok(())
    }

    // A template stack sends the item before the count, then an inline patch,
    // even when nested inside a length-delimited component of an untrusted stack.
    fn read_template(
        r: &mut Reader<'_>,
        context: &mut ReadContext,
        depth: usize,
    ) -> Result<Self, DecodeError> {
        let item = read_item(r)?;
        let count = r.varint()?;
        if item.0 == 0 || count == 0 {
            return Err(DecodeError::Invalid("empty item stack template"));
        }
        check_count(count, context.codec)?;
        let patch = ComponentPatch::read(r, StackCodec::Trusted, context, depth)?;
        Ok(Self { item, count, patch })
    }

    pub(crate) fn write_template(&self, out: &mut impl BufMut) {
        out.put_varint(i32::from(self.item.0));
        out.put_varint(self.count);
        ComponentPatch::encode(self.patch.as_deref(), out, StackCodec::Trusted);
    }
}

fn check_count(count: i32, codec: StackCodec) -> Result<(), DecodeError> {
    if codec == StackCodec::Untrusted && !(1..=99).contains(&count) {
        return Err(DecodeError::Invalid("item count outside the range 1..=99"));
    }
    Ok(())
}

fn read_item(r: &mut Reader<'_>) -> Result<ItemId, DecodeError> {
    Ok(ItemId(read_registry_id(r, "minecraft:item")? as u16))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ComponentType(u16);

impl ComponentType {
    /// Components that can appear in a saved item or a command.
    pub fn persistent_names() -> impl Iterator<Item = &'static str> {
        registry_entries("minecraft:data_component_type")
            .unwrap()
            .iter()
            .copied()
            .filter(|name| !persistent::transient(name))
    }

    pub fn from_name(name: &str) -> Option<Self> {
        let registry = StaticRegistry::get("minecraft:data_component_type")?;
        Some(Self(registry.id_of(name)? as u16))
    }

    pub fn name(self) -> &'static str {
        registry_entries("minecraft:data_component_type").unwrap()[usize::from(self.0)]
    }

    /// Takes this component out of saved components, set or removed, with or
    /// without vanilla's namespace.
    pub fn forget(self, components: &mut Compound) {
        let name = self.name();
        for name in [name, name.trim_start_matches("minecraft:")] {
            components.remove(name);
            components.remove(&format!("!{name}"));
        }
    }

    fn read(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Ok(Self(
            read_registry_id(r, "minecraft:data_component_type")? as u16
        ))
    }

    fn write(self, out: &mut impl BufMut) {
        out.put_varint(i32::from(self.0));
    }

    /// Checks a value against this type by reading it back the way a
    /// client's creative slot would be read, returning what was read.
    fn check(self, value: &Component) -> Result<Component, DecodeError> {
        let mut bytes = Vec::new();
        value.write(&mut bytes)?;
        let mut reader = Reader::new(&bytes);
        let mut context = ReadContext::new(StackCodec::Untrusted);
        let decoded = self.read_value(&mut reader, &mut context, 0)?;
        if reader.remaining() != 0
            || std::mem::discriminant(value) != std::mem::discriminant(&decoded)
        {
            return Err(DecodeError::Invalid("item component does not match type"));
        }
        // A template's saved-only components have no wire representation.
        // Keep the validated templates when a container or bundle is edited or loaded.
        if matches!(value, Component::Container(_)) {
            return Ok(value.clone());
        }
        if self.name() == "minecraft:bundle_contents"
            && let Component::Other(ComponentValue::List(items)) = value
            && items
                .iter()
                .all(|item| matches!(item, ComponentValue::Stack(_)))
        {
            return Ok(value.clone());
        }
        Ok(decoded)
    }
}

#[derive(Debug)]
pub struct ComponentPatch {
    added: Box<[(ComponentType, Component)]>,
    removed: Box<[ComponentType]>,
    /// Saved components Glowberry can't turn into protocol values, under their
    /// saved keys. They are written back as they were read; clients never
    /// see them.
    kept: Compound,
    /// Shared by every stack with this patch. Only adventure items need storage.
    block_predicates: Option<Box<Compound>>,
}

/// The order the components came in means nothing.
impl PartialEq for ComponentPatch {
    fn eq(&self, other: &Self) -> bool {
        same_entries(&self.removed, &other.removed)
            && same_entries(&self.added, &other.added)
            && self.kept == other.kept
    }
}

impl ComponentPatch {
    /// Builds a patch from protocol values, checking each value against its
    /// component type. Supplying a component twice is an error.
    pub fn from_changes(
        changes: impl IntoIterator<Item = (ComponentType, Option<Component>)>,
    ) -> Result<Option<Arc<Self>>, DecodeError> {
        Self::from_changes_keeping(changes, Compound::new())
    }

    /// As `from_changes`, carrying saved components that have no protocol
    /// value.
    fn from_changes_keeping(
        changes: impl IntoIterator<Item = (ComponentType, Option<Component>)>,
        kept: Compound,
    ) -> Result<Option<Arc<Self>>, DecodeError> {
        let mut added = Vec::new();
        let mut removed = Vec::new();
        for (ty, value) in changes {
            if removed.contains(&ty) || added.iter().any(|(kind, _)| *kind == ty) {
                return Err(DecodeError::Invalid("duplicate item component"));
            }
            if let Some(value) = value {
                added.push((ty, ty.check(&value)?));
            } else {
                removed.push(ty);
            }
        }
        Self {
            block_predicates: None,
            added: added.into(),
            removed: removed.into(),
            kept,
        }
        .intern()
    }

    pub fn added(&self) -> &[(ComponentType, Component)] {
        &self.added
    }

    pub fn removed(&self) -> &[ComponentType] {
        &self.removed
    }

    pub fn kept(&self) -> &Compound {
        &self.kept
    }

    /// Outer None means the item prototype supplies the value. Inner None
    /// means this patch explicitly removes it.
    pub fn get(&self, kind: ComponentType) -> Option<Option<&Component>> {
        if self.removed.contains(&kind) {
            return Some(None);
        }
        self.added
            .iter()
            .find(|(ty, _)| *ty == kind)
            .map(|(_, value)| Some(value))
    }

    pub fn decode(r: &mut Reader<'_>, codec: StackCodec) -> Result<Option<Arc<Self>>, DecodeError> {
        Self::read(r, codec, &mut ReadContext::new(codec), 0)
    }

    fn read(
        r: &mut Reader<'_>,
        codec: StackCodec,
        context: &mut ReadContext,
        depth: usize,
    ) -> Result<Option<Arc<Self>>, DecodeError> {
        context.check_depth(depth)?;
        let types = registry_entries("minecraft:data_component_type")
            .unwrap()
            .len();
        let adds = read_len(r, types)?;
        let removes = read_len(r, types - adds)?;
        if adds + removes == 0 {
            return Ok(None);
        }
        if adds + removes > r.remaining() {
            return Err(DecodeError::UnexpectedEnd);
        }

        let mut added = Vec::new();
        let mut removed = Vec::new();
        for _ in 0..adds {
            let kind = ComponentType::read(r)?;
            let value = if codec == StackCodec::Untrusted {
                let len = read_len(r, r.remaining())?;
                let mut payload = Reader::new(r.bytes(len)?);
                let value = kind.read_value(&mut payload, context, depth + 1)?;
                if payload.remaining() != 0 {
                    return Err(DecodeError::Invalid("trailing bytes in item component"));
                }
                value
            } else {
                kind.read_value(r, context, depth + 1)?
            };
            if added.iter().any(|(ty, _)| *ty == kind) {
                return Err(DecodeError::Invalid("duplicate item component"));
            }
            added.push((kind, value));
        }
        for _ in 0..removes {
            let kind = ComponentType::read(r)?;
            if removed.contains(&kind) || added.iter().any(|(ty, _)| *ty == kind) {
                return Err(DecodeError::Invalid("duplicate item component"));
            }
            removed.push(kind);
        }

        Self {
            block_predicates: None,
            added: added.into(),
            removed: removed.into(),
            kept: Compound::new(),
        }
        .intern()
    }

    pub fn encode(patch: Option<&Self>, out: &mut impl BufMut, codec: StackCodec) {
        Self::try_encode(patch, out, codec).expect("validated item component patch");
    }

    /// Writes the added components as an exact match list, the form a
    /// merchant's item cost takes on the wire.
    pub fn encode_exact(patch: Option<&Self>, out: &mut impl BufMut) {
        let added = patch.map_or(&[][..], |patch| &patch.added);
        out.put_varint(added.len() as i32);
        for (kind, value) in added {
            kind.write(out);
            value.write(out).expect("validated item component patch");
        }
    }

    fn try_encode(
        patch: Option<&Self>,
        out: &mut impl BufMut,
        codec: StackCodec,
    ) -> Result<(), DecodeError> {
        let Some(patch) = patch else {
            out.put_slice(&[0, 0]);
            return Ok(());
        };
        out.put_varint(patch.added.len() as i32);
        out.put_varint(patch.removed.len() as i32);
        let mut payload = Vec::new();
        for (kind, value) in &patch.added {
            kind.write(out);
            if codec == StackCodec::Untrusted {
                payload.clear();
                value.write(&mut payload)?;
                out.put_varint(payload.len() as i32);
                out.put_slice(&payload);
            } else {
                value.write(out)?;
            }
        }
        for kind in &patch.removed {
            kind.write(out);
        }
        Ok(())
    }

    fn intern(mut self) -> Result<Option<Arc<Self>>, DecodeError> {
        if self.added.is_empty() && self.removed.is_empty() && self.kept.is_empty() {
            return Ok(None);
        }
        struct Pool {
            hash: RandomState,
            buckets: HashMap<u64, Vec<Weak<ComponentPatch>>>,
            until_cleanup: usize,
        }
        static POOL: Mutex<Option<Pool>> = Mutex::new(None);

        let bytes = self.intern_key()?;
        self.cache_block_predicates();
        let mut guard = POOL.lock().unwrap();
        let pool = guard.get_or_insert_with(|| Pool {
            hash: RandomState::new(),
            buckets: HashMap::new(),
            until_cleanup: 64,
        });
        if pool.until_cleanup == 0 {
            pool.buckets.retain(|_, bucket| {
                bucket.retain(|patch| patch.strong_count() != 0);
                !bucket.is_empty()
            });
            pool.buckets.shrink_to_fit();
            pool.until_cleanup = pool.buckets.len().max(64);
        }
        pool.until_cleanup -= 1;

        let bucket = pool.buckets.entry(pool.hash.hash_one(&bytes)).or_default();
        let mut candidates = bucket.iter().filter_map(Weak::upgrade);
        if let Some(candidate) =
            candidates.find(|candidate| candidate.intern_key().is_ok_and(|key| key == bytes))
        {
            return Ok(Some(candidate));
        }
        let patch = Arc::new(self);
        bucket.push(Arc::downgrade(&patch));
        Ok(Some(patch))
    }
}

impl ComponentPatch {
    /// Bytes that identify the patch. They include ordering, so round trips
    /// preserve vanilla's bytes.
    fn intern_key(&self) -> Result<Vec<u8>, DecodeError> {
        let mut bytes = Vec::new();
        Self::try_encode(Some(self), &mut bytes, StackCodec::Trusted)?;
        if !self.kept.is_empty() {
            Tag::compound(self.kept.clone()).write_network(&mut bytes);
        }
        // Equal previews can contain different saved-only values. Nested
        // patches are already interned, so their identity distinguishes them
        // without serialising the contents a second time.
        let mut include = |stack: &ItemStack| {
            bytes.put_u64(stack.patch().map_or(0, |patch| Arc::as_ptr(patch) as u64));
        };
        for (kind, component) in &self.added {
            if let Component::Container(slots) = component {
                for stack in slots.iter().flatten() {
                    include(stack);
                }
            } else if let Component::Other(ComponentValue::List(items)) = component
                && kind.name() == "minecraft:bundle_contents"
            {
                for item in items {
                    if let ComponentValue::Stack(stack) = item {
                        include(stack);
                    }
                }
            }
        }
        Ok(bytes)
    }
}

fn registry_entries(registry: &str) -> Option<&'static [&'static str]> {
    SyncedRegistry::get(registry)
        .map(|r| r.entries)
        .or_else(|| StaticRegistry::get(registry).map(|r| r.entries))
}

fn read_registry_id(r: &mut Reader<'_>, registry: &str) -> Result<i32, DecodeError> {
    let id = r.varint()?;
    check_registry_id(id, registry)?;
    Ok(id)
}

fn check_registry_id(id: i32, registry: &str) -> Result<(), DecodeError> {
    if registry_entries(registry).is_some_and(|entries| (id as usize) < entries.len()) {
        Ok(())
    } else {
        Err(DecodeError::Invalid("unknown item component registry id"))
    }
}

pub(crate) fn read_len(r: &mut Reader<'_>, max: usize) -> Result<usize, DecodeError> {
    let count = r.varint()? as usize;
    if count > max {
        return Err(DecodeError::Invalid("invalid item collection length"));
    }
    Ok(count)
}

struct ReadContext {
    codec: StackCodec,
    values_left: usize,
    nbt_left: u64,
}

impl ReadContext {
    fn new(codec: StackCodec) -> Self {
        Self {
            codec,
            values_left: 262_144,
            // Each untrusted NBT value gets the vanilla quota. Bound their
            // combined heap cost as well because a stack can nest many tags.
            nbt_left: crate::frame::MAX_UNCOMPRESSED_LEN as u64,
        }
    }

    fn check_depth(&self, depth: usize) -> Result<(), DecodeError> {
        if depth > 64 {
            return Err(DecodeError::Invalid(
                "item components are nested too deeply",
            ));
        }
        Ok(())
    }

    fn read_value(&mut self, depth: usize) -> Result<(), DecodeError> {
        self.check_depth(depth)?;
        self.values_left = self
            .values_left
            .checked_sub(1)
            .ok_or(DecodeError::Invalid("too many item component values"))?;
        Ok(())
    }
}
