//! Region files: 32 x 32 chunks in one `r.<x>.<z>.mca`.
//!
//! The file is a list of 4 KiB sectors. Sector 0 holds each chunk's location
//! (a 3 byte sector index and a 1 byte sector count, big endian), sector 1 its
//! last save time in epoch seconds. A chunk's sectors start with a 4 byte
//! length, then its compression id, then the compressed NBT. A chunk that needs
//! 256 sectors or more lives in `c.<x>.<z>.mcc` beside the region, and its
//! region entry is a single sector with the compression id's high bit set.
//!
//! Writes follow vanilla's order so a crash never leaves a location pointing
//! at half-written data: new sectors first, then the header, and only then are
//! the old sectors released for reuse.

mod memory;
pub use memory::MemoryRegion;

#[cfg(unix)]
use std::os::unix::fs::FileExt;
use std::{
    fs::{self, File, OpenOptions},
    io::{ErrorKind, Write},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use tracing::warn;

use crate::{Compression, Error, ReadScratch, Result};

pub const SECTOR: usize = 4096;
const CHUNKS: usize = 1024;
const HEADER_SECTORS: usize = 2;
const EXTERNAL_FLAG: u8 = 0x80;
/// The sector count is one byte, so a chunk this big goes to a `.mcc` file.
const EXTERNAL_SECTORS: usize = 256;

fn index(x: i32, z: i32) -> usize {
    (x & 31) as usize + (z & 31) as usize * 32
}

/// A 24-bit sector index can address more than 4 GiB on a 32-bit host.
fn sector_offset(start: usize) -> u64 {
    start as u64 * SECTOR as u64
}

/// One open `.mca` file. Chunk positions are absolute; only their low five
/// bits pick the slot.
pub struct RegionFile {
    file: File,
    // Without positional IO, concurrent readers share the file cursor.
    #[cfg(not(unix))]
    cursor: std::sync::Mutex<()>,
    path: PathBuf,
    /// Sector index << 8 | sector count, or 0 for no chunk.
    locations: Box<[u32; CHUNKS]>,
    timestamps: Box<[u32; CHUNKS]>,
    /// One bit per sector in use, the header included.
    used: Vec<u64>,
    /// Whether the on-disk 8 KiB header needs a full rewrite (e.g. truncated
    /// or invalid locations cleared on open).
    header_dirty: bool,
    /// Wait for every write to reach the disk, in order.
    sync: bool,
    /// Something written has yet to be waited for.
    unsynced: bool,
}

impl RegionFile {
    /// Opens `path`, creating it if `create` is set. Returns `None` if it
    /// doesn't exist and `create` isn't set.
    pub fn open(path: &Path, create: bool) -> Result<Option<Self>> {
        let file = match OpenOptions::new()
            .read(true)
            .write(true)
            .create(create)
            .open(path)
        {
            Ok(file) => file,
            Err(e) if e.kind() == ErrorKind::NotFound && !create => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        let size = file.metadata()?.len();
        let mut header = vec![0u8; HEADER_SECTORS * SECTOR];
        let read = read_at_most(&file, &mut header, 0)?;
        if read != 0 && read != header.len() {
            warn!(path = %path.display(), read, "region file has a truncated header");
        }
        let mut header_dirty = read != 0 && read != header.len();
        let word = |at: usize| u32::from_be_bytes(header[at..at + 4].try_into().expect("4 bytes"));
        let mut region = Self {
            file,
            #[cfg(not(unix))]
            cursor: std::sync::Mutex::new(()),
            path: path.to_owned(),
            locations: Box::new(std::array::from_fn(|i| word(i * 4))),
            timestamps: Box::new(std::array::from_fn(|i| word(SECTOR + i * 4))),
            used: Vec::new(),
            header_dirty: false,
            sync: true,
            unsynced: false,
        };
        region.mark(0, HEADER_SECTORS, true);
        for i in 0..CHUNKS {
            let location = region.locations[i];
            if location == 0 {
                continue;
            }
            let (start, count) = split(location);
            // As vanilla does, forget locations that can't hold a chunk. Their
            // data is unreachable either way.
            let problem = if start < HEADER_SECTORS {
                Some("overlaps the header")
            } else if count == 0 {
                Some("has no sectors")
            } else if sector_offset(start) > size {
                Some("starts past the end of the file")
            } else {
                None
            };
            match problem {
                Some(problem) => {
                    warn!(path = %path.display(), slot = i, "region location {problem}, ignoring it");
                    region.locations[i] = 0;
                    header_dirty = true;
                }
                None => region.mark(start, count, true),
            }
        }
        region.header_dirty = header_dirty;
        Ok(Some(region))
    }

    /// The chunk's decompressed NBT, or `None` if the region has no chunk
    /// there. A chunk that is listed but can't be read is an error, never
    /// `None`, so callers can't mistake damage for absence.
    pub fn read(&self, x: i32, z: i32) -> Result<Option<Vec<u8>>> {
        let location = self.locations[index(x, z)];
        if location == 0 {
            return Ok(None);
        }
        let (start, count) = split(location);
        let mut data = vec![0; count * SECTOR];
        let read = {
            #[cfg(not(unix))]
            let _cursor = self.cursor.lock().unwrap();
            read_at_most(&self.file, &mut data, sector_offset(start))?
        };
        data.truncate(read);
        decode(x, z, &data, || fs::read(self.external_path(x, z)))
    }

    /// Reads the chunk's decompressed NBT into `scratch`, returning `false` if
    /// the region has no chunk there.
    pub fn read_into(&self, x: i32, z: i32, scratch: &mut ReadScratch) -> Result<bool> {
        let location = self.locations[index(x, z)];
        if location == 0 {
            return Ok(false);
        }
        let (start, count) = split(location);
        scratch.sectors.resize(count * SECTOR, 0);
        let read = {
            #[cfg(not(unix))]
            let _cursor = self.cursor.lock().unwrap();
            read_at_most(&self.file, &mut scratch.sectors, sector_offset(start))?
        };
        scratch.sectors.truncate(read);
        decode_into(x, z, scratch, || fs::read(self.external_path(x, z)))?;
        Ok(true)
    }

    /// Stores already compressed chunk data.
    pub fn write(&mut self, x: i32, z: i32, compression: Compression, data: &[u8]) -> Result<()> {
        let slot = index(x, z);
        let old = self.locations[slot];
        let length = data.len() + 1;
        let needed = (length + 4).div_ceil(SECTOR);
        let external = needed >= EXTERNAL_SECTORS;

        let (start, count, external_paths) = if external {
            // The data goes to a temporary file first and is renamed into
            // place once the header points at the stub.
            let external_path = self.external_path(x, z);
            let temp = external_path.with_extension("mcc.tmp");
            let mut file = File::create(&temp)?;
            file.write_all(data)?;
            file.sync_all()?;
            let start = self.allocate(1);
            let mut stub = [0u8; 5];
            stub[..4].copy_from_slice(&1u32.to_be_bytes());
            stub[4] = compression.id() | EXTERNAL_FLAG;
            self.file.write_all_at(&stub, sector_offset(start))?;
            (start, 1, Some((temp, external_path)))
        } else {
            let start = self.write_inline(compression, data, needed)?;
            (start, needed, None)
        };
        self.settle()?;

        self.locations[slot] = (start << 8 | count) as u32;
        self.timestamps[slot] = now();
        self.write_slot_header(slot)?;

        if let Some((temp, external_path)) = external_paths {
            fs::rename(&temp, &external_path)?;
        } else if old != 0 && split(old).1 == 1 {
            remove_if_present(&self.external_path(x, z))?;
        }
        if old != 0 {
            let (start, count) = split(old);
            self.mark(start, count, false);
        }
        Ok(())
    }

    fn write_inline(
        &mut self,
        compression: Compression,
        data: &[u8],
        count: usize,
    ) -> Result<usize> {
        let start = self.allocate(count);
        let mut sectors = Vec::with_capacity(data.len() + 5);
        sectors.extend_from_slice(&((data.len() + 1) as u32).to_be_bytes());
        sectors.push(compression.id());
        sectors.extend_from_slice(data);
        self.file.write_all_at(&sectors, sector_offset(start))?;
        Ok(start)
    }

    fn write_slot_header(&mut self, slot: usize) -> Result<()> {
        if self.header_dirty {
            self.write_header()?;
            self.header_dirty = false;
            return Ok(());
        }
        self.write_slot(slot, self.locations[slot], self.timestamps[slot])?;
        self.settle()
    }

    fn write_slot(&mut self, slot: usize, location: u32, timestamp: u32) -> Result<()> {
        self.file
            .write_all_at(&location.to_be_bytes(), (slot * 4) as u64)?;
        self.file
            .write_all_at(&timestamp.to_be_bytes(), (SECTOR + slot * 4) as u64)?;
        Ok(())
    }

    fn write_header(&mut self) -> Result<()> {
        let mut header = Vec::with_capacity(HEADER_SECTORS * SECTOR);
        for word in self.locations.iter().chain(self.timestamps.iter()) {
            header.extend_from_slice(&word.to_be_bytes());
        }
        self.file.write_all_at(&header, 0)?;
        self.settle()
    }

    /// Puts what has been written on disk before anything that relies on it,
    /// unless told not to wait.
    fn settle(&mut self) -> Result<()> {
        self.unsynced = !self.sync;
        if self.sync {
            self.file.sync_data()?;
        }
        Ok(())
    }

    /// Waits for whatever hasn't been waited for yet.
    fn catch_up(&mut self) -> Result<()> {
        if self.unsynced {
            self.file.sync_data()?;
            self.unsynced = false;
        }
        Ok(())
    }

    /// Clears the region slot before releasing its sectors or external file.
    pub fn clear(&mut self, x: i32, z: i32) -> Result<()> {
        let slot = index(x, z);
        let old = self.locations[slot];
        if old == 0 {
            return Ok(());
        }
        let timestamp = self.timestamps[slot];
        self.locations[slot] = 0;
        self.timestamps[slot] = now();
        if let Err(error) = self.write_slot_header(slot) {
            self.locations[slot] = old;
            self.timestamps[slot] = timestamp;
            return Err(error);
        }
        let (start, count) = split(old);
        self.mark(start, count, false);
        if count == 1 {
            remove_if_present(&self.external_path(x, z))?;
        }
        Ok(())
    }

    fn external_path(&self, x: i32, z: i32) -> PathBuf {
        self.path.with_file_name(format!("c.{x}.{z}.mcc"))
    }

    fn is_used(&self, sector: usize) -> bool {
        self.used
            .get(sector / 64)
            .is_some_and(|word| word & (1 << (sector % 64)) != 0)
    }

    fn mark(&mut self, start: usize, count: usize, used: bool) {
        let end = start + count;
        if self.used.len() * 64 < end {
            self.used.resize(end.div_ceil(64), 0);
        }
        for sector in start..end {
            let bit = 1 << (sector % 64);
            if used {
                self.used[sector / 64] |= bit;
            } else {
                self.used[sector / 64] &= !bit;
            }
        }
    }

    /// Finds the first free run of sectors from the start of the file.
    fn allocate(&mut self, count: usize) -> usize {
        let mut start = 0;
        loop {
            let mut word_idx = start / 64;
            let bit_off = start % 64;
            if word_idx < self.used.len() {
                let shifted = self.used[word_idx] >> bit_off;
                if shifted == (u64::MAX >> bit_off) {
                    word_idx += 1;
                    while word_idx < self.used.len() && self.used[word_idx] == u64::MAX {
                        word_idx += 1;
                    }
                    start = word_idx * 64;
                    if word_idx < self.used.len() {
                        start += (!self.used[word_idx]).trailing_zeros() as usize;
                    }
                } else {
                    start += (!shifted).trailing_zeros() as usize;
                }
            }
            let free = (start..start + count)
                .take_while(|&s| !self.is_used(s))
                .count();
            if free == count {
                self.mark(start, count, true);
                return start;
            }
            start += free;
        }
    }
}

impl Drop for RegionFile {
    /// Pads the file to a whole sector, as vanilla does on close.
    fn drop(&mut self) {
        let result = self.file.metadata().and_then(|meta| {
            let size = meta.len();
            let padded = size.div_ceil(SECTOR as u64) * SECTOR as u64;
            if padded != size {
                self.file.write_all_at(&[0], padded - 1)?;
            }
            self.file.sync_all()
        });
        if let Err(e) = result {
            warn!(path = %self.path.display(), "closing region file: {e}");
        }
    }
}

fn decode(
    x: i32,
    z: i32,
    data: &[u8],
    external: impl FnOnce() -> std::io::Result<Vec<u8>>,
) -> Result<Option<Vec<u8>>> {
    let Some((&[a, b, c, d, id], rest)) = data.split_first_chunk::<5>() else {
        return Err(Error::corrupt(format!(
            "chunk {x} {z}: header is truncated"
        )));
    };
    let length = u32::from_be_bytes([a, b, c, d]) as usize;
    if length == 0 {
        return Err(Error::corrupt(format!("chunk {x} {z}: stream is missing")));
    }
    let compression = Compression::from_id(id & !EXTERNAL_FLAG)
        .ok_or(Error::UnknownCompression(id & !EXTERNAL_FLAG))?;
    if id & EXTERNAL_FLAG != 0 {
        let external = external().map_err(|e| {
            Error::corrupt(format!("chunk {x} {z}: external file can't be read: {e}"))
        })?;
        return compression.decompress(&external).map(Some);
    }
    let Some(stream) = rest.get(..length - 1) else {
        return Err(Error::corrupt(format!(
            "chunk {x} {z}: stream is truncated"
        )));
    };
    compression.decompress(stream).map(Some)
}

fn decode_into(
    x: i32,
    z: i32,
    scratch: &mut ReadScratch,
    external: impl FnOnce() -> std::io::Result<Vec<u8>>,
) -> Result<()> {
    let Some((&[a, b, c, d, id], rest)) = scratch.sectors.split_first_chunk::<5>() else {
        return Err(Error::corrupt(format!(
            "chunk {x} {z}: header is truncated"
        )));
    };
    let length = u32::from_be_bytes([a, b, c, d]) as usize;
    if length == 0 {
        return Err(Error::corrupt(format!("chunk {x} {z}: stream is missing")));
    }
    let compression = Compression::from_id(id & !EXTERNAL_FLAG)
        .ok_or(Error::UnknownCompression(id & !EXTERNAL_FLAG))?;
    if id & EXTERNAL_FLAG != 0 {
        let external = external().map_err(|e| {
            Error::corrupt(format!("chunk {x} {z}: external file can't be read: {e}"))
        })?;
        return scratch.decompress_into(compression, &external);
    }
    if rest.len() < length - 1 {
        return Err(Error::corrupt(format!(
            "chunk {x} {z}: stream is truncated"
        )));
    }
    scratch.decompress_sectors(compression, 5..5 + (length - 1))
}

fn split(location: u32) -> (usize, usize) {
    ((location >> 8) as usize, (location & 0xFF) as usize)
}

fn now() -> u32 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as u32)
}

fn read_at_most(file: &File, buf: &mut [u8], offset: u64) -> std::io::Result<usize> {
    let mut filled = 0;
    while filled < buf.len() {
        match file.read_at(&mut buf[filled..], offset + filled as u64) {
            Ok(0) => break,
            Ok(n) => filled += n,
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(filled)
}

// WASI's FileExt is unstable. Use the ordinary cursor where Unix's
// positional operations aren't available. Writes have exclusive access.
#[cfg(not(unix))]
trait FileExt {
    fn read_at(&self, buf: &mut [u8], offset: u64) -> std::io::Result<usize>;
    fn write_all_at(&mut self, buf: &[u8], offset: u64) -> std::io::Result<()>;
}

#[cfg(not(unix))]
impl FileExt for File {
    fn read_at(&self, buf: &mut [u8], offset: u64) -> std::io::Result<usize> {
        use std::io::{Read, Seek, SeekFrom};
        let mut file = self;
        file.seek(SeekFrom::Start(offset))?;
        file.read(buf)
    }

    fn write_all_at(&mut self, buf: &[u8], offset: u64) -> std::io::Result<()> {
        use std::io::{Seek, SeekFrom};
        self.seek(SeekFrom::Start(offset))?;
        self.write_all(buf)
    }
}

fn remove_if_present(path: &Path) -> std::io::Result<()> {
    match fs::remove_file(path) {
        Err(e) if e.kind() != ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// How a store writes. Reading takes every scheme.
#[derive(Clone, Copy, Debug)]
pub struct RegionOptions {
    pub compression: Compression,
    /// Wait for each write to reach the disk. Without it the writes are made
    /// in the same order, so a process that dies loses nothing written. A
    /// machine that does can lose or damage recently written chunks.
    pub sync: bool,
}

impl From<Compression> for RegionOptions {
    fn from(compression: Compression) -> Self {
        Self {
            compression,
            sync: true,
        }
    }
}

impl Default for RegionOptions {
    fn default() -> Self {
        Compression::default().into()
    }
}

/// The region files of one folder, with a bounded number held open.
pub struct RegionStorage {
    dir: PathBuf,
    options: RegionOptions,
    max_open: usize,
    /// Least recently used first.
    open: Vec<((i32, i32), RegionFile)>,
}

impl RegionStorage {
    /// `options` can be just the compression scheme for writes.
    pub fn new(
        dir: impl Into<PathBuf>,
        options: impl Into<RegionOptions>,
        max_open: usize,
    ) -> Self {
        Self {
            dir: dir.into(),
            options: options.into(),
            max_open: max_open.max(1),
            open: Vec::new(),
        }
    }

    /// The compression scheme used for writes.
    pub fn compression(&self) -> Compression {
        self.options.compression
    }

    /// The chunk's uncompressed NBT, or `None` if it was never saved.
    pub fn read(&mut self, x: i32, z: i32) -> Result<Option<Vec<u8>>> {
        match self.region(x, z, false)? {
            Some(region) => region.read(x, z),
            None => Ok(None),
        }
    }

    /// Reads the chunk's uncompressed NBT into `scratch`, returning `false` if
    /// it was never saved.
    pub fn read_into(&mut self, x: i32, z: i32, scratch: &mut ReadScratch) -> Result<bool> {
        match self.region(x, z, false)? {
            Some(region) => region.read_into(x, z, scratch),
            None => Ok(false),
        }
    }

    /// Compresses and stores a chunk's uncompressed NBT.
    pub fn write(&mut self, x: i32, z: i32, nbt: &[u8]) -> Result<()> {
        self.write_compressed(x, z, &self.compress(nbt))
    }

    /// Compress separately when measuring encoding and disk IO independently.
    pub fn compress(&self, nbt: &[u8]) -> Vec<u8> {
        self.options.compression.compress(nbt)
    }

    /// Stores a chunk compressed with this store's compression scheme.
    pub fn write_compressed(&mut self, x: i32, z: i32, data: &[u8]) -> Result<()> {
        let compression = self.options.compression;
        let region = self.region(x, z, true)?.expect("created");
        region.write(x, z, compression, data)
    }

    /// Share both syncs across new, inline chunks in one region. Returns
    /// false without writing if any slot needs the ordinary replacement path.
    pub fn try_write_new(&mut self, chunks: &[(i32, i32, &[u8])]) -> Result<bool> {
        let Some(&(x, z, _)) = chunks.first() else {
            return Ok(true);
        };
        let compression = self.options.compression;
        let region = self.region(x, z, true)?.expect("created");
        let mut seen = [0u64; CHUNKS / 64];
        if region.header_dirty
            || chunks.iter().any(|&(cx, cz, data)| {
                let slot = index(cx, cz);
                let mask = 1 << (slot % 64);
                let word = &mut seen[slot / 64];
                let duplicate = *word & mask != 0;
                *word |= mask;
                duplicate
                    || (cx >> 5, cz >> 5) != (x >> 5, z >> 5)
                    || region.locations[slot] != 0
                    || (data.len() + 5).div_ceil(SECTOR) >= EXTERNAL_SECTORS
            })
        {
            return Ok(false);
        }

        let mut slots = Vec::with_capacity(chunks.len());
        for &(x, z, data) in chunks {
            let count = (data.len() + 5).div_ceil(SECTOR);
            let start = region.write_inline(compression, data, count)?;
            slots.push((index(x, z), (start << 8 | count) as u32));
        }
        region.settle()?;
        // A failed header write may have published some locations. Keep
        // their sectors reserved even on error until the file is reopened.
        let timestamp = now();
        for &(slot, location) in &slots {
            region.write_slot(slot, location, timestamp)?;
        }
        region.settle()?;
        for (slot, location) in slots {
            region.locations[slot] = location;
            region.timestamps[slot] = timestamp;
        }
        Ok(true)
    }

    /// Removes a chunk, leaving a missing region file absent.
    pub fn clear(&mut self, x: i32, z: i32) -> Result<()> {
        if let Some(region) = self.region(x, z, false)? {
            region.clear(x, z)?;
        }
        Ok(())
    }

    /// Waits for every write so far to reach the disk, if they don't anyway.
    pub fn sync(&mut self) -> Result<()> {
        // A region file closed since has done its own.
        self.open
            .iter_mut()
            .try_for_each(|(_, region)| region.catch_up())
    }

    /// Closes every open region file.
    pub fn close_all(&mut self) {
        self.open.clear();
    }

    fn region(&mut self, x: i32, z: i32, create: bool) -> Result<Option<&mut RegionFile>> {
        let key = (x >> 5, z >> 5);
        if let Some(i) = self.open.iter().position(|(k, _)| *k == key) {
            let entry = self.open.remove(i);
            self.open.push(entry);
        } else {
            if create {
                fs::create_dir_all(&self.dir)?;
            }
            let path = self.dir.join(format!("r.{}.{}.mca", key.0, key.1));
            let Some(mut region) = RegionFile::open(&path, create)? else {
                return Ok(None);
            };
            region.sync = self.options.sync;
            if self.open.len() >= self.max_open {
                self.open.remove(0);
            }
            self.open.push((key, region));
        }
        Ok(self.open.last_mut().map(|(_, region)| region))
    }
}
