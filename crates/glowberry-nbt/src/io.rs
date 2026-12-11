use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::io::{self, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use bytes::BufMut;
use flate2::Compression;
use flate2::read::{GzDecoder, ZlibDecoder};
use flate2::write::{GzEncoder, ZlibEncoder};

use crate::limits::cost;
use crate::{Accounter, Compound, Error, Limits, Tag, TagKind, mutf8};

/// Cap on initial `Vec::with_capacity` for lists (64 * 24 B = 1.5 KiB) so
/// deeply nested truncated lists cannot reserve megabytes before failing.
const MAX_LIST_INITIAL_CAPACITY: usize = 64;

/// Cap on initial byte reservation for primitive arrays (ByteArray, IntArray,
/// LongArray) when decoding from streams.
const MAX_ARRAY_INITIAL_BYTES: usize = 4096;

/// Above this many entries in a single compound during decoding, switch to a
/// temporary hash map so duplicate-key checks stay O(1) against adversarial
/// inputs.
const COMPOUND_LINEAR_LIMIT: usize = 32;

const TAG_END: u8 = 0;

/// Canonical quiet NaN bit patterns written by Java's `DataOutputStream`.
const CANONICAL_F32_NAN_BITS: u32 = 0x7fc0_0000;
const CANONICAL_F64_NAN_BITS: u64 = 0x7ff8_0000_0000_0000;

static TEMP_FILE_COUNTER: AtomicU64 = AtomicU64::new(0);

// ---------------------------------------------------------------------------
// Public read API (disk, network, compressed streams and files)
// ---------------------------------------------------------------------------

/// Reads a named disk root tag (`type`, `name`, `payload`) from a stream.
/// Returns [`Error::UnexpectedEndTag`] if the root type byte is `0`.
pub fn read_disk(reader: impl Read, limits: Limits) -> Result<(String, Tag), Error> {
    let mut accounter = Accounter::new(limits);
    read_disk_with_accounter(reader, &mut accounter)
}

/// Reads a named disk root tag using an existing [`Accounter`].
pub fn read_disk_with_accounter(
    reader: impl Read,
    accounter: &mut Accounter,
) -> Result<(String, Tag), Error> {
    read_disk_optional_with_accounter(reader, accounter)?.ok_or(Error::UnexpectedEndTag)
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
    read_disk_optional_slice_with_accounter(input, accounter)?.ok_or(Error::UnexpectedEndTag)
}

/// Reads an optional named disk root tag. A standalone `TAG_End` yields `Ok(None)`.
pub fn read_disk_optional(
    reader: impl Read,
    limits: Limits,
) -> Result<Option<(String, Tag)>, Error> {
    let mut accounter = Accounter::new(limits);
    read_disk_optional_with_accounter(reader, &mut accounter)
}

/// Reads an optional named disk root tag using an existing [`Accounter`].
pub fn read_disk_optional_with_accounter(
    reader: impl Read,
    accounter: &mut Accounter,
) -> Result<Option<(String, Tag)>, Error> {
    let mut input = ReadInput(reader);
    read_disk_inner(&mut input, accounter)
}

/// Reads an optional named disk root tag from a byte slice, advancing `input`.
pub fn read_disk_optional_slice(
    input: &mut &[u8],
    limits: Limits,
) -> Result<Option<(String, Tag)>, Error> {
    let mut accounter = Accounter::new(limits);
    read_disk_optional_slice_with_accounter(input, &mut accounter)
}

/// Reads an optional named disk root tag from a byte slice using an existing
/// [`Accounter`].
pub fn read_disk_optional_slice_with_accounter(
    input: &mut &[u8],
    accounter: &mut Accounter,
) -> Result<Option<(String, Tag)>, Error> {
    let mut cursor = SliceInput(input);
    read_disk_inner(&mut cursor, accounter)
}

/// Reads a disk root compound, skipping the ignored root name bytes without
/// decoding or allocating them.
pub fn read_disk_compound(reader: impl Read, limits: Limits) -> Result<Compound, Error> {
    let mut accounter = Accounter::new(limits);
    read_disk_compound_with_accounter(reader, &mut accounter)
}

/// Reads a disk root compound using an existing [`Accounter`], skipping the
/// ignored root name bytes.
pub fn read_disk_compound_with_accounter(
    reader: impl Read,
    accounter: &mut Accounter,
) -> Result<Compound, Error> {
    let mut input = ReadInput(reader);
    read_disk_compound_inner(&mut input, accounter)
}

/// Reads a disk root compound from a byte slice, skipping the ignored root name
/// bytes and advancing `input`.
pub fn read_disk_compound_slice(input: &mut &[u8], limits: Limits) -> Result<Compound, Error> {
    let mut accounter = Accounter::new(limits);
    read_disk_compound_slice_with_accounter(input, &mut accounter)
}

/// Reads a disk root compound from a byte slice using an existing [`Accounter`],
/// skipping the ignored root name bytes and advancing `input`.
pub fn read_disk_compound_slice_with_accounter(
    input: &mut &[u8],
    accounter: &mut Accounter,
) -> Result<Compound, Error> {
    let mut cursor = SliceInput(input);
    read_disk_compound_inner(&mut cursor, accounter)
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

/// Reads an optional nameless network root tag. A zero type byte yields `Ok(None)`.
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
///
/// Strings exceeding 65,535 modified UTF-8 bytes are written as empty strings.
pub fn write_disk(writer: impl Write, name: &str, tag: &Tag) -> Result<(), Error> {
    let mut out = WriteOutput(writer);
    write_disk_inner(&mut out, name, tag, WriteMode::DiskFallback)
}

/// Writes a named disk root tag into a [`BufMut`], with the same string fallback as [`write_disk`].
pub fn write_disk_buf(out: &mut impl BufMut, name: &str, tag: &Tag) -> Result<(), Error> {
    let mut sink = BufMutOutput(out);
    write_disk_inner(&mut sink, name, tag, WriteMode::DiskFallback)
}

/// Encodes a named disk root tag into a `Vec<u8>`, with the same string fallback as [`write_disk`].
pub fn to_disk_bytes(name: &str, tag: &Tag) -> Result<Vec<u8>, Error> {
    let mut buf = Vec::new();
    write_disk_buf(&mut buf, name, tag)?;
    Ok(buf)
}

/// Writes a nameless network root tag (`type`, `payload`) to `writer`.
pub fn write_network(writer: impl Write, tag: &Tag) -> Result<(), Error> {
    let mut out = WriteOutput(writer);
    write_network_inner(&mut out, tag, WriteMode::Strict)
}

/// Writes an optional nameless network root tag (`0` when `None`) to `writer`.
pub fn write_network_optional(writer: impl Write, tag: Option<&Tag>) -> Result<(), Error> {
    let mut out = WriteOutput(writer);
    match tag {
        Some(tag) => write_network_inner(&mut out, tag, WriteMode::Strict),
        None => out.write_u8(TAG_END),
    }
}

/// Writes a nameless network root tag into a [`BufMut`].
pub fn write_network_buf(out: &mut impl BufMut, tag: &Tag) -> Result<(), Error> {
    let mut sink = BufMutOutput(out);
    write_network_inner(&mut sink, tag, WriteMode::Strict)
}

/// Writes an optional nameless network root tag (`0` when `None`) into a [`BufMut`].
pub fn write_network_optional_buf(out: &mut impl BufMut, tag: Option<&Tag>) -> Result<(), Error> {
    let mut sink = BufMutOutput(out);
    match tag {
        Some(tag) => write_network_inner(&mut sink, tag, WriteMode::Strict),
        None => sink.write_u8(TAG_END),
    }
}

/// Infallible network encoder backing [`Tag::write_network`].
pub(crate) fn write_network_buf_infallible(out: &mut impl BufMut, tag: &Tag) {
    let mut sink = BufMutOutput(out);
    let result = write_network_inner(&mut sink, tag, WriteMode::Infallible);
    debug_assert!(result.is_ok());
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

/// Atomically writes an uncompressed disk NBT file.
///
/// Encodes into memory first, then writes a temporary file in the same
/// directory, fsyncs it and renames it over `path` so a failure never
/// truncates or corrupts an existing file.
pub fn write_file(path: impl AsRef<Path>, name: &str, tag: &Tag) -> Result<(), Error> {
    write_file_atomic(path.as_ref(), |buf| write_disk(buf, name, tag))
}

/// Atomically writes a gzip-compressed disk NBT file (such as `level.dat`).
pub fn write_gzip_file(path: impl AsRef<Path>, name: &str, tag: &Tag) -> Result<(), Error> {
    write_file_atomic(path.as_ref(), |buf| write_disk_gzip(buf, name, tag))
}

/// Atomically writes a zlib-compressed disk NBT file.
pub fn write_zlib_file(path: impl AsRef<Path>, name: &str, tag: &Tag) -> Result<(), Error> {
    write_file_atomic(path.as_ref(), |buf| write_disk_zlib(buf, name, tag))
}

fn write_file_atomic(
    path: &Path,
    encode: impl FnOnce(&mut Vec<u8>) -> Result<(), Error>,
) -> Result<(), Error> {
    let mut encoded = Vec::new();
    encode(&mut encoded)?;

    let parent = match path.parent() {
        Some(dir) if !dir.as_os_str().is_empty() => dir,
        _ => Path::new("."),
    };
    let stem = path.file_name().and_then(|n| n.to_str()).unwrap_or("nbt");
    let pid = std::process::id();

    let (mut tmp_file, tmp_path) = create_temp_file(parent, stem, pid)?;
    let write_res = (|| -> io::Result<()> {
        tmp_file.write_all(&encoded)?;
        tmp_file.sync_all()?;
        drop(tmp_file);
        std::fs::rename(&tmp_path, path)
    })();

    if let Err(err) = write_res {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(Error::Io(err));
    }
    Ok(())
}

fn create_temp_file(parent: &Path, stem: &str, pid: u32) -> io::Result<(File, PathBuf)> {
    for _ in 0..1024 {
        let seq = TEMP_FILE_COUNTER.fetch_add(1, Ordering::Relaxed);
        let candidate = parent.join(format!(".{stem}.{pid}.{seq}.tmp"));
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&candidate)
        {
            Ok(file) => return Ok((file, candidate)),
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(err),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "could not create unique temporary NBT file",
    ))
}

// ---------------------------------------------------------------------------
// Internal reader plumbing
// ---------------------------------------------------------------------------

trait Input {
    fn read_exact(&mut self, buf: &mut [u8]) -> Result<(), Error>;

    /// Returns the exact number of remaining bytes when reading from an
    /// in-memory slice, used to bound collection pre-allocations.
    fn remaining_hint(&self) -> Option<usize> {
        None
    }

    /// Discards `len` raw bytes without decoding or heap-allocating.
    fn skip_bytes(&mut self, mut len: usize) -> Result<(), Error> {
        let mut scratch = [0u8; 256];
        while len > 0 {
            let chunk = len.min(scratch.len());
            self.read_exact(&mut scratch[..chunk])?;
            len -= chunk;
        }
        Ok(())
    }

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

    fn remaining_hint(&self) -> Option<usize> {
        Some(self.0.len())
    }

    fn skip_bytes(&mut self, len: usize) -> Result<(), Error> {
        if self.0.len() < len {
            return Err(Error::UnexpectedEof);
        }
        *self.0 = &self.0[len..];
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
) -> Result<Option<(String, Tag)>, Error> {
    let type_id = input.read_u8()?;
    if type_id == TAG_END {
        return Ok(None);
    }
    let kind = TagKind::from_id(type_id).ok_or(Error::UnknownTagType(type_id))?;
    // Return the root name without counting it towards the quota.
    let name_len = usize::from(input.read_u16()?);
    let (name, _) = input.read_mutf8(name_len)?;
    let tag = read_payload(input, kind, accounter)?;
    Ok(Some((name, tag)))
}

fn read_disk_compound_inner(
    input: &mut impl Input,
    accounter: &mut Accounter,
) -> Result<Compound, Error> {
    let type_id = input.read_u8()?;
    if type_id == TAG_END {
        return Err(Error::UnexpectedEndTag);
    }
    let kind = TagKind::from_id(type_id).ok_or(Error::UnknownTagType(type_id))?;
    if kind != TagKind::Compound {
        return Err(Error::RootNotCompound(kind));
    }
    // Skip the ignored root name bytes without decoding or allocating.
    let name_len = usize::from(input.read_u16()?);
    input.skip_bytes(name_len)?;
    let tag = read_payload(input, TagKind::Compound, accounter)?;
    Ok(tag.into_compound().expect("root compound tag"))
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
                    // Vanilla normalises -0.0 to +0.0.
                    let v = input.read_f32()?;
                    completed = Some(Tag::Float(if v == 0.0 { 0.0 } else { v }));
                }
                TagKind::Double => {
                    accounter.account_bytes(cost::DOUBLE)?;
                    // Vanilla normalises -0.0 to +0.0.
                    let v = input.read_f64()?;
                    completed = Some(Tag::Double(if v == 0.0 { 0.0 } else { v }));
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
                    if elem_type_id == TAG_END && count > 0 {
                        return Err(Error::MissingListElementType(count as i32));
                    }
                    accounter.account_elements(cost::LIST_ELEMENT, count)?;
                    if count == 0 {
                        // Vanilla accepts empty lists with any element type id
                        // (including unknown ids) because no element is loaded.
                        accounter.pop_depth();
                        completed = Some(Tag::List(Box::new([])));
                    } else {
                        let elem_kind = TagKind::from_id(elem_type_id)
                            .ok_or(Error::UnknownTagType(elem_type_id))?;
                        let initial_cap = list_initial_capacity(
                            count,
                            elem_kind,
                            input.remaining_hint(),
                            accounter.remaining_bytes(),
                        );
                        stack.push(ReadFrame::List {
                            elem_kind,
                            remaining: count,
                            items: Vec::with_capacity(initial_cap),
                        });
                        next_kind = Some(elem_kind);
                        continue;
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

fn min_element_cost(kind: TagKind) -> u64 {
    match kind {
        TagKind::Byte => cost::BYTE,
        TagKind::Short => cost::SHORT,
        TagKind::Int => cost::INT,
        TagKind::Long => cost::LONG,
        TagKind::Float => cost::FLOAT,
        TagKind::Double => cost::DOUBLE,
        TagKind::ByteArray => cost::BYTE_ARRAY,
        TagKind::String => cost::STRING,
        TagKind::List => cost::LIST,
        TagKind::Compound => cost::COMPOUND,
        TagKind::IntArray => cost::INT_ARRAY,
        TagKind::LongArray => cost::LONG_ARRAY,
    }
}

fn min_element_wire_bytes(kind: TagKind) -> usize {
    match kind {
        TagKind::Byte => 1,
        TagKind::Short => 2,
        TagKind::Int => 4,
        TagKind::Long => 8,
        TagKind::Float => 4,
        TagKind::Double => 8,
        TagKind::ByteArray => 4,
        TagKind::String => 2,
        TagKind::List => 5,
        TagKind::Compound => 1,
        TagKind::IntArray => 4,
        TagKind::LongArray => 4,
    }
}

/// Bounds a list's initial `Vec` reservation by the hard cap, what the
/// remaining byte quota can pay for, and (for slices) what fits in the
/// remaining wire bytes.
fn list_initial_capacity(
    count: usize,
    elem_kind: TagKind,
    remaining_input: Option<usize>,
    remaining_quota: u64,
) -> usize {
    let quota_cap =
        usize::try_from(remaining_quota / min_element_cost(elem_kind)).unwrap_or(usize::MAX);
    let input_cap = match remaining_input {
        Some(rem) => rem / min_element_wire_bytes(elem_kind),
        None => usize::MAX,
    };
    count
        .min(MAX_LIST_INITIAL_CAPACITY)
        .min(quota_cap)
        .min(input_cap)
}

fn array_initial_capacity(
    len: usize,
    elem_wire_bytes: usize,
    remaining_input: Option<usize>,
) -> usize {
    let hard_cap = MAX_ARRAY_INITIAL_BYTES / elem_wire_bytes;
    let input_cap = match remaining_input {
        Some(rem) => rem / elem_wire_bytes,
        None => usize::MAX,
    };
    len.min(hard_cap).min(input_cap)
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
    let mut out = Vec::with_capacity(array_initial_capacity(len, 1, input.remaining_hint()));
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
    let mut out = Vec::with_capacity(array_initial_capacity(len, 4, input.remaining_hint()));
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
    let mut out = Vec::with_capacity(array_initial_capacity(len, 8, input.remaining_hint()));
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
        // Java's DataOutputStream.writeFloat writes Float.floatToIntBits, which
        // collapses every NaN payload to canonical 0x7fc0_0000.
        let bits = if value.is_nan() {
            CANONICAL_F32_NAN_BITS
        } else {
            value.to_bits()
        };
        self.write_slice(&bits.to_be_bytes())
    }

    fn write_f64(&mut self, value: f64) -> Result<(), Error> {
        // Java's DataOutputStream.writeDouble writes Double.doubleToLongBits,
        // collapsing every NaN payload to canonical 0x7ff8_0000_0000_0000.
        let bits = if value.is_nan() {
            CANONICAL_F64_NAN_BITS
        } else {
            value.to_bits()
        };
        self.write_slice(&bits.to_be_bytes())
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum WriteMode {
    /// Strict network mode rejects oversized strings and collections.
    Strict,
    /// Vanilla disk mode writes strings over 65,535 MUTF-8 bytes as empty strings.
    DiskFallback,
    /// Infallible network mode (`Tag::write_network`): oversized strings fall
    /// back to `""` and collections over `i32::MAX` are clamped so encoding
    /// into a `BufMut` can never fail or panic.
    Infallible,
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

fn write_disk_inner(
    out: &mut impl Output,
    name: &str,
    tag: &Tag,
    mode: WriteMode,
) -> Result<(), Error> {
    out.write_u8(tag.type_id())?;
    write_mutf8(out, name, mode)?;
    write_payload(out, tag, mode)
}

fn write_network_inner(out: &mut impl Output, tag: &Tag, mode: WriteMode) -> Result<(), Error> {
    out.write_u8(tag.type_id())?;
    write_payload(out, tag, mode)
}

fn write_mutf8(out: &mut impl Output, text: &str, mode: WriteMode) -> Result<(), Error> {
    if mutf8::is_utf8_identical(text) {
        match u16::try_from(text.len()) {
            Ok(len) => {
                out.write_u16(len)?;
                return out.write_slice(text.as_bytes());
            }
            Err(_) if mode != WriteMode::Strict => return out.write_u16(0),
            Err(_) => return Err(Error::StringTooLong(text.len())),
        }
    }
    let mut encoded = Vec::new();
    match mutf8::encode_into(text, &mut encoded) {
        Ok(len) => {
            out.write_u16(len)?;
            out.write_slice(&encoded)
        }
        Err(Error::StringTooLong(_)) if mode != WriteMode::Strict => out.write_u16(0),
        Err(err) => Err(err),
    }
}

fn write_length(out: &mut impl Output, len: usize, mode: WriteMode) -> Result<usize, Error> {
    match i32::try_from(len) {
        Ok(len_i32) => {
            out.write_i32(len_i32)?;
            Ok(len)
        }
        Err(_) if mode == WriteMode::Infallible => {
            out.write_i32(i32::MAX)?;
            Ok(i32::MAX as usize)
        }
        Err(_) => Err(Error::LengthTooLong(len)),
    }
}

enum WriteFrame<'a> {
    List(std::slice::Iter<'a, Tag>),
    CompoundList(std::slice::Iter<'a, Tag>),
    Compound(std::slice::Iter<'a, (Box<str>, Tag)>),
    WrapperEnd,
}

/// Encodes a tag payload iteratively so deep nesting (up to 512 containers)
/// uses O(1) call stack.
fn write_payload(out: &mut impl Output, root: &Tag, mode: WriteMode) -> Result<(), Error> {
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
                Tag::ByteArray(values) => write_byte_array(out, values, mode)?,
                Tag::String(text) => write_mutf8(out, text, mode)?,
                Tag::IntArray(values) => write_int_array(out, values, mode)?,
                Tag::LongArray(values) => write_long_array(out, values, mode)?,
                Tag::List(items) => {
                    let count = items.len().min(if mode == WriteMode::Infallible {
                        i32::MAX as usize
                    } else {
                        usize::MAX
                    });
                    let slice = &items[..count];
                    let elem_type = identify_list_element_type(slice);
                    out.write_u8(elem_type)?;
                    write_length(out, slice.len(), mode)?;
                    if !slice.is_empty() {
                        if elem_type == TagKind::Compound.id() {
                            stack.push(WriteFrame::CompoundList(slice.iter()));
                        } else {
                            stack.push(WriteFrame::List(slice.iter()));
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
                        // Wrap non-compounds and `{ "": ... }` compounds under
                        // `""` so vanilla unwraps them to the original values.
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
                    write_mutf8(out, name, mode)?;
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

fn write_byte_array(out: &mut impl Output, values: &[i8], mode: WriteMode) -> Result<(), Error> {
    let count = write_length(out, values.len(), mode)?;
    let mut buf = [0u8; 4096];
    for chunk in values[..count].chunks(buf.len()) {
        for (dst, &src) in buf.iter_mut().zip(chunk) {
            *dst = src as u8;
        }
        out.write_slice(&buf[..chunk.len()])?;
    }
    Ok(())
}

fn write_int_array(out: &mut impl Output, values: &[i32], mode: WriteMode) -> Result<(), Error> {
    let count = write_length(out, values.len(), mode)?;
    let mut buf = [0u8; 4096];
    for chunk in values[..count].chunks(buf.len() / 4) {
        for (dst, &src) in buf.as_chunks_mut::<4>().0.iter_mut().zip(chunk) {
            *dst = src.to_be_bytes();
        }
        out.write_slice(&buf[..chunk.len() * 4])?;
    }
    Ok(())
}

fn write_long_array(out: &mut impl Output, values: &[i64], mode: WriteMode) -> Result<(), Error> {
    let count = write_length(out, values.len(), mode)?;
    let mut buf = [0u8; 4096];
    for chunk in values[..count].chunks(buf.len() / 8) {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn list_initial_capacity_is_bounded_by_cap_quota_and_input() {
        // Hard cap applies even on unlimited quota and unknown stream length.
        assert_eq!(
            list_initial_capacity(100_000, TagKind::Compound, None, u64::MAX),
            MAX_LIST_INITIAL_CAPACITY
        );
        // Tight remaining quota bounds capacity to what the quota can pay for.
        assert_eq!(
            list_initial_capacity(1000, TagKind::Compound, None, cost::COMPOUND * 3 + 10),
            3
        );
        // Known remaining slice bytes bound capacity on truncated input.
        assert_eq!(
            list_initial_capacity(1000, TagKind::List, Some(12), u64::MAX),
            2
        );
        assert_eq!(
            list_initial_capacity(1000, TagKind::Byte, Some(0), u64::MAX),
            0
        );
    }

    #[test]
    fn atomic_file_writer_preserves_existing_file_on_encode_or_rename_failure() {
        let dir =
            std::env::temp_dir().join(format!("glowberry-nbt-atomic-unit-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let target = dir.join("level.dat");
        std::fs::write(&target, b"original-bytes").unwrap();

        // Failing during encoding never touches the destination or creates a temp file.
        let err = write_file_atomic(&target, |_| Err(Error::LengthTooLong(usize::MAX)));
        assert!(matches!(err, Err(Error::LengthTooLong(_))));
        assert_eq!(std::fs::read(&target).unwrap(), b"original-bytes");
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);

        // Failing at rename (target is a directory) cleans up its temporary file.
        let subdir = dir.join("is-a-dir");
        std::fs::create_dir(&subdir).unwrap();
        let err = write_file_atomic(&subdir, |buf| {
            buf.extend_from_slice(b"payload");
            Ok(())
        });
        assert!(matches!(err, Err(Error::Io(_))));
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 2);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
