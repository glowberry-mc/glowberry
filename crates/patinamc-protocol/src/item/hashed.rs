pub(super) mod value;

use std::collections::{BTreeMap, BTreeSet};

use bytes::BufMut;
use patinamc_data::ItemId;

use super::{ComponentPatch, ComponentType, ItemStack, read_item, read_len};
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
            let hash = u32::from_be_bytes(r.bytes(4)?.try_into().unwrap());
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
            .map(|(ty, value)| {
                Ok((
                    *ty,
                    value::component_hash(*ty, value).ok_or(UnsupportedComponentHash(*ty))?,
                ))
            })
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
            let actual =
                value::component_hash(*ty, component).ok_or(UnsupportedComponentHash(*ty))?;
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
