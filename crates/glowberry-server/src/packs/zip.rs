//! The ZIP central directory and the stored or deflated metadata entry.

use std::{
    fs::File,
    io::{self, Read, Seek, SeekFrom},
    path::Path,
};

use flate2::{Crc, Decompress, FlushDecompress, Status};

const END_RECORD: usize = 22;
const MAX_COMMENT: usize = u16::MAX as usize;
const MAX_DIRECTORY: u64 = 32 << 20;
const ZIP64_U32: u64 = u32::MAX as u64;
const ZIP64_U16: u64 = u16::MAX as u64;
const DATA_DESCRIPTOR: u16 = 1 << 3;

pub struct Archive {
    file: File,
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

fn read_at(file: &mut File, offset: u64, bytes: &mut [u8]) -> io::Result<()> {
    file.seek(SeekFrom::Start(offset))?;
    file.read_exact(bytes)
}

struct Directory {
    count: u64,
    size: u64,
    start: u64,
}

impl Directory {
    fn locate(file: &mut File, end: &[u8], offset: u64) -> io::Result<Self> {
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

    fn read(&self, file: &mut File) -> io::Result<Vec<Entry>> {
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

impl Archive {
    pub fn open(path: &Path) -> io::Result<Self> {
        let mut file = File::open(path)?;
        let len = file.metadata()?.len();
        let tail_len = len.min((END_RECORD + MAX_COMMENT) as u64);
        let tail_start = len - tail_len;
        let mut tail = vec![0; tail_len as usize];
        read_at(&mut file, tail_start, &mut tail)?;
        let mut error = invalid("not a ZIP archive");
        for (at, end) in tail.windows(END_RECORD).enumerate().rev() {
            if !end.starts_with(b"PK\x05\x06")
                || at + END_RECORD + usize::from(u16_at(end, 20)) != tail.len()
            {
                continue;
            }
            match Directory::locate(&mut file, end, tail_start + at as u64).and_then(|directory| {
                directory
                    .read(&mut file)
                    .map(|entries| (directory.start, entries))
            }) {
                Ok((directory_start, entries)) => {
                    return Ok(Self {
                        file,
                        directory_start,
                        entries,
                    });
                }
                Err(reason) => error = reason,
            }
        }
        Err(error)
    }

    /// Every file's path, as the archive spells it. Directories end in `/`.
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.entries.iter().map(|entry| &*entry.name)
    }

    /// Reads one metadata entry and checks its local header and contents.
    pub fn read(&mut self, name: &str, limit: u64) -> io::Result<Option<Vec<u8>>> {
        let mut matching = self.entries.iter().filter(|entry| &*entry.name == name);
        let Some(entry) = matching.next() else {
            return Ok(None);
        };
        if matching.next().is_some() {
            return Err(invalid("duplicate root pack.mcmeta"));
        }
        // Extra room for deflate overhead, with a bound on input as well as output.
        if entry.size > limit || entry.compressed > limit.saturating_mul(2) {
            return Err(invalid("the ZIP metadata entry is too large"));
        }
        if entry.flags & 0x2041 != 0 {
            return Err(invalid("the ZIP metadata entry is encrypted"));
        }
        let mut local = [0; 30];
        let Some(header_end) = entry
            .header
            .checked_add(local.len() as u64)
            .filter(|end| *end <= self.directory_start)
        else {
            return Err(invalid("truncated ZIP local header"));
        };
        read_at(&mut self.file, entry.header, &mut local)?;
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
            return Err(invalid("truncated ZIP metadata payload"));
        }
        let mut fields = vec![0; name_len + extra_len];
        self.file.read_exact(&mut fields)?;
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
                    "the ZIP local and central metadata sizes or CRC disagree",
                ));
            }
        }
        let mut data = vec![0; entry.compressed as usize];
        self.file.read_exact(&mut data)?;
        let contents = match entry.method {
            0 => data,
            8 => {
                let mut contents = vec![0; entry.size as usize + 1];
                let mut decoder = Decompress::new(false);
                let status = decoder
                    .decompress(&data, &mut contents, FlushDecompress::Finish)
                    .map_err(|_| invalid("damaged ZIP deflate stream"))?;
                if status != Status::StreamEnd || decoder.total_in() != entry.compressed {
                    return Err(invalid("unclean end of ZIP deflate stream"));
                }
                contents.truncate(decoder.total_out() as usize);
                contents
            }
            _ => return Err(invalid("the ZIP uses an unsupported compression method")),
        };
        let mut crc = Crc::new();
        crc.update(&contents);
        if contents.len() as u64 != entry.size || crc.sum() != entry.crc {
            return Err(invalid(
                "the ZIP metadata size or CRC does not match its contents",
            ));
        }
        Ok(Some(contents))
    }
}

#[cfg(test)]
pub(super) mod tests {
    use std::io::Write;

    use flate2::{Compression, write::DeflateEncoder};

    use super::*;

    /// Writes a zip of `files`, deflating every second one, the way any zip
    /// tool lays one out: local headers and data, then the directory.
    pub fn write_zip(path: &Path, files: &[(&str, &str)]) {
        let mut out = Vec::new();
        let mut directory = Vec::new();
        for (index, (name, contents)) in files.iter().enumerate() {
            let (method, data) = if index % 2 == 0 {
                (0u16, contents.as_bytes().to_vec())
            } else {
                let mut encoder = DeflateEncoder::new(Vec::new(), Compression::default());
                encoder.write_all(contents.as_bytes()).unwrap();
                (8u16, encoder.finish().unwrap())
            };
            let offset = out.len() as u32;
            let mut crc = Crc::new();
            crc.update(contents.as_bytes());
            let mut header = Vec::new();
            header.extend(
                [20u16, 0, method, 0, 0]
                    .into_iter()
                    .flat_map(u16::to_le_bytes),
            );
            header.extend(
                [crc.sum(), data.len() as u32, contents.len() as u32]
                    .into_iter()
                    .flat_map(u32::to_le_bytes),
            );
            header.extend((name.len() as u16).to_le_bytes());
            header.extend(0u16.to_le_bytes());
            out.extend(b"PK\x03\x04");
            out.extend(&header);
            out.extend(name.as_bytes());
            out.extend(&data);
            directory.extend(b"PK\x01\x02");
            directory.extend(20u16.to_le_bytes());
            directory.extend(&header);
            directory.extend([0u8; 10]);
            directory.extend(offset.to_le_bytes());
            directory.extend(name.as_bytes());
        }
        let start = out.len() as u32;
        out.extend(&directory);
        out.extend(b"PK\x05\x06");
        out.extend([0u8; 4]);
        out.extend((files.len() as u16).to_le_bytes());
        out.extend((files.len() as u16).to_le_bytes());
        out.extend((directory.len() as u32).to_le_bytes());
        out.extend(start.to_le_bytes());
        out.extend(0u16.to_le_bytes());
        std::fs::write(path, out).unwrap();
    }

    /// Python's `zipfile` wrote this archive, so the reader is checked against
    /// a zip it didn't lay out itself: `a.txt` stored and `b/c.txt` deflated.
    const FOREIGN: &[u8] = include_bytes!("fixture.zip");

    #[test]
    fn reads_stored_and_deflated_files() {
        let dir = std::env::temp_dir().join(format!("glowberry-zip-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let ours = dir.join("ours.zip");
        write_zip(
            &ours,
            &[("a.txt", "stored"), ("b/c.txt", "deflated deflated")],
        );
        let foreign = dir.join("foreign.zip");
        std::fs::write(&foreign, FOREIGN).unwrap();
        for path in [&ours, &foreign] {
            let mut archive = Archive::open(path).unwrap();
            let names: Vec<_> = archive.names().filter(|n| !n.ends_with('/')).collect();
            assert_eq!(names, ["a.txt", "b/c.txt"]);
            assert_eq!(archive.read("a.txt", 64).unwrap().unwrap(), b"stored");
            assert_eq!(
                archive.read("b/c.txt", 64).unwrap().unwrap(),
                b"deflated deflated"
            );
            assert!(archive.read("missing", 64).unwrap().is_none());
            assert!(archive.read("b/c.txt", 4).is_err(), "over the size limit");
        }
        std::fs::write(dir.join("not.zip"), b"plain text").unwrap();
        assert!(Archive::open(&dir.join("not.zip")).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn rejects_duplicate_root_metadata() {
        let server = super::super::tests::Server::new("zip-duplicate");
        let path = server.0.join("duplicate.zip");
        write_zip(
            &path,
            &[("pack.mcmeta", "first"), ("pack.mcmeta", "second")],
        );
        let error = Archive::open(&path)
            .unwrap()
            .read("pack.mcmeta", 64)
            .unwrap_err();
        assert!(error.to_string().contains("duplicate"));
    }

    #[test]
    fn rejects_bad_header_payload_size_and_crc() {
        let server = super::super::tests::Server::new("zip-integrity");
        let path = server.0.join("integrity.zip");
        let original = include_bytes!("fixture-descriptor.zip");
        let central = original
            .windows(4)
            .position(|sig| sig == b"PK\x01\x02")
            .unwrap();
        for (label, offset, value, message) in [
            (
                "truncated local header",
                central + 42,
                central as u32 - 1,
                "local header",
            ),
            (
                "payload overlaps directory",
                central + 20,
                central as u32,
                "payload",
            ),
            (
                "truncated deflate stream",
                central + 20,
                u32_at(original, central + 20) - 1,
                "deflate stream",
            ),
            (
                "false output length",
                central + 24,
                u32_at(original, central + 24) + 1,
                "size or CRC",
            ),
            (
                "false CRC",
                central + 16,
                u32_at(original, central + 16) ^ 1,
                "size or CRC",
            ),
        ] {
            let mut damaged = *original;
            damaged[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
            std::fs::write(&path, damaged).unwrap();
            let error = Archive::open(&path)
                .unwrap()
                .read("pack.mcmeta", 256)
                .unwrap_err();
            assert!(error.to_string().contains(message), "{label}: {error}");
        }
    }

    #[test]
    fn rejects_disagreement_between_local_and_central_headers() {
        let server = super::super::tests::Server::new("zip-header-mismatch");
        let path = server.0.join("mismatch.zip");
        write_zip(&path, &[("pack.mcmeta", "metadata")]);
        let original = std::fs::read(&path).unwrap();
        for (offset, message) in [
            (8, "headers disagree"),
            (14, "sizes or CRC disagree"),
            (30, "file names disagree"),
        ] {
            let mut damaged = original.clone();
            damaged[offset] ^= 1;
            std::fs::write(&path, damaged).unwrap();
            let error = Archive::open(&path)
                .unwrap()
                .read("pack.mcmeta", 64)
                .unwrap_err();
            assert!(error.to_string().contains(message), "{error}");
        }
    }
}
