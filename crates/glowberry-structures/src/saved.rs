//! Structures players save, as the files in a world's `generated` folder
//! hold them.
//!
//! The layout and what a damaged file comes to were read off
//! `tools/admin-probe/structure_blocks.py`:
//!
//! - Blocks go down in the file's order, wherever its `size` says it ends.
//! - A state the palette doesn't have is air, and a missing number is zero.
//! - `palettes` wins over `palette`.
//! - An entity without `nbt` is left out.
//!
//! A file can come from anywhere, so reading one is bounded by the limits
//! below, and the blocks are never held as NBT.

use std::io::{self, BufWriter, Read, Write};

use flate2::{Compression, read::GzDecoder, write::GzEncoder};
use glowberry_data::{BlockId, BlockState, block};
use glowberry_features::random::FeatureRandom;
use glowberry_nbt::{Compound, Limits, Tag, read_disk_compound_slice, to_disk_bytes};
use glowberry_terrain::random::{Legacy, Rng, hash};

use crate::{
    World,
    start::Bounds,
    template::{Laying, Record, Resident, lay},
};

/// Blocks one structure can hold. The editor's largest box has 110,592.
pub const MAX_BLOCKS: usize = 1 << 20;
/// Entities one can hold, and the bytes of data between them. Vanilla has no
/// limit, but they all arrive in one tick, and in one spot each of them pushes
/// all the others.
const MAX_ENTITIES: usize = 1 << 12;
const MAX_ENTITY_DATA: usize = 8 << 20;
/// States one palette can hold, so that no place in it is [`NO_STATE`].
const MAX_PALETTE: usize = NO_STATE as usize;
/// States a file's palettes can hold between them, and how many palettes it
/// can choose among.
const MAX_STATES: usize = 1 << 18;
const MAX_PALETTES: usize = 1 << 10;
/// Uncompressed bytes a file can come to.
const MAX_BYTES: u64 = 64 << 20;
/// How far from the first block another can be along each axis.
const REACH: i32 = 512;
/// What one block or entity may hold.
const LIMITS: Limits = Limits::new(16 << 20, Limits::DEFAULT_MAX_DEPTH);

/// The place of a state that no palette has.
const NO_STATE: u16 = u16::MAX;

const END: u8 = 0;
const INT: u8 = 3;
const DOUBLE: u8 = 6;
const STRING: u8 = 8;
const LIST: u8 = 9;
const COMPOUND: u8 = 10;

#[derive(Clone, Copy, Debug, PartialEq)]
struct Cell {
    at: [i16; 3],
    /// Its place in the palette.
    state: u16,
}

#[derive(Clone, Debug, PartialEq)]
struct Entity {
    point: [f64; 3],
    block: [i32; 3],
    nbt: Box<[u8]>,
}

/// A structure read from a file or the world.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Saved {
    /// As the file says. Its blocks needn't keep to it.
    pub size: [i32; 3],
    palettes: Vec<Vec<BlockState>>,
    blocks: Vec<Cell>,
    /// Encoded save data, by the block's place in the list.
    data: Vec<(u32, Box<[u8]>)>,
    entities: Vec<Entity>,
}

/// Collects what a save takes of the world, given in order of y, x, then z.
pub struct Capture {
    saved: Saved,
    /// Which place in the palette each state was given.
    known: std::collections::HashMap<BlockState, u16>,
    /// Full cubes go first in the file, then everything else without data,
    /// then what has some.
    groups: [Vec<([i16; 3], BlockState)>; 2],
    holders: Vec<([i16; 3], BlockState, Box<[u8]>)>,
    /// Bytes the entities hold.
    entity_data: usize,
}

impl Capture {
    pub fn new(size: [i32; 3]) -> Self {
        Self {
            saved: Saved {
                size,
                ..Saved::default()
            },
            known: Default::default(),
            groups: Default::default(),
            holders: Vec::new(),
            entity_data: 0,
        }
    }

    /// `cube` says whether the block fills its space.
    pub fn block(&mut self, at: [i16; 3], state: BlockState, cube: bool, data: Option<Compound>) {
        match data {
            Some(data) => self.holders.push((at, state, encode(data))),
            None => self.groups[usize::from(!cube)].push((at, state)),
        }
    }

    /// Says why if there is no room left for it.
    pub fn entity(
        &mut self,
        point: [f64; 3],
        block: [i32; 3],
        nbt: Compound,
    ) -> Result<(), String> {
        let nbt = encode(nbt);
        self.entity_data += nbt.len();
        check_entities(self.saved.entities.len() + 1, self.entity_data)?;
        self.saved.entities.push(Entity { point, block, nbt });
        Ok(())
    }

    pub fn finish(mut self) -> Saved {
        let mut palette = Vec::new();
        let mut index = |state| {
            *self.known.entry(state).or_insert_with(|| {
                palette.push(state);
                palette.len() as u16 - 1
            })
        };
        let saved = &mut self.saved;
        for (at, state) in self.groups.into_iter().flatten() {
            let state = index(state);
            saved.blocks.push(Cell { at, state });
        }
        for (at, state, nbt) in self.holders {
            saved.data.push((saved.blocks.len() as u32, nbt));
            let state = index(state);
            saved.blocks.push(Cell { at, state });
        }
        saved.palettes.push(palette);
        self.saved
    }
}

/// As the baked templates keep theirs, so that both are read alike.
fn encode(nbt: Compound) -> Box<[u8]> {
    to_disk_bytes("", &Tag::compound(nbt))
        .expect("save data the server wrote")
        .into()
}

impl Saved {
    /// Roughly the heap it holds.
    pub fn weight(&self) -> usize {
        let nbt = self.data.iter().map(|(_, nbt)| nbt);
        let nbt = nbt.chain(self.entities.iter().map(|entity| &entity.nbt));
        size_of::<Self>()
            + self.blocks.len() * size_of::<Cell>()
            + self
                .palettes
                .iter()
                .map(|p| p.len() * size_of::<BlockState>())
                .sum::<usize>()
            + nbt.map(|nbt| nbt.len() + 64).sum::<usize>()
    }

    /// How many palettes it has to choose from.
    pub fn palettes(&self) -> usize {
        self.palettes.len()
    }

    /// The box around whatever it puts in the world, if there is anything.
    pub fn bounds(&self, laying: &Laying<'_>, entities: bool) -> Option<Bounds> {
        if self.palettes.is_empty() {
            return None;
        }
        let blocks = self.blocks.iter().map(|cell| cell.at.map(i32::from));
        let blocks = blocks.map(|at| laying.block(at));
        let entities = self.entities.iter().filter(|_| entities);
        let entities = entities.map(|entity| laying.point(entity.point).map(|n| n.floor() as i32));
        let mut all = blocks.chain(entities);
        let first = all.next()?;
        Some(all.fold(Bounds::spanning(first, first), |bounds, at| {
            bounds.joined(Bounds::spanning(at, at))
        }))
    }

    /// Lays it into the world, leaving out the blocks `keep` turns down. It
    /// is asked about each in the file's order.
    pub fn place<W: World>(
        &self,
        world: &mut W,
        random: &mut FeatureRandom,
        laying: &Laying<'_>,
        mut keep: impl FnMut() -> bool,
    ) {
        let index = laying.palette.unwrap_or_else(|| {
            let [x, y, z] = laying.origin;
            match self.palettes.len() {
                0 | 1 => 0,
                several => {
                    Legacy::new(hash::block_seed(x, y, z)).next_int_below(several as i32) as usize
                }
            }
        });
        let Some(palette) = self.palettes.get(index) else {
            return;
        };
        let mut data = self.data.iter().peekable();
        let records = self.blocks.iter().enumerate().map(|(index, cell)| Record {
            at: cell.at.map(i32::from),
            state: palette
                .get(usize::from(cell.state))
                .copied()
                .unwrap_or(block::AIR),
            nbt: data
                .next_if(|(at, _)| *at as usize == index)
                .map(|(_, nbt)| &**nbt),
            fate: Default::default(),
        });
        let entities = self.entities.iter().map(|entity| Resident {
            point: entity.point,
            block: entity.block,
            nbt: &entity.nbt,
        });
        lay(
            world,
            random,
            laying,
            None,
            records,
            entities,
            |_, at, state, _| keep().then_some((at, state)),
            |_, _, _, _| {},
        );
    }

    /// Reads a compressed file.
    pub fn read(file: impl Read) -> io::Result<Self> {
        let mut bytes = Vec::new();
        let limit = MAX_BYTES + 1;
        GzDecoder::new(file).take(limit).read_to_end(&mut bytes)?;
        if bytes.len() as u64 == limit {
            return Err(over("it unpacks to more than 64 MiB".into()));
        }
        let mut reader = Reader(&bytes);
        if reader.byte()? != COMPOUND {
            return Err(bad("it has no root compound"));
        }
        reader.string()?;
        let mut saved = Self::default();
        let mut version = 0;
        let mut palette = None;
        let mut palettes = None;
        reader.fields(|reader, kind, name| {
            match (name, kind) {
                (b"size", LIST) => saved.size = reader.ints()?,
                (b"DataVersion", INT) => version = i32::from_be_bytes(reader.array()?),
                (b"palette", LIST) => palette = Some(reader.span(LIST)?),
                (b"palettes", LIST) => palettes = Some(reader.span(LIST)?),
                (b"blocks", LIST) => saved.read_blocks(reader)?,
                (b"entities", LIST) => saved.read_entities(reader)?,
                _ => return Ok(false),
            }
            Ok(true)
        })?;
        let dated = version != glowberry_data::WORLD_VERSION;
        if let Some(palettes) = palettes {
            let mut reader = Reader(palettes);
            let (kind, count) = reader.list()?;
            if kind == LIST {
                if count > MAX_PALETTES {
                    return Err(too_many(MAX_PALETTES, "palettes"));
                }
                let mut room = MAX_STATES;
                for _ in 0..count {
                    let palette = reader.palette(dated, room)?;
                    room -= palette.len();
                    saved.palettes.push(palette);
                }
            }
        } else {
            let palette = palette.map(|palette| Reader(palette).palette(dated, MAX_STATES));
            saved
                .palettes
                .push(palette.transpose()?.unwrap_or_default());
        }
        Ok(saved)
    }

    fn read_blocks(&mut self, reader: &mut Reader<'_>) -> io::Result<()> {
        self.blocks.clear();
        self.data.clear();
        let (kind, count) = reader.list()?;
        if kind != COMPOUND {
            return reader.skip_items(kind, count, 0);
        }
        if count > MAX_BLOCKS {
            return Err(too_many(MAX_BLOCKS, "blocks"));
        }
        for _ in 0..count {
            let mut at = [0; 3];
            let mut state = 0;
            let mut nbt = None;
            reader.fields(|reader, kind, name| {
                match (name, kind) {
                    (b"pos", LIST) => at = reader.ints()?,
                    (b"state", INT) => state = i32::from_be_bytes(reader.array()?),
                    (b"nbt", COMPOUND) => nbt = Some(reader.compound()?.0),
                    _ => return Ok(false),
                }
                Ok(true)
            })?;
            if at.iter().any(|n| !(-REACH..=REACH).contains(n)) {
                continue;
            }
            if let Some(nbt) = nbt {
                self.data.push((self.blocks.len() as u32, nbt));
            }
            self.blocks.push(Cell {
                at: at.map(|n| n as i16),
                state: u16::try_from(state).unwrap_or(NO_STATE),
            });
        }
        Ok(())
    }

    fn read_entities(&mut self, reader: &mut Reader<'_>) -> io::Result<()> {
        self.entities.clear();
        let (kind, count) = reader.list()?;
        if kind != COMPOUND {
            return reader.skip_items(kind, count, 0);
        }
        let mut data = 0;
        check_entities(count, data).map_err(over)?;
        for _ in 0..count {
            let mut point = [0.0; 3];
            let mut block = [0; 3];
            let mut nbt = None;
            reader.fields(|reader, kind, name| {
                match (name, kind) {
                    (b"pos", LIST) => point = reader.doubles()?,
                    (b"blockPos", LIST) => block = reader.ints()?,
                    (b"nbt", COMPOUND) => nbt = Some(reader.compound()?.0),
                    _ => return Ok(false),
                }
                Ok(true)
            })?;
            let far = f64::from(REACH);
            let near = point.iter().all(|n| (-far..=far).contains(n))
                && block.iter().all(|n| (-REACH..=REACH).contains(n));
            if let Some(nbt) = nbt.filter(|_| near) {
                data += nbt.len();
                check_entities(count, data).map_err(over)?;
                self.entities.push(Entity { point, block, nbt });
            }
        }
        Ok(())
    }

    /// Writes it as a compressed file.
    pub fn write(&self, file: impl Write) -> io::Result<()> {
        let mut out = Writer(BufWriter::new(GzEncoder::new(file, Compression::default())));
        out.0.write_all(&[COMPOUND, 0, 0])?;
        out.ints("size", self.size)?;
        out.list("entities", COMPOUND, self.entities.len())?;
        for entity in &self.entities {
            out.payload("nbt", &entity.nbt)?;
            out.ints("blockPos", entity.block)?;
            out.list("pos", DOUBLE, 3)?;
            for n in entity.point {
                out.0.write_all(&n.to_be_bytes())?;
            }
            out.0.write_all(&[END])?;
        }
        let mut data = self.data.iter().peekable();
        out.list("blocks", COMPOUND, self.blocks.len())?;
        for (index, cell) in self.blocks.iter().enumerate() {
            if let Some((_, nbt)) = data.next_if(|(at, _)| *at as usize == index) {
                out.payload("nbt", nbt)?;
            }
            out.ints("pos", cell.at.map(i32::from))?;
            out.field(INT, "state")?;
            out.0.write_all(&i32::from(cell.state).to_be_bytes())?;
            out.0.write_all(&[END])?;
        }
        if let [palette] = &self.palettes[..] {
            out.list("palette", COMPOUND, palette.len())?;
            out.palette(palette)?;
        } else {
            out.list("palettes", LIST, self.palettes.len())?;
            for palette in &self.palettes {
                out.length(COMPOUND, palette.len())?;
                out.palette(palette)?;
            }
        }
        out.field(INT, "DataVersion")?;
        out.0
            .write_all(&glowberry_data::WORLD_VERSION.to_be_bytes())?;
        out.0.write_all(&[END])?;
        out.0.into_inner()?.finish().map(drop)
    }
}

fn bad(why: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, why)
}

/// A file past one of the limits here. Whoever asked for it is told why.
fn over(why: String) -> io::Error {
    io::Error::new(io::ErrorKind::FileTooLarge, why)
}

fn check_entities(count: usize, data: usize) -> Result<(), String> {
    if count > MAX_ENTITIES {
        return Err(format!("it has more than {MAX_ENTITIES} entities"));
    }
    if data > MAX_ENTITY_DATA {
        let most = MAX_ENTITY_DATA >> 20;
        return Err(format!("its entities hold more than {most} MiB of data"));
    }
    Ok(())
}

fn too_many(limit: usize, what: &str) -> io::Error {
    over(format!("it has more than {limit} {what}"))
}

struct Writer<W: Write>(BufWriter<GzEncoder<W>>);

impl<W: Write> Writer<W> {
    fn field(&mut self, kind: u8, name: &str) -> io::Result<()> {
        self.0.write_all(&[kind])?;
        self.text(name)
    }

    /// Only ever ids and keys, which are ASCII.
    fn text(&mut self, text: &str) -> io::Result<()> {
        self.0.write_all(&(text.len() as u16).to_be_bytes())?;
        self.0.write_all(text.as_bytes())
    }

    fn length(&mut self, kind: u8, count: usize) -> io::Result<()> {
        self.0.write_all(&[if count == 0 { END } else { kind }])?;
        self.0.write_all(&(count as i32).to_be_bytes())
    }

    fn list(&mut self, name: &str, kind: u8, count: usize) -> io::Result<()> {
        self.field(LIST, name)?;
        self.length(kind, count)
    }

    fn ints(&mut self, name: &str, numbers: [i32; 3]) -> io::Result<()> {
        self.list(name, INT, 3)?;
        for n in numbers {
            self.0.write_all(&n.to_be_bytes())?;
        }
        Ok(())
    }

    /// A compound that is already encoded, as a root without a name.
    fn payload(&mut self, name: &str, nbt: &[u8]) -> io::Result<()> {
        self.field(COMPOUND, name)?;
        self.0.write_all(&nbt[3..])
    }

    fn palette(&mut self, palette: &[BlockState]) -> io::Result<()> {
        for state in palette {
            self.field(STRING, "id")?;
            self.text(state.block().name())?;
            let mut properties = state.properties().peekable();
            if properties.peek().is_some() {
                self.field(COMPOUND, "properties")?;
                for (key, value) in properties {
                    self.field(STRING, key)?;
                    self.text(value)?;
                }
                self.0.write_all(&[END])?;
            }
            self.0.write_all(&[END])?;
        }
        Ok(())
    }
}

/// What is left of some encoded NBT.
struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, count: usize) -> io::Result<&'a [u8]> {
        let (taken, rest) = self
            .0
            .split_at_checked(count)
            .ok_or_else(|| bad("it is cut short"))?;
        self.0 = rest;
        Ok(taken)
    }

    fn array<const N: usize>(&mut self) -> io::Result<[u8; N]> {
        Ok(self.take(N)?.try_into().expect("as many as asked for"))
    }

    fn byte(&mut self) -> io::Result<u8> {
        Ok(self.array::<1>()?[0])
    }

    fn string(&mut self) -> io::Result<&'a [u8]> {
        let length = u16::from_be_bytes(self.array()?);
        self.take(length.into())
    }

    fn count(&mut self) -> io::Result<usize> {
        usize::try_from(i32::from_be_bytes(self.array()?)).map_err(|_| bad("a length is negative"))
    }

    /// A list's kind and length.
    fn list(&mut self) -> io::Result<(u8, usize)> {
        Ok((self.byte()?, self.count()?))
    }

    /// The first three numbers of a list, or zero for each it doesn't have.
    fn numbers<const N: usize, T: Copy + Default>(
        &mut self,
        wanted: u8,
        read: fn([u8; N]) -> T,
    ) -> io::Result<[T; 3]> {
        let (kind, count) = self.list()?;
        let mut numbers = [T::default(); 3];
        if kind != wanted {
            self.skip_items(kind, count, 0)?;
            return Ok(numbers);
        }
        for index in 0..count {
            let number = read(self.array()?);
            if let Some(slot) = numbers.get_mut(index) {
                *slot = number;
            }
        }
        Ok(numbers)
    }

    fn ints(&mut self) -> io::Result<[i32; 3]> {
        self.numbers(INT, i32::from_be_bytes)
    }

    fn doubles(&mut self) -> io::Result<[f64; 3]> {
        self.numbers(DOUBLE, f64::from_be_bytes)
    }

    /// Goes through a compound. `field` says whether it read the value.
    fn fields(
        &mut self,
        mut field: impl FnMut(&mut Self, u8, &[u8]) -> io::Result<bool>,
    ) -> io::Result<()> {
        loop {
            let kind = self.byte()?;
            if kind == END {
                return Ok(());
            }
            let name = self.string()?;
            if !field(self, kind, name)? {
                self.skip(kind, 0)?;
            }
        }
    }

    fn skip(&mut self, kind: u8, depth: usize) -> io::Result<()> {
        if depth > Limits::DEFAULT_MAX_DEPTH {
            return Err(bad("it is nested too deeply"));
        }
        let size = match kind {
            1 => 1,
            2 => 2,
            INT | 5 => 4,
            4 | DOUBLE => 8,
            7 => self.count()?,
            STRING => return self.string().map(drop),
            LIST => {
                let (kind, count) = self.list()?;
                return self.skip_items(kind, count, depth + 1);
            }
            COMPOUND => loop {
                let kind = self.byte()?;
                if kind == END {
                    return Ok(());
                }
                self.string()?;
                self.skip(kind, depth + 1)?;
            },
            11 => self.count()?.saturating_mul(4),
            12 => self.count()?.saturating_mul(8),
            _ => return Err(bad("it has a tag of an unknown kind")),
        };
        self.take(size).map(drop)
    }

    fn skip_items(&mut self, kind: u8, count: usize, depth: usize) -> io::Result<()> {
        // A list of nothing says it is empty with a kind of its own.
        if count > 0 && kind == END {
            return Err(bad("a list has no kind"));
        }
        (0..count).try_for_each(|_| self.skip(kind, depth))
    }

    /// Steps over a value and returns its bytes.
    fn span(&mut self, kind: u8) -> io::Result<&'a [u8]> {
        let before = self.0;
        self.skip(kind, 0)?;
        Ok(&before[..before.len() - self.0.len()])
    }

    /// Reads a compound, encoded as a root without a name and decoded.
    fn compound(&mut self) -> io::Result<(Box<[u8]>, Compound)> {
        let payload = self.span(COMPOUND)?;
        let mut nbt = Vec::with_capacity(payload.len() + 3);
        nbt.extend([COMPOUND, 0, 0]);
        nbt.extend(payload);
        let decoded = read_disk_compound_slice(&mut &nbt[..], LIMITS)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
        Ok((nbt.into(), decoded))
    }

    /// `dated` ones from another version can spell their keys the old way.
    fn palette(&mut self, dated: bool, room: usize) -> io::Result<Vec<BlockState>> {
        let (kind, count) = self.list()?;
        if kind != COMPOUND {
            self.skip_items(kind, count, 0)?;
            return Ok(Vec::new());
        }
        if count > MAX_PALETTE {
            return Err(too_many(MAX_PALETTE, "states in a palette"));
        }
        if count > room {
            return Err(too_many(MAX_STATES, "states in its palettes"));
        }
        (0..count)
            .map(|_| {
                let entry = self.compound()?.1;
                Ok(state(&entry, ["id", "properties"])
                    .or_else(|| state(&entry, ["Name", "Properties"]).filter(|_| dated))
                    .unwrap_or(block::AIR))
            })
            .collect()
    }
}

/// The state a palette's entry names. Properties it hasn't got, or not with
/// that value, are left as they are by default.
fn state(entry: &Compound, [name, properties]: [&str; 2]) -> Option<BlockState> {
    let mut state = BlockId::from_name(entry.str(name)?)?.default_state();
    for (key, value) in entry
        .compound(properties)
        .into_iter()
        .flat_map(|p| p.iter())
    {
        if let Some(value) = value.as_str() {
            state = state.with_str(key, value).unwrap_or(state);
        }
    }
    Some(state)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn zip(bytes: impl Read) -> Vec<u8> {
        let mut zipped = GzEncoder::new(Vec::new(), Compression::fast());
        io::copy(&mut { bytes }, &mut zipped).unwrap();
        zipped.finish().unwrap()
    }

    #[test]
    fn a_structure_reads_back_as_written() {
        let mut capture = Capture::new([2, 1, 2]);
        let chest = Compound::new().with("id", "minecraft:chest");
        capture.block([0, 0, 0], block::CHEST, false, Some(chest));
        capture.block([0, 0, 1], block::TORCH, false, None);
        capture.block([1, 0, 0], block::OAK_LOG, true, None);
        capture.block([1, 0, 1], block::STONE, true, None);
        let pig = Compound::new().with("id", "minecraft:pig");
        capture.entity([0.5, 0.0, 1.25], [0, 0, 1], pig).unwrap();
        let saved = capture.finish();
        // Full cubes, then the rest, then what has data.
        assert_eq!(
            saved.palettes,
            [[block::OAK_LOG, block::STONE, block::TORCH, block::CHEST]]
        );

        let mut file = Vec::new();
        saved.write(&mut file).unwrap();
        assert_eq!(Saved::read(&file[..]).unwrap(), saved);
        for cut in [0, 1, file.len() / 2, file.len() - 1] {
            assert!(Saved::read(&file[..cut]).is_err(), "cut at {cut}");
        }
    }

    /// The largest palette still has no state for a block that names one past
    /// its end.
    #[test]
    fn a_state_past_the_palette_is_air() {
        let ids = |id: &str| Tag::compound(Compound::new().with("id", id));
        let mut palette = vec![ids("minecraft:stone"); MAX_PALETTE];
        palette[MAX_PALETTE - 1] = ids("minecraft:gold_block");
        let ints = |n: [i32; 3]| Tag::list(n.map(Tag::Int).to_vec());
        let block = |x: i32, state: i32| {
            Tag::compound(
                Compound::new()
                    .with("pos", ints([x, 0, 0]))
                    .with("state", state),
            )
        };
        let states = [0, 65_534, 65_535, 65_536, i32::MAX, -1];
        let blocks: Vec<_> = (0..)
            .zip(states)
            .map(|(x, state)| block(x, state))
            .collect();
        let root = Compound::new()
            .with("DataVersion", glowberry_data::WORLD_VERSION)
            .with("size", ints([6, 1, 1]))
            .with("palette", Tag::list(palette))
            .with("blocks", Tag::list(blocks));
        let bytes = glowberry_nbt::to_disk_bytes("", &Tag::compound(root)).unwrap();
        let saved = Saved::read(&zip(&bytes[..])[..]).unwrap();
        let [palette] = &saved.palettes[..] else {
            panic!("one palette")
        };
        let found = |cell: &Cell| palette.get(usize::from(cell.state)).copied();
        assert_eq!(
            saved.blocks.iter().map(found).collect::<Vec<_>>(),
            [
                Some(block::STONE),
                Some(block::GOLD_BLOCK),
                None,
                None,
                None,
                None
            ]
        );
    }

    #[test]
    fn entities_can_hold_only_so_much_data() {
        let mut capture = Capture::new([1; 3]);
        let name = "a".repeat(60_000);
        let sign = Compound::new().with("text", name);
        let mut add = || capture.entity([0.5; 3], [0; 3], sign.clone());
        let fitted = std::iter::from_fn(|| add().ok()).count();
        assert_eq!(fitted, (8 << 20) / 60_015);
        let why = add().unwrap_err();
        assert_eq!(why, "its entities hold more than 8 MiB of data");
        // What was refused is left out, so the rest still loads.
        let mut saved = capture.finish();
        let mut file = Vec::new();
        saved.write(&mut file).unwrap();
        assert_eq!(Saved::read(&file[..]).unwrap(), saved);
        saved.entities.push(saved.entities[0].clone());
        file.clear();
        saved.write(&mut file).unwrap();
        assert_eq!(Saved::read(&file[..]).unwrap_err().to_string(), why);
    }

    /// Any of these could otherwise take all the memory there is.
    #[test]
    fn an_oversized_file_is_refused() {
        let list = |name: &str, kind: u8, count: i32| {
            let mut file = vec![COMPOUND, 0, 0, LIST, 0, name.len() as u8];
            file.extend(name.as_bytes());
            file.push(kind);
            file.extend(count.to_be_bytes());
            file
        };
        // Compounds with nothing in them take a byte each.
        let nothing = |count| io::repeat(END).take(count);
        let refused = |file: &[u8]| {
            let file = zip(file.chain(nothing(2 * MAX_BLOCKS as u64)));
            Saved::read(&file[..]).unwrap_err().to_string()
        };
        for (name, kind, count, why) in [
            ("blocks", COMPOUND, 1 << 20, "more than 1048576 blocks"),
            ("blocks", COMPOUND, i32::MAX - 1, "more than 1048576 blocks"),
            ("blocks", COMPOUND, -2, "a length is negative"),
            ("entities", COMPOUND, 4096, "more than 4096 entities"),
            ("palette", COMPOUND, 65_535, "more than 65535 states"),
            ("palettes", LIST, 1 << 10, "more than 1024 palettes"),
        ] {
            let error = refused(&list(name, kind, count + 1));
            assert!(error.contains(why), "{} {name}: {error}", count + 1);
        }
        let mut palettes = list("palettes", LIST, 5);
        for _ in 0..5 {
            palettes.push(COMPOUND);
            palettes.extend(65_535i32.to_be_bytes());
            palettes.extend([END; 65_535]);
        }
        let error = refused(&palettes);
        assert!(error.contains("more than 262144 states"), "{error}");
        let nested = [LIST, 0, 0, 0, 1].repeat(100_000);
        let file = zip(list("extra", LIST, 1).as_slice().chain(&nested[..]));
        assert!(Saved::read(&file[..]).is_err());
        let endless = zip(list("extra", 1, i32::MAX)
            .as_slice()
            .chain(nothing(MAX_BYTES + 1)));
        let error = Saved::read(&endless[..]).unwrap_err();
        assert_eq!(error.to_string(), "it unpacks to more than 64 MiB");
    }
}
