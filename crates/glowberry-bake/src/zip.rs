//! The ZIP central directory and its stored or deflated entries.

use std::io::{self, Read, Seek, SeekFrom, Write};

use flate2::{Crc, Decompress, FlushDecompress, Status};

const END_RECORD: usize = 22;
const MAX_COMMENT: usize = u16::MAX as usize;
const MAX_DIRECTORY: u64 = 32 << 20;
const ZIP64_U32: u64 = u32::MAX as u64;
const ZIP64_U16: u64 = u16::MAX as u64;
const DATA_DESCRIPTOR: u16 = 1 << 3;

pub struct Archive<R> {
    reader: R,
    directory_start: u64,
    entries: Vec<Entry>,
}

struct Entry {
    name: Box<str>,
    flags: u16,
    method: u16,
    crc: u32,
    compressed: u64,
    size: u64,
    header: u64,
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

fn u16_at(bytes: &[u8], at: usize) -> u16 {
    u16::from_le_bytes(bytes[at..at + 2].try_into().unwrap())
}

fn u32_at(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap())
}

fn u64_at(bytes: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(bytes[at..at + 8].try_into().unwrap())
}

fn read_at(file: &mut (impl Read + Seek), offset: u64, bytes: &mut [u8]) -> io::Result<()> {
    file.seek(SeekFrom::Start(offset))?;
    file.read_exact(bytes)
}

struct Directory {
    count: u64,
    size: u64,
    start: u64,
}

impl Directory {
    fn locate(file: &mut (impl Read + Seek), end: &[u8], offset: u64) -> io::Result<Self> {
        let disk = u16_at(end, 4);
        let start_disk = u16_at(end, 6);
        let disk_count = u64::from(u16_at(end, 8));
        let count = u64::from(u16_at(end, 10));
        let size = u64::from(u32_at(end, 12));
        let start = u64::from(u32_at(end, 16));
        if disk == 0 && start_disk == 0 && disk_count == count && start + size == offset {
            return Ok(Self { count, size, start });
        }

        // A ZIP64 locator sits immediately before the classic end record.
        let locator_start = offset
            .checked_sub(20)
            .ok_or_else(|| invalid("invalid ZIP end record"))?;
        let mut locator = [0; 20];
        read_at(file, locator_start, &mut locator)?;
        if !locator.starts_with(b"PK\x06\x07")
            || u32_at(&locator, 4) != 0
            || u32_at(&locator, 16) != 1
        {
            return Err(invalid("invalid or split ZIP directory"));
        }
        let extended_start = u64_at(&locator, 8);
        let mut extended = [0; 56];
        if extended_start
            .checked_add(56)
            .is_none_or(|end| end > locator_start)
        {
            return Err(invalid("invalid ZIP64 end record offset"));
        }
        read_at(file, extended_start, &mut extended)?;
        let extended_size = u64_at(&extended, 4);
        let fits = |classic, value, sentinel| classic == value || classic == sentinel;
        let directory = Self {
            count: u64_at(&extended, 32),
            size: u64_at(&extended, 40),
            start: u64_at(&extended, 48),
        };
        if !extended.starts_with(b"PK\x06\x06")
            || extended_size < 44
            || extended_start
                .checked_add(12)
                .and_then(|start| start.checked_add(extended_size))
                != Some(locator_start)
            || u32_at(&extended, 16) != 0
            || u32_at(&extended, 20) != 0
            || u64_at(&extended, 24) != directory.count
            || !fits(u64::from(disk), 0, ZIP64_U16)
            || !fits(u64::from(start_disk), 0, ZIP64_U16)
            || !fits(disk_count, directory.count, ZIP64_U16)
            || !fits(count, directory.count, ZIP64_U16)
            || !fits(size, directory.size, ZIP64_U32)
            || !fits(start, directory.start, ZIP64_U32)
            || directory.start.checked_add(directory.size) != Some(extended_start)
        {
            return Err(invalid("invalid or split ZIP64 directory"));
        }
        Ok(directory)
    }

    fn read(&self, file: &mut (impl Read + Seek)) -> io::Result<Vec<Entry>> {
        if self.size > MAX_DIRECTORY || self.count > self.size / 46 {
            return Err(invalid("the ZIP directory is too large or cut short"));
        }
        let mut directory = vec![0; self.size as usize];
        read_at(file, self.start, &mut directory)?;
        let mut entries = Vec::with_capacity(self.count as usize);
        let mut rest = directory.as_slice();
        for _ in 0..self.count {
            if rest.len() < 46 || !rest.starts_with(b"PK\x01\x02") {
                return Err(invalid("the ZIP directory is damaged"));
            }
            let name_end = 46 + usize::from(u16_at(rest, 28));
            let extra_end = name_end + usize::from(u16_at(rest, 30));
            let next = extra_end + usize::from(u16_at(rest, 32));
            if next > rest.len() {
                return Err(invalid("the ZIP directory is damaged"));
            }
            let [size, compressed, header, disk] = extended_fields(
                &rest[name_end..extra_end],
                [
                    (u64::from(u32_at(rest, 24)), ZIP64_U32),
                    (u64::from(u32_at(rest, 20)), ZIP64_U32),
                    (u64::from(u32_at(rest, 42)), ZIP64_U32),
                    (u64::from(u16_at(rest, 34)), ZIP64_U16),
                ],
            )?;
            if disk != 0 {
                return Err(invalid("split ZIP entries aren't supported"));
            }
            // A name that isn't UTF-8 can't be a resource path.
            if let Ok(name) = std::str::from_utf8(&rest[46..name_end]) {
                entries.push(Entry {
                    name: name.into(),
                    flags: u16_at(rest, 8),
                    method: u16_at(rest, 10),
                    crc: u32_at(rest, 16),
                    compressed,
                    size,
                    header,
                });
            }
            rest = &rest[next..];
        }
        if !rest.is_empty()
            && !(rest.len() >= 6
                && rest.starts_with(b"PK\x05\x05")
                && rest.len() == 6 + usize::from(u16_at(rest, 4)))
        {
            return Err(invalid("unexpected data after the ZIP directory"));
        }
        Ok(entries)
    }
}

/// ZIP64 puts only the fields marked with a sentinel in the extra record,
/// in a fixed order. The disk number takes four bytes and the rest eight.
fn extended_fields<const N: usize>(
    mut extra: &[u8],
    fields: [(u64, u64); N],
) -> io::Result<[u64; N]> {
    let mut values = fields.map(|(value, _)| value);
    if !fields.iter().any(|(value, sentinel)| value == sentinel) {
        return Ok(values);
    }
    while extra.len() >= 4 {
        let end = 4 + usize::from(u16_at(extra, 2));
        let record = extra
            .get(4..end)
            .ok_or_else(|| invalid("damaged ZIP extra field"))?;
        if u16_at(extra, 0) == 1 {
            let mut offset = 0;
            for ((value, sentinel), output) in fields.into_iter().zip(&mut values) {
                if value != sentinel {
                    continue;
                }
                let width = if sentinel == ZIP64_U16 { 4 } else { 8 };
                if offset + width > record.len() {
                    return Err(invalid("truncated ZIP64 extra field"));
                }
                *output = if width == 4 {
                    u64::from(u32_at(record, offset))
                } else {
                    u64_at(record, offset)
                };
                offset += width;
            }
            return Ok(values);
        }
        extra = &extra[end..];
    }
    Err(invalid("missing ZIP64 extra field"))
}

impl<R: Read + Seek> Archive<R> {
    pub fn open(mut reader: R) -> io::Result<Self> {
        let len = reader.seek(SeekFrom::End(0))?;
        let tail_len = len.min((END_RECORD + MAX_COMMENT) as u64);
        let tail_start = len - tail_len;
        let mut tail = vec![0; tail_len as usize];
        read_at(&mut reader, tail_start, &mut tail)?;
        let mut error = invalid("not a ZIP archive");
        for (at, end) in tail.windows(END_RECORD).enumerate().rev() {
            if !end.starts_with(b"PK\x05\x06")
                || at + END_RECORD + usize::from(u16_at(end, 20)) != tail.len()
            {
                continue;
            }
            match Directory::locate(&mut reader, end, tail_start + at as u64).and_then(
                |directory| {
                    directory
                        .read(&mut reader)
                        .map(|entries| (directory.start, entries))
                },
            ) {
                Ok((directory_start, mut entries)) => {
                    entries.sort_unstable_by(|a, b| a.name.cmp(&b.name));
                    return Ok(Self {
                        reader,
                        directory_start,
                        entries,
                    });
                }
                Err(reason) => error = reason,
            }
        }
        Err(error)
    }

    /// Every path in sorted order. Directories end in `/`.
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.entries.iter().map(|entry| &*entry.name)
    }

    pub(crate) fn under<'a>(&'a self, prefix: &'a str) -> impl Iterator<Item = &'a str> {
        let start = self.entries.partition_point(|entry| &*entry.name < prefix);
        self.entries[start..]
            .iter()
            .map_while(move |entry| entry.name.strip_prefix(prefix))
    }

    /// Reads one entry and checks its local header and contents.
    pub fn read(&mut self, name: &str, limit: u64) -> io::Result<Option<Vec<u8>>> {
        let mut data = Vec::new();
        Ok(self.copy(name, limit, &mut data)?.then_some(data))
    }

    /// Writes one checked entry to a scratch output, returning false if it
    /// is absent. On failure the output may hold part of the entry.
    pub fn copy(&mut self, name: &str, limit: u64, out: &mut impl Write) -> io::Result<bool> {
        let index = self.entries.partition_point(|entry| &*entry.name < name);
        let Some(entry) = self.entries.get(index).filter(|entry| &*entry.name == name) else {
            return Ok(false);
        };
        if self
            .entries
            .get(index + 1)
            .is_some_and(|entry| &*entry.name == name)
        {
            return Err(invalid("duplicate ZIP entry"));
        }
        // Extra room for deflate overhead, with a bound on input as well as output.
        if entry.size > limit || entry.compressed > limit.saturating_mul(2) {
            return Err(invalid("the ZIP entry entry is too large"));
        }
        if entry.flags & 0x2041 != 0 {
            return Err(invalid("the ZIP entry entry is encrypted"));
        }
        let mut local = [0; 30];
        let Some(header_end) = entry
            .header
            .checked_add(local.len() as u64)
            .filter(|end| *end <= self.directory_start)
        else {
            return Err(invalid("truncated ZIP local header"));
        };
        read_at(&mut self.reader, entry.header, &mut local)?;
        if !local.starts_with(b"PK\x03\x04")
            || u16_at(&local, 6) != entry.flags
            || u16_at(&local, 8) != entry.method
        {
            return Err(invalid("the ZIP local and central headers disagree"));
        }
        let name_len = usize::from(u16_at(&local, 26));
        let extra_len = usize::from(u16_at(&local, 28));
        let data_start = header_end + (name_len + extra_len) as u64;
        if data_start
            .checked_add(entry.compressed)
            .is_none_or(|end| end > self.directory_start)
        {
            return Err(invalid("truncated ZIP entry payload"));
        }
        let mut fields = vec![0; name_len + extra_len];
        self.reader.read_exact(&mut fields)?;
        if &fields[..name_len] != name.as_bytes() {
            return Err(invalid("the ZIP local and central file names disagree"));
        }
        // A streaming writer leaves the CRC and sizes for the data descriptor
        // and central directory, since it writes the local header first.
        if entry.flags & DATA_DESCRIPTOR == 0 {
            let [size, compressed] = extended_fields(
                &fields[name_len..],
                [
                    (u64::from(u32_at(&local, 22)), ZIP64_U32),
                    (u64::from(u32_at(&local, 18)), ZIP64_U32),
                ],
            )?;
            if size != entry.size
                || compressed != entry.compressed
                || u32_at(&local, 14) != entry.crc
            {
                return Err(invalid(
                    "the ZIP local and central entry sizes or CRC disagree",
                ));
            }
        }
        let mut crc = Crc::new();
        let mut write = |bytes: &[u8]| -> io::Result<()> {
            crc.update(bytes);
            out.write_all(bytes)
        };
        let mut input = [0; 32 * 1024];
        match entry.method {
            0 if entry.compressed == entry.size => {
                let mut remaining = entry.size;
                while remaining > 0 {
                    let len = remaining.min(input.len() as u64) as usize;
                    self.reader.read_exact(&mut input[..len])?;
                    write(&input[..len])?;
                    remaining -= len as u64;
                }
            }
            0 => {
                return Err(invalid(
                    "the ZIP entry size or CRC does not match its contents",
                ));
            }
            8 => {
                let mut decoder = Decompress::new(false);
                let mut output = [0; 32 * 1024];
                let mut remaining = entry.compressed;
                'inflate: loop {
                    let len = remaining.min(input.len() as u64) as usize;
                    self.reader.read_exact(&mut input[..len])?;
                    remaining -= len as u64;
                    let mut pending = &input[..len];
                    loop {
                        let before_in = decoder.total_in();
                        let before_out = decoder.total_out();
                        let status = decoder
                            .decompress(pending, &mut output, FlushDecompress::None)
                            .map_err(|_| invalid("damaged ZIP deflate stream"))?;
                        let consumed = (decoder.total_in() - before_in) as usize;
                        let produced = (decoder.total_out() - before_out) as usize;
                        if decoder.total_out() > entry.size {
                            return Err(invalid(
                                "the ZIP entry size or CRC does not match its contents",
                            ));
                        }
                        write(&output[..produced])?;
                        pending = &pending[consumed..];
                        if status == Status::StreamEnd {
                            if decoder.total_in() != entry.compressed {
                                return Err(invalid("unclean end of ZIP deflate stream"));
                            }
                            break 'inflate;
                        }
                        if pending.is_empty() && remaining > 0 {
                            break;
                        }
                        if consumed == 0 && produced == 0 {
                            return Err(invalid("unclean end of ZIP deflate stream"));
                        }
                    }
                }
                if decoder.total_out() != entry.size {
                    return Err(invalid(
                        "the ZIP entry size or CRC does not match its contents",
                    ));
                }
            }
            _ => return Err(invalid("the ZIP uses an unsupported compression method")),
        }
        if crc.sum() != entry.crc {
            return Err(invalid(
                "the ZIP entry size or CRC does not match its contents",
            ));
        }
        Ok(true)
    }
}
