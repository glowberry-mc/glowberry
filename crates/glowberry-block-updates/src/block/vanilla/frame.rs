//! Nether portals, and the fire that lights them.

use crate::block::Host;
use glowberry_data::{
    BlockState, TagKey, block,
    property::{AXIS, Axis},
    tags,
};
use glowberry_protocol::packets::block::BlockPos;

use super::{BlockWorld, has};
use crate::block::level::flags;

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
    pub portals: i32,
}

/// One block along a portal's axis.
pub fn along(axis: Axis, pos: BlockPos, blocks: i32) -> BlockPos {
    match axis {
        Axis::X => BlockPos::new(pos.x + blocks, pos.y, pos.z),
        _ => BlockPos::new(pos.x, pos.y, pos.z + blocks),
    }
}

pub fn above(pos: BlockPos, blocks: i32) -> BlockPos {
    BlockPos::new(pos.x, pos.y + blocks, pos.z)
}

/// Air, fire and portal blocks are the inside of a frame.
fn is_open<W: Host>(level: &BlockWorld<'_, W>, pos: BlockPos) -> bool {
    let state = level.block(pos);
    state.data().is_air() || level.rules.is_fire(state) || is_portal(state)
}

pub fn is_frame<W: Host>(level: &BlockWorld<'_, W>, pos: BlockPos) -> bool {
    has(FRAME_BLOCKS, level.block(pos))
}

pub fn is_portal(state: BlockState) -> bool {
    state.block() == block::NETHER_PORTAL.block()
}

impl Frame {
    /// The frame standing along `axis` whose interior holds `pos`, if there
    /// is a whole one of a size a portal can have.
    pub fn around<W: Host>(level: &BlockWorld<'_, W>, pos: BlockPos, axis: Axis) -> Option<Self> {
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
    pub fn unlit<W: Host>(level: &BlockWorld<'_, W>, pos: BlockPos) -> Option<Self> {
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
    pub fn light<W: Host>(&self, level: &mut BlockWorld<'_, W>) {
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

/// A new fire inside an empty frame becomes the portal. Returns whether it
/// did.
pub(super) fn light_frame<W: Host>(level: &mut BlockWorld<'_, W>, pos: BlockPos) -> bool {
    let Some(frame) = Frame::unlit(level, pos) else {
        return false;
    };
    frame.light(level);
    true
}
