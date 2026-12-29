//! Bounded path searches share their working memory on the game thread.

mod ground;
#[cfg(test)]
mod tests;

use std::{
    collections::{HashMap, VecDeque},
    hash::BuildHasherDefault,
};

use glowberry_protocol::packets::block::BlockPos;
use smallvec::SmallVec;

use super::{FlightGoal, LandStroll, Mob, Pursuit, Target, block_at};
use crate::{
    entity::physics::{Terrain, TerrainChange, TerrainChanges},
    rng::Rng,
    world::{ChunkHasher, chunk::ChunkPos},
};

#[cfg(not(target_arch = "wasm32"))]
pub(crate) use ground::reset_surfaces;
pub use ground::{
    Afloat, Costs, FARM_GROUND, GOLEM_GROUND, Ground, HEAVY_GROUND, Surface, VILLAGE_GROUND,
    WILD_GROUND, surface_changed,
};

#[derive(Clone, Copy, Debug, PartialEq)]
#[repr(u8)]
pub(super) enum Intent {
    Stroll = 0,
    Visit = 1,
    Panic = 2,
    Tempt = 3,
    Breed = 4,
    Parent = 5,
    Walk = 6,
    Melee = 7,
    Ranged = 8,
}

/// Packs the optional queued replan goal, last tick's horizontal collision and
/// jump, whether that tick started in water and whether it paddles into a
/// single byte so `Mob` stays 280 bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct NavState(u8);

impl NavState {
    const NONE: u8 = 0x0f;
    const GOAL_MASK: u8 = 0x0f;
    const HORIZONTAL_COLLISION: u8 = 0x80;
    const WET: u8 = 0x40;
    const JUMPED: u8 = 0x10;
    const PADDLING: u8 = 0x20;

    pub(super) const EMPTY: Self = Self(Self::NONE);

    pub(super) fn pending_goal(self) -> Option<Intent> {
        match self.0 & Self::GOAL_MASK {
            0 => Some(Intent::Stroll),
            1 => Some(Intent::Visit),
            2 => Some(Intent::Panic),
            3 => Some(Intent::Tempt),
            4 => Some(Intent::Breed),
            5 => Some(Intent::Parent),
            6 => Some(Intent::Walk),
            7 => Some(Intent::Melee),
            8 => Some(Intent::Ranged),
            _ => None,
        }
    }

    pub(super) fn set_pending_goal(&mut self, goal: Option<Intent>) {
        let bits = goal.map_or(Self::NONE, |intent| intent as u8);
        self.0 = (self.0 & !Self::GOAL_MASK) | bits;
    }

    /// Whether it means to stay afloat, which it only thinks about on a goal
    /// update.
    pub(super) fn paddle(&mut self, thinks: bool, afloat: bool) -> bool {
        if thinks {
            self.0 = (self.0 & !Self::PADDLING) | (u8::from(afloat) * Self::PADDLING);
        }
        self.0 & Self::PADDLING != 0
    }

    /// Notes whether it jumps for its next step now. It can't on two ticks in
    /// a row.
    pub(super) fn jump(&mut self, wants_to: bool) -> bool {
        let jumps = wants_to && self.0 & Self::JUMPED == 0;
        self.0 = (self.0 & !Self::JUMPED) | (u8::from(jumps) * Self::JUMPED);
        jumps
    }

    pub(super) fn horizontal_collision(self) -> bool {
        self.0 & Self::HORIZONTAL_COLLISION != 0
    }

    pub(super) fn set_horizontal_collision(&mut self, value: bool) {
        if value {
            self.0 |= Self::HORIZONTAL_COLLISION;
        } else {
            self.0 &= !Self::HORIZONTAL_COLLISION;
        }
    }

    pub(super) fn wet(self) -> bool {
        self.0 & Self::WET != 0
    }

    pub(super) fn set_wet(&mut self, wet: bool) {
        self.0 = (self.0 & !Self::WET) | (u8::from(wet) * Self::WET);
    }
}

#[derive(Clone)]
pub(super) struct Path {
    nodes: Box<[i64]>,
    target: BlockPos,
    checkpoint: [f32; 3],
    revision: u64,
    cursor: u16,
    node_ticks: u16,
    node_timeout: u16,
    progress_ticks: u8,
    goal: Intent,
}

#[derive(Clone, Copy)]
pub struct Step {
    pub point: [f64; 3],
    pub speed: f64,
}

/// The search operates on weighted edges supplied by the registered movement type.
/// Ground rules live in the evaluator, including which positions are safe goals.
pub trait Navigation: Sync {
    fn can_plan(&self, terrain: &dyn Terrain, mob: &Mob) -> bool;
    fn start(&self, view: &mut View<'_>, mob: &Mob) -> Option<BlockPos>;
    fn project(&self, view: &mut View<'_>, target: BlockPos) -> Option<BlockPos>;
    fn edges(&self, view: &mut View<'_>, mob: &Mob, from: BlockPos) -> Edges;
    /// True only if no edge from a reachable node can finish within one
    /// Manhattan step of the projected place.
    fn place_blocked(&self, _: &mut View<'_>, _: &Mob, _: BlockPos, _: BlockPos) -> bool {
        false
    }
    fn waypoint(&self, terrain: &dyn Terrain, mob: &Mob, node: BlockPos) -> [f64; 3];
    /// Whether the mob is close enough to `point`, its waypoint for `node`, to
    /// make for the next one.
    fn passed(&self, mob: &Mob, _node: BlockPos, point: [f64; 3]) -> bool {
        mob.at_waypoint(point)
    }
    fn sample(&self, view: &mut View<'_>, mob: &Mob, rng: &mut Rng, panic: bool) -> Destinations;
    /// The open cell a guess at somewhere to walk to stands for, or nothing
    /// if it hangs in the air or isn't safe.
    fn surfaces(
        &self,
        _view: &mut View<'_>,
        _mob: &Mob,
        _guess: BlockPos,
        _rise: i32,
    ) -> Option<BlockPos> {
        None
    }
    fn step_height(&self) -> f64;
    /// Whether it can cut straight across to a later cell of its route.
    fn sees(&self, _: &dyn Terrain, _mob: &Mob, _node: BlockPos) -> bool {
        false
    }
    /// Count only the chosen route towards the range, ignoring rejected detours.
    fn keep_route_distance(&self, _mob: &Mob) -> bool {
        false
    }
    /// Stop on the first edge into the target, before another path can
    /// replace its approach.
    fn stop_on_contact(&self, _mob: &Mob) -> bool {
        false
    }
    /// How long it reckons a step is.
    fn length(&self, from: BlockPos, to: BlockPos) -> f32 {
        distance(from, to)
    }
    /// Whether the mob paddles to the top of water and lava.
    fn floats(&self) -> bool {
        false
    }
    /// For those that plan over the ground.
    #[cfg(test)]
    fn ground(&self) -> Option<&Ground> {
        None
    }
}

/// The most cells an [`Errand::Beside`] looks at. Vanilla spends up to 512 on
/// somewhere it can't reach. In natural terrain one fox in ten or so ends up
/// elsewhere for it, by a block or two.
const SHORT_SEARCH: usize = 96;

/// Why a mob set off by itself: at its usual pace, or on a `Pursuit::Visit`.
#[derive(Clone, Copy)]
pub enum Errand {
    Stroll,
    /// A stroll it can change pace on.
    Amble,
    /// An amble to the block next to a place, once that is put on the ground.
    /// It settles for the nearest of the first [`SHORT_SEARCH`] cells.
    Beside,
    Visit,
}

pub type Edges = SmallVec<[(BlockPos, f32); 26]>;
pub type Destinations = SmallVec<[BlockPos; 10]>;

/// The terrain view lasts for one search or route check.
pub struct View<'a> {
    pub terrain: &'a dyn Terrain,
    cells: &'a mut ground::Cache,
}

impl View<'_> {
    pub fn loaded(&self, pos: BlockPos) -> bool {
        self.terrain.is_loaded(ChunkPos::of_block(pos))
    }
}

#[derive(Default)]
pub struct SearchScratch {
    cells: ground::Cache,
    seen: HashMap<BlockPos, usize, BuildHasherDefault<ChunkHasher>>,
    nodes: Vec<SearchNode>,
    open: OpenSet,
    route: Vec<i64>,
    #[cfg(test)]
    pub(crate) slowest_search: std::time::Duration,
    #[cfg(test)]
    pub(crate) most_expanded: usize,
}

const UNQUEUED: u32 = u32::MAX;

struct SearchNode {
    pos: BlockPos,
    parent: usize,
    distance: f32,
    cost: f32,
    score: f32,
    slot: u32,
    expanded: bool,
}

/// Indexed binary min-heap over [`SearchNode::score`] with in-place priority
/// updates and no secondary tie-breaker, matching vanilla's heap mechanics.
#[derive(Default)]
struct OpenSet(Vec<usize>);

impl OpenSet {
    fn clear(&mut self) {
        self.0.clear();
    }

    fn push(&mut self, nodes: &mut [SearchNode], id: usize) {
        let slot = self.0.len();
        self.0.push(id);
        nodes[id].slot = slot as u32;
        self.bubble_up(nodes, slot);
    }

    fn pop(&mut self, nodes: &mut [SearchNode]) -> Option<usize> {
        let best = *self.0.first()?;
        let tail = self.0.pop().unwrap();
        if !self.0.is_empty() {
            self.0[0] = tail;
            self.sink_down(nodes, 0);
        }
        nodes[best].slot = UNQUEUED;
        Some(best)
    }

    fn update(&mut self, nodes: &mut [SearchNode], id: usize, score: f32) {
        let previous = nodes[id].score;
        nodes[id].score = score;
        let slot = nodes[id].slot as usize;
        if score < previous {
            self.bubble_up(nodes, slot);
        } else {
            self.sink_down(nodes, slot);
        }
    }

    fn bubble_up(&mut self, nodes: &mut [SearchNode], mut slot: usize) {
        let id = self.0[slot];
        let score = nodes[id].score;
        while slot > 0 {
            let parent = (slot - 1) >> 1;
            let parent_id = self.0[parent];
            if score >= nodes[parent_id].score {
                break;
            }
            self.0[slot] = parent_id;
            nodes[parent_id].slot = slot as u32;
            slot = parent;
        }
        self.0[slot] = id;
        nodes[id].slot = slot as u32;
    }

    fn sink_down(&mut self, nodes: &mut [SearchNode], mut slot: usize) {
        let len = self.0.len();
        let id = self.0[slot];
        let score = nodes[id].score;
        loop {
            let left = (slot << 1) + 1;
            if left >= len {
                break;
            }
            let right = left + 1;
            let left_id = self.0[left];
            let left_score = nodes[left_id].score;
            let (child, child_id, child_score) = if right < len {
                let right_id = self.0[right];
                let right_score = nodes[right_id].score;
                // Strict `<` favours the right child on equal scores, which
                // matches vanilla's tie resolution on symmetric obstacles.
                if left_score < right_score {
                    (left, left_id, left_score)
                } else {
                    (right, right_id, right_score)
                }
            } else {
                (left, left_id, left_score)
            };
            if child_score >= score {
                break;
            }
            self.0[slot] = child_id;
            nodes[child_id].slot = slot as u32;
            slot = child;
        }
        self.0[slot] = id;
        nodes[id].slot = slot as u32;
    }
}

impl SearchScratch {
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn reset_cells(&mut self) {
        self.cells = ground::Cache::default();
    }

    pub fn surfaces(
        &mut self,
        terrain: &dyn Terrain,
        mob: &Mob,
        guess: BlockPos,
        rise: i32,
    ) -> Option<BlockPos> {
        let evaluator = mob.ty.navigation;
        evaluator.surfaces(&mut self.view(terrain), mob, guess, rise)
    }

    /// Checks a point of interest without replacing the mob's walk target.
    pub fn can_reach_place(&mut self, terrain: &dyn Terrain, mob: &Mob, place: BlockPos) -> bool {
        let evaluator = mob.ty.navigation;
        let mut view = self.view(terrain);
        let Some(start) = evaluator.start(&mut view, mob) else {
            return false;
        };
        let Some(target) = evaluator.project(&mut view, place) else {
            return false;
        };
        if manhattan(start, target) > 1 && evaluator.place_blocked(&mut view, mob, start, target) {
            return false;
        }
        let range = if mob.ty.hooks.flight.is_some() {
            (mob.follow_range() as f32).max(mob.ty.hooks.route_range)
        } else {
            48.0
        };
        let limits = (range, (range * 16.0) as usize);
        let (end, _) = self.search(terrain, mob, start, &[target], limits, Some(1));
        end.is_some_and(|end| manhattan(self.nodes[end].pos, target) <= 1)
    }

    /// How far it would walk to a place, if it can get there at all.
    pub fn walk_length(
        &mut self,
        terrain: &dyn Terrain,
        mob: &Mob,
        place: BlockPos,
    ) -> Option<f32> {
        let evaluator = mob.ty.navigation;
        let start = evaluator.start(&mut self.view(terrain), mob)?;
        let range = (mob.follow_range() as f32).max(mob.ty.hooks.route_range);
        let limits = (range, (range * 16.0) as usize);
        let (end, _) = self.search(terrain, mob, start, &[place], limits, None);
        end.map(|end| self.nodes[end].distance)
    }

    /// Whether a mob could stand at `place` with a full, opaque block under it
    /// and nothing nearby that it would rather keep away from.
    pub fn firm_footing(&mut self, terrain: &dyn Terrain, place: BlockPos) -> bool {
        let floor = terrain.block(shift(place, 0, -1, 0)).data();
        floor.has_occlusion()
            && floor.light_block == 15
            && Costs::USUAL.of(self.view(terrain).surface(place)) == 0.
    }

    /// Measures the walk to each cell up to `reach` blocks along either axis,
    /// for `strolls_to`, in tenths of a block. A step up or down makes a
    /// move longer. A way round outside that square is always a detour.
    pub fn survey(&mut self, terrain: &dyn Terrain, mob: &Mob, reach: u32, budget: usize) {
        self.seen.clear();
        let evaluator = mob.ty.navigation;
        self.cells.prepare(terrain);
        let Self { cells, seen, .. } = self;
        let mut view = View { terrain, cells };
        let Some(start) = evaluator.start(&mut view, mob) else {
            return;
        };
        let at = block_at(mob.pos);
        seen.insert(start, 0);
        let mut queue = VecDeque::from([start]);
        while let Some(from) = queue.pop_front() {
            let walked = seen[&from];
            for (pos, _) in evaluator.edges(&mut view, mob, from) {
                if at.x.abs_diff(pos.x).max(at.z.abs_diff(pos.z)) > reach {
                    continue;
                }
                let cost = walked + octile(from, pos);
                if cost <= budget && seen.get(&pos).is_none_or(|&best| cost < best) {
                    seen.insert(pos, cost);
                    queue.push_back(pos);
                }
            }
        }
    }

    /// Whether the last survey found a way there without a detour.
    pub fn strolls_to(&self, from: BlockPos, to: BlockPos) -> bool {
        const DETOUR: usize = 5;
        let walked = self.seen.get(&to);
        walked.is_some_and(|&walked| walked <= octile(from, to) + DETOUR)
    }

    fn view<'a>(&'a mut self, terrain: &'a dyn Terrain) -> View<'a> {
        self.cells.prepare(terrain);
        View {
            terrain,
            cells: &mut self.cells,
        }
    }

    fn find(
        &mut self,
        terrain: &dyn Terrain,
        mob: &Mob,
        goal: Intent,
        target: Option<BlockPos>,
        rng: &mut Rng,
    ) -> Option<Box<Path>> {
        let evaluator = mob.ty.navigation;
        let mut view = self.view(terrain);
        let start = evaluator.start(&mut view, mob)?;
        // A flying attack still heads for a player whose own block it can't
        // enter, and stops as near as it gets.
        let flying_melee = goal == Intent::Melee && mob.ty.hooks.flight.is_some();
        let destinations = if let Some(target) = target {
            let place = evaluator.project(&mut view, target);
            smallvec::smallvec![place.or(flying_melee.then_some(target))?]
        } else {
            evaluator.sample(&mut view, mob, rng, goal == Intent::Panic)
        };
        if destinations.is_empty() {
            return None;
        }

        let range = (mob.follow_range() as f32).max(mob.ty.hooks.route_range);
        let pursuit = matches!(
            goal,
            Intent::Parent | Intent::Tempt | Intent::Breed | Intent::Melee | Intent::Ranged
        );
        let reach = if mob.ty.hooks.flight.is_some() {
            match target {
                // A wander flight can end one block short. Partial routes
                // help on long flights, but a local visit needs a full path.
                None => Some(1),
                Some(pos) if flying_melee || distance(start, pos) >= range => Some(0),
                Some(_) => mob.ty.hooks.partial_visits.then_some(0),
            }
        } else if goal == Intent::Stroll
            && let Some(swimmer) = mob.ty.hooks.swimmer
        {
            // Vanilla swimmers follow a partial stroll route towards a target
            // behind a wall or beyond the path budget.
            Some(swimmer.stroll_reach)
        } else if goal == Intent::Visit
            // A nest is a visit to the cell above the eggs.
            && (mob.ty.hooks.adjacent_visits || mob.ty.hooks.raids_eggs)
        {
            Some(1)
        } else if goal == Intent::Visit && mob.ty.hooks.partial_visits {
            // Even a nearby goal can need a detour longer than the follow range.
            Some(0)
        } else {
            // A melee target can be standing somewhere the mob cannot enter.
            pursuit.then_some(u32::from(goal != Intent::Melee))
        };
        let ends = (start, &destinations[..]);
        // A wall can separate two valid places to stand. A walker goes
        // as far as it can without spending a full pursuit budget.
        let limits = if goal == Intent::Stroll
            && target.is_none()
            && mob.ty.hooks.land_stroll != LandStroll::Other
            && mob.ty.hooks.flight.is_none()
            && mob.ty.hooks.swimmer.is_none()
        {
            (Some(0), SHORT_SEARCH)
        } else {
            (reach, usize::MAX)
        };
        self.route(terrain, mob, goal, target, ends, limits)
    }

    /// Searches from the first of `ends` to the others. With no `reach` only
    /// a whole route will do. Otherwise it may stop that many blocks short,
    /// or as near as it gets in the `most` cells it looks at.
    fn route(
        &mut self,
        terrain: &dyn Terrain,
        mob: &Mob,
        goal: Intent,
        target: Option<BlockPos>,
        (start, destinations): (BlockPos, &[BlockPos]),
        (reach, most): (Option<u32>, usize),
    ) -> Option<Box<Path>> {
        #[cfg(test)]
        let started = std::time::Instant::now();
        let range = (mob.follow_range() as f32).max(mob.ty.hooks.route_range);
        // As in vanilla, only those that plan further than they see get a
        // budget to match.
        let budget = if mob.ty.hooks.route_range > super::MobHooks::DEFAULT.route_range {
            range
        } else {
            mob.ty.follow_range as f32
        };
        let limits = (range, ((budget * 16.0) as usize).min(most));
        let (end, expanded) = self.search(terrain, mob, start, destinations, limits, reach);
        #[cfg(test)]
        {
            self.slowest_search = self.slowest_search.max(started.elapsed());
            self.most_expanded = self.most_expanded.max(expanded);
        }
        let _ = expanded;
        let end = end?;
        if end == 0 {
            return None;
        }

        self.route.clear();
        let mut index = end;
        loop {
            let node = &self.nodes[index];
            self.route.push(node.pos.packed());
            if index == 0 {
                break;
            }
            index = node.parent;
        }
        self.route.reverse();
        Some(Box::new(Path {
            nodes: self.route.as_slice().into(),
            target: target.unwrap_or(self.nodes[end].pos),
            checkpoint: relative_position(start, mob.pos),
            revision: terrain.path_revision(),
            cursor: 0,
            node_ticks: 0,
            node_timeout: 0,
            progress_ticks: 0,
            goal,
        }))
    }

    fn search(
        &mut self,
        terrain: &dyn Terrain,
        mob: &Mob,
        start: BlockPos,
        destinations: &[BlockPos],
        (range, limit): (f32, usize),
        reach: Option<u32>,
    ) -> (Option<usize>, usize) {
        let Self {
            cells,
            seen,
            nodes,
            open,
            ..
        } = self;
        let mut view = View { terrain, cells };
        let (preferred, alternatives) = destinations
            .split_first()
            .expect("search has a destination");
        let length = |from, to| mob.ty.navigation.length(from, to);
        let remaining = |pos| distance(pos, *preferred);
        let keep_distance = mob.ty.navigation.keep_route_distance(mob);
        seen.clear();
        nodes.clear();
        open.clear();
        seen.insert(start, 0);
        nodes.push(SearchNode {
            pos: start,
            parent: 0,
            distance: 0.0,
            cost: 0.0,
            score: remaining(start),
            slot: UNQUEUED,
            expanded: false,
        });
        open.push(nodes, 0);

        let mut closest = (remaining(start), 0);
        let mut fallback: Option<(usize, usize)> = None;
        let mut expanded = 0;
        while expanded + 1 < limit {
            let Some(current_id) = open.pop(nodes) else {
                break;
            };
            expanded += 1;
            let (from, walked, base_cost) = {
                let current = &mut nodes[current_id];
                current.expanded = true;
                (current.pos, current.distance, current.cost)
            };
            if manhattan(from, *preferred) <= reach.unwrap_or(0) {
                return (Some(current_id), expanded);
            }
            if let Some(rank) = alternatives.iter().position(|&candidate| from == candidate)
                && fallback.is_none_or(|(old_rank, _)| rank < old_rank)
            {
                fallback = Some((rank, current_id));
            }
            for (pos, penalty) in mob.ty.navigation.edges(&mut view, mob, from) {
                let length = length(from, pos);
                let walked = walked + length;
                let index = seen.get(&pos).copied().unwrap_or(nodes.len());
                if let Some(old) = nodes.get_mut(index) {
                    if old.expanded {
                        continue;
                    }
                    // Most mobs count the last way tried even when a
                    // shorter path to this cell is kept.
                    if !keep_distance {
                        old.distance = walked;
                    }
                }
                let cost = base_cost + length + penalty;
                if walked >= range
                    || nodes
                        .get(index)
                        .is_some_and(|old| old.slot != UNQUEUED && old.cost <= cost)
                {
                    continue;
                }
                let gap = remaining(pos);
                if gap < closest.0 {
                    closest = (gap, index);
                }
                let score = cost + 1.5 * gap;
                if index == nodes.len() {
                    seen.insert(pos, index);
                    nodes.push(SearchNode {
                        pos,
                        parent: current_id,
                        distance: walked,
                        cost,
                        score,
                        slot: UNQUEUED,
                        expanded: false,
                    });
                    open.push(nodes, index);
                } else {
                    let old = &mut nodes[index];
                    old.parent = current_id;
                    old.distance = walked;
                    old.cost = cost;
                    if old.slot != UNQUEUED {
                        open.update(nodes, index, score);
                    } else {
                        old.score = score;
                        open.push(nodes, index);
                    }
                }
                if pos == *preferred && mob.ty.navigation.stop_on_contact(mob) {
                    return (Some(index), expanded);
                }
            }
        }
        let end = fallback.map(|(_, node)| node).or(reach.map(|_| closest.1));
        (end, expanded)
    }
}

/// A position in 256ths of a block, with the low 21 bits of each axis. That
/// wraps every 8,192 blocks, far beyond any chase.
fn pack_feet(feet: [f64; 3]) -> i64 {
    feet.iter().fold(0, |bits, axis| {
        bits << 21 | ((axis * 256.0).floor() as i64 & 0x1f_ffff)
    })
}

/// Whether `feet` is at least a block from the packed position.
fn moved_a_block(packed: i64, feet: [f64; 3]) -> bool {
    let now = pack_feet(feet);
    let squared: i64 = [0, 21, 42]
        .into_iter()
        .map(|shift| {
            // Sign extend the wrapped difference.
            let delta = ((now >> shift) - (packed >> shift)) << 43 >> 43;
            delta * delta
        })
        .sum();
    squared >= 256 * 256
}

impl Mob {
    pub(crate) fn at_waypoint(&self, point: [f64; 3]) -> bool {
        let vertical = if self.ty.hooks.flight.is_some() {
            1.0
        } else {
            0.5
        };
        self.over_waypoint(point) && (self.pos[1] - point[1]).abs() < vertical
    }

    /// Whether it is near enough to a waypoint sideways.
    fn over_waypoint(&self, point: [f64; 3]) -> bool {
        let tolerance = f64::from(self.waypoint_tolerance());
        (self.pos[0] - point[0]).abs() < tolerance && (self.pos[2] - point[2]).abs() < tolerance
    }

    pub(crate) fn waypoint_tolerance(&self) -> f32 {
        // Both the width and the subtraction round before comparing positions.
        let width = self.dimensions()[0] as f32;
        if width > 0.75 {
            width / 2.0
        } else {
            0.75 - width / 2.0
        }
    }

    /// A visit can start in mid-air, before a ground route is available.
    /// A replan for this visit uses the same destination.
    pub fn start_visit(&mut self, target: BlockPos) {
        self.reset_navigation();
        self.nav_target = target.packed();
    }

    pub fn visit_target(&self) -> BlockPos {
        BlockPos::from_packed(self.nav_target)
    }

    pub fn path_target(&self) -> Option<BlockPos> {
        self.path.as_ref().map(|path| path.target)
    }

    pub(crate) fn debug_route(&self) -> Option<(&[i64], u16, BlockPos, u8)> {
        let path = self.path.as_ref()?;
        Some((
            &path.nodes,
            path.cursor,
            path.target,
            100 - path.progress_ticks,
        ))
    }

    /// Every cell of its route, including those behind it, and the one it is
    /// making for.
    #[cfg(test)]
    pub(crate) fn route(&self) -> Option<(&[i64], u16)> {
        let path = self.path.as_ref()?;
        Some((&path.nodes, path.cursor))
    }

    /// Where it is off to on a [`Pursuit::Visit`].
    pub fn visiting(&self) -> Option<BlockPos> {
        let path = self.path.as_ref()?;
        (path.goal == Intent::Visit).then_some(path.target)
    }

    pub(crate) fn ranged_path(&self) -> Option<BlockPos> {
        let path = self.path.as_ref()?;
        (path.goal == Intent::Ranged).then_some(path.target)
    }

    pub fn has_path(&self) -> bool {
        self.path.is_some()
    }

    pub(crate) fn strolling(&self) -> bool {
        self.path
            .as_ref()
            .is_some_and(|path| path.goal == Intent::Stroll)
    }

    /// Counts the current route as one to `target` without replanning it,
    /// so a later request for `target` keeps following the old nodes.
    pub fn retarget_path(&mut self, target: BlockPos) {
        if let Some(path) = &mut self.path {
            path.target = target;
        }
    }

    /// Chases a target standing at `feet`. The chase plans as it starts, once
    /// the target has moved a block from where it stood at the last plan, or
    /// on a 1 in 20 roll, waiting 4 to 10 ticks between plans. A plan keeps
    /// a route that already leads to the target's block, even one planned for
    /// something else and retargeted.
    pub fn chase_melee(
        &mut self,
        terrain: &dyn Terrain,
        finder: &mut SearchScratch,
        feet: [f64; 3],
        start: bool,
        rng: &mut Rng,
    ) {
        // `nav_target` only means something else with a goal pending.
        self.nav_state.set_pending_goal(None);
        self.nav_delay = self.nav_delay.saturating_sub(1);
        let due = start
            || (self.nav_delay == 0
                && (moved_a_block(self.nav_target, feet) || rng.below(20) == 0));
        if !due {
            return;
        }
        self.nav_target = pack_feet(feet);
        self.nav_delay = 4 + rng.below(7) as u8;
        let target = block_at(feet);
        if self.path_target() != Some(target) {
            self.path = finder.find(terrain, self, Intent::Melee, Some(target), rng);
        }
    }

    pub fn partial_path_to(&self, target: BlockPos) -> bool {
        self.path.as_ref().is_some_and(|path| {
            path.target == target && path.nodes.last().is_some_and(|&end| end != target.packed())
        })
    }
    #[cfg(test)]
    pub fn path_layout(&self) -> Option<(usize, usize)> {
        let path = self.path.as_ref()?;
        Some((
            std::mem::size_of::<Path>(),
            std::mem::size_of_val(path.nodes.as_ref()),
        ))
    }

    pub fn can_tempt(&self) -> bool {
        matches!(self.tempt_ticks, 0 | u8::MAX)
    }

    pub(crate) fn following_food(&self) -> bool {
        self.tempt_ticks == u8::MAX
    }

    fn stop_navigation(&mut self) {
        self.path = None;
        self.nav_state.set_pending_goal(None);
    }

    fn queue_replan(&mut self, target: BlockPos, goal: Intent) {
        self.nav_target = target.packed();
        self.nav_state.set_pending_goal(Some(goal));
    }

    fn pending_replan(&self) -> Option<(BlockPos, Intent)> {
        self.nav_state
            .pending_goal()
            .map(|goal| (BlockPos::from_packed(self.nav_target), goal))
    }

    /// Observes collision-changing terrain edits on the active path and runs
    /// any pending edit-triggered replan once vanilla's 20-tick level-time
    /// cooldown has elapsed.
    ///
    /// The replan timestamp (`nav_replan_at`, starting at 0 like vanilla) and
    /// queued destination live on the mob rather than `Path`, so a delayed
    /// replan survives a partial route finishing and failed attempts still
    /// stamp the cooldown. The ring records each edit's tick. Multiple relevant
    /// edits in one tick trigger an immediate replan and queue another for
    /// when the cooldown ends.
    fn advance_path(
        &mut self,
        terrain: &dyn Terrain,
        finder: &mut SearchScratch,
        rng: &mut Rng,
    ) -> bool {
        let now = terrain.game_time();
        let mut replan_at = self.nav_replan_at;
        let mut pending = self.pending_replan();
        let mut immediate: Option<(BlockPos, Intent, i64)> = None;

        if let Some(path) = &mut self.path {
            if pending.is_some() && now.saturating_sub(replan_at) <= 20 {
                path.revision = terrain.path_revision();
            } else {
                let (target, goal) = (path.target, path.goal);
                path.observe_changes(terrain, self.pos, now, |edit_time| {
                    if edit_time.saturating_sub(replan_at) > 20 {
                        replan_at = edit_time;
                        immediate = Some((target, goal, edit_time));
                        pending = None;
                    } else {
                        pending = Some((target, goal));
                    }
                    !(pending.is_some() && now.saturating_sub(replan_at) <= 20)
                });
            }
        }

        if let Some((destination, pending_goal)) = pending
            && now.saturating_sub(replan_at) > 20
        {
            immediate = Some((destination, pending_goal, now));
            pending = None;
        }

        if let Some((destination, goal, stamp)) = immediate {
            if self.ty.navigation.can_plan(terrain, self) {
                self.nav_replan_at = stamp;
                let previous = self.path.take();
                self.path = finder.find(terrain, self, goal, Some(destination), rng);
                if let (Some(old), Some(new_path)) = (previous.as_deref(), self.path.as_deref_mut())
                {
                    new_path.carry_progress(old);
                }
                if self.has_path()
                    && let Some((pending_target, pending_goal)) = pending
                {
                    self.queue_replan(pending_target, pending_goal);
                } else {
                    self.nav_state.set_pending_goal(None);
                }
                return true;
            }
            self.queue_replan(destination, goal);
            return false;
        }

        if let Some((pending_target, pending_goal)) = pending {
            self.queue_replan(pending_target, pending_goal);
        }
        false
    }

    /// Plans a visit on any tick, for a mob that keeps its own time instead of
    /// waiting for its goals' turn. Whatever else it was on the way to goes.
    /// A place out of reach isn't searched for again for a while.
    pub fn begin_visit(
        &mut self,
        terrain: &dyn Terrain,
        finder: &mut SearchScratch,
        to: BlockPos,
        rng: &mut Rng,
    ) -> bool {
        if self
            .path
            .as_ref()
            .is_some_and(|path| path.goal == Intent::Visit)
        {
            return true;
        }
        self.stop_navigation();
        if self.no_ai || self.health <= 0. || !self.ty.navigation.can_plan(terrain, self) {
            return false;
        }
        if self.nav_delay > 0 {
            self.wait_to_plan();
            return false;
        }
        self.path = finder.find(terrain, self, Intent::Visit, Some(to), rng);
        if self.path.is_none() {
            self.nav_delay = 20;
        }
        self.path.is_some()
    }

    /// Counts down to its next try while it has nowhere to go.
    pub fn wait_to_plan(&mut self) {
        self.nav_delay = self.nav_delay.saturating_sub(1);
    }

    /// Takes the next step along the current route, whatever it was planned
    /// for, without searching for a new one.
    pub fn follow_path(&mut self, terrain: &dyn Terrain, speed: f64) -> Option<Step> {
        // Temporarily take ownership so the evaluator can read the mob while
        // the path advances, and free the route immediately when it ends.
        self.path.take().and_then(|mut path| {
            let step = path.follow(terrain, self, speed);
            if step.is_some() {
                self.path = Some(path);
            }
            step
        })
    }

    pub fn navigate(
        &mut self,
        terrain: &dyn Terrain,
        finder: &mut SearchScratch,
        target: Option<&Target>,
        rng: &mut Rng,
    ) -> Option<Step> {
        if self.no_ai || self.health <= 0.0 {
            self.stop_navigation();
            return None;
        }
        self.nav_delay = self.nav_delay.saturating_sub(1);
        let pursuit =
            target.and_then(|target| target.pursuit.map(|pursuit| (target.feet, pursuit)));
        // At the lip the feet are dry for a few ticks before the centre
        // crosses onto land. Finish that step before turning to fight.
        let shore = self.ty.hooks.seeks_shore
            && !terrain.bright_outside()
            && (self.travel_fluid(terrain) == Some(super::TravelFluid::Water)
                || self.path.as_ref().is_some_and(|path| {
                    path.goal == Intent::Stroll
                        && self.path_doorway().is_some_and(|(from, to)| {
                            to == path.target
                                && from.y < to.y
                                && terrain.block(from).data().fluid.is_water()
                        })
                }));
        let entering = !self.nav_state.wet() && target.is_none();
        let pursuit = pursuit.filter(|(feet, goal)| {
            !shore
                || !matches!(goal, Pursuit::Melee)
                || crate::entity::physics::in_water(terrain, *feet)
        });
        let held = self.ty.hooks.holds_still.is_some_and(|held| held(self));
        let panic = self.panicking() && !held;
        let tempting = !panic && matches!(pursuit, Some((_, Pursuit::Tempt)));
        self.tempt_ticks = match self.tempt_ticks {
            _ if tempting => u8::MAX,
            u8::MAX => 100,
            ticks => ticks.saturating_sub(1),
        };
        let (goal, speed, target) = if panic {
            (Intent::Panic, self.ty.panic_speed, None)
        } else if let Some((feet, pursuit)) = pursuit {
            let (goal, speed) = match pursuit {
                Pursuit::Tempt => {
                    if distance_squared(self.pos, feet) < 2.5 * 2.5 {
                        self.reset_navigation();
                        return None;
                    }
                    (Intent::Tempt, self.ty.tempt_speed)
                }
                Pursuit::Melee => (
                    Intent::Melee,
                    self.ty
                        .hostile
                        .as_ref()
                        .unwrap()
                        .melee
                        .as_ref()
                        .map_or(1.0, |melee| melee.speed),
                ),
                Pursuit::Chase { speed } => (Intent::Melee, speed),
                Pursuit::Ranged => (
                    Intent::Ranged,
                    self.ty
                        .hostile
                        .as_ref()
                        .unwrap()
                        .ranged
                        .as_ref()
                        .unwrap()
                        .speed,
                ),
                Pursuit::Strafe {
                    backwards,
                    clockwise,
                } => {
                    self.reset_navigation();
                    let x = feet[0] - self.pos[0];
                    let z = feet[2] - self.pos[2];
                    let progress = if backwards { -1.0 } else { 1.0 };
                    let side = if clockwise { 1.0 } else { -1.0 };
                    return Some(Step {
                        point: [
                            self.pos[0] + x * progress - z * side,
                            self.pos[1],
                            self.pos[2] + z * progress + x * side,
                        ],
                        speed: self.speed() * 0.25,
                    });
                }
                Pursuit::Walk { speed } => (Intent::Walk, speed),
                Pursuit::Visit { speed, close } => {
                    if distance_squared(self.pos, feet) < f64::from(close * close) {
                        self.reset_navigation();
                        return None;
                    }
                    (Intent::Visit, f64::from(speed))
                }
                Pursuit::Hold => {
                    self.stop_navigation();
                    return None;
                }
                Pursuit::Hop { yaw, speed } => {
                    self.reset_navigation();
                    let (sin, cos) = f64::from(yaw).to_radians().sin_cos();
                    return Some(Step {
                        point: [self.pos[0] - sin, self.pos[1], self.pos[2] + cos],
                        speed,
                    });
                }
                Pursuit::Direct => {
                    self.reset_navigation();
                    return Some(Step {
                        point: feet,
                        speed: self.speed(),
                    });
                }
                Pursuit::Swim { speed } => {
                    self.reset_navigation();
                    return Some(Step {
                        point: feet,
                        speed: self.speed() * speed,
                    });
                }
                Pursuit::Breed => (Intent::Breed, 1.0),
                Pursuit::Parent => (
                    Intent::Parent,
                    self.ty.breeding.as_ref().unwrap().follow_speed,
                ),
            };
            (goal, speed, Some(block_at(feet)))
        } else {
            if let Some(hostile) = &self.ty.hostile
                && target.is_some()
                && !shore
                && (hostile.melee.is_some() || self.ty.hooks.hostile_pursuit.is_some())
            {
                if self
                    .path
                    .as_ref()
                    .is_some_and(|path| path.goal == Intent::Melee)
                {
                    self.path = None;
                }
                if self.nav_state.pending_goal() == Some(Intent::Melee) {
                    self.nav_state.set_pending_goal(None);
                }
                return None;
            }
            (
                Intent::Stroll,
                self.ty.hooks.stroll_speed.unwrap_or(1.0),
                None,
            )
        };

        if self.path.as_ref().is_some_and(|path| path.goal != goal) {
            self.path = None;
            self.nav_delay = 0;
        }
        if self
            .nav_state
            .pending_goal()
            .is_some_and(|pending| pending != goal)
        {
            self.nav_state.set_pending_goal(None);
        }
        let recomputed = self.advance_path(terrain, finder, rng);
        let first_swim = goal == Intent::Stroll
            && self.ticks == 1
            && self.nav_state.wet()
            && self.ty.hooks.swimmer.is_some_and(|kind| kind.early_stroll);
        // A target acquired before setting off keeps it on the bed. Otherwise
        // it starts the walk as soon as it enters the water after dark.
        let beach = shore && goal == Intent::Stroll && entering;
        let update = beach
            || first_swim
            || self.goal_update()
            || (goal == Intent::Stroll && self.ty.hooks.stroll_every_tick);
        let should_search = if recomputed || !update || self.nav_delay != 0 {
            false
        } else if let Some(path) = &self.path {
            target.is_some_and(|target| target != path.target)
                && self.ty.navigation.can_plan(terrain, self)
        } else if !self.ty.navigation.can_plan(terrain, self) {
            if goal == Intent::Melee {
                // Vanilla's melee goal applies its 20-tick canUse cooldown when
                // initial path planning fails (e.g. before a newly spawned
                // ground mob settles on the floor).
                self.nav_delay = 20;
            }
            false
        } else if shore && goal == Intent::Stroll && !beach && !self.on_ground {
            false
        } else if goal != Intent::Stroll
            || first_swim
            || beach
            || self.ty.hooks.forced_stroll.is_some_and(|take| take(self))
        {
            true
        } else if self.ty.hooks.land_stroll == LandStroll::Never
            || self.ty.hooks.stroll_requires_no_target && self.goal_target != 0
            || self.ty.hooks.land_stroll.checks_idle() && self.idle_ticks() >= 100 && !shore
        {
            // Distant mobs finish a walk but stop picking fresh ones.
            // Monsters count three times as fast in bright light.
            false
        } else if let Some(swimmer) = self
            .ty
            .hooks
            .swimmer
            .filter(|_| !self.ty.hooks.land_stroll.checks_idle() || self.nav_state.wet())
        {
            // A larva can also roll an ordinary stroll on its first tick.
            let settling = self.ticks == 0
                && swimmer.early_stroll
                && swimmer.amphibious
                && self.travel_fluid(terrain) == Some(super::TravelFluid::Water);
            !settling && rng.below(swimmer.stroll) == 0
        } else {
            rng.below(if shore {
                20
            } else if self.ty.hooks.flight.is_some() && !self.ty.hooks.land_stroll.checks_idle() {
                10
            } else {
                self.ty.hooks.stroll_interval
            }) == 0
        };
        if should_search {
            self.nav_delay = match goal {
                Intent::Parent | Intent::Walk => 10,
                Intent::Melee | Intent::Ranged => {
                    let distance = distance_squared(
                        self.pos,
                        target.map_or(self.pos, |pos| [pos.x, pos.y, pos.z].map(f64::from)),
                    );
                    4 + rng.below(7) as u8
                        + if distance > 1024.0 {
                            10
                        } else if distance > 256.0 {
                            5
                        } else {
                            0
                        }
                }
                Intent::Panic | Intent::Tempt | Intent::Breed => 2,
                // A place out of reach isn't searched for every tick.
                Intent::Visit => 20,
                Intent::Stroll => 0,
            };
            let route = finder.find(terrain, self, goal, target, rng);
            if matches!(goal, Intent::Melee | Intent::Ranged) && route.is_none() {
                self.nav_delay += 15;
            }
            if let Some(route) = route {
                // Keep a delayed edit-triggered replan when a regular search
                // rebuilds a route for the same goal and destination.
                if self.pending_replan() != Some((route.target, goal)) {
                    self.nav_state.set_pending_goal(None);
                }
                self.path = Some(route);
            }
        }

        // Path timeouts must use walking speed on shore as well.
        let speed = match self.ty.hooks.swimmer.filter(|s| s.amphibious) {
            Some(kind) if self.travel_fluid(terrain).is_none() && self.speed() > 0. => {
                (kind.land_pace)(speed * self.speed()) / self.speed()
            }
            _ => speed,
        };
        let step = self.follow_path(terrain, speed);
        match target {
            Some(target)
                if step.is_none() && goal == Intent::Melee && self.ty.hooks.climbs_walls
                    // A failed first search in mid-air starts the melee delay.
                    // It cannot steer as though a climb had already begun.
                    && (self.on_ground || self.flags.climbing()) =>
            {
                self.climb_towards(target, speed)
            }
            _ => step,
        }
    }

    /// A climber with no route left heads straight for the target's block,
    /// up any wall on the way, until it is within its own width of it.
    fn climb_towards(&self, target: BlockPos, speed: f64) -> Option<Step> {
        let width = self.dimensions()[0];
        let near = |y: i32| {
            let centre = [target.x, y, target.z].map(|axis| f64::from(axis) + 0.5);
            distance_squared(centre, self.pos) < width * width
        };
        let arrived = near(target.y)
            || (self.pos[1] > f64::from(target.y) && near(self.pos[1].floor() as i32));
        // Like any wanted position, this aims at the block's corner.
        (!arrived).then(|| Step {
            point: [target.x, target.y, target.z].map(f64::from),
            speed: self.speed() * speed,
        })
    }
}

impl Mob {
    /// The node its path last passed and the one it is heading for, while
    /// it follows one.
    pub fn path_doorway(&self) -> Option<(BlockPos, BlockPos)> {
        let path = self.path.as_ref()?;
        let cursor = usize::from(path.cursor);
        let next = BlockPos::from_packed(*path.nodes.get(cursor)?);
        let previous = cursor
            .checked_sub(1)
            .map_or(next, |index| BlockPos::from_packed(path.nodes[index]));
        Some((previous, next))
    }

    /// Up to three nearby path nodes (current, next, previous) for door breaking.
    pub fn path_door_candidates(&self) -> SmallVec<[BlockPos; 3]> {
        let mut nodes = SmallVec::new();
        let Some(path) = self.path.as_ref() else {
            return nodes;
        };
        let cursor = usize::from(path.cursor);
        for index in [cursor, cursor + 1]
            .into_iter()
            .chain(cursor.checked_sub(1))
        {
            if let Some(&packed) = path.nodes.get(index) {
                nodes.push(BlockPos::from_packed(packed));
            }
        }
        nodes
    }

    /// Plans a walk to `to` for a mob that picks its own places. A stroll goes
    /// as near as it can and a visit has to end beside it at least.
    pub fn set_off(
        &mut self,
        terrain: &dyn Terrain,
        finder: &mut SearchScratch,
        to: BlockPos,
        errand: Errand,
    ) -> bool {
        if !self.ty.navigation.can_plan(terrain, self) {
            return false;
        }
        let (intent, reach) = match errand {
            Errand::Stroll => (Intent::Stroll, 0),
            Errand::Amble => (Intent::Visit, 0),
            Errand::Beside | Errand::Visit => (Intent::Visit, 1),
        };
        self.stop_navigation();
        let navigation = self.ty.navigation;
        let (to, most) = match errand {
            Errand::Beside => (
                navigation.project(&mut finder.view(terrain), to),
                SHORT_SEARCH,
            ),
            _ => (Some(to), usize::MAX),
        };
        let Some(to) = to else {
            return false;
        };
        let start = navigation.start(&mut finder.view(terrain), self);
        self.path = start.and_then(|start| {
            let ends = (start, &[to][..]);
            finder.route(terrain, self, intent, Some(to), ends, (Some(reach), most))
        });
        let near = self.path.as_ref().and_then(|path| path.nodes.last());
        let near = near.is_some_and(|&end| manhattan(BlockPos::from_packed(end), to) <= reach);
        if !near && matches!(errand, Errand::Visit) {
            self.path = None;
        }
        self.path.is_some()
    }

    /// What it makes of a cell and where it could go from there.
    #[cfg(test)]
    pub(crate) fn look(
        &self,
        terrain: &dyn Terrain,
        finder: &mut SearchScratch,
        at: BlockPos,
    ) -> Option<(Surface, Edges)> {
        finder.cells.prepare(terrain);
        let mut view = finder.view(terrain);
        let surface = self.ty.navigation.ground()?.surface(&mut view, self, at);
        Some((surface, self.ty.navigation.edges(&mut view, self, at)))
    }

    /// The route it would take to a cell, or as near as it gets.
    #[cfg(test)]
    pub(crate) fn plan(
        &mut self,
        terrain: &dyn Terrain,
        finder: &mut SearchScratch,
        to: BlockPos,
    ) -> Vec<BlockPos> {
        self.path = None;
        let to = self.ty.navigation.project(&mut finder.view(terrain), to);
        self.set_off(terrain, finder, to.unwrap(), Errand::Stroll);
        let nodes = self.path.iter().flat_map(|path| path.nodes.iter());
        nodes.map(|&node| BlockPos::from_packed(node)).collect()
    }

    #[cfg(test)]
    pub(crate) fn move_to(
        &mut self,
        terrain: &dyn Terrain,
        finder: &mut SearchScratch,
        destination: BlockPos,
        rng: &mut Rng,
    ) -> bool {
        if !self.ty.navigation.can_plan(terrain, self) {
            return false;
        }
        self.path = finder.find(terrain, self, Intent::Stroll, Some(destination), rng);
        self.path.is_some()
    }
}

impl Path {
    /// Carries the stuck-detection timer and checkpoint across an edit-triggered
    /// replan, matching vanilla's stuck check.
    fn carry_progress(&mut self, old: &Path) {
        let (Some(&old_start), Some(&new_start)) = (old.nodes.first(), self.nodes.first()) else {
            return;
        };
        let old_origin = BlockPos::from_packed(old_start);
        let new_origin = BlockPos::from_packed(new_start);
        self.progress_ticks = old.progress_ticks;
        self.checkpoint = [
            old.checkpoint[0] + (old_origin.x - new_origin.x) as f32,
            old.checkpoint[1] + (old_origin.y - new_origin.y) as f32,
            old.checkpoint[2] + (old_origin.z - new_origin.z) as f32,
        ];
    }

    /// Feeds each relevant collision-changing edit or chunk boundary event
    /// since the last observation to `on_hit` with its level `game_time`,
    /// stopping early if `on_hit` returns `false`.
    fn observe_changes(
        &mut self,
        terrain: &dyn Terrain,
        mob_pos: [f64; 3],
        now: i64,
        mut on_hit: impl FnMut(i64) -> bool,
    ) {
        let revision = terrain.path_revision();
        if self.revision == revision {
            return;
        }
        match terrain.path_changes_since(self.revision) {
            TerrainChanges::None => {}
            TerrainChanges::Exact(head, tail) => {
                for &entry in head.iter().chain(tail.iter()) {
                    if self.affected_by(mob_pos, entry.change()) && !on_hit(entry.time(now)) {
                        break;
                    }
                }
            }
            TerrainChanges::Overflow => {
                let _ = on_hit(now);
            }
        }
        self.revision = revision;
    }

    fn affected_by(&self, mob_pos: [f64; 3], change: TerrainChange) -> bool {
        let remaining = self.nodes.len().saturating_sub(usize::from(self.cursor));
        let Some(&last) = self.nodes.last() else {
            return false;
        };
        if remaining == 0 {
            return false;
        }
        let end = BlockPos::from_packed(last);
        let mid = [
            (f64::from(end.x) + mob_pos[0]) * 0.5,
            (f64::from(end.y) + mob_pos[1]) * 0.5,
            (f64::from(end.z) + mob_pos[2]) * 0.5,
        ];
        let radius = remaining as f64;
        let radius_sq = radius * radius;
        match change {
            TerrainChange::Block(pos) => {
                let dx = (f64::from(pos.x) + 0.5) - mid[0];
                let dy = (f64::from(pos.y) + 0.5) - mid[1];
                let dz = (f64::from(pos.z) + 0.5) - mid[2];
                dx * dx + dy * dy + dz * dz < radius_sq
            }
            TerrainChange::Chunk(chunk) => {
                let min_x = f64::from(chunk.x * 16);
                let max_x = f64::from(chunk.x * 16 + 16);
                let min_z = f64::from(chunk.z * 16);
                let max_z = f64::from(chunk.z * 16 + 16);
                let dx = mid[0] - mid[0].clamp(min_x, max_x);
                let dz = mid[2] - mid[2].clamp(min_z, max_z);
                dx * dx + dz * dz < radius_sq
            }
        }
    }

    fn follow(&mut self, terrain: &dyn Terrain, mob: &Mob, speed: f64) -> Option<Step> {
        let evaluator = mob.ty.navigation;
        let mut node = BlockPos::from_packed(*self.nodes.get(usize::from(self.cursor))?);
        let mut point = evaluator.waypoint(terrain, mob, node);
        let reached = if !mob.on_ground
            && let Some(passed) = mob.ty.hooks.airborne_waypoint
        {
            passed(mob, node)
        } else {
            evaluator.passed(mob, node, point)
        };
        // A wandering or attacking bee can aim ahead along a leg. A turn back
        // or across an opening needs the current waypoint first. Allays
        // and ghastlings always look ahead.
        let ahead = mob.ty.hooks.flight.is_some_and(|flight| {
            matches!(flight, FlightGoal::Fetch | FlightGoal::Balloon)
                || matches!(self.goal, Intent::Stroll | Intent::Melee)
        }) && distance_squared(mob.pos, point) < 4.0
            && self
                .nodes
                .get(usize::from(self.cursor) + 1)
                .is_some_and(|&next| {
                    let next = evaluator.waypoint(terrain, mob, BlockPos::from_packed(next));
                    (0..3)
                        .map(|i| (point[i] - mob.pos[i]) * (next[i] - point[i]))
                        .sum::<f64>()
                        > 0.0
                });
        // An attack never turns back to the cell its route starts in.
        let starting =
            self.goal == Intent::Melee && self.cursor == 0 && mob.ty.hooks.flight.is_some();
        // So does a swimmer with clear water in between.
        let clear = distance_squared(mob.pos, point) < 4.0
            && self
                .nodes
                .get(usize::from(self.cursor) + 1)
                .is_some_and(|&next| evaluator.sees(terrain, mob, BlockPos::from_packed(next)));
        // A fast runner can land beyond a cell without stopping in it. It only
        // turns back if it has run past the next one too, or has yet to drop
        // into it.
        let level = mob.on_ground && (mob.pos[1] - point[1]).abs() < 0.5;
        let overran = level && mob.ty.hooks.flight.is_none() && {
            let next = self.nodes.get(usize::from(self.cursor) + 1);
            next.is_some_and(|&next| {
                let next = evaluator.waypoint(terrain, mob, BlockPos::from_packed(next));
                let [dx, dz] = [0, 2].map(|i| next[i] - point[i]);
                let [x, z] = [0, 2].map(|i| mob.pos[i] - point[i]);
                let along = x * dx + z * dz;
                let aside = (x * dz - z * dx).abs();
                along > 0. && x * x + z * z < 4. && aside < 0.5 * dx.hypot(dz)
            })
        };
        // Several edits in one tick can truncate a route before the queued
        // search sees the new edge. Keep approaching the last safe centre
        // until it is within a stride, without aiming across the gap.
        let approaching = reached
            && level
            && usize::from(self.cursor) + 1 == self.nodes.len()
            && mob.nav_state.pending_goal().is_some()
            && manhattan(node, self.target) > 1
            && (point[0] - mob.pos[0]).hypot(point[2] - mob.pos[2]) > mob.speed() * speed
            && terrain
                .block(shift(
                    node,
                    (self.target.x - node.x).signum(),
                    -1,
                    (self.target.z - node.z).signum(),
                ))
                .data()
                .is_air();
        let advanced = (reached && !approaching) || ahead || clear || starting || overran;
        if advanced {
            self.cursor += 1;
            self.node_timeout = 0;
            node = BlockPos::from_packed(*self.nodes.get(usize::from(self.cursor))?);
            point = evaluator.waypoint(terrain, mob, node);
        }
        if !terrain.is_loaded(ChunkPos::of_block(node)) {
            return None;
        }

        let speed = mob.speed() * speed;
        let start = BlockPos::from_packed(self.nodes[0]);
        self.progress_ticks += 1;
        // Leaving the first cell of a route planned round an edit keeps the
        // progress carried over from the old one.
        let carried = self.cursor == 1 && self.progress_ticks > 1;
        if advanced && !carried {
            // Each node gets the full time to make headway in.
            self.progress_ticks = 0;
            self.checkpoint = relative_position(start, mob.pos);
        } else if self.progress_ticks > 100 {
            let minimum = speed.min(speed * speed) * 25.0;
            let relative = relative_position(start, mob.pos);
            if distance_squared(relative.map(f64::from), self.checkpoint.map(f64::from))
                < minimum * minimum
            {
                return None;
            }
            self.progress_ticks = 0;
            self.checkpoint = relative;
        }
        if self.node_timeout == 0 {
            self.node_ticks = 0;
            self.node_timeout =
                (distance_squared(mob.pos, point).sqrt() / speed * 60.0).ceil() as u16;
        } else {
            self.node_ticks = self.node_ticks.saturating_add(1);
            if self.node_ticks >= self.node_timeout {
                return None;
            }
        }
        Some(Step { point, speed })
    }
}

fn distance(a: BlockPos, b: BlockPos) -> f32 {
    let [x, y, z] = [a.x - b.x, a.y - b.y, a.z - b.z].map(|d| d as f32);
    (x * x + y * y + z * z).sqrt()
}

/// The shortest walk between two cells on open ground, in tenths of a block.
fn octile(a: BlockPos, b: BlockPos) -> usize {
    let (x, z) = (a.x.abs_diff(b.x), a.z.abs_diff(b.z));
    let climb = [0, 4, 10][a.y.abs_diff(b.y).min(2) as usize];
    (x.max(z) * 10 + x.min(z) * 4 + climb) as usize
}

fn manhattan(a: BlockPos, b: BlockPos) -> u32 {
    a.x.abs_diff(b.x) + a.y.abs_diff(b.y) + a.z.abs_diff(b.z)
}

// Subtract the block origin before narrowing, including far from spawn.
fn relative_position(origin: BlockPos, pos: [f64; 3]) -> [f32; 3] {
    let origin = [origin.x, origin.y, origin.z].map(f64::from);
    std::array::from_fn(|axis| (pos[axis] - origin[axis]) as f32)
}

fn distance_squared(a: [f64; 3], b: [f64; 3]) -> f64 {
    (a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)
}

fn shift(pos: BlockPos, x: i32, y: i32, z: i32) -> BlockPos {
    BlockPos::new(pos.x + x, pos.y + y, pos.z + z)
}
