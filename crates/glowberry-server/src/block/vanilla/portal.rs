//! Nether portals, and the fire that lights them.

use glowberry_data::{
    Aabb, BlockState, TagKey, block,
    property::{AXIS, Axis},
    tags,
};
use glowberry_protocol::{item::ItemStack, packets::block::BlockHit, packets::block::BlockPos};

use super::{Behaviour, BlockWorld, Rules, fire, has};
use crate::block::{
    DirectionExt, NEIGHBOUR_ORDER, UseResult, interact::Actor, level::flags, relative,
};

const FRAME_BLOCKS: TagKey = tags::block::NETHER_PORTAL_FRAME;

/// The longest side a portal's interior may have.
pub const MAX_SIDE: i32 = 21;
const MIN_WIDTH: i32 = 2;
const MIN_HEIGHT: i32 = 3;

/// The inside of an obsidian frame: a rectangle of open blocks with frame
/// under, over and to both sides of it. The corners don't matter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Frame {
    pub axis: Axis,
    /// The interior's lowest block, at its lower x or z.
    pub corner: BlockPos,
    pub width: i32,
    pub height: i32,
    /// How many of the interior's blocks are portal blocks.
    portals: i32,
}

/// One block along a portal's axis.
pub fn along(axis: Axis, pos: BlockPos, blocks: i32) -> BlockPos {
    match axis {
        Axis::X => BlockPos::new(pos.x + blocks, pos.y, pos.z),
        _ => BlockPos::new(pos.x, pos.y, pos.z + blocks),
    }
}

fn above(pos: BlockPos, blocks: i32) -> BlockPos {
    BlockPos::new(pos.x, pos.y + blocks, pos.z)
}

/// Air, fire and portal blocks are the inside of a frame.
fn is_open(level: &BlockWorld<'_>, pos: BlockPos) -> bool {
    let state = level.block(pos);
    state.data().is_air() || level.rules.is_fire(state) || is_portal(state)
}

fn is_frame(level: &BlockWorld<'_>, pos: BlockPos) -> bool {
    has(FRAME_BLOCKS, level.block(pos))
}

pub fn is_portal(state: BlockState) -> bool {
    state.block() == block::NETHER_PORTAL.block()
}

impl Frame {
    /// The frame standing along `axis` whose interior holds `pos`, if there
    /// is a whole one of a size a portal can have.
    pub fn around(level: &BlockWorld<'_>, pos: BlockPos, axis: Axis) -> Option<Self> {
        // Down to the interior's lowest row.
        let mut base = pos;
        for _ in 0..MAX_SIDE {
            if !is_open(level, above(base, -1)) {
                break;
            }
            base = above(base, -1);
        }
        // How far the lowest row runs over frame blocks before it meets one.
        let run = |from: BlockPos, sign: i32| {
            for distance in 0..=MAX_SIDE {
                let at = along(axis, from, sign * distance);
                if !is_open(level, at) {
                    return is_frame(level, at).then_some(distance);
                }
                if !is_frame(level, above(at, -1)) {
                    return None;
                }
            }
            None
        };
        let back = run(base, -1)?;
        let corner = along(axis, base, 1 - back);
        let width = run(corner, 1).filter(|width| (MIN_WIDTH..=MAX_SIDE).contains(width))?;

        let mut portals = 0;
        let mut height = MAX_SIDE;
        'rows: for row in 0..MAX_SIDE {
            let start = above(corner, row);
            let walled = is_frame(level, along(axis, start, -1))
                && is_frame(level, along(axis, start, width));
            if !walled {
                height = row;
                break;
            }
            for column in 0..width {
                let at = along(axis, start, column);
                if !is_open(level, at) {
                    height = row;
                    break 'rows;
                }
                portals += i32::from(is_portal(level.block(at)));
            }
        }
        let roofed =
            (0..width).all(|column| is_frame(level, along(axis, above(corner, height), column)));
        ((MIN_HEIGHT..=MAX_SIDE).contains(&height) && roofed).then_some(Self {
            axis,
            corner,
            width,
            height,
            portals,
        })
    }

    /// A frame around `pos` with no portal in it yet, trying the x axis
    /// first.
    fn unlit(level: &BlockWorld<'_>, pos: BlockPos) -> Option<Self> {
        [Axis::X, Axis::Z]
            .into_iter()
            .filter_map(|axis| Self::around(level, pos, axis))
            .find(|frame| frame.portals == 0)
    }

    /// Whether every block of the interior is a portal block.
    pub fn is_lit(&self) -> bool {
        self.portals == self.width * self.height
    }

    /// Fills the interior with portal blocks, which don't check on each
    /// other as they go in.
    fn light(&self, level: &mut BlockWorld<'_>) {
        let portal = block::NETHER_PORTAL
            .with(AXIS, self.axis)
            .unwrap_or(block::NETHER_PORTAL);
        for row in 0..self.height {
            for column in 0..self.width {
                let at = along(self.axis, above(self.corner, row), column);
                level.set_block(at, portal, flags::SEND | flags::NO_RESHAPE);
            }
        }
    }
}

/// Portal blocks: gone as soon as their frame or one of their own is.
pub static NETHER_PORTAL: Behaviour = Behaviour {
    reshape: |level, change| {
        let axis = change.state.get(AXIS).unwrap_or(Axis::X);
        let direction = change.direction.axis();
        // What happens in front of a portal or behind it doesn't matter.
        let beside = direction != axis && direction != Axis::Y;
        let stays = beside
            || is_portal(change.neighbour)
            || Frame::around(level, change.pos, axis).is_some_and(|frame| frame.is_lit());
        if stays { change.state } else { block::AIR }
    },
    ..Behaviour::DEFAULT
};

/// A new fire inside an empty frame becomes the portal. Returns whether it
/// did.
pub(super) fn light_frame(level: &mut BlockWorld<'_>, pos: BlockPos) -> bool {
    let Some(frame) = Frame::unlit(level, pos) else {
        return false;
    };
    frame.light(level);
    true
}

/// A click with flint and steel or a fire charge: fire in front of the
/// clicked face, if it can burn there or would light a portal. `None` if
/// the item lights nothing.
pub fn ignite(
    level: &mut BlockWorld<'_>,
    actor: &Actor<'_>,
    item: &ItemStack,
    hit: BlockHit,
) -> Option<UseResult> {
    let (sound, result) = match item.item().name() {
        "minecraft:flint_and_steel" => ("minecraft:item.flintandsteel.use", UseResult::WoreTool(1)),
        "minecraft:fire_charge" => ("minecraft:item.firecharge.use", UseResult::Consumed),
        _ => return None,
    };
    let target = level.block(hit.pos);
    if target.block() == block::TNT.block() {
        if !super::redstone::prime(level, hit.pos, Some(actor.entity_id)) {
            return Some(UseResult::Refused);
        }
        level.set_block(hit.pos, block::AIR, flags::DEFAULT);
        return Some(result);
    }
    if super::interactions::lightable(target) {
        use glowberry_terrain::random::Rng;
        let pitch = level.block_random().map_or(1.0, |rng| {
            if matches!(result, UseResult::WoreTool(_)) {
                0.8 + 0.4 * rng.next_float()
            } else {
                1.0 + (rng.next_float() - rng.next_float()) * 0.2
            }
        });
        level.play_sound(Some(actor.entity_id), hit.pos, sound, 1.0, pitch);
        level.set_block(
            hit.pos,
            super::set(target, glowberry_data::property::LIT, true),
            flags::DEFAULT,
        );
        return Some(result);
    }
    let pos = relative(hit.pos, hit.face);
    if !level.block(pos).data().is_air() {
        return Some(UseResult::Refused);
    }
    let Some(fire) = ignition_state(level, pos) else {
        return Some(UseResult::Refused);
    };
    level.play_sound(Some(actor.entity_id), pos, sound, 1.0, 1.0);
    level.set_block(pos, fire, flags::DEFAULT);
    Some(result)
}

/// Fire without support can still light an empty frame.
pub(super) fn ignition_state(level: &BlockWorld<'_>, pos: BlockPos) -> Option<BlockState> {
    fire::burning_at(level, pos).or_else(|| {
        (NEIGHBOUR_ORDER
            .iter()
            .any(|&side| is_frame(level, relative(pos, side)))
            && Frame::unlit(level, pos).is_some())
        .then_some(block::FIRE)
    })
}

/// A standing portal: the upright rectangle of its blocks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Gate {
    pub axis: Axis,
    /// The lowest block, at the lower x or z.
    pub corner: BlockPos,
    pub width: i32,
    pub height: i32,
}

impl Gate {
    /// The portal the block at `pos` is part of: the largest rectangle of
    /// blocks in the same state around it, found from the row through
    /// `pos` and the height all of that row's columns share. `None` if
    /// there is no portal block there.
    pub fn around(block_at: impl Fn(BlockPos) -> BlockState, pos: BlockPos) -> Option<Self> {
        let state = block_at(pos);
        let axis = state.get(AXIS).filter(|_| is_portal(state))?;
        let reach = |from: BlockPos, step: &dyn Fn(BlockPos, i32) -> BlockPos| {
            (1..MAX_SIDE)
                .take_while(|&n| block_at(step(from, n)) == state)
                .count() as i32
        };
        let left = reach(pos, &|at, n| along(axis, at, -n));
        let right = reach(pos, &|at, n| along(axis, at, n));
        let columns = || (-left..=right).map(|column| along(axis, pos, column));
        let down = columns().map(|at| reach(at, &|at, n| above(at, -n))).min();
        let up = columns().map(|at| reach(at, &|at, n| above(at, n))).min();
        let (down, up) = (down.unwrap_or(0), up.unwrap_or(0));
        Some(Self {
            axis,
            corner: above(along(axis, pos, -left), -down),
            width: left + 1 + right,
            height: down + 1 + up,
        })
    }

    /// Where someone at `position` stands in the portal: how far across
    /// and how far up the room their body leaves (0 to 1 each), and how
    /// many blocks in front of its middle.
    pub fn standing(&self, position: [f64; 3], body_width: f64, body_height: f64) -> [f64; 3] {
        let (across, through) = match self.axis {
            Axis::X => (0, 2),
            _ => (2, 0),
        };
        let corner = [self.corner.x, self.corner.y, self.corner.z].map(f64::from);
        let room = f64::from(self.width) - body_width;
        let headroom = f64::from(self.height) - body_height;
        let share = |distance: f64, room: f64| (distance / room).clamp(0.0, 1.0);
        [
            if room > 0.0 {
                share(position[across] - (corner[across] + body_width / 2.0), room)
            } else {
                0.5
            },
            if headroom > 0.0 {
                share(position[1] - corner[1], headroom)
            } else {
                0.0
            },
            position[through] - (corner[through] + 0.5),
        ]
    }

    /// The position in this portal that matches a [`Self::standing`] in
    /// another.
    pub fn position(&self, standing: [f64; 3], body_width: f64, body_height: f64) -> [f64; 3] {
        let [across, up, through] = standing;
        let across = body_width / 2.0 + (f64::from(self.width) - body_width) * across;
        let up = (f64::from(self.height) - body_height) * up;
        let through = 0.5 + through;
        let corner = [self.corner.x, self.corner.y, self.corner.z].map(f64::from);
        match self.axis {
            Axis::X => [corner[0] + across, corner[1] + up, corner[2] + through],
            _ => [corner[0] + through, corner[1] + up, corner[2] + across],
        }
    }

    /// Whether a box overlaps one of the portal's blocks: the thin pane in
    /// the middle of each, not the whole block.
    pub fn touches(state: BlockState, pos: BlockPos, body: &Aabb) -> bool {
        const PANE: (f64, f64) = (6.0 / 16.0, 10.0 / 16.0);
        let thin = match state.get(AXIS) {
            Some(Axis::X) => 2,
            _ => 0,
        };
        let origin = [pos.x, pos.y, pos.z].map(f64::from);
        (0..3).all(|i| {
            let (low, high) = if i == thin { PANE } else { (0.0, 1.0) };
            body.min[i] < origin[i] + high && body.max[i] > origin[i] + low
        })
    }
}

/// The columns a new portal is looked for in, as offsets from the
/// traveller: out to 16 blocks, winding outwards from the middle. Vanilla
/// takes the first of equally near spots, so the order is its own.
fn columns() -> impl Iterator<Item = (i32, i32)> {
    // East, south, west, north, each pair of legs one block longer.
    const TURNS: [(i32, i32); 4] = [(1, 0), (0, 1), (-1, 0), (0, -1)];
    let mut at = (0, 0);
    let legs = (0..).flat_map(|leg| std::iter::repeat_n(TURNS[leg % 4], leg / 2 + 1));
    std::iter::once(at)
        .chain(legs.map(move |(x, z)| {
            at = (at.0 + x, at.1 + z);
            at
        }))
        .take(33 * 33)
}

/// How far a new portal's blocks can be from the traveller along x or z.
pub const BUILD_REACH: i32 = 16 + 3;

/// Where a new portal goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Site {
    /// The lowest portal block, at the lower x or z.
    pub corner: BlockPos,
    /// Nothing there to stand on or step out into: it gets a platform.
    pub platform: bool,
}

/// A block of a new portal: `across` along its axis from the corner, `up`
/// from it and `aside` in front of or behind it.
fn part(axis: Axis, corner: BlockPos, across: i32, up: i32, aside: i32) -> BlockPos {
    let at = along(axis, above(corner, up), across);
    match axis {
        Axis::X => BlockPos::new(at.x, at.y, at.z + aside),
        _ => BlockPos::new(at.x + aside, at.y, at.z),
    }
}

/// Where the portal goes that a traveller arriving at `origin` comes out
/// of when none is near, as vanilla chooses: the nearest ground in reach
/// with room for the frame, ground wide enough to step off on both sides
/// if there is any, and failing all that a platform in mid air or solid
/// rock. `surface` gives a column's motion blocking height and
/// `bottom..=top` the layers a portal may use. `None` if the dimension is
/// too low for a portal.
pub fn site(
    block_at: impl Fn(BlockPos) -> BlockState,
    rules: &Rules,
    origin: BlockPos,
    axis: Axis,
    (bottom, top): (i32, i32),
    surface: impl Fn(i32, i32) -> i32,
    border: i32,
) -> Option<Site> {
    let free = |pos: BlockPos| {
        let data = block_at(pos).data();
        data.is_replaceable() && data.fluid.is_empty()
    };
    // Room for the frame and what stands in it, on solid ground, `aside`
    // blocks in front of or behind the portal.
    let fits = |corner: BlockPos, aside: i32| {
        (-1..3).all(|across| {
            (-1..4).all(|up| {
                let at = part(axis, corner, across, up, aside);
                match up {
                    -1 => rules.counts_as_solid(block_at(at)),
                    _ => free(at),
                }
            })
        })
    };

    let mut roomy: Option<(i64, BlockPos)> = None;
    let mut cramped: Option<(i64, BlockPos)> = None;
    for (x, z) in columns().map(|(x, z)| (origin.x + x, origin.z + z)) {
        // Both columns of the opening must be inside the border.
        if !(-border..border - i32::from(axis == Axis::X)).contains(&x)
            || !(-border..border - i32::from(axis == Axis::Z)).contains(&z)
        {
            continue;
        }
        let mut y = top.min(surface(x, z));
        while y >= bottom {
            if free(BlockPos::new(x, y, z)) {
                // The floor of this gap, which must be one block or at
                // least three high.
                let ceiling = y;
                while y > bottom && free(BlockPos::new(x, y - 1, z)) {
                    y -= 1;
                }
                let corner = BlockPos::new(x, y, z);
                let gap = ceiling - y;
                if y + 4 <= top && (gap == 0 || gap >= 3) && fits(corner, 0) {
                    let [dx, dy, dz] = [x - origin.x, y - origin.y, z - origin.z].map(i64::from);
                    let distance = dx * dx + dy * dy + dz * dz;
                    let nearer = |best: Option<(i64, BlockPos)>| {
                        best.is_none_or(|(nearest, _)| distance < nearest)
                    };
                    if fits(corner, -1) && fits(corner, 1) && nearer(roomy) {
                        roomy = Some((distance, corner));
                    }
                    if roomy.is_none() && nearer(cramped) {
                        cramped = Some((distance, corner));
                    }
                }
            }
            y -= 1;
        }
    }
    if let Some((_, corner)) = roomy.or(cramped) {
        return Some(Site {
            corner,
            platform: false,
        });
    }
    let (lowest, highest) = ((bottom + 1).max(70), top - 9);
    (lowest <= highest).then(|| Site {
        corner: BlockPos::new(
            (origin.x - i32::from(axis == Axis::X)).max(-border),
            origin.y.clamp(lowest, highest),
            (origin.z - i32::from(axis == Axis::Z)).max(-border),
        ),
        platform: true,
    })
}

/// Builds a two by three portal at `site`: its platform if it needs one,
/// the obsidian around it and the portal blocks.
pub fn raise(level: &mut BlockWorld<'_>, site: Site, axis: Axis) -> Gate {
    let Site { corner, platform } = site;
    if platform {
        for aside in -1..2 {
            for across in 0..2 {
                for up in -1..3 {
                    let state = if up < 0 { block::OBSIDIAN } else { block::AIR };
                    level.set_block(part(axis, corner, across, up, aside), state, flags::DEFAULT);
                }
            }
        }
    }
    for across in -1..3 {
        for up in -1..4 {
            if across == -1 || across == 2 || up == -1 || up == 3 {
                let at = part(axis, corner, across, up, 0);
                level.set_block(at, block::OBSIDIAN, flags::DEFAULT);
            }
        }
    }
    let gate = Gate {
        axis,
        corner,
        width: 2,
        height: 3,
    };
    Frame {
        axis,
        corner,
        width: gate.width,
        height: gate.height,
        portals: 0,
    }
    .light(level);
    gate
}
