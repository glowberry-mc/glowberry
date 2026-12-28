//! Where a dimension's nether portal blocks are.
//!
//! Vanilla finds the portal to come out of through its points of interest,
//! which Glowberry doesn't keep. A portal may be 128 blocks from where a
//! player arrives, far outside the loaded chunks, so each dimension lists
//! its portal blocks and saves the list in a file of its own. Loaded
//! chunks keep the list right: every block change passes through
//! [`Portals::block_changed`], and a chunk coming in replaces its entries,
//! which also picks up portals lit in vanilla.

use std::{collections::HashMap, hash::BuildHasherDefault};
#[cfg(not(target_arch = "wasm32"))]
use std::{
    fs::{self, File},
    io::{BufReader, ErrorKind},
    path::{Path, PathBuf},
};

use glowberry_data::{BlockState, block};
#[cfg(not(target_arch = "wasm32"))]
use glowberry_nbt::{Compound, Limits, Tag};
use glowberry_protocol::packets::block::BlockPos;

#[cfg(not(target_arch = "wasm32"))]
use super::Dimension;
use super::{
    ChunkHasher,
    border::Border,
    chunk::{Chunk, ChunkPos},
};

#[derive(Default)]
pub struct Portals {
    chunks: HashMap<ChunkPos, Vec<BlockPos>, BuildHasherDefault<ChunkHasher>>,
    unsaved: bool,
}

fn is_portal(state: BlockState) -> bool {
    state.block() == block::NETHER_PORTAL.block()
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) const FILE: &str = "data/glowberry/portals.dat";

#[cfg(not(target_arch = "wasm32"))]
fn path(world: &Path, dimension: Dimension) -> PathBuf {
    dimension.folder(world).join(FILE)
}

/// Where worlds made before the rename kept the list. It is read when the
/// new file is missing and never written.
#[cfg(not(target_arch = "wasm32"))]
fn legacy_path(world: &Path, dimension: Dimension) -> PathBuf {
    dimension.folder(world).join("data/patinamc/portals.dat")
}

/// Writes a dimension's list, synced under a temporary name and renamed
/// into place. That waits for the disk: never on the game thread.
#[cfg(not(target_arch = "wasm32"))]
pub fn write(world: &Path, dimension: Dimension, blocks: Vec<i32>) -> bool {
    let root = Tag::compound(Compound::new().with("blocks", Tag::int_array(blocks)));
    let path = path(world, dimension);
    let temp = path.with_extension("dat.tmp");
    let written = fs::create_dir_all(path.parent().expect("a file in a folder"))
        .and_then(|()| File::create(&temp))
        .and_then(|file| {
            glowberry_nbt::write_disk_gzip(&file, "", &root).map_err(std::io::Error::other)?;
            file.sync_all()
        })
        .and_then(|()| fs::rename(&temp, &path));
    if let Err(e) = &written {
        tracing::warn!("can't write {}: {e}", path.display());
    }
    written.is_ok()
}

impl Portals {
    /// Reads the dimension's list. A missing or unreadable file gives an
    /// empty one, which fills in again as chunks load. A world from before
    /// the rename has only the old file: that is read, and the next save
    /// writes the new one.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn read(world: &Path, dimension: Dimension, protect: impl FnOnce(&'static str)) -> Self {
        let mut path = path(world, dimension);
        let mut legacy = false;
        if matches!(path.try_exists(), Ok(false)) {
            let old = legacy_path(world, dimension);
            if old.exists() {
                path = old;
                legacy = true;
            }
        }
        let file = match File::open(&path) {
            Ok(file) => file,
            Err(e) if e.kind() == ErrorKind::NotFound => return Self::default(),
            Err(e) => {
                if !legacy {
                    protect(FILE);
                }
                tracing::warn!("can't open {}: {e}", path.display());
                return Self::default();
            }
        };
        let mut portals = Self::default();
        match glowberry_nbt::read_disk_gzip(BufReader::new(file), Limits::level_data()) {
            Ok((_, root)) => {
                let Some(blocks) = root.as_compound().and_then(|root| root.int_array("blocks"))
                else {
                    if !legacy {
                        protect(FILE);
                    }
                    tracing::warn!("can't read {}: missing blocks int array", path.display());
                    return portals;
                };
                portals = Self::from_blocks(blocks);
                portals.unsaved = legacy;
            }
            Err(e) => {
                if !legacy {
                    protect(FILE);
                }
                tracing::warn!("can't read {}: {e}", path.display());
            }
        }
        portals
    }

    pub(super) fn from_blocks(blocks: &[i32]) -> Self {
        let mut portals = Self::default();
        for &[x, y, z] in blocks.as_chunks().0 {
            portals.insert(BlockPos::new(x, y, z));
        }
        portals.unsaved = false;
        portals
    }

    /// The list as its file holds it, if it changed since it was read or
    /// last taken. [`write`] puts it on disk, which is the IO thread's work.
    pub fn take_unsaved(&mut self) -> Option<Vec<i32>> {
        std::mem::take(&mut self.unsaved).then(|| {
            self.chunks
                .values()
                .flatten()
                .flat_map(|pos| [pos.x, pos.y, pos.z])
                .collect()
        })
    }

    fn insert(&mut self, pos: BlockPos) {
        let blocks = self.chunks.entry(ChunkPos::of_block(pos)).or_default();
        if !blocks.contains(&pos) {
            blocks.push(pos);
            self.unsaved = true;
        }
    }

    fn remove(&mut self, pos: BlockPos) {
        let chunk = ChunkPos::of_block(pos);
        let Some(blocks) = self.chunks.get_mut(&chunk) else {
            return;
        };
        if let Some(index) = blocks.iter().position(|&block| block == pos) {
            blocks.swap_remove(index);
            self.unsaved = true;
            if blocks.is_empty() {
                self.chunks.remove(&chunk);
            }
        }
    }

    pub fn block_changed(&mut self, pos: BlockPos, old: BlockState, new: BlockState) {
        match (is_portal(old), is_portal(new)) {
            (false, true) => self.insert(pos),
            (true, false) => self.remove(pos),
            _ => {}
        }
    }

    /// Fast path when the caller already verified no section in `pos` contains
    /// a portal block.
    pub fn chunk_loaded_without_portals(&mut self, pos: ChunkPos) {
        if self.chunks.remove(&pos).is_some() {
            self.unsaved = true;
        }
    }

    /// A chunk came in: its blocks say which portals it holds.
    pub fn chunk_loaded(&mut self, pos: ChunkPos, chunk: &Chunk) {
        let mut found = Vec::new();
        for (index, section) in chunk.sections.iter().enumerate() {
            if !section.blocks.any_state(is_portal) {
                continue;
            }
            let bottom = chunk.min_y() + 16 * index as i32;
            for y in bottom..bottom + 16 {
                for z in 0..16 {
                    for x in 0..16 {
                        if is_portal(chunk.block(x, y, z)) {
                            found.push(BlockPos::new(
                                16 * pos.x + x as i32,
                                y,
                                16 * pos.z + z as i32,
                            ));
                        }
                    }
                }
            }
        }
        let known = self.chunks.get(&pos).map_or(&[][..], Vec::as_slice);
        if known.len() == found.len() && found.iter().all(|block| known.contains(block)) {
            return;
        }
        self.unsaved = true;
        if found.is_empty() {
            self.chunks.remove(&pos);
        } else {
            self.chunks.insert(pos, found);
        }
    }

    /// The portal block a traveller heading for `to` comes out of: the
    /// nearest within `radius` blocks along both x and z, and the lowest of
    /// those equally near.
    #[cfg(test)]
    pub(super) fn nearest(&self, to: BlockPos, radius: i32) -> Option<BlockPos> {
        self.nearest_inside(to, radius, Border::default())
    }

    pub fn nearest_inside(&self, to: BlockPos, radius: i32, border: Border) -> Option<BlockPos> {
        if radius < 0 || self.chunks.is_empty() {
            return None;
        }
        let [(x0, x1), (z0, z1)] =
            [to.x, to.z].map(|v| (v.saturating_sub(radius) >> 4, v.saturating_add(radius) >> 4));
        // Never probe more chunks than a scan would visit, even for a huge radius.
        let area = ((x1 - x0 + 1) as usize).saturating_mul((z1 - z0 + 1) as usize);
        if area >= self.chunks.len() {
            return nearest_in(self.chunks.values(), to, radius, border);
        }
        let nearby = (z0..=z1)
            .flat_map(|z| (x0..=x1).filter_map(move |x| self.chunks.get(&ChunkPos { x, z })));
        nearest_in(nearby, to, radius, border)
    }
}

fn nearest_in<'a>(
    chunks: impl Iterator<Item = &'a Vec<BlockPos>>,
    to: BlockPos,
    radius: i32,
    border: Border,
) -> Option<BlockPos> {
    let radius = radius as u32;
    let distance = |pos: &BlockPos| {
        let [x, y, z] = [
            pos.x.abs_diff(to.x),
            pos.y.abs_diff(to.y),
            pos.z.abs_diff(to.z),
        ]
        .map(u128::from);
        x * x + y * y + z * z
    };
    chunks
        .flatten()
        .filter(|pos| pos.x.abs_diff(to.x) <= radius && pos.z.abs_diff(to.z) <= radius)
        .filter(|pos| border.contains(**pos))
        .min_by_key(|pos| (distance(pos), pos.y, pos.x, pos.z))
        .copied()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "release timing of portal lookups"]
    fn bench_portal_lookup() {
        use std::{
            hint::black_box,
            time::{Duration, Instant},
        };

        let border = black_box(crate::world::border::Border::default());
        for count in [0, 1, 8, 256, 10_000] {
            let mut portals = Portals::default();
            for i in 0..count {
                let x = -40 - (i % 100) * 512;
                let z = -40 - (i / 100) * 512;
                for y in 64..67 {
                    for dx in 0..2 {
                        let pos = BlockPos::new(x + dx, y, z);
                        portals.block_changed(pos, block::AIR, block::NETHER_PORTAL);
                    }
                }
            }

            for radius in [16, 128] {
                let measure = |case: &str, to, expected| {
                    assert_eq!(portals.nearest_inside(to, radius, border), expected);
                    let batch = |repeats: u32| {
                        let start = Instant::now();
                        for _ in 0..repeats {
                            let index = black_box(&portals);
                            black_box(index.nearest_inside(black_box(to), radius, border));
                        }
                        start.elapsed()
                    };
                    let mut repeats = 1;
                    while repeats < (1 << 24) && batch(repeats) < Duration::from_millis(20) {
                        repeats *= 2;
                    }
                    let mut samples = [repeats; 5].map(batch);
                    samples.sort_unstable();
                    let ns = samples[2].as_nanos() as f64 / f64::from(repeats);
                    println!("{count} portals, radius {radius}, {case}: median {ns:.1} ns/lookup");
                };
                measure("miss", BlockPos::new(-296, 65, -296), None);
                if count > 0 {
                    let nearest = BlockPos::new(-39, 65, -40);
                    measure("hit", BlockPos::new(-30, 65, -30), Some(nearest));
                }
            }
        }
    }

    #[test]
    fn the_nearest_portal_is_within_a_square_and_lowest_on_a_tie() {
        let mut portals = Portals::default();
        let lit = block::NETHER_PORTAL;
        for pos in [[20, 64, 0], [0, 70, 16], [0, 58, 16], [0, 64, -17]] {
            portals.block_changed(BlockPos::new(pos[0], pos[1], pos[2]), block::AIR, lit);
        }
        let from = BlockPos::new(0, 64, 0);
        // Both at z 16 are six blocks off in height: the lower one wins.
        assert_eq!(portals.nearest(from, 16), Some(BlockPos::new(0, 58, 16)));
        // The one at z -17 is outside the square whatever its distance.
        portals.block_changed(BlockPos::new(0, 58, 16), lit, block::AIR);
        portals.block_changed(BlockPos::new(0, 70, 16), lit, block::AIR);
        assert_eq!(portals.nearest(from, 16), None);
        assert_eq!(portals.nearest(from, 20), Some(BlockPos::new(0, 64, -17)));
    }

    #[test]
    fn portal_chunk_lookups_match_a_full_scan() {
        let scan = |blocks: &[BlockPos], to: BlockPos, radius: i32, border: Border| {
            blocks
                .iter()
                .copied()
                .filter(|p| (p.x - to.x).abs() <= radius && (p.z - to.z).abs() <= radius)
                .filter(|p| border.contains(*p))
                .min_by_key(|p| {
                    let [x, y, z] = [p.x - to.x, p.y - to.y, p.z - to.z].map(i64::from);
                    (x * x + y * y + z * z, p.y, p.x, p.z)
                })
        };
        let mut border = Border::default();
        border.packet.size = 257.;
        crate::checks::compare(
            0..32,
            |rng| {
                (0..512)
                    .map(|_| {
                        let [x, z] = [(); 2].map(|_| rng.between(-256, 256) as i32);
                        BlockPos::new(x, rng.between(50, 80) as i32, z)
                    })
                    .collect()
            },
            |_| Vec::new(),
            |blocks| {
                let mut portals = Portals::default();
                for &pos in blocks {
                    portals.insert(pos);
                }
                for x in [-129, -17, -16, -1, 0, 15, 128] {
                    let to = BlockPos::new(x, 64, -17);
                    for radius in [-1, 0, 15, 16, 128, i32::MAX] {
                        let expected = scan(blocks, to, radius, border);
                        let found = portals.nearest_inside(to, radius, border);
                        if found != expected {
                            return Err(format!(
                                "{to:?} radius {radius}: {found:?} vs {expected:?}"
                            ));
                        }
                    }
                }
                Ok(())
            },
        );
    }

    #[test]
    fn the_list_survives_a_restart() {
        let dir = std::env::temp_dir().join(format!("glowberry-portals-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let mut portals = Portals::default();
        let pos = BlockPos::new(-33, 70, 1000);
        portals.block_changed(pos, block::AIR, block::NETHER_PORTAL);
        write(&dir, Dimension::Nether, portals.take_unsaved().unwrap());
        assert_eq!(portals.take_unsaved(), None);
        let read = Portals::read(&dir, Dimension::Nether, |_| {});
        assert_eq!(read.nearest(pos, 0), Some(pos));
        assert!(
            Portals::read(&dir, Dimension::Overworld, |_| {})
                .nearest(pos, 0)
                .is_none()
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_list_from_before_the_rename_is_read_and_moved() {
        let dir =
            std::env::temp_dir().join(format!("glowberry-portals-legacy-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let pos = BlockPos::new(8, 70, -40);
        // Write the list where the old name kept it.
        write(&dir, Dimension::Nether, vec![pos.x, pos.y, pos.z]);
        let new = path(&dir, Dimension::Nether);
        let old = legacy_path(&dir, Dimension::Nether);
        fs::create_dir_all(old.parent().unwrap()).unwrap();
        fs::rename(&new, &old).unwrap();

        let mut read = Portals::read(&dir, Dimension::Nether, |_| {});
        assert_eq!(read.nearest(pos, 0), Some(pos));
        // The next save writes the new file only.
        write(&dir, Dimension::Nether, read.take_unsaved().unwrap());
        assert!(new.exists());
        fs::remove_file(&old).unwrap();
        assert_eq!(
            Portals::read(&dir, Dimension::Nether, |_| {}).nearest(pos, 0),
            Some(pos)
        );
        let _ = fs::remove_dir_all(&dir);
    }
}
