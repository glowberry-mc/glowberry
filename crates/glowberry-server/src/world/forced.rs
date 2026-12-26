//! Chunks `/forceload` keeps in memory. They are saved as vanilla saves
//! its lasting chunk tickets, so a world can move either way. A dimension
//! with none keeps empty lists.
//!
//! A forced chunk ticks in full. The chunks touching it only run their
//! blocks and the ring beyond those is loaded but still, since blocks may
//! reach into it.

use glowberry_nbt::{Compound, Tag};

use super::{
    View,
    chunk::{Chunk, ChunkPos},
};

pub(super) const FILE: &str = "data/minecraft/chunk_tickets.dat";

const KIND: &str = "minecraft:forced";
/// The level vanilla gives a forced chunk's ticket.
const LEVEL: i32 = 31;
/// How far the loaded chunks around a forced one reach.
const REACH: i32 = 2;
/// Requests in flight at once, so a long list doesn't bury the IO queue
/// ahead of a player's view.
const BATCH: usize = 64;

/// What a chunk near a forced one does.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Standing {
    /// Forced itself, or in use for another reason too.
    Full,
    /// Touches a forced chunk. Its blocks tick but its entities wait.
    Blocks,
    /// Loaded only so the chunks inside it can reach across the edge.
    Still,
}

#[derive(Default)]
pub(crate) struct Forced {
    /// In the order vanilla lists them.
    chunks: Vec<ChunkPos>,
    /// Every chunk held for them, in the same order.
    held: Vec<(ChunkPos, Standing)>,
    /// Held chunks asked for but not here yet.
    pending: Vec<ChunkPos>,
    /// Whether some held chunks may still need asking for.
    missing: bool,
    /// Tickets of other kinds, kept for vanilla.
    others: Vec<Tag>,
    dirty: bool,
    /// Whether `held` is behind `chunks`.
    stale: bool,
}

/// Vanilla sorts by the packed position, whose low half is x without a sign.
fn key(pos: ChunkPos) -> (i32, u32) {
    (pos.z, pos.x as u32)
}

impl Forced {
    pub(super) fn decode(data: &Compound) -> Self {
        let mut forced = Self::default();
        for ticket in data.list("tickets").into_iter().flatten() {
            let Some(fields) = ticket.as_compound() else {
                continue;
            };
            match (fields.str("type"), fields.int_array("chunk_pos")) {
                (Some(KIND), Some(&[x, z])) => forced.chunks.push(ChunkPos { x, z }),
                _ => forced.others.push(ticket.clone()),
            }
        }
        forced.chunks.sort_unstable_by_key(|&pos| key(pos));
        forced.chunks.dedup();
        forced.stale = !forced.chunks.is_empty();
        forced
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn read(
        dir: &std::path::Path,
        dimension: super::Dimension,
        protect: impl FnOnce(&'static str),
    ) -> Self {
        let path = dimension.folder(dir).join(FILE);
        match glowberry_anvil::world_state::read_saved_data(&path) {
            Ok(Some((data, _))) => Self::decode(&data),
            Ok(None) => Self::default(),
            Err(error) => {
                protect(FILE);
                tracing::warn!(%error, "could not read the forced chunks");
                Self::default()
            }
        }
    }

    pub(super) fn snapshot(&mut self) -> Option<Compound> {
        std::mem::take(&mut self.dirty).then(|| {
            let forced = self.chunks.iter().map(|pos| {
                Tag::compound(
                    Compound::new()
                        .with("type", KIND)
                        .with("level", LEVEL)
                        .with("chunk_pos", Tag::int_array(vec![pos.x, pos.z])),
                )
            });
            let tickets: Vec<_> = forced.chain(self.others.iter().cloned()).collect();
            if tickets.is_empty() {
                Compound::new()
            } else {
                Compound::new().with("tickets", Tag::list(tickets))
            }
        })
    }

    pub(crate) fn chunks(&self) -> &[ChunkPos] {
        &self.chunks
    }

    pub(crate) fn contains(&self, pos: ChunkPos) -> bool {
        self.chunks
            .binary_search_by_key(&key(pos), |&p| key(p))
            .is_ok()
    }

    /// Forces a chunk or lets it go. Returns whether that changed anything.
    pub(crate) fn set(&mut self, pos: ChunkPos, forced: bool) -> bool {
        match (
            self.chunks.binary_search_by_key(&key(pos), |&p| key(p)),
            forced,
        ) {
            (Err(at), true) => self.chunks.insert(at, pos),
            (Ok(at), false) => {
                self.chunks.remove(at);
            }
            _ => return false,
        }
        self.dirty = true;
        self.stale = true;
        true
    }

    pub(crate) fn clear(&mut self) {
        if !self.chunks.is_empty() {
            self.chunks = Vec::new();
            self.dirty = true;
            self.stale = true;
        }
    }

    fn standing(&self, pos: ChunkPos) -> Option<Standing> {
        if self.held.is_empty() {
            return None;
        }
        let at = self
            .held
            .binary_search_by_key(&key(pos), |&(p, _)| key(p))
            .ok()?;
        Some(self.held[at].1)
    }

    pub(crate) fn holds(&self, pos: ChunkPos) -> bool {
        self.standing(pos).is_some()
    }

    /// Whether only the edge of a forced area keeps this chunk loaded, so
    /// that not even its blocks tick.
    pub(crate) fn still(&self, pos: ChunkPos) -> bool {
        self.standing(pos) == Some(Standing::Still)
    }

    /// Whether entities wait here: the chunk is loaded for a forced one
    /// nearby and nothing else.
    pub(crate) fn entities_wait(&self, pos: ChunkPos) -> bool {
        self.standing(pos).is_some_and(|s| s != Standing::Full)
    }

    /// Works out again what is held and which of it players or travellers
    /// use too, after either has changed.
    pub(crate) fn refresh(&mut self, views: &[View]) {
        self.stale = false;
        self.held = Vec::with_capacity(self.chunks.len() * 25);
        for &ChunkPos { x, z } in &self.chunks {
            for dz in -REACH..=REACH {
                for dx in -REACH..=REACH {
                    let standing = match dx.abs().max(dz.abs()) {
                        0 => Standing::Full,
                        1 => Standing::Blocks,
                        _ => Standing::Still,
                    };
                    let pos = ChunkPos {
                        x: x + dx,
                        z: z + dz,
                    };
                    self.held.push((pos, standing));
                }
            }
        }
        self.held
            .sort_unstable_by_key(|&(pos, standing)| (key(pos), standing));
        self.held.dedup_by_key(|(pos, _)| *pos);
        self.held.shrink_to_fit();
        for (pos, standing) in &mut self.held {
            if views.iter().any(|view| view.contains(*pos)) {
                *standing = Standing::Full;
            }
        }
        let held = std::mem::take(&mut self.held);
        self.pending.retain(|&pos| {
            held.binary_search_by_key(&key(pos), |&(p, _)| key(p))
                .is_ok()
        });
        self.held = held;
        self.missing = !self.held.is_empty();
    }

    /// Whether the list has changed since [`Self::refresh`].
    pub(crate) fn is_stale(&self) -> bool {
        self.stale
    }

    /// The loads to keep when views change. Pending chunks are few, and a
    /// view can't be smaller than this.
    pub(crate) fn load_views(&self) -> impl Iterator<Item = View> {
        self.pending
            .iter()
            .map(|&center| View { center, radius: 1 })
    }
}

impl super::World {
    /// Asks for the next held chunks once the last ones are in. Returns
    /// whether the loads to keep have changed.
    pub(crate) fn plan_forced_loads(&mut self) -> bool {
        let forced = &mut self.forced;
        if !forced.missing {
            return false;
        }
        let chunks = &self.chunks;
        forced.pending.retain(|pos| !chunks.contains_key(pos));
        if !forced.pending.is_empty() {
            return false;
        }
        let waited = forced.pending.capacity() != 0;
        forced.pending.extend(
            forced
                .held
                .iter()
                .map(|&(pos, _)| pos)
                .filter(|pos| !chunks.contains_key(pos))
                .take(BATCH),
        );
        if forced.pending.is_empty() {
            forced.missing = false;
            forced.pending = Vec::new();
            return waited;
        }
        true
    }

    /// Starts loading what is pending, or starts again for a load that was
    /// cancelled.
    pub(crate) fn request_forced(&mut self) {
        for index in 0..self.forced.pending.len() {
            self.chunk(self.forced.pending[index]);
        }
    }

    /// The chunk, if its entities tick. `execute if loaded` asks for this.
    pub(crate) fn ticking_chunk(&self, pos: ChunkPos) -> Option<&Chunk> {
        self.loaded(pos).filter(|_| !self.forced.entities_wait(pos))
    }
}

#[cfg(test)]
mod tests;
