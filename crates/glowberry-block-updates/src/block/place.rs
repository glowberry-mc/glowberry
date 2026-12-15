use super::{Host, Registry};
use glowberry_data::{BlockState, property::Direction};
use glowberry_protocol::{
    item::ItemStack,
    packets::block::{BlockHit, BlockPos},
};

use super::{
    BlockWorld, DirectionExt, horizontal_facing, interact::Actor, nearest_directions, relative,
};

/// A block item on its way into the world: where it was clicked, where it
/// goes, and how the player was looking.
pub struct Placing<'a, 'w, W: Host> {
    pub level: &'a BlockWorld<'w, W>,
    pub actor: &'a Actor<'a>,
    pub item: &'a ItemStack,
    pub hit: BlockHit,
    /// The clicked block itself gives way, rather than the one in front of the face.
    pub into_clicked: bool,
}

impl<'a, 'w, W: Host> Placing<'a, 'w, W> {
    pub fn new(
        level: &'a BlockWorld<'w, W>,
        actor: &'a Actor<'a>,
        item: &'a ItemStack,
        hit: BlockHit,
    ) -> Self {
        let mut context = Self {
            level,
            actor,
            item,
            hit,
            // The clicked block is asked while this still reads true, as in vanilla.
            into_clicked: true,
        };
        let clicked = level.block(hit.pos);
        context.into_clicked = (level.rules.behaviour(clicked).replaceable)(&context, clicked);
        context
    }

    /// The position the block goes in.
    pub fn pos(&self) -> BlockPos {
        if self.into_clicked {
            self.hit.pos
        } else {
            relative(self.hit.pos, self.hit.face)
        }
    }

    /// Whether whatever is in the way gives way.
    pub fn fits(&self) -> bool {
        if self.into_clicked {
            return true;
        }
        let state = self.level.block(self.pos());
        (self.level.rules.behaviour(state).replaceable)(self, state)
    }

    pub fn face(&self) -> Direction {
        self.hit.face
    }

    /// The click's height within the block it goes in, as vanilla measures
    /// it for slabs, stairs and trapdoors (which may be past 1 or below 0).
    pub fn click_height(&self) -> f64 {
        self.hit.location()[1] - f64::from(self.pos().y)
    }

    pub fn block(&self, pos: BlockPos) -> BlockState {
        self.level.block(pos)
    }

    /// Whether the target holds still water, for `waterlogged`.
    pub fn in_water(&self) -> bool {
        self.level.is_water_source(self.pos())
    }

    /// The horizontal direction the player faces.
    pub fn look_horizontal(&self) -> Direction {
        horizontal_facing(self.actor.yaw)
    }

    pub fn yaw(&self) -> f32 {
        self.actor.yaw
    }

    pub fn look_nearest(&self) -> Direction {
        nearest_directions(self.actor.yaw, self.actor.pitch)[0]
    }

    /// The directions by how directly the player looks along them. Unless the
    /// clicked block is being replaced, the face clicked against comes first.
    pub fn look_order(&self) -> [Direction; 6] {
        let mut directions = nearest_directions(self.actor.yaw, self.actor.pitch);
        if !self.into_clicked {
            let behind = self.hit.face.opposite();
            if let Some(index) = directions.iter().position(|&d| d == behind) {
                directions[..=index].rotate_right(1);
            }
        }
        directions
    }

    pub fn sneaking(&self) -> bool {
        self.actor.sneaking
    }
}
