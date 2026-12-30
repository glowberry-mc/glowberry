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

/// Server tickets and the rounded client view have different boundaries.
#[derive(Clone, Copy)]
pub(crate) struct PlayerArea {
    pub view: u8,
    pub simulation: u8,
}

impl PlayerArea {
    /// Keep the square needed by spawn attempts, including the two support
    /// rings at short distances. Beyond eight use the rounded terrain view.
    fn square(self) -> i32 {
        i32::from((self.view + 2).min(8))
    }

    fn terrain(self, mut view: View) -> View {
        view.radius = view.radius.max(i32::from(self.view.min(self.simulation)));
        view
    }

    pub fn contains(self, view: View, pos: ChunkPos) -> bool {
        let centre = view.center;
        let distance = centre.x.abs_diff(pos.x).max(centre.z.abs_diff(pos.z));
        distance <= self.square() as u32 || self.terrain(view).contains(pos)
    }

    /// Sending terrain keeps it resident without increasing the ticket radii.
    pub fn holds(self, view: View, pos: ChunkPos) -> bool {
        self.contains(view, pos) || view.sends(pos)
    }

    /// The IO queue uses rounded views to cancel work. Cover the corners
    /// here, but only request the exact union below.
    pub fn cover(self, view: View) -> View {
        let mut cover = self.terrain(view);
        let r = self.square();
        while !cover.contains(ChunkPos {
            x: view.center.x + r,
            z: view.center.z + r,
        }) {
            cover.radius += 1;
        }
        cover
    }

    pub fn extra(self, view: View) -> impl Iterator<Item = ChunkPos> {
        let r = self.terrain(view).radius.max(self.square());
        (-r..=r)
            .flat_map(move |x| {
                (-r..=r).map(move |z| ChunkPos {
                    x: view.center.x + x,
                    z: view.center.z + z,
                })
            })
            .filter(move |&pos| !view.contains(pos) && self.contains(view, pos))
    }
}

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
    pub(crate) retry_areas: bool,
    /// Before the first ticket update a standalone world runs its loaded chunks.
    managed: bool,
    /// Active player and traveller views, including the sent border.
    limits: Option<Box<Limits>>,
}

#[derive(Clone, Copy)]
enum Activity {
    Entity,
    Block,
    LoadedCondition,
}

struct Limits {
    area: PlayerArea,
    players: Vec<(u64, View)>,
    other: Vec<View>,
    // Tick functions still see the previous player tickets for one turn.
    previous: Vec<(u64, View)>,
    // Neighbours needed only for scheduled ticks on the sent border.
    support: Vec<ChunkPos>,
}

impl Limits {
    fn supports(&self, pos: ChunkPos) -> bool {
        self.support
            .binary_search_by_key(&key(pos), |&p| key(p))
            .is_ok()
    }
}

/// Landed pearls have a single chunk rather than a rounded view.
fn ticket_covers(view: View, pos: ChunkPos) -> bool {
    view.center == pos || view.contains(pos)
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
        self.standing(pos).is_some() || self.limits.as_ref().is_some_and(|l| l.supports(pos))
    }

    pub(crate) fn refresh_players(
        &mut self,
        area: PlayerArea,
        players: impl IntoIterator<Item = (u64, View)>,
        other: &[View],
    ) {
        let mut players = players.into_iter().peekable();
        self.managed = true;
        if players.peek().is_some() || !other.is_empty() {
            let limits = self.limits.get_or_insert_with(|| {
                Box::new(Limits {
                    area,
                    players: Vec::new(),
                    other: Vec::new(),
                    previous: Vec::new(),
                    support: Vec::new(),
                })
            });
            limits.area = area;
            std::mem::swap(&mut limits.previous, &mut limits.players);
            limits.players.clear();
            limits.players.extend(players);
            // Only a connection still in this level can keep its old ticket
            // for the next function. Joins can replace departures in one tick.
            limits.players.sort_unstable_by_key(|&(conn, _)| conn);
            let mut current = limits.players.iter().peekable();
            limits.previous.retain(|&(conn, _)| {
                while current.peek().is_some_and(|&&(id, _)| id < conn) {
                    current.next();
                }
                current.peek().is_some_and(|&&(id, _)| id == conn)
            });
            // A newcomer has no old ticket. Include their current view even
            // when another player is still using the previous tick's view.
            let kept = limits.previous.len();
            if kept != 0 && kept < limits.players.len() {
                let mut next = 0;
                for &(id, view) in &limits.players {
                    if next < kept && limits.previous[next].0 == id {
                        next += 1;
                    } else {
                        limits.previous.push((id, view));
                    }
                }
            }
            other.clone_into(&mut limits.other);
        } else {
            self.limits = None;
        }
        self.refresh(other);
    }

    pub(crate) fn advance_loaded_condition(&mut self) {
        if let Some(limits) = &mut self.limits {
            limits.previous.clear();
        }
    }

    fn waits(&self, pos: ChunkPos, activity: Activity) -> bool {
        let forced = self.standing(pos);
        let waits = |standing| match standing {
            Standing::Full => false,
            Standing::Blocks => !matches!(activity, Activity::Block),
            Standing::Still => true,
        };
        let Some(limits) = &self.limits else {
            return forced.map_or(self.managed, waits);
        };
        if forced.is_some_and(|standing| !waits(standing)) {
            return false;
        }
        let edge = limits.area.view.min(limits.area.simulation);
        let radius = match activity {
            Activity::Entity => edge,
            Activity::Block => edge + 1,
            Activity::LoadedCondition => limits.area.view,
        };
        let loaded = matches!(activity, Activity::LoadedCondition);
        let players = if loaded && !limits.previous.is_empty() {
            &limits.previous
        } else {
            &limits.players
        };
        for &(_, view) in players {
            let distance = view
                .center
                .x
                .abs_diff(pos.x)
                .max(view.center.z.abs_diff(pos.z));
            if distance <= u32::from(radius) && limits.area.holds(view, pos) {
                return false;
            }
        }
        // Losing the last ticket stops work immediately. The chunk may
        // still be in memory until the next unload pass.
        !limits.other.iter().any(|&view| ticket_covers(view, pos))
    }

    /// Whether this chunk is only loaded to support its neighbours.
    pub(crate) fn still(&self, pos: ChunkPos) -> bool {
        self.waits(pos, Activity::Block)
    }

    /// Whether no ticket here allows an entity turn.
    pub(crate) fn entities_wait(&self, pos: ChunkPos) -> bool {
        self.waits(pos, Activity::Entity)
    }

    /// Works out again what is held and which of it players or travellers
    /// use too, after either has changed.
    pub(crate) fn refresh(&mut self, views: &[View]) {
        self.stale = false;
        self.held.clear();
        self.held.reserve(self.chunks.len() * 25);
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
        if self.chunks.is_empty() {
            self.held = Vec::new();
        }
        for (pos, standing) in &mut self.held {
            if views.iter().any(|&view| ticket_covers(view, *pos)) {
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
    /// Scheduled ticks need all eight neighbours. Only request missing
    /// support outside the sent border while that border has pending work.
    pub(crate) fn request_border_neighbours(&mut self, refresh: bool) {
        let Some(limits) = &mut self.forced.limits else {
            return;
        };
        let mut support = std::mem::take(&mut limits.support);
        // Keep neighbours frozen until the next unload, even when the
        // last scheduled tick has just run.
        if refresh {
            support.clear();
        }
        if self.ticking.is_empty() {
            limits.support = support;
            return;
        }
        let edge = u32::from(limits.area.view.min(limits.area.simulation)) + 1;
        for &at in &self.ticking {
            if !limits.players.iter().any(|&(_, view)| {
                view.center
                    .x
                    .abs_diff(at.x)
                    .max(view.center.z.abs_diff(at.z))
                    <= edge
                    && !view.contains(at)
                    && view.sends(at)
            }) {
                continue;
            }
            for pos in super::pipeline::around(at, 1) {
                if !limits
                    .players
                    .iter()
                    .any(|&(_, v)| limits.area.holds(v, pos))
                {
                    support.push(pos);
                }
            }
        }
        if !support.is_empty() {
            support.sort_unstable_by_key(|&pos| key(pos));
            support.dedup();
            {
                let mut batch = self.chunk_batch(true);
                for &pos in &support {
                    batch.chunk(pos);
                }
            }
            self.forced.limits.as_mut().unwrap().support = support;
        }
    }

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

    /// Player tickets satisfy `execute if loaded` out to the server view,
    /// even when simulation stops closer to the player.
    pub(crate) fn ticking_chunk(&self, pos: ChunkPos) -> Option<&Chunk> {
        self.loaded(pos)
            .filter(|_| !self.forced.waits(pos, Activity::LoadedCondition))
    }
}

#[cfg(test)]
mod tests;
