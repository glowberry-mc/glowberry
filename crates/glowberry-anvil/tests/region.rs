//! Checks vanilla's region file layout and sector allocation.

use std::{fs, path::PathBuf};

use glowberry_anvil::{
    Compression, RegionFile, RegionOptions, RegionStorage,
    region::{MemoryRegion, SECTOR},
};

struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("glowberry-region-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// The location word vanilla stores for chunk `(x, z)`.
fn location(file: &[u8], x: usize, z: usize) -> (usize, usize) {
    let i = (x & 31) + (z & 31) * 32;
    let word = u32::from_be_bytes(file[i * 4..i * 4 + 4].try_into().unwrap());
    ((word >> 8) as usize, (word & 0xFF) as usize)
}

fn bytes(len: usize, seed: u8) -> Vec<u8> {
    (0..len)
        .map(|i| (i as u8).wrapping_mul(31) ^ seed)
        .collect()
}

#[test]
fn a_region_can_hold_every_compression_and_go_without_syncing() {
    let dir = TempDir::new("mixed");
    let kinds = [
        Compression::Deflate,
        Compression::Lz4,
        Compression::Uncompressed,
    ];
    let data = |x: usize| bytes(SECTOR + x, x as u8);
    for (x, compression) in kinds.into_iter().enumerate() {
        for sync in [true, false] {
            let options = RegionOptions { compression, sync };
            let mut store = RegionStorage::new(&dir.0, options, 1);
            // Rewrites the chunk the first pass wrote with another scheme.
            store.write(0, 0, &data(0)).unwrap();
            store
                .write(x as i32, usize::from(sync) as i32, &data(x))
                .unwrap();
            store.sync().unwrap();
        }
    }
    let mut store = RegionStorage::new(&dir.0, Compression::Deflate, 1);
    assert_eq!(store.read(0, 0).unwrap(), Some(data(0)));
    for x in 0..kinds.len() {
        assert_eq!(store.read(x as i32, 0).unwrap(), Some(data(x)));
        assert_eq!(store.read(x as i32, 1).unwrap(), Some(data(x)));
    }
}

#[test]
fn a_batch_only_publishes_distinct_new_slots_in_one_region() {
    let dir = TempDir::new("batch");
    let mut store = RegionStorage::new(&dir.0, Compression::Uncompressed, 1);
    let data = bytes(SECTOR * 2, 7);
    assert!(
        store
            .try_write_new(&[(-1, 0, &data), (-2, 0, b"second")])
            .unwrap()
    );
    let new = (-3, 0, b"third".as_slice());
    for other in [new, (-1, 0, b"overwrite"), (0, 0, b"elsewhere")] {
        assert!(!store.try_write_new(&[new, other]).unwrap());
    }
    store.close_all();
    assert_eq!(store.read(-1, 0).unwrap(), Some(data));
    assert_eq!(store.read(-2, 0).unwrap().unwrap(), b"second");
    assert!(store.read(-3, 0).unwrap().is_none());
    assert!(store.read(0, 0).unwrap().is_none());
}

#[test]
fn open_region_without_final_padding_imports_into_memory() {
    let dir = TempDir::new("unpadded");
    let path = dir.0.join("r.0.0.mca");
    let mut disk = RegionFile::open(&path, true).unwrap().unwrap();
    disk.write(1, 2, Compression::Uncompressed, &bytes(SECTOR + 7, 3))
        .unwrap();
    let file = fs::read(path).unwrap();
    assert!(!file.len().is_multiple_of(SECTOR));
    let memory = MemoryRegion::from_bytes(&file).unwrap();
    assert_eq!(
        memory.read(1, 2, || unreachable!()).unwrap(),
        disk.read(1, 2).unwrap()
    );
    let truncated = MemoryRegion::from_bytes(&file[..file.len() - 1]).unwrap();
    assert!(truncated.read(1, 2, || unreachable!()).is_err());
}

#[test]
fn disk_and_memory_share_region_files() {
    let dir = TempDir::new("memory");
    let path = dir.0.join("r.-1.0.mca");
    let mut disk = RegionFile::open(&path, true).unwrap().unwrap();
    disk.write(-1, 2, Compression::Uncompressed, b"saved")
        .unwrap();
    disk.write(-2, 2, Compression::Uncompressed, b"removed")
        .unwrap();
    let big = bytes(SECTOR * 256, 9);
    disk.write(-3, 2, Compression::Uncompressed, &big).unwrap();
    drop(disk);

    let mut memory = MemoryRegion::from_bytes(&fs::read(&path).unwrap()).unwrap();
    let external = || fs::read(dir.0.join("c.-3.2.mcc"));
    assert_eq!(memory.read(-3, 2, external).unwrap().unwrap(), big);
    assert_eq!(
        memory.read(-1, 2, || unreachable!()).unwrap().unwrap(),
        b"saved"
    );
    memory.replace(-2, 2, 0, None);
    memory.replace(-4, 2, 123, Some(b"new"));

    fs::write(&path, memory.to_bytes()).unwrap();
    let disk = RegionFile::open(&path, false).unwrap().unwrap();
    assert_eq!(disk.read(-1, 2).unwrap().unwrap(), b"saved");
    assert!(disk.read(-2, 2).unwrap().is_none());
    assert_eq!(disk.read(-3, 2).unwrap().unwrap(), big);
    assert_eq!(disk.read(-4, 2).unwrap().unwrap(), b"new");
}

#[test]
fn layout_matches_vanilla() {
    let dir = TempDir::new("layout");
    let path = dir.0.join("r.-1.0.mca");
    let data = bytes(5000, 1);
    {
        let mut region = RegionFile::open(&path, true).unwrap().unwrap();
        region.write(-31, 2, Compression::Deflate, &data).unwrap();
    }
    let file = fs::read(&path).unwrap();
    // Slot (1, 2) in the region: sectors from 2, two of them for 5 + 5000 bytes.
    assert_eq!(location(&file, 1, 2), (2, 2));
    // Length counts the compression byte; the id is 2 for deflate.
    assert_eq!(file[2 * SECTOR..2 * SECTOR + 5], [0, 0, 0x13, 0x89, 2]);
    assert_eq!(&file[2 * SECTOR + 5..2 * SECTOR + 5005], &data[..]);
    // Closing pads to whole sectors and the timestamp is set.
    assert_eq!(file.len(), 4 * SECTOR);
    assert_ne!(file[SECTOR + (1 + 2 * 32) * 4..][..4], [0; 4]);

    let region = RegionFile::open(&path, false).unwrap().unwrap();
    // The bytes aren't really deflated, so a listed chunk reads as an error.
    assert!(region.read(-31, 2).is_err());
    assert!(region.read(-32, 2).unwrap().is_none());
}

#[test]
fn sectors_are_reused_first_fit() {
    let dir = TempDir::new("reuse");
    let path = dir.0.join("r.0.0.mca");
    let mut region = RegionFile::open(&path, true).unwrap().unwrap();
    let raw = Compression::Uncompressed;
    region.write(0, 0, raw, &bytes(6000, 1)).unwrap(); // sectors 2-3
    region.write(1, 0, raw, &bytes(100, 2)).unwrap(); // sector 4
    // The new copy is placed before the old one is freed, so it can't reuse it.
    region.write(0, 0, raw, &bytes(100, 3)).unwrap(); // sector 5, frees 2-3
    region.write(2, 0, raw, &bytes(6000, 4)).unwrap(); // back into 2-3
    region.write(3, 0, raw, &bytes(9000, 5)).unwrap(); // 3 sectors, from 6
    drop(region);

    let file = fs::read(&path).unwrap();
    let locations: Vec<_> = (0..4).map(|x| location(&file, x, 0)).collect();
    assert_eq!(locations, [(5, 1), (4, 1), (2, 2), (6, 3)]);

    let region = RegionFile::open(&path, false).unwrap().unwrap();
    for (x, len, seed) in [(0, 100, 3), (1, 100, 2), (2, 6000, 4), (3, 9000, 5)] {
        assert_eq!(region.read(x, 0).unwrap().unwrap(), bytes(len, seed));
    }
    assert_eq!(region.read(4, 0).unwrap(), None);
}

#[test]
fn clearing_an_entity_chunk_releases_its_region_slot() {
    let dir = TempDir::new("clear");
    let path = dir.0.join("r.0.0.mca");
    let mut region = RegionFile::open(&path, true).unwrap().unwrap();
    let big = bytes(255 * SECTOR - 4, 9);
    region.write(0, 0, Compression::Uncompressed, &big).unwrap();
    assert!(dir.0.join("c.0.0.mcc").exists());
    region.clear(0, 0).unwrap();
    assert_eq!(region.read(0, 0).unwrap(), None);
    assert!(!dir.0.join("c.0.0.mcc").exists());
    region
        .write(1, 0, Compression::Uncompressed, b"remaining")
        .unwrap();
    drop(region);

    let file = fs::read(&path).unwrap();
    assert_eq!(location(&file, 0, 0), (0, 0));
    assert_eq!(location(&file, 1, 0), (2, 1));
}

#[test]
fn failed_external_file_operations_release_the_previous_sectors() {
    let dir = TempDir::new("blocked-mcc");
    let path = dir.0.join("r.0.0.mca");
    let raw = Compression::Uncompressed;
    let mut region = RegionFile::open(&path, true).unwrap().unwrap();
    region.write(0, 0, raw, b"old").unwrap();
    // A directory at the destination refuses both rename and removal.
    fs::create_dir(dir.0.join("c.0.0.mcc")).unwrap();
    let big = bytes(255 * SECTOR - 4, 9);
    region.write(0, 0, raw, &big).unwrap_err();
    assert_eq!(location(&fs::read(&path).unwrap(), 0, 0), (3, 1));

    region.write(0, 0, raw, b"new").unwrap_err();
    assert_eq!(location(&fs::read(&path).unwrap(), 0, 0), (2, 1));
    assert_eq!(region.read(0, 0).unwrap().unwrap(), b"new");
    region.clear(0, 0).unwrap_err();
    region.write(1, 0, raw, &bytes(SECTOR, 3)).unwrap();
    assert_eq!(location(&fs::read(&path).unwrap(), 1, 0), (2, 2));
}

#[test]
fn chunks_over_a_mebibyte_go_to_mcc() {
    let dir = TempDir::new("mcc");
    let path = dir.0.join("r.0.-1.mca");
    let mcc = dir.0.join("c.3.-30.mcc");
    // 255 sectors hold 1,044,475 bytes of stream; one more spills over.
    let big = bytes(255 * SECTOR - 4, 9);
    let mut region = RegionFile::open(&path, true).unwrap().unwrap();
    region
        .write(3, -30, Compression::Uncompressed, &big)
        .unwrap();

    let file = fs::read(&path).unwrap();
    let (start, count) = location(&file, 3, 2);
    assert_eq!(count, 1);
    // A one byte stream with the external flag on the compression id.
    assert_eq!(file[start * SECTOR..start * SECTOR + 5], [0, 0, 0, 1, 0x83]);
    assert_eq!(fs::read(&mcc).unwrap(), big);
    assert_eq!(region.read(3, -30).unwrap().unwrap(), big);

    // Shrinking it back moves it into the region and deletes the .mcc.
    region
        .write(3, -30, Compression::Uncompressed, b"small")
        .unwrap();
    assert!(!mcc.exists());
    assert_eq!(region.read(3, -30).unwrap().unwrap(), b"small");

    // One byte less than the threshold stays in the region: 255 sectors.
    let fits = bytes(255 * SECTOR - 5, 7);
    region
        .write(4, -30, Compression::Uncompressed, &fits)
        .unwrap();
    drop(region);
    let file = fs::read(&path).unwrap();
    assert_eq!(location(&file, 4, 2).1, 255);
}

#[test]
fn damage_is_an_error_not_a_missing_chunk() {
    let dir = TempDir::new("damage");
    let path = dir.0.join("r.0.0.mca");
    let mut region = RegionFile::open(&path, true).unwrap().unwrap();
    region
        .write(
            0,
            0,
            Compression::Deflate,
            &Compression::Deflate.compress(&bytes(3000, 1)),
        )
        .unwrap();
    region
        .write(1, 0, Compression::Deflate, &[0x78, 0x9c, 1, 2, 3])
        .unwrap();
    drop(region);

    // Claim a longer stream than the sector holds for chunk (0, 0).
    let mut file = fs::read(&path).unwrap();
    file[2 * SECTOR..2 * SECTOR + 4].copy_from_slice(&5000u32.to_be_bytes());
    // Slot 2 points to 4 GiB, past EOF even on a 32-bit host.
    file[8..12].copy_from_slice(&0x1000_0001u32.to_be_bytes());
    fs::write(&path, &file).unwrap();

    let region = RegionFile::open(&path, false).unwrap().unwrap();
    assert!(region.read(0, 0).is_err());
    assert!(region.read(1, 0).is_err());
    assert!(region.read(2, 0).unwrap().is_none());
}

#[cfg(target_os = "linux")]
#[test]
#[ignore = "run with TMPDIR on a private 12 KiB tmpfs"]
fn refused_header_does_not_publish_the_chunk() {
    let dir = TempDir::new("full");
    fs::write(dir.0.join("spare"), [0; 2 * SECTOR]).unwrap();
    let path = dir.0.join("r.0.0.mca");
    let mut region = RegionFile::open(&path, true).unwrap().unwrap();
    // The payload fills the last page. The sparse header needs a second.
    let error = region
        .write(0, 0, Compression::Uncompressed, b"new")
        .unwrap_err();
    assert!(error.to_string().contains("os error 28"), "{error}");
    assert_eq!(&fs::read(&path).unwrap()[2 * SECTOR + 5..], b"new");
    assert!(region.read(0, 0).unwrap().is_none());
    drop(region);
    let reopened = RegionFile::open(&path, false).unwrap().unwrap();
    assert!(reopened.read(0, 0).unwrap().is_none());
}

#[cfg(target_os = "linux")]
#[test]
#[ignore = "run with TMPDIR on a private 12 KiB tmpfs"]
fn clear_repairs_a_partly_written_first_location() {
    let dir = TempDir::new("timestamp");
    let path = dir.0.join("r.0.0.mca");
    let spare = dir.0.join("spare");
    fs::write(&spare, [0; SECTOR]).unwrap();
    let mut region = RegionFile::open(&path, true).unwrap().unwrap();
    // The payload and location fit. Only the timestamp needs another page.
    let error = region
        .write(0, 0, Compression::Uncompressed, b"new")
        .unwrap_err();
    assert!(error.to_string().contains("os error 28"), "{error}");
    assert_eq!(location(&fs::read(&path).unwrap(), 0, 0), (2, 1));
    assert!(region.read(0, 0).unwrap().is_none());
    fs::remove_file(spare).unwrap();
    region.clear(0, 0).unwrap();
    // Only the failed write's page is available for reuse.
    region
        .write(1, 0, Compression::Uncompressed, b"next")
        .unwrap();
    drop(region);
    let reopened = RegionFile::open(&path, false).unwrap().unwrap();
    assert!(reopened.read(0, 0).unwrap().is_none());
    assert_eq!(reopened.read(1, 0).unwrap().unwrap(), b"next");
}
