pub use glowberry_block_updates::block::vanilla::gravity::{falls_through, hardened};

use super::Behaviour;
use crate::{
    block::{BlockWorld, flags},
    block_entity::BlockEntityData,
};
use glowberry_data::{
    BlockState,
    property::{DUSTED, Direction},
};
use glowberry_nbt::{Compound, Tag};
use glowberry_protocol::packets::block::BlockPos;

pub const ID: &str = "minecraft:brushable_block";

/// Only the loot (pending or revealed) survives a reload.
#[derive(Clone, Debug, Default)]
pub struct Brush {
    pub data: Compound,
    pub face: Option<Direction>,
    pub strokes: u8,
    pub decay: i64,
}

impl Brush {
    pub fn update(&self) -> Tag {
        let mut tag = Compound::new();
        if let Some(face) = self.face {
            tag.insert("hit_direction", crate::block::direction_index(face) as i8);
        }
        if let Some(item) = self.data.get("item") {
            tag.insert("item", item.clone());
        }
        Tag::compound(tag)
    }

    pub fn state(&self, state: BlockState) -> BlockState {
        state
            .with(
                DUSTED,
                match self.strokes {
                    0 => 0,
                    1..=2 => 1,
                    3..=5 => 2,
                    _ => 3,
                },
            )
            .unwrap()
    }
}

fn decay(level: &mut BlockWorld<'_>, pos: BlockPos, state: BlockState) {
    let Some(world) = level.world() else { return };
    let Some(BlockEntityData::Brush(brush)) = world.block_entity(pos).map(|be| &be.data) else {
        return;
    };
    let now = world.game_time();
    if brush.strokes == 0 {
        if state.get(DUSTED) != Some(0) {
            level.set_block(pos, state.with(DUSTED, 0).unwrap(), flags::DEFAULT);
        }
        return;
    }
    if now < brush.decay {
        level.schedule_tick(pos, (brush.decay - now) as u32);
        return;
    }
    let Some(BlockEntityData::Brush(brush)) = level
        .world_mut()
        .unwrap()
        .block_entity_mut(pos)
        .map(|be| &mut be.data)
    else {
        return;
    };
    brush.strokes = brush.strokes.saturating_sub(2);
    let active = brush.strokes != 0;
    if active {
        brush.decay = now + 4;
    } else {
        brush.face = None;
    }
    let next = brush.state(state);
    if next != state {
        level.set_block(pos, next, flags::DEFAULT);
        level.sync_block_entity(pos);
    }
    if active {
        level.schedule_tick(pos, 4);
    }
}

pub static SUSPICIOUS: Behaviour = Behaviour {
    scheduled_tick: |level, pos, state| {
        decay(level, pos, state);
        (Behaviour::GRAVITY.scheduled_tick)(level, pos, level.block(pos));
    },
    ..Behaviour::GRAVITY
};
