//! Chunk NBT as vanilla 26.4 writes it, as a plain data model.
//!
//! The model covers what Glowberry reads: position, status, retrogen, timings,
//! light flag, heightmaps and each section's blocks, biomes and light. Every
//! other key
//! (block entities, scheduled ticks, structures, post-processing, proto chunk
//! data, anything unknown) stays as NBT in `extra` and is written back as it
//! was, so loading and saving a chunk loses nothing.
//!
//! Parsing is strict: a field of the wrong type is an error rather than a
//! default, so damage is never silently turned into an empty chunk.

use glowberry_nbt::{Compound, Tag};

use crate::{Error, Result};

/// One light layer: 4096 nibbles, low nibble first, in section index order.
pub type Nibbles = Box<[u8; 2048]>;

#[derive(Clone, Debug, PartialEq)]
pub struct ChunkData {
    pub data_version: i32,
    pub x: i32,
    pub z: i32,
    /// The lowest section's y.
    pub y: i32,
    /// A `minecraft:chunk_status` id. Only `minecraft:full` chunks are
    /// playable in vanilla; the rest are partway through generation.
    pub status: Box<str>,
    /// Steps vanilla's upgrade left for the chunk to run again. A chunk
    /// carrying one isn't what its status says yet.
    pub retrogen: Option<Retrogen>,
    /// Game time of the last save.
    pub last_update: i64,
    pub inhabited_time: i64,
    /// `isLightOn`: the stored light is complete and correct.
    pub light_on: bool,
    /// By vanilla's names (`WORLD_SURFACE`, `MOTION_BLOCKING`, ...), each
    /// 256 heights packed into longs.
    pub heightmaps: Vec<(Box<str>, Box<[i64]>)>,
    pub sections: Vec<SectionData>,
    pub extra: Compound,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SectionData {
    pub y: i8,
    /// Absent for the light-only sections just above and below the world.
    pub block_states: Option<Paletted<BlockStateEntry>>,
    /// One biome per 4 by 4 by 4 cell, as the noise picked it. Saved while
    /// a chunk generates, from the `noise_biomes` status to `terrain`.
    pub noise_biomes: Option<Paletted<Box<str>>>,
    /// One biome per block.
    pub biomes: Option<Paletted<Box<str>>>,
    pub block_light: Option<Nibbles>,
    pub sky_light: Option<Nibbles>,
    pub extra: Compound,
}

/// A paletted container as stored on disk: always a local palette, values
/// packed into longs without spanning a long boundary.
#[derive(Clone, Debug, PartialEq)]
pub struct Paletted<T> {
    pub palette: Vec<T>,
    /// Absent when the palette has one entry.
    pub data: Option<Box<[i64]>>,
}

impl<T> Paletted<T> {
    /// The width vanilla stores for this palette: none for a single entry,
    /// otherwise enough bits for every entry but at least `min_bits`.
    pub fn bits(&self, min_bits: u8) -> u8 {
        match self.palette.len() {
            0 | 1 => 0,
            len => (usize::BITS - (len - 1).leading_zeros()).max(u32::from(min_bits)) as u8,
        }
    }
}

/// The kinds of paletted container.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    BlockStates,
    /// A biome per block.
    Biomes,
    /// A biome per 4 by 4 by 4 cell.
    NoiseBiomes,
}

impl Kind {
    pub const fn entries(self) -> usize {
        match self {
            Kind::BlockStates | Kind::Biomes => 4096,
            Kind::NoiseBiomes => 64,
        }
    }

    /// Vanilla's narrowest local palette width.
    pub const fn min_bits(self) -> u8 {
        match self {
            Kind::BlockStates => 4,
            Kind::Biomes | Kind::NoiseBiomes => 1,
        }
    }
}

/// A chunk's `retrogen`: what vanilla's upgrade wants run again.
#[derive(Clone, Debug, PartialEq)]
pub enum Retrogen {
    /// Run `statuses_to_rerun` again, then call the chunk `target_status`.
    Rerun {
        target_status: Box<str>,
        statuses_to_rerun: Vec<Box<str>>,
    },
    /// Anything else, kept as it was.
    Unknown(Tag),
}

impl Retrogen {
    fn from_tag(tag: Tag) -> Self {
        let parsed = match &tag {
            Tag::Compound(retrogen) if retrogen.len() == 2 => {
                match (
                    retrogen.get("target_status"),
                    retrogen.get("statuses_to_rerun"),
                ) {
                    (Some(Tag::String(target)), Some(Tag::List(statuses))) => statuses
                        .iter()
                        .map(|status| match status {
                            Tag::String(status) => Some(status.clone()),
                            _ => None,
                        })
                        .collect::<Option<Vec<_>>>()
                        .map(|statuses_to_rerun| Retrogen::Rerun {
                            target_status: target.clone(),
                            statuses_to_rerun,
                        }),
                    _ => None,
                }
            }
            _ => None,
        };
        parsed.unwrap_or(Retrogen::Unknown(tag))
    }

    fn into_tag(self) -> Tag {
        match self {
            Retrogen::Rerun {
                target_status,
                statuses_to_rerun,
            } => {
                let statuses: Vec<Tag> = statuses_to_rerun.into_iter().map(Tag::String).collect();
                Tag::compound(
                    Compound::with_capacity(2)
                        .with("target_status", target_status)
                        .with("statuses_to_rerun", statuses),
                )
            }
            Retrogen::Unknown(tag) => tag,
        }
    }
}

/// Longs needed for `entries` values of `bits` each.
pub const fn packed_len(entries: usize, bits: u8) -> usize {
    entries.div_ceil(64 / bits as usize)
}

/// A block state palette entry. Vanilla writes a default state as its bare
/// block id and any other state as `{id, properties}`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BlockStateEntry {
    pub name: Box<str>,
    /// `None` for the bare id form.
    pub properties: Option<Vec<(Box<str>, Box<str>)>>,
}

impl BlockStateEntry {
    pub fn new(name: impl Into<Box<str>>) -> Self {
        Self {
            name: name.into(),
            properties: None,
        }
    }
}

fn wrong(what: &str) -> Error {
    Error::corrupt(format!("chunk NBT: {what}"))
}

fn take_int(tag: Tag, what: &str) -> Result<i32> {
    match tag {
        Tag::Int(v) => Ok(v),
        _ => Err(wrong(&format!("{what} is not an int"))),
    }
}

fn take_long(tag: Tag, what: &str) -> Result<i64> {
    match tag {
        Tag::Long(v) => Ok(v),
        _ => Err(wrong(&format!("{what} is not a long"))),
    }
}

fn take_string(tag: Tag, what: &str) -> Result<Box<str>> {
    match tag {
        Tag::String(v) => Ok(v),
        _ => Err(wrong(&format!("{what} is not a string"))),
    }
}

fn take_compound(tag: Tag, what: &str) -> Result<Compound> {
    match tag {
        Tag::Compound(v) => Ok(*v),
        _ => Err(wrong(&format!("{what} is not a compound"))),
    }
}

fn take_list(tag: Tag, what: &str) -> Result<Box<[Tag]>> {
    match tag {
        Tag::List(v) => Ok(v),
        _ => Err(wrong(&format!("{what} is not a list"))),
    }
}

fn take_nibbles(tag: Tag, what: &str) -> Result<Nibbles> {
    let Tag::ByteArray(bytes) = tag else {
        return Err(wrong(&format!("{what} is not a byte array")));
    };
    let bytes: Box<[u8]> = bytes.iter().map(|&b| b as u8).collect();
    bytes
        .try_into()
        .map_err(|_| wrong(&format!("{what} is not 2048 bytes")))
}

fn nibbles_tag(nibbles: &[u8; 2048]) -> Tag {
    Tag::ByteArray(nibbles.iter().map(|&b| b as i8).collect())
}

impl ChunkData {
    pub fn from_nbt(root: Compound) -> Result<Self> {
        let (mut data_version, mut x, mut z, mut y, mut status) = (None, None, None, None, None);
        let mut chunk = ChunkData {
            data_version: 0,
            x: 0,
            z: 0,
            y: 0,
            status: "".into(),
            retrogen: None,
            last_update: 0,
            inhabited_time: 0,
            light_on: false,
            heightmaps: Vec::new(),
            sections: Vec::new(),
            extra: Compound::new(),
        };
        for (key, tag) in root {
            match &*key {
                "DataVersion" => data_version = Some(take_int(tag, "DataVersion")?),
                "xPos" => x = Some(take_int(tag, "xPos")?),
                "zPos" => z = Some(take_int(tag, "zPos")?),
                "yPos" => y = Some(take_int(tag, "yPos")?),
                "status" => status = Some(take_string(tag, "status")?),
                "retrogen" => chunk.retrogen = Some(Retrogen::from_tag(tag)),
                "LastUpdate" => chunk.last_update = take_long(tag, "LastUpdate")?,
                "InhabitedTime" => chunk.inhabited_time = take_long(tag, "InhabitedTime")?,
                "isLightOn" => match tag {
                    Tag::Byte(v) => chunk.light_on = v != 0,
                    _ => return Err(wrong("isLightOn is not a byte")),
                },
                "Heightmaps" => {
                    for (name, map) in take_compound(tag, "Heightmaps")? {
                        let Tag::LongArray(longs) = map else {
                            return Err(wrong("a heightmap is not a long array"));
                        };
                        chunk.heightmaps.push((name, longs));
                    }
                }
                "sections" => {
                    for section in take_list(tag, "sections")? {
                        let section = take_compound(section, "a section")?;
                        chunk.sections.push(SectionData::from_nbt(section)?);
                    }
                }
                _ => {
                    chunk.extra.insert(key, tag);
                }
            }
        }
        chunk.data_version = data_version.ok_or_else(|| wrong("DataVersion is missing"))?;
        chunk.x = x.ok_or_else(|| wrong("xPos is missing"))?;
        chunk.z = z.ok_or_else(|| wrong("zPos is missing"))?;
        chunk.y = y.ok_or_else(|| wrong("yPos is missing"))?;
        chunk.status = status
            .filter(|s| !s.is_empty())
            .ok_or_else(|| wrong("status is missing"))?;
        Ok(chunk)
    }

    /// Reads a chunk from uncompressed NBT bytes, as region files hold it.
    /// Vanilla reads chunks with no byte quota and nesting capped at 512.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self> {
        let root = glowberry_nbt::read_disk_compound_slice(
            &mut &bytes[..],
            glowberry_nbt::Limits::unlimited(),
        )?;
        Self::from_nbt(root)
    }

    pub fn into_nbt(self) -> Compound {
        let mut root = Compound::with_capacity(13 + self.extra.len());
        root.insert("DataVersion", self.data_version);
        root.insert("xPos", self.x);
        root.insert("yPos", self.y);
        root.insert("zPos", self.z);
        root.insert("LastUpdate", self.last_update);
        root.insert("InhabitedTime", self.inhabited_time);
        root.insert("status", self.status);
        if let Some(retrogen) = self.retrogen {
            root.insert("retrogen", retrogen.into_tag());
        }
        let sections: Vec<Tag> = self
            .sections
            .into_iter()
            .map(|s| Tag::compound(s.into_nbt()))
            .collect();
        root.insert("sections", sections);
        if self.light_on {
            root.insert("isLightOn", true);
        }
        let heightmaps: Compound = self
            .heightmaps
            .into_iter()
            .map(|(name, longs)| (name, Tag::LongArray(longs)))
            .collect();
        root.insert("Heightmaps", heightmaps);
        for (key, tag) in self.extra {
            root.insert(key, tag);
        }
        root
    }

    pub fn to_bytes(self) -> Result<Vec<u8>> {
        Ok(glowberry_nbt::to_disk_bytes(
            "",
            &Tag::compound(self.into_nbt()),
        )?)
    }
}

impl SectionData {
    fn from_nbt(section: Compound) -> Result<Self> {
        let mut y = None;
        let mut out = SectionData {
            y: 0,
            block_states: None,
            noise_biomes: None,
            biomes: None,
            block_light: None,
            sky_light: None,
            extra: Compound::new(),
        };
        for (key, tag) in section {
            match &*key {
                "Y" => match tag {
                    Tag::Byte(v) => y = Some(v),
                    _ => return Err(wrong("section Y is not a byte")),
                },
                "block_states" => {
                    let container = take_compound(tag, "block_states")?;
                    out.block_states = Some(Paletted::from_nbt(
                        container,
                        Kind::BlockStates,
                        BlockStateEntry::from_tag,
                    )?);
                }
                "noise_biomes" => {
                    let container = take_compound(tag, "noise_biomes")?;
                    out.noise_biomes =
                        Some(Paletted::from_nbt(container, Kind::NoiseBiomes, |tag| {
                            take_string(tag, "a biome")
                        })?);
                }
                "biomes" => {
                    let container = take_compound(tag, "biomes")?;
                    out.biomes = Some(Paletted::from_nbt(container, Kind::Biomes, |tag| {
                        take_string(tag, "a biome")
                    })?);
                }
                "BlockLight" => out.block_light = Some(take_nibbles(tag, "BlockLight")?),
                "SkyLight" => out.sky_light = Some(take_nibbles(tag, "SkyLight")?),
                _ => {
                    out.extra.insert(key, tag);
                }
            }
        }
        out.y = y.ok_or_else(|| wrong("a section has no Y"))?;
        Ok(out)
    }

    fn into_nbt(self) -> Compound {
        let mut section = Compound::with_capacity(6 + self.extra.len());
        if let Some(blocks) = self.block_states {
            section.insert("block_states", blocks.into_nbt(BlockStateEntry::into_tag));
        }
        if let Some(cells) = self.noise_biomes {
            section.insert("noise_biomes", cells.into_nbt(Tag::String));
        }
        if let Some(biomes) = self.biomes {
            section.insert("biomes", biomes.into_nbt(Tag::String));
        }
        if let Some(light) = &self.block_light {
            section.insert("BlockLight", nibbles_tag(light));
        }
        if let Some(light) = &self.sky_light {
            section.insert("SkyLight", nibbles_tag(light));
        }
        section.insert("Y", self.y);
        for (key, tag) in self.extra {
            section.insert(key, tag);
        }
        section
    }
}

impl<T> Paletted<T> {
    fn from_nbt(
        container: Compound,
        kind: Kind,
        mut entry: impl FnMut(Tag) -> Result<T>,
    ) -> Result<Self> {
        let mut palette = None;
        let mut data = None;
        for (key, tag) in container {
            match &*key {
                "palette" => {
                    let tags = take_list(tag, "palette")?;
                    palette = Some(
                        tags.into_vec()
                            .into_iter()
                            .map(&mut entry)
                            .collect::<Result<Vec<_>>>()?,
                    );
                }
                "data" => match tag {
                    Tag::LongArray(longs) => data = Some(longs),
                    _ => return Err(wrong("container data is not a long array")),
                },
                other => return Err(wrong(&format!("unexpected container key {other:?}"))),
            }
        }
        let palette = palette
            .filter(|p| !p.is_empty())
            .ok_or_else(|| wrong("a container has no palette"))?;
        let out = Paletted { palette, data };
        // The same checks vanilla's codec makes; it rejects the chunk too.
        let bits = out.bits(kind.min_bits());
        if bits > 0 {
            match &out.data {
                None => return Err(wrong("a container has no data")),
                Some(longs) if longs.len() != packed_len(kind.entries(), bits) => {
                    return Err(wrong(&format!(
                        "a container has {} longs, expected {} for {bits} bits",
                        longs.len(),
                        packed_len(kind.entries(), bits)
                    )));
                }
                Some(_) => {}
            }
        }
        Ok(out)
    }

    fn into_nbt(self, entry: impl FnMut(T) -> Tag) -> Compound {
        let palette: Vec<Tag> = self.palette.into_iter().map(entry).collect();
        let mut container = Compound::with_capacity(2).with("palette", palette);
        if let Some(data) = self.data {
            container.insert("data", Tag::LongArray(data));
        }
        container
    }
}

impl BlockStateEntry {
    pub fn from_tag(tag: Tag) -> Result<Self> {
        let entry = match tag {
            Tag::String(name) => Self::new(name),
            Tag::Compound(state) => {
                let (mut name, mut properties) = (None, Vec::new());
                for (key, tag) in *state {
                    match &*key {
                        "id" => name = Some(take_string(tag, "a block id")?),
                        "properties" => {
                            for (property, value) in take_compound(tag, "block properties")? {
                                properties
                                    .push((property, take_string(value, "a property value")?));
                            }
                        }
                        other => {
                            return Err(wrong(&format!("unexpected block state key {other:?}")));
                        }
                    }
                }
                Self {
                    name: name.ok_or_else(|| wrong("a block state has no id"))?,
                    properties: Some(properties),
                }
            }
            _ => return Err(wrong("a block state is neither a string nor a compound")),
        };
        Ok(entry)
    }

    pub fn into_tag(self) -> Tag {
        match self.properties {
            None => Tag::String(self.name),
            Some(properties) => {
                let mut state = Compound::with_capacity(2).with("id", self.name);
                if !properties.is_empty() {
                    let properties: Compound = properties
                        .into_iter()
                        .map(|(k, v)| (k, Tag::String(v)))
                        .collect();
                    state.insert("properties", properties);
                }
                Tag::compound(state)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn container(palette: &[&str], longs: usize) -> Tag {
        let palette: Vec<Tag> = palette
            .iter()
            .map(|&name| Tag::String(name.into()))
            .collect();
        let mut container = Compound::new().with("palette", palette);
        if longs > 0 {
            let data: Box<[i64]> = (0..longs as i64).map(|i| i * 0x0101_0101).collect();
            container.insert("data", Tag::LongArray(data));
        }
        Tag::compound(container)
    }

    /// A chunk as vanilla 26.4's upgrade leaves it, plus the block biomes a
    /// finished chunk carries, so every modelled key is present.
    fn upgraded() -> Compound {
        let section = Compound::new()
            .with("Y", -4i8)
            .with(
                "noise_biomes",
                container(&["minecraft:plains", "minecraft:river"], 1),
            )
            .with(
                "biomes",
                container(
                    &["minecraft:plains", "minecraft:river", "minecraft:beach"],
                    128,
                ),
            );
        let retrogen = Compound::new()
            .with("target_status", "minecraft:full")
            .with(
                "statuses_to_rerun",
                vec![Tag::String("minecraft:biomes".into())],
            );
        Compound::new()
            .with("DataVersion", 5136i32)
            .with("xPos", 3i32)
            .with("yPos", -4i32)
            .with("zPos", -7i32)
            .with("LastUpdate", 10i64)
            .with("InhabitedTime", 0i64)
            .with("status", "minecraft:noise_biomes")
            .with("retrogen", Tag::compound(retrogen))
            .with("sections", vec![Tag::compound(section)])
            .with("Heightmaps", Compound::new())
            .with(
                "blending_data",
                Compound::new()
                    .with("min_section", -4i32)
                    .with("max_section", 20i32),
            )
    }

    #[test]
    fn upgraded_chunk_round_trips() {
        let original = upgraded();
        let chunk = ChunkData::from_nbt(original.clone()).unwrap();
        assert_eq!(&*chunk.status, "minecraft:noise_biomes");
        assert_eq!(
            chunk.retrogen,
            Some(Retrogen::Rerun {
                target_status: "minecraft:full".into(),
                statuses_to_rerun: vec!["minecraft:biomes".into()],
            })
        );
        let section = &chunk.sections[0];
        assert_eq!(section.noise_biomes.as_ref().unwrap().bits(1), 1);
        let biomes = section.biomes.as_ref().unwrap();
        // Three biomes take two bits: 4,096 of them fill 128 longs.
        assert_eq!(
            (biomes.bits(1), biomes.data.as_ref().unwrap().len()),
            (2, 128)
        );
        assert!(chunk.extra.get("blending_data").is_some());
        assert!(chunk.into_nbt() == original);
    }

    #[test]
    fn unknown_retrogen_is_kept_as_it_was() {
        let mut original = upgraded();
        let odd = Compound::new()
            .with("target_status", "minecraft:full")
            .with("statuses_to_rerun", vec![Tag::Int(1)]);
        original.insert("retrogen", Tag::compound(odd.clone()));
        let chunk = ChunkData::from_nbt(original.clone()).unwrap();
        assert_eq!(chunk.retrogen, Some(Retrogen::Unknown(Tag::compound(odd))));
        assert!(chunk.into_nbt() == original);
    }

    #[test]
    fn biome_containers_are_checked_by_their_size() {
        // 64 cells at one bit fit one long; 4,096 blocks need 64.
        let mut root = upgraded();
        let Some(Tag::List(sections)) = root.get_mut("sections") else {
            panic!()
        };
        let Tag::Compound(section) = &mut sections[0] else {
            panic!()
        };
        section.insert(
            "biomes",
            container(&["minecraft:plains", "minecraft:river"], 1),
        );
        assert!(ChunkData::from_nbt(root).is_err());
    }
}
