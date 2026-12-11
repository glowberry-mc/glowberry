use std::collections::{BTreeMap, BTreeSet};

use bytes::BufMut;
use glowberry_data::ItemId;

use super::{
    ComponentPatch, ComponentType, ItemStack,
    persistent::{Persistent, component_value},
    read_item, read_len,
};
use crate::nbt::{Compound, Tag};
use crate::{DecodeError, Reader, WriteExt};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HashedPatchMap {
    pub added: BTreeMap<ComponentType, u32>,
    pub removed: BTreeSet<ComponentType>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("cannot hash item component {0:?}")]
pub struct UnsupportedComponentHash(pub ComponentType);

impl HashedPatchMap {
    pub fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        let count = read_len(r, 256)?;
        let mut added = BTreeMap::new();
        for _ in 0..count {
            let ty = ComponentType::read(r)?;
            let hash = u32::from_be_bytes(r.array()?);
            added.insert(ty, hash);
        }
        let count = read_len(r, 256)?;
        let mut removed = BTreeSet::new();
        for _ in 0..count {
            removed.insert(ComponentType::read(r)?);
        }
        Ok(Self { added, removed })
    }

    pub fn encode(&self, out: &mut impl BufMut) {
        out.put_varint(self.added.len() as i32);
        for (ty, hash) in &self.added {
            ty.write(out);
            out.put_u32(*hash);
        }
        out.put_varint(self.removed.len() as i32);
        for ty in &self.removed {
            ty.write(out);
        }
    }

    pub fn from_patch(patch: Option<&ComponentPatch>) -> Result<Self, UnsupportedComponentHash> {
        let Some(patch) = patch else {
            return Ok(Self::default());
        };
        let added = patch
            .added()
            .iter()
            .map(|(ty, value)| Ok((*ty, component_hash(*ty, value)?)))
            .collect::<Result<_, _>>()?;
        Ok(Self {
            added,
            removed: patch.removed().iter().copied().collect(),
        })
    }
    pub fn matches(
        &self,
        patch: Option<&ComponentPatch>,
    ) -> Result<bool, UnsupportedComponentHash> {
        let Some(patch) = patch else {
            return Ok(self.added.is_empty() && self.removed.is_empty());
        };
        if self.added.len() != patch.added().len()
            || self.removed.len() != patch.removed().len()
            || !patch.removed().iter().all(|ty| self.removed.contains(ty))
        {
            return Ok(false);
        }
        for (ty, component) in patch.added() {
            let Some(&expected) = self.added.get(ty) else {
                return Ok(false);
            };
            let actual = component_hash(*ty, component)?;
            if actual != expected {
                return Ok(false);
            }
        }
        Ok(true)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HashedStack {
    Empty,
    Item {
        item: ItemId,
        count: i32,
        patch: HashedPatchMap,
    },
}

impl HashedStack {
    pub fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        if !r.bool()? {
            return Ok(Self::Empty);
        }
        Ok(Self::Item {
            item: read_item(r)?,
            count: r.varint()?,
            patch: HashedPatchMap::decode(r)?,
        })
    }

    pub fn encode(&self, out: &mut impl BufMut) {
        match self {
            Self::Empty => out.put_bool(false),
            Self::Item { item, count, patch } => {
                out.put_bool(true);
                out.put_varint(i32::from(item.0));
                out.put_varint(*count);
                patch.encode(out);
            }
        }
    }

    pub fn from_stack(stack: &ItemStack) -> Result<Self, UnsupportedComponentHash> {
        if stack.is_empty() {
            return Ok(Self::Empty);
        }
        Ok(Self::Item {
            item: stack.item(),
            count: stack.count(),
            patch: HashedPatchMap::from_patch(stack.patch().map(AsRef::as_ref))?,
        })
    }

    pub fn matches(&self, stack: &ItemStack) -> Result<bool, UnsupportedComponentHash> {
        match self {
            Self::Empty => Ok(stack.is_empty()),
            Self::Item { item, count, patch } => {
                if stack.is_empty() || stack.item() != *item || stack.count() != *count {
                    return Ok(false);
                }
                patch.matches(stack.patch().map(AsRef::as_ref))
            }
        }
    }
}

pub(super) fn component_hash(
    ty: ComponentType,
    component: &super::Component,
) -> Result<u32, UnsupportedComponentHash> {
    component_value(ty, component)
        .map(|value| hash(&value))
        .ok_or(UnsupportedComponentHash(ty))
}

/// Hashes component values with CRC32C. Each value carries a type tag,
/// and the map hash sorts entries.
fn hash(value: &Persistent) -> u32 {
    match value {
        Persistent::Bool(value) => scalar(13, &[u8::from(*value)]),
        Persistent::Byte(value) => scalar(6, &value.to_le_bytes()),
        Persistent::Int(value) => scalar(8, &value.to_le_bytes()),
        Persistent::Long(value) => scalar(9, &value.to_le_bytes()),
        Persistent::Float(value) => scalar(10, &value.to_bits().to_le_bytes()),
        Persistent::Double(value) => scalar(11, &value.to_bits().to_le_bytes()),
        Persistent::String(value) => string(value),
        Persistent::List(values) => list(values.iter().map(hash)),
        Persistent::Map(entries) => map(entries
            .iter()
            .filter(|(_, value)| !matches!(value, Persistent::Kept(_)))
            .map(|(key, value)| (hash(key), hash(value)))),
        Persistent::IntArray(values) => {
            delimited(16, values.iter().map(|value| value.to_le_bytes()))
        }
        Persistent::Nbt(tag) | Persistent::Kept(tag) => nbt_hash(tag),
    }
}

// NBT bytes use a different hash tag from booleans.
fn nbt_hash(tag: &Tag) -> u32 {
    match tag {
        Tag::Byte(value) => scalar(6, &value.to_le_bytes()),
        Tag::Short(value) => scalar(7, &value.to_le_bytes()),
        Tag::Int(value) => scalar(8, &value.to_le_bytes()),
        Tag::Long(value) => scalar(9, &value.to_le_bytes()),
        Tag::Float(value) => scalar(10, &value.to_bits().to_le_bytes()),
        Tag::Double(value) => scalar(11, &value.to_bits().to_le_bytes()),
        Tag::String(value) => string(value),
        Tag::List(values) => list(values.iter().map(nbt_hash)),
        Tag::Compound(fields) => nbt_map(fields),
        Tag::ByteArray(values) => delimited(14, values.iter().map(|value| value.to_le_bytes())),
        Tag::IntArray(values) => delimited(16, values.iter().map(|value| value.to_le_bytes())),
        Tag::LongArray(values) => delimited(18, values.iter().map(|value| value.to_le_bytes())),
    }
}

fn nbt_map(compound: &Compound) -> u32 {
    map(compound
        .iter()
        .map(|(key, value)| (string(key), nbt_hash(value))))
}

fn map(entries: impl IntoIterator<Item = (u32, u32)>) -> u32 {
    let mut entries: Vec<_> = entries.into_iter().collect();
    entries.sort_unstable();
    delimited(
        2,
        entries
            .into_iter()
            .flat_map(|(key, value)| [key.to_le_bytes(), value.to_le_bytes()]),
    )
}

fn list(entries: impl IntoIterator<Item = u32>) -> u32 {
    delimited(4, entries.into_iter().map(u32::to_le_bytes))
}

fn string(value: &str) -> u32 {
    let mut crc = Crc32c::new(12);
    crc.write(&(value.encode_utf16().count() as u32).to_le_bytes());
    for unit in value.encode_utf16() {
        crc.write(&unit.to_le_bytes());
    }
    crc.finish()
}

fn scalar(kind: u8, value: &[u8]) -> u32 {
    let mut crc = Crc32c::new(kind);
    crc.write(value);
    crc.finish()
}

fn delimited<const N: usize>(kind: u8, values: impl IntoIterator<Item = [u8; N]>) -> u32 {
    let mut crc = Crc32c::new(kind);
    for value in values {
        crc.write(&value);
    }
    crc.write(&[kind + 1]);
    crc.finish()
}

struct Crc32c(u32);

impl Crc32c {
    fn new(kind: u8) -> Self {
        let mut crc = Self(!0);
        crc.write(&[kind]);
        crc
    }

    fn write(&mut self, input: &[u8]) {
        const TABLE: [u32; 256] = {
            let mut table = [0; 256];
            let mut i = 0;
            while i < 256 {
                let mut value = i as u32;
                let mut bit = 0;
                while bit < 8 {
                    value = (value >> 1) ^ (0x82f6_3b78 * (value & 1));
                    bit += 1;
                }
                table[i] = value;
                i += 1;
            }
            table
        };
        for byte in input {
            self.0 = TABLE[usize::from(*byte ^ self.0 as u8)] ^ (self.0 >> 8);
        }
    }

    fn finish(self) -> u32 {
        !self.0
    }
}
