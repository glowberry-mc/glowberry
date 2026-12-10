//! The NBT in the dimension's `entities/r.<x>.<z>.mca` files.

use std::path::{Path, PathBuf};

use glowberry_nbt::{Compound, Limits, Tag};

use crate::{Error, Result};

#[derive(Debug, PartialEq)]
pub struct EntityChunk {
    pub data_version: i32,
    pub position: [i32; 2],
    /// Root entities in file order, with any passengers nested inside.
    pub entities: Vec<Compound>,
    pub extra: Compound,
}

impl EntityChunk {
    pub fn from_bytes(bytes: &[u8]) -> Result<Self> {
        let mut input = bytes;
        let nbt = glowberry_nbt::read_disk_compound_slice(&mut input, Limits::unlimited())?;
        if !input.is_empty() {
            return Err(Error::corrupt("trailing NBT in entity chunk"));
        }
        Self::from_nbt(nbt)
    }

    pub fn from_nbt(mut nbt: Compound) -> Result<Self> {
        let Some(Tag::Int(data_version)) = nbt.remove("DataVersion") else {
            return Err(Error::corrupt("entity chunk has no int DataVersion"));
        };
        let Some(&[x, z]) = nbt.int_array("Position") else {
            return Err(Error::corrupt("entity chunk Position is not two ints"));
        };
        nbt.remove("Position");
        let entities = nbt
            .remove("Entities")
            .and_then(Tag::into_list)
            .ok_or_else(|| Error::corrupt("entity chunk has no Entities list"))?
            .into_iter()
            .map(|tag| {
                tag.into_compound()
                    .ok_or_else(|| Error::corrupt("entity chunk contains a non-compound entity"))
            })
            .collect::<Result<_>>()?;
        Ok(Self {
            data_version,
            position: [x, z],
            entities,
            extra: nbt,
        })
    }

    pub fn to_bytes(self) -> Result<Vec<u8>> {
        Ok(glowberry_nbt::to_disk_bytes(
            "",
            &Tag::compound(self.into_nbt()),
        )?)
    }

    pub fn into_nbt(self) -> Compound {
        self.extra
            .with("DataVersion", self.data_version)
            .with("Position", self.position.to_vec())
            .with(
                "Entities",
                Tag::list(
                    self.entities
                        .into_iter()
                        .map(Tag::compound)
                        .collect::<Vec<_>>(),
                ),
            )
    }
}

pub fn overworld_folder(world: &Path) -> PathBuf {
    world.join("dimensions/minecraft/overworld/entities")
}
