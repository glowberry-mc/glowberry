use std::collections::HashMap;
use std::fs::File;
use std::io::{self, BufReader, BufWriter, Read, Write};
use std::path::Path;

use bytes::BufMut;
use flate2::Compression;
use flate2::read::{GzDecoder, ZlibDecoder};
use flate2::write::{GzEncoder, ZlibEncoder};

use crate::limits::cost;
use crate::{Accounter, Compound, Error, Limits, Tag, TagKind, mutf8};

/// Cap on initial `Vec::with_capacity` when decoding collections from streams,
/// so a corrupt header claiming millions of elements cannot trigger a giant
/// allocation before hitting EOF or the byte quota.
const MAX_INITIAL_CAPACITY: usize = 4096;

/// Above this many entries in a single compound during decoding, switch to a
/// temporary hash map so duplicate-key checks stay O(1) against adversarial
/// inputs.
const COMPOUND_LINEAR_LIMIT: usize = 32;

const TAG_END: u8 = 0;

// ---------------------------------------------------------------------------
// Public read API (disk, network, compressed streams and files)
// ---------------------------------------------------------------------------

/// Reads a named disk root tag (`type`, `name`, `payload`) from a stream.
pub fn read_disk(reader: impl Read, limits: Limits) -> Result<(String, Tag), Error> {
    let mut accounter = Accounter::new(limits);
    read_disk_with_accounter(reader, &mut accounter)
}

/// Reads a named disk root tag using an existing [`Accounter`].
pub fn read_disk_with_accounter(
    reader: impl Read,
    accounter: &mut Accounter,
) -> Result<(String, Tag), Error> {
    let mut input = ReadInput(reader);
    read_disk_inner(&mut input, accounter)
}

/// Reads a named disk root tag from a byte slice, advancing `input` past the
/// consumed bytes.
pub fn read_disk_slice(input: &mut &[u8], limits: Limits) -> Result<(String, Tag), Error> {
    let mut accounter = Accounter::new(limits);
    read_disk_slice_with_accounter(input, &mut accounter)
}

/// Reads a named disk root tag from a byte slice using an existing [`Accounter`].
pub fn read_disk_slice_with_accounter(
    input: &mut &[u8],
    accounter: &mut Accounter,
) -> Result<(String, Tag), Error> {
    let mut cursor = SliceInput(input);
    read_disk_inner(&mut cursor, accounter)
}

pub fn read_disk_compound(reader: impl Read, limits: Limits) -> Result<(String, Compound), Error> {
    let mut accounter = Accounter::new(limits);
    let mut input = ReadInput(reader);
    read_disk_compound_inner(&mut input, &mut accounter)
}

/// Reads a named disk root compound from a byte slice, advancing `input`.
pub fn read_disk_compound_slice(
    input: &mut &[u8],
    limits: Limits,
) -> Result<(String, Compound), Error> {
    let mut accounter = Accounter::new(limits);
    let mut cursor = SliceInput(input);
    read_disk_compound_inner(&mut cursor, &mut accounter)
}

/// Reads a nameless network root tag (`type`, `payload`, as since 1.20.2).
/// Returns [`Error::UnexpectedEndTag`] if the root type byte is `0`.
pub fn read_network(reader: impl Read, limits: Limits) -> Result<Tag, Error> {
    let mut accounter = Accounter::new(limits);
    read_network_with_accounter(reader, &mut accounter)
}

/// Reads a nameless network root tag using an existing [`Accounter`].
pub fn read_network_with_accounter(
    reader: impl Read,
    accounter: &mut Accounter,
) -> Result<Tag, Error> {
    read_network_optional_with_accounter(reader, accounter)?.ok_or(Error::UnexpectedEndTag)
}

pub fn read_network_optional(reader: impl Read, limits: Limits) -> Result<Option<Tag>, Error> {
    let mut accounter = Accounter::new(limits);
    read_network_optional_with_accounter(reader, &mut accounter)
}

/// Reads an optional nameless network root tag using an existing [`Accounter`].
pub fn read_network_optional_with_accounter(
    reader: impl Read,
    accounter: &mut Accounter,
) -> Result<Option<Tag>, Error> {
    let mut input = ReadInput(reader);
    read_network_inner(&mut input, accounter)
}

/// Reads a nameless network root tag from a byte slice, advancing `input`.
pub fn read_network_slice(input: &mut &[u8], limits: Limits) -> Result<Tag, Error> {
    let mut accounter = Accounter::new(limits);
    read_network_slice_with_accounter(input, &mut accounter)
}

/// Reads a nameless network root tag from a byte slice using an existing [`Accounter`].
pub fn read_network_slice_with_accounter(
    input: &mut &[u8],
    accounter: &mut Accounter,
) -> Result<Tag, Error> {
    read_network_optional_slice_with_accounter(input, accounter)?.ok_or(Error::UnexpectedEndTag)
}

/// Reads an optional nameless network root tag from a byte slice, advancing `input`.
pub fn read_network_optional_slice(
    input: &mut &[u8],
    limits: Limits,
) -> Result<Option<Tag>, Error> {
    let mut accounter = Accounter::new(limits);
    read_network_optional_slice_with_accounter(input, &mut accounter)
}

/// Reads an optional nameless network root tag from a byte slice using an
/// existing [`Accounter`].
pub fn read_network_optional_slice_with_accounter(
    input: &mut &[u8],
    accounter: &mut Accounter,
) -> Result<Option<Tag>, Error> {
    let mut cursor = SliceInput(input);
    read_network_inner(&mut cursor, accounter)
}

/// Reads a gzip-compressed disk NBT stream (such as `level.dat`).
pub fn read_disk_gzip(reader: impl Read, limits: Limits) -> Result<(String, Tag), Error> {
    let decoder = BufReader::new(GzDecoder::new(reader));
    read_disk(decoder, limits)
}

/// Reads a zlib-compressed disk NBT stream (the default for Anvil region chunks).
pub fn read_disk_zlib(reader: impl Read, limits: Limits) -> Result<(String, Tag), Error> {
    let decoder = BufReader::new(ZlibDecoder::new(reader));
    read_disk(decoder, limits)
}

/// Reads an uncompressed disk NBT file.
pub fn read_file(path: impl AsRef<Path>, limits: Limits) -> Result<(String, Tag), Error> {
    let file = BufReader::new(File::open(path)?);
    read_disk(file, limits)
}

/// Reads a gzip-compressed disk NBT file (such as `level.dat`).
pub fn read_gzip_file(path: impl AsRef<Path>, limits: Limits) -> Result<(String, Tag), Error> {
    let file = BufReader::new(File::open(path)?);
    read_disk_gzip(file, limits)
}

/// Reads a zlib-compressed disk NBT file.
pub fn read_zlib_file(path: impl AsRef<Path>, limits: Limits) -> Result<(String, Tag), Error> {
    let file = BufReader::new(File::open(path)?);
    read_disk_zlib(file, limits)
}

// ---------------------------------------------------------------------------
// Public write API (disk, network, BufMut, compressed streams and files)
// ---------------------------------------------------------------------------

/// Writes a named disk root tag (`type`, `name`, `payload`) to `writer`.
pub fn write_disk(writer: impl Write, name: &str, tag: &Tag) -> Result<(), Error> {
    let mut out = WriteOutput(writer);
    write_disk_inner(&mut out, name, tag)
}

/// Writes a named disk root tag into a [`BufMut`].
pub fn write_disk_buf(out: &mut impl BufMut, name: &str, tag: &Tag) -> Result<(), Error> {
    let mut sink = BufMutOutput(out);
    write_disk_inner(&mut sink, name, tag)
}

/// Encodes a named disk root tag into a `Vec<u8>`.
pub fn to_disk_bytes(name: &str, tag: &Tag) -> Result<Vec<u8>, Error> {
    let mut buf = Vec::new();
    write_disk_buf(&mut buf, name, tag)?;
    Ok(buf)
}

/// Writes a nameless network root tag (`type`, `payload`) to `writer`.
pub fn write_network(writer: impl Write, tag: &Tag) -> Result<(), Error> {
    let mut out = WriteOutput(writer);
    write_network_inner(&mut out, tag)
}

/// Writes an optional nameless network root tag (`0` when `None`) to `writer`.
pub fn write_network_optional(writer: impl Write, tag: Option<&Tag>) -> Result<(), Error> {
    let mut out = WriteOutput(writer);
    match tag {
        Some(tag) => write_network_inner(&mut out, tag),
        None => out.write_u8(TAG_END),
    }
}

/// Writes a nameless network root tag into a [`BufMut`].
pub fn write_network_buf(out: &mut impl BufMut, tag: &Tag) -> Result<(), Error> {
    let mut sink = BufMutOutput(out);
    write_network_inner(&mut sink, tag)
}

/// Writes an optional nameless network root tag (`0` when `None`) into a [`BufMut`].
pub fn write_network_optional_buf(out: &mut impl BufMut, tag: Option<&Tag>) -> Result<(), Error> {
    let mut sink = BufMutOutput(out);
    match tag {
        Some(tag) => write_network_inner(&mut sink, tag),
        None => sink.write_u8(TAG_END),
    }
}

/// Encodes a nameless network root tag into a `Vec<u8>`.
pub fn to_network_bytes(tag: &Tag) -> Result<Vec<u8>, Error> {
    let mut buf = Vec::new();
    write_network_buf(&mut buf, tag)?;
    Ok(buf)
}

/// Writes a gzip-compressed disk NBT stream (such as `level.dat`).
pub fn write_disk_gzip(writer: impl Write, name: &str, tag: &Tag) -> Result<(), Error> {
    let mut encoder = GzEncoder::new(writer, Compression::default());
    write_disk(&mut encoder, name, tag)?;
    encoder.finish()?;
    Ok(())
}

/// Writes a zlib-compressed disk NBT stream (the default for Anvil region chunks).
pub fn write_disk_zlib(writer: impl Write, name: &str, tag: &Tag) -> Result<(), Error> {
    let mut encoder = ZlibEncoder::new(writer, Compression::default());
    write_disk(&mut encoder, name, tag)?;
    encoder.finish()?;
    Ok(())
}

/// Writes an uncompressed disk NBT file.
pub fn write_file(path: impl AsRef<Path>, name: &str, tag: &Tag) -> Result<(), Error> {
    let mut file = BufWriter::new(File::create(path)?);
    write_disk(&mut file, name, tag)?;
    file.flush()?;
    Ok(())
}

/// Writes a gzip-compressed disk NBT file (such as `level.dat`).
pub fn write_gzip_file(path: impl AsRef<Path>, name: &str, tag: &Tag) -> Result<(), Error> {
    let mut file = BufWriter::new(File::create(path)?);
    write_disk_gzip(&mut file, name, tag)?;
    file.flush()?;
    Ok(())
}

/// Writes a zlib-compressed disk NBT file.
pub fn write_zlib_file(path: impl AsRef<Path>, name: &str, tag: &Tag) -> Result<(), Error> {
    let mut file = BufWriter::new(File::create(path)?);
    write_disk_zlib(&mut file, name, tag)?;
    file.flush()?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Internal reader plumbing
// ---------------------------------------------------------------------------

trait Input {
    fn read_exact(&mut self, buf: &mut [u8]) -> Result<(), Error>;

    fn read_array<const N: usize>(&mut self) -> Result<[u8; N], Error> {
        let mut buf = [0u8; N];
        self.read_exact(&mut buf)?;
        Ok(buf)
    }

    fn read_u8(&mut self) -> Result<u8, Error> {
        Ok(self.read_array::<1>()?[0])
    }

    fn read_i8(&mut self) -> Result<i8, Error> {
        Ok(self.read_u8()? as i8)
    }

    fn read_u16(&mut self) -> Result<u16, Error> {
        Ok(u16::from_be_bytes(self.read_array()?))
    }

    fn read_i16(&mut self) -> Result<i16, Error> {
        Ok(i16::from_be_bytes(self.read_array()?))
    }

    fn read_i32(&mut self) -> Result<i32, Error> {
        Ok(i32::from_be_bytes(self.read_array()?))
    }

    fn read_i64(&mut self) -> Result<i64, Error> {
        Ok(i64::from_be_bytes(self.read_array()?))
    }

    fn read_f32(&mut self) -> Result<f32, Error> {
        Ok(f32::from_be_bytes(self.read_array()?))
    }

    fn read_f64(&mut self) -> Result<f64, Error> {
        Ok(f64::from_be_bytes(self.read_array()?))
    }

    /// Reads `len` MUTF-8 bytes and decodes them into `(String, utf16_len)`.
    fn read_mutf8(&mut self, len: usize) -> Result<(String, usize), Error> {
        if len == 0 {
            return Ok((String::new(), 0));
        }
        let mut raw = vec![0u8; len];
        self.read_exact(&mut raw)?;
        mutf8::decode(&raw)
    }
}

struct ReadInput<R>(R);

impl<R: Read> Input for ReadInput<R> {
    fn read_exact(&mut self, buf: &mut [u8]) -> Result<(), Error> {
        self.0.read_exact(buf).map_err(|err| {
            if err.kind() == io::ErrorKind::UnexpectedEof {
                Error::UnexpectedEof
            } else {
                Error::Io(err)
            }
        })
    }
}

struct SliceInput<'a, 'b>(&'b mut &'a [u8]);

impl Input for SliceInput<'_, '_> {
    fn read_exact(&mut self, buf: &mut [u8]) -> Result<(), Error> {
        if self.0.len() < buf.len() {
            return Err(Error::UnexpectedEof);
        }
        let (head, tail) = self.0.split_at(buf.len());
        buf.copy_from_slice(head);
        *self.0 = tail;
        Ok(())
    }

    fn read_mutf8(&mut self, len: usize) -> Result<(String, usize), Error> {
        if len == 0 {
            return Ok((String::new(), 0));
        }
        if self.0.len() < len {
            return Err(Error::UnexpectedEof);
        }
        let (head, tail) = self.0.split_at(len);
        *self.0 = tail;
        mutf8::decode(head)
    }
}

fn read_disk_inner(
    input: &mut impl Input,
    accounter: &mut Accounter,
) -> Result<(String, Tag), Error> {
    let type_id = input.read_u8()?;
    if type_id == TAG_END {
        return Err(Error::UnexpectedEndTag);
    }
    let kind = TagKind::from_id(type_id).ok_or(Error::UnknownTagType(type_id))?;
    let name_len = usize::from(input.read_u16()?);
    let (name, _) = input.read_mutf8(name_len)?;
    let tag = read_payload(input, kind, accounter)?;
    Ok((name, tag))
}

fn read_disk_compound_inner(
    input: &mut impl Input,
    accounter: &mut Accounter,
) -> Result<(String, Compound), Error> {
    let type_id = input.read_u8()?;
    if type_id == TAG_END {
        return Err(Error::UnexpectedEndTag);
    }
    let kind = TagKind::from_id(type_id).ok_or(Error::UnknownTagType(type_id))?;
    if kind != TagKind::Compound {
        return Err(Error::RootNotCompound(kind));
    }
    let name_len = usize::from(input.read_u16()?);
    let (name, _) = input.read_mutf8(name_len)?;
    let tag = read_payload(input, TagKind::Compound, accounter)?;
    let compound = tag.into_compound().expect("root compound tag");
    Ok((name, compound))
}

fn read_network_inner(
    input: &mut impl Input,
    accounter: &mut Accounter,
) -> Result<Option<Tag>, Error> {
    let type_id = input.read_u8()?;
    if type_id == TAG_END {
        return Ok(None);
    }
    let kind = TagKind::from_id(type_id).ok_or(Error::UnknownTagType(type_id))?;
    let tag = read_payload(input, kind, accounter)?;
    Ok(Some(tag))
}

enum ReadFrame {
    List {
        elem_kind: TagKind,
        remaining: usize,
        items: Vec<Tag>,
    },
    Compound {
        entries: Vec<(Box<str>, Tag)>,
        // Lazily promoted above COMPOUND_LINEAR_LIMIT so duplicate checks stay
        // O(1) while preserving first-seen insertion order.
        large: Option<HashMap<Box<str>, (usize, Tag)>>,
        next_order: usize,
        pending_key: Option<Box<str>>,
    },
}

/// Decodes a tag payload iteratively so deep nesting (up to 512 containers)
/// uses O(1) call stack even in debug builds or on small Tokio worker stacks.
fn read_payload(
    input: &mut impl Input,
    root_kind: TagKind,
    accounter: &mut Accounter,
) -> Result<Tag, Error> {
    let saved_depth = accounter.depth();
    let result = read_payload_iterative(input, root_kind, accounter);
    if result.is_err() {
        accounter.set_depth(saved_depth);
    }
    result
}

fn read_payload_iterative(
    input: &mut impl Input,
    root_kind: TagKind,
    accounter: &mut Accounter,
) -> Result<Tag, Error> {
    let mut stack: Vec<ReadFrame> = Vec::new();
    let mut next_kind = Some(root_kind);
    let mut completed: Option<Tag> = None;

    loop {
        if let Some(kind) = next_kind.take() {
            match kind {
                TagKind::Byte => {
                    accounter.account_bytes(cost::BYTE)?;
                    completed = Some(Tag::Byte(input.read_i8()?));
                }
                TagKind::Short => {
                    accounter.account_bytes(cost::SHORT)?;
                    completed = Some(Tag::Short(input.read_i16()?));
                }
                TagKind::Int => {
                    accounter.account_bytes(cost::INT)?;
                    completed = Some(Tag::Int(input.read_i32()?));
                }
                TagKind::Long => {
                    accounter.account_bytes(cost::LONG)?;
                    completed = Some(Tag::Long(input.read_i64()?));
                }
                TagKind::Float => {
                    accounter.account_bytes(cost::FLOAT)?;
                    completed = Some(Tag::Float(input.read_f32()?));
                }
                TagKind::Double => {
                    accounter.account_bytes(cost::DOUBLE)?;
                    completed = Some(Tag::Double(input.read_f64()?));
                }
                TagKind::ByteArray => {
                    completed = Some(Tag::ByteArray(read_byte_array(input, accounter)?));
                }
                TagKind::String => {
                    completed = Some(Tag::String(read_string_tag(input, accounter)?));
                }
                TagKind::IntArray => {
                    completed = Some(Tag::IntArray(read_int_array(input, accounter)?));
                }
                TagKind::LongArray => {
                    completed = Some(Tag::LongArray(read_long_array(input, accounter)?));
                }
                TagKind::List => {
                    accounter.push_depth()?;
                    accounter.account_bytes(cost::LIST)?;
                    let elem_type_id = input.read_u8()?;
                    let count = read_length(input)?;
                    if elem_type_id == TAG_END {
                        if count > 0 {
                            return Err(Error::MissingListElementType(count as i32));
                        }
                        accounter.pop_depth();
                        completed = Some(Tag::List(Box::new([])));
                    } else {
                        let elem_kind = TagKind::from_id(elem_type_id)
                            .ok_or(Error::UnknownTagType(elem_type_id))?;
                        accounter.account_elements(cost::LIST_ELEMENT, count)?;
                        if count == 0 {
                            accounter.pop_depth();
                            completed = Some(Tag::List(Box::new([])));
                        } else {
                            stack.push(ReadFrame::List {
                                elem_kind,
                                remaining: count,
                                items: Vec::with_capacity(count.min(MAX_INITIAL_CAPACITY)),
                            });
                            next_kind = Some(elem_kind);
                            continue;
                        }
                    }
                }
                TagKind::Compound => {
                    accounter.push_depth()?;
                    accounter.account_bytes(cost::COMPOUND)?;
                    stack.push(ReadFrame::Compound {
                        entries: Vec::new(),
                        large: None,
                        next_order: 0,
                        pending_key: None,
                    });
                }
            }
        }

        if let Some(value) = completed.take() {
            match stack.last_mut() {
                None => return Ok(value),
                Some(ReadFrame::List {
                    elem_kind,
                    remaining,
                    items,
                }) => {
                    let item = if *elem_kind == TagKind::Compound {
                        match value.into_compound() {
                            Some(compound) => compound.unwrap_list_element(),
                            None => unreachable!(),
                        }
                    } else {
                        value
                    };
                    items.push(item);
                    *remaining -= 1;
                    if *remaining > 0 {
                        next_kind = Some(*elem_kind);
                        continue;
                    }
                    let Some(ReadFrame::List { items, .. }) = stack.pop() else {
                        unreachable!();
                    };
                    accounter.pop_depth();
                    completed = Some(Tag::List(items.into_boxed_slice()));
                    continue;
                }
                Some(ReadFrame::Compound {
                    entries,
                    large,
                    next_order,
                    pending_key,
                }) => {
                    let key = pending_key.take().expect("compound entry key");
                    insert_decoded_entry(entries, large, next_order, key, value, accounter)?;
                }
            }
        }

        let Some(ReadFrame::Compound { pending_key, .. }) = stack.last_mut() else {
            unreachable!();
        };
        let tag_type_id = input.read_u8()?;
        if tag_type_id == TAG_END {
            let Some(ReadFrame::Compound { entries, large, .. }) = stack.pop() else {
                unreachable!();
            };
            accounter.pop_depth();
            let compound = finish_compound(entries, large);
            completed = Some(Tag::Compound(Box::new(compound)));
        } else {
            let kind = TagKind::from_id(tag_type_id).ok_or(Error::UnknownTagType(tag_type_id))?;
            let key_len = usize::from(input.read_u16()?);
            let (key, utf16_len) = input.read_mutf8(key_len)?;
            accounter.account_bytes(cost::COMPOUND_KEY_BASE)?;
            accounter.account_elements(cost::UTF16_UNIT, utf16_len)?;
            *pending_key = Some(key.into_boxed_str());
            next_kind = Some(kind);
        }
    }
}

fn insert_decoded_entry(
    entries: &mut Vec<(Box<str>, Tag)>,
    large: &mut Option<HashMap<Box<str>, (usize, Tag)>>,
    next_order: &mut usize,
    key: Box<str>,
    value: Tag,
    accounter: &mut Accounter,
) -> Result<(), Error> {
    if let Some(map) = large {
        match map.get_mut(&key) {
            Some((_, existing)) => {
                *existing = value;
            }
            None => {
                accounter.account_bytes(cost::COMPOUND_ENTRY)?;
                map.insert(key, (*next_order, value));
                *next_order += 1;
            }
        }
    } else if let Some((_, existing)) = entries.iter_mut().find(|(k, _)| *k == key) {
        // Vanilla only charges the 36 byte map entry cost for new keys.
        *existing = value;
    } else {
        accounter.account_bytes(cost::COMPOUND_ENTRY)?;
        entries.push((key, value));
        if entries.len() > COMPOUND_LINEAR_LIMIT {
            let mut map = HashMap::with_capacity(entries.len() * 2);
            for (idx, (k, v)) in entries.drain(..).enumerate() {
                map.insert(k, (idx, v));
            }
            *next_order = map.len();
            *large = Some(map);
        }
    }
    Ok(())
}

fn finish_compound(
    mut entries: Vec<(Box<str>, Tag)>,
    large: Option<HashMap<Box<str>, (usize, Tag)>>,
) -> Compound {
    if let Some(map) = large {
        let mut ordered: Vec<(usize, Box<str>, Tag)> =
            map.into_iter().map(|(k, (idx, v))| (idx, k, v)).collect();
        ordered.sort_unstable_by_key(|(idx, _, _)| *idx);
        entries = ordered.into_iter().map(|(_, k, v)| (k, v)).collect();
    }
    Compound::from_unique_entries(entries)
}

fn read_length(input: &mut impl Input) -> Result<usize, Error> {
    let raw = input.read_i32()?;
    usize::try_from(raw).map_err(|_| Error::NegativeLength(raw))
}

fn read_byte_array(input: &mut impl Input, accounter: &mut Accounter) -> Result<Box<[i8]>, Error> {
    accounter.account_bytes(cost::BYTE_ARRAY)?;
    let len = read_length(input)?;
    accounter.account_elements(1, len)?;
    if len == 0 {
        return Ok(Box::new([]));
    }
    let mut out = Vec::with_capacity(len.min(MAX_INITIAL_CAPACITY));
    let mut buf = [0u8; 4096];
    let mut remaining = len;
    while remaining > 0 {
        let chunk = remaining.min(buf.len());
        input.read_exact(&mut buf[..chunk])?;
        out.extend(buf[..chunk].iter().map(|&b| b as i8));
        remaining -= chunk;
    }
    Ok(out.into_boxed_slice())
}

fn read_int_array(input: &mut impl Input, accounter: &mut Accounter) -> Result<Box<[i32]>, Error> {
    accounter.account_bytes(cost::INT_ARRAY)?;
    let len = read_length(input)?;
    accounter.account_elements(4, len)?;
    if len == 0 {
        return Ok(Box::new([]));
    }
    let mut out = Vec::with_capacity(len.min(MAX_INITIAL_CAPACITY));
    let mut buf = [0u8; 4096];
    let mut remaining = len;
    while remaining > 0 {
        let count = remaining.min(buf.len() / 4);
        let byte_len = count * 4;
        input.read_exact(&mut buf[..byte_len])?;
        for &chunk in buf[..byte_len].as_chunks::<4>().0 {
            out.push(i32::from_be_bytes(chunk));
        }
        remaining -= count;
    }
    Ok(out.into_boxed_slice())
}

fn read_long_array(input: &mut impl Input, accounter: &mut Accounter) -> Result<Box<[i64]>, Error> {
    accounter.account_bytes(cost::LONG_ARRAY)?;
    let len = read_length(input)?;
    accounter.account_elements(8, len)?;
    if len == 0 {
        return Ok(Box::new([]));
    }
    let mut out = Vec::with_capacity(len.min(MAX_INITIAL_CAPACITY));
    let mut buf = [0u8; 4096];
    let mut remaining = len;
    while remaining > 0 {
        let count = remaining.min(buf.len() / 8);
        let byte_len = count * 8;
        input.read_exact(&mut buf[..byte_len])?;
        for &chunk in buf[..byte_len].as_chunks::<8>().0 {
            out.push(i64::from_be_bytes(chunk));
        }
        remaining -= count;
    }
    Ok(out.into_boxed_slice())
}

fn read_string_tag(input: &mut impl Input, accounter: &mut Accounter) -> Result<Box<str>, Error> {
    accounter.account_bytes(cost::STRING)?;
    let byte_len = usize::from(input.read_u16()?);
    let (text, utf16_len) = input.read_mutf8(byte_len)?;
    accounter.account_elements(cost::UTF16_UNIT, utf16_len)?;
    Ok(text.into_boxed_str())
}

// ---------------------------------------------------------------------------
// Internal writer plumbing
// ---------------------------------------------------------------------------

trait Output {
    fn write_u8(&mut self, value: u8) -> Result<(), Error>;
    fn write_slice(&mut self, bytes: &[u8]) -> Result<(), Error>;

    fn write_i8(&mut self, value: i8) -> Result<(), Error> {
        self.write_u8(value as u8)
    }

    fn write_u16(&mut self, value: u16) -> Result<(), Error> {
        self.write_slice(&value.to_be_bytes())
    }

    fn write_i16(&mut self, value: i16) -> Result<(), Error> {
        self.write_slice(&value.to_be_bytes())
    }

    fn write_i32(&mut self, value: i32) -> Result<(), Error> {
        self.write_slice(&value.to_be_bytes())
    }

    fn write_i64(&mut self, value: i64) -> Result<(), Error> {
        self.write_slice(&value.to_be_bytes())
    }

    fn write_f32(&mut self, value: f32) -> Result<(), Error> {
        self.write_slice(&value.to_be_bytes())
    }

    fn write_f64(&mut self, value: f64) -> Result<(), Error> {
        self.write_slice(&value.to_be_bytes())
    }
}

struct WriteOutput<W>(W);

impl<W: Write> Output for WriteOutput<W> {
    fn write_u8(&mut self, value: u8) -> Result<(), Error> {
        self.0.write_all(&[value])?;
        Ok(())
    }

    fn write_slice(&mut self, bytes: &[u8]) -> Result<(), Error> {
        self.0.write_all(bytes)?;
        Ok(())
    }
}

struct BufMutOutput<'a, B: BufMut + ?Sized>(&'a mut B);

impl<B: BufMut + ?Sized> Output for BufMutOutput<'_, B> {
    fn write_u8(&mut self, value: u8) -> Result<(), Error> {
        self.0.put_u8(value);
        Ok(())
    }

    fn write_slice(&mut self, bytes: &[u8]) -> Result<(), Error> {
        self.0.put_slice(bytes);
        Ok(())
    }
}

fn write_disk_inner(out: &mut impl Output, name: &str, tag: &Tag) -> Result<(), Error> {
    out.write_u8(tag.type_id())?;
    write_mutf8(out, name)?;
    write_payload(out, tag)
}

fn write_network_inner(out: &mut impl Output, tag: &Tag) -> Result<(), Error> {
    out.write_u8(tag.type_id())?;
    write_payload(out, tag)
}

fn write_mutf8(out: &mut impl Output, text: &str) -> Result<(), Error> {
    if mutf8::is_utf8_identical(text) {
        let len = u16::try_from(text.len()).map_err(|_| Error::StringTooLong(text.len()))?;
        out.write_u16(len)?;
        return out.write_slice(text.as_bytes());
    }
    let mut encoded = Vec::new();
    let len = mutf8::encode_into(text, &mut encoded)?;
    out.write_u16(len)?;
    out.write_slice(&encoded)
}

fn write_length(out: &mut impl Output, len: usize) -> Result<(), Error> {
    let len_i32 = i32::try_from(len).map_err(|_| Error::LengthTooLong(len))?;
    out.write_i32(len_i32)
}

enum WriteFrame<'a> {
    List(std::slice::Iter<'a, Tag>),
    CompoundList(std::slice::Iter<'a, Tag>),
    Compound(std::slice::Iter<'a, (Box<str>, Tag)>),
    WrapperEnd,
}

/// Encodes a tag payload iteratively so deep nesting (up to 512 containers)
/// uses O(1) call stack.
fn write_payload(out: &mut impl Output, root: &Tag) -> Result<(), Error> {
    let mut stack: Vec<WriteFrame<'_>> = Vec::new();
    let mut current = Some(root);

    loop {
        if let Some(tag) = current.take() {
            match tag {
                Tag::Byte(v) => out.write_i8(*v)?,
                Tag::Short(v) => out.write_i16(*v)?,
                Tag::Int(v) => out.write_i32(*v)?,
                Tag::Long(v) => out.write_i64(*v)?,
                Tag::Float(v) => out.write_f32(*v)?,
                Tag::Double(v) => out.write_f64(*v)?,
                Tag::ByteArray(values) => write_byte_array(out, values)?,
                Tag::String(text) => write_mutf8(out, text)?,
                Tag::IntArray(values) => write_int_array(out, values)?,
                Tag::LongArray(values) => write_long_array(out, values)?,
                Tag::List(items) => {
                    let elem_type = identify_list_element_type(items);
                    out.write_u8(elem_type)?;
                    write_length(out, items.len())?;
                    if !items.is_empty() {
                        if elem_type == TagKind::Compound.id() {
                            stack.push(WriteFrame::CompoundList(items.iter()));
                        } else {
                            stack.push(WriteFrame::List(items.iter()));
                        }
                    }
                }
                Tag::Compound(compound) => {
                    stack.push(WriteFrame::Compound(compound.entries().iter()));
                }
            }
        }

        match stack.last_mut() {
            None => return Ok(()),
            Some(WriteFrame::List(iter)) => {
                if let Some(item) = iter.next() {
                    current = Some(item);
                } else {
                    stack.pop();
                }
            }
            Some(WriteFrame::CompoundList(iter)) => {
                if let Some(item) = iter.next() {
                    match item {
                        Tag::Compound(compound) if !compound.is_list_wrapper() => {
                            stack.push(WriteFrame::Compound(compound.entries().iter()));
                        }
                        other => {
                            out.write_u8(other.type_id())?;
                            out.write_u16(0)?;
                            stack.push(WriteFrame::WrapperEnd);
                            current = Some(other);
                        }
                    }
                } else {
                    stack.pop();
                }
            }
            Some(WriteFrame::Compound(iter)) => {
                if let Some((name, tag)) = iter.next() {
                    out.write_u8(tag.type_id())?;
                    write_mutf8(out, name)?;
                    current = Some(tag);
                } else {
                    stack.pop();
                    out.write_u8(TAG_END)?;
                }
            }
            Some(WriteFrame::WrapperEnd) => {
                stack.pop();
                out.write_u8(TAG_END)?;
            }
        }
    }
}

fn write_byte_array(out: &mut impl Output, values: &[i8]) -> Result<(), Error> {
    write_length(out, values.len())?;
    let mut buf = [0u8; 4096];
    for chunk in values.chunks(buf.len()) {
        for (dst, &src) in buf.iter_mut().zip(chunk) {
            *dst = src as u8;
        }
        out.write_slice(&buf[..chunk.len()])?;
    }
    Ok(())
}

fn write_int_array(out: &mut impl Output, values: &[i32]) -> Result<(), Error> {
    write_length(out, values.len())?;
    let mut buf = [0u8; 4096];
    for chunk in values.chunks(buf.len() / 4) {
        for (dst, &src) in buf.as_chunks_mut::<4>().0.iter_mut().zip(chunk) {
            *dst = src.to_be_bytes();
        }
        out.write_slice(&buf[..chunk.len() * 4])?;
    }
    Ok(())
}

fn write_long_array(out: &mut impl Output, values: &[i64]) -> Result<(), Error> {
    write_length(out, values.len())?;
    let mut buf = [0u8; 4096];
    for chunk in values.chunks(buf.len() / 8) {
        for (dst, &src) in buf.as_chunks_mut::<8>().0.iter_mut().zip(chunk) {
            *dst = src.to_be_bytes();
        }
        out.write_slice(&buf[..chunk.len() * 8])?;
    }
    Ok(())
}

fn identify_list_element_type(items: &[Tag]) -> u8 {
    let mut homogeneous = TAG_END;
    for item in items {
        let id = item.type_id();
        if homogeneous == TAG_END {
            homogeneous = id;
        } else if homogeneous != id {
            return TagKind::Compound.id();
        }
    }
    homogeneous
}
