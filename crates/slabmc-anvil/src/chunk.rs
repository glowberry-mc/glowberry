//!
//! The model covers what SlabMC reads: position, status, timings, light flag,
//! heightmaps and each section's blocks, biomes and light. Every other key
//! (block entities, scheduled ticks, structures, post-processing, proto chunk
//! data, anything unknown) stays as NBT in `extra` and is written back as it
//! was, so loading and saving a chunk loses nothing.
//!
//! Parsing is strict: a field of the wrong type is an error rather than a
//! default, so damage is never silently turned into an empty chunk.

use slabmc_nbt::{Compound, Tag};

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

/// The two kinds of paletted container.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    BlockStates,
    Biomes,
}

impl Kind {
    pub const fn entries(self) -> usize {
        match self {
            Kind::BlockStates => 4096,
            Kind::Biomes => 64,
        }
    }

    /// Vanilla's narrowest local palette width.
    pub const fn min_bits(self) -> u8 {
        match self {
            Kind::BlockStates => 4,
            Kind::Biomes => 1,
        }
    }
}

/// Longs needed for `entries` values of `bits` each.
pub const fn packed_len(entries: usize, bits: u8) -> usize {
    entries.div_ceil(64 / bits as usize)
}

/// A block state palette entry. 26.3 writes a default state as its bare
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
    // 26.4: Read and write lowercase status, retrogen and both biome palettes.
    pub fn from_nbt(root: Compound) -> Result<Self> {
        let (mut data_version, mut x, mut z, mut y, mut status) = (None, None, None, None, None);
        let mut chunk = ChunkData {
            data_version: 0,
            x: 0,
            z: 0,
            y: 0,
            status: "".into(),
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
                "Status" => status = Some(take_string(tag, "Status")?),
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
            .ok_or_else(|| wrong("Status is missing"))?;
        Ok(chunk)
    }

    /// Reads a chunk from uncompressed NBT bytes, as region files hold it.
    /// Vanilla reads chunks with no byte quota and nesting capped at 512.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self> {
        let root =
            slabmc_nbt::read_disk_compound_slice(&mut &bytes[..], slabmc_nbt::Limits::unlimited())?;
        Self::from_nbt(root)
    }

    pub fn into_nbt(self) -> Compound {
        let mut root = Compound::with_capacity(12 + self.extra.len());
        root.insert("DataVersion", self.data_version);
        root.insert("xPos", self.x);
        root.insert("yPos", self.y);
        root.insert("zPos", self.z);
        root.insert("LastUpdate", self.last_update);
        root.insert("InhabitedTime", self.inhabited_time);
        root.insert("Status", self.status);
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
        Ok(slabmc_nbt::to_disk_bytes(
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
        let mut section = Compound::with_capacity(5 + self.extra.len());
        if let Some(blocks) = self.block_states {
            section.insert("block_states", blocks.into_nbt(BlockStateEntry::into_tag));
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
