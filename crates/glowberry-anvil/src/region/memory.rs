//! Keep compressed records without sector padding in memory. Sector addresses
//! are only needed at the boundary, when the host imports or exports a file.

use std::collections::BTreeMap;

use super::*;

#[derive(Default)]
pub struct MemoryRegion {
    slots: BTreeMap<usize, (u32, Vec<u8>)>,
}

impl MemoryRegion {
    /// Opens an Anvil region, retaining even unreadable records verbatim.
    /// Reject invalid locations before accepting any writes to this region.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self> {
        if bytes.len() < HEADER_SECTORS * SECTOR {
            return Err(Error::corrupt("truncated region header"));
        }
        let word = |at: usize| u32::from_be_bytes(bytes[at..at + 4].try_into().unwrap());
        let mut region = Self::default();
        for slot in 0..CHUNKS {
            let location = word(slot * 4);
            if location == 0 {
                continue;
            }
            let (start, count) = split(location);
            // An open region file gets its final sector padding only on close.
            let record = usize::try_from(sector_offset(start))
                .ok()
                .and_then(|offset| bytes.get(offset..))
                .filter(|tail| start >= HEADER_SECTORS && count != 0 && tail.len() >= 5)
                .ok_or_else(|| Error::corrupt(format!("invalid region location at slot {slot}")))?;
            let length = u32::from_be_bytes(record[..4].try_into().unwrap()) as usize;
            let len = length
                .saturating_add(4)
                .clamp(5, record.len().min(count * SECTOR));
            region
                .slots
                .insert(slot, (word(SECTOR + slot * 4), record[..len].to_vec()));
        }
        Ok(region)
    }

    /// Packs a fresh .mca file with the same slot and timestamp layout as disk.
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut bytes = vec![0; HEADER_SECTORS * SECTOR];
        for (&slot, (time, record)) in &self.slots {
            let start = bytes.len() / SECTOR;
            let count = record.len().div_ceil(SECTOR);
            let location = ((start << 8) | count) as u32;
            let at = slot * 4;
            bytes[at..at + 4].copy_from_slice(&location.to_be_bytes());
            bytes[SECTOR + at..SECTOR + at + 4].copy_from_slice(&time.to_be_bytes());
            bytes.extend_from_slice(record);
            bytes.resize((start + count) * SECTOR, 0);
        }
        bytes
    }

    /// Reads one chunk. Only oversized chunks need the external .mcc file.
    pub fn read(
        &self,
        x: i32,
        z: i32,
        external: impl FnOnce() -> std::io::Result<Vec<u8>>,
    ) -> Result<Option<Vec<u8>>> {
        match self.slots.get(&index(x, z)) {
            Some((_, record)) => decode(x, z, record, external),
            None => Ok(None),
        }
    }

    /// Replaces or clears a chunk. The return value replaces its .mcc file,
    /// with None meaning to remove any previous external file.
    pub fn replace(
        &mut self,
        x: i32,
        z: i32,
        timestamp: u32,
        nbt: Option<&[u8]>,
    ) -> Option<Vec<u8>> {
        let slot = index(x, z);
        let Some(nbt) = nbt else {
            self.slots.remove(&slot);
            return None;
        };
        let compression = Compression::default();
        let data = compression.compress(nbt);
        let external = (data.len() + 5).div_ceil(SECTOR) >= EXTERNAL_SECTORS;
        let length = if external { 1 } else { data.len() + 1 };
        let mut record = Vec::with_capacity(length + 4);
        record.extend_from_slice(&(length as u32).to_be_bytes());
        record.push(compression.id() | if external { EXTERNAL_FLAG } else { 0 });
        if !external {
            record.extend_from_slice(&data);
        }
        self.slots.insert(slot, (timestamp, record));
        external.then_some(data)
    }
}
