use patinamc_data::{BlockId, BlockState, block, property::Direction};
use patinamc_protocol::packets::block::BlockPos;

use crate::{
    block::{
        Behaviour, BlockWorld, DirectionExt, NEIGHBOUR_ORDER, Rules, Support, flags, relative,
    },
    world::chunk::MIN_Y,
};

/// A block can start falling through more states than its entity can land in.
pub fn falls_through(rules: &Rules, state: BlockState) -> bool {
    let data = state.data();
    data.is_air()
        || data.is_replaceable()
        || matches!(state.block(), id if id == block::WATER.block() || id == block::LAVA.block())
        || rules.is_fire(state)
}

pub fn hardened(state: BlockState) -> Option<BlockState> {
    let name = state.block().name().strip_suffix("_powder")?;
    if !name.ends_with("_concrete") {
        return None;
    }
    BlockId::from_name(name).map(BlockId::default_state)
}

fn water_touches(level: &BlockWorld<'_>, pos: BlockPos) -> bool {
    NEIGHBOUR_ORDER.into_iter().any(|face| {
        let at = relative(pos, face);
        face != Direction::Down
            && level.is_water(at)
            && !level
                .rules
                .face_supports(level.block(at), face.opposite(), Support::Full)
    })
}

fn fall_if_unsupported(level: &mut BlockWorld<'_>, pos: BlockPos, state: BlockState) {
    if pos.y >= MIN_Y && falls_through(level.rules, level.block(relative(pos, Direction::Down))) {
        let damage = if matches!(
            state.block().name(),
            "minecraft:anvil" | "minecraft:chipped_anvil" | "minecraft:damaged_anvil"
        ) {
            2.0
        } else {
            0.0
        };
        level.start_fall(pos, state, damage);
    }
}

pub static GRAVITY: Behaviour = Behaviour {
    generation: Some(&Behaviour::DEFAULT),
    on_write: |level, pos, state, old| {
        if state.block() != old.block() {
            level.schedule_tick(pos, 2);
        }
    },
    schedule_neighbour_ticks: |level, change| level.schedule_tick(change.pos, 2),
    scheduled_tick: fall_if_unsupported,
    ..Behaviour::DEFAULT
};

pub static DRAGON_EGG: Behaviour = Behaviour {
    on_write: |level, pos, _, _| level.schedule_tick(pos, 5),
    schedule_neighbour_ticks: |level, change| level.schedule_tick(change.pos, 5),
    ..GRAVITY
};

pub static CONCRETE_POWDER: Behaviour = Behaviour {
    placement: |context, block| {
        let state = block.default_state();
        let pos = context.pos();
        if context.level.is_water(pos) || water_touches(context.level, pos) {
            hardened(state)
        } else {
            Some(state)
        }
    },
    on_write: |level, pos, state, old| {
        let fluid = old.data().fluid.kind();
        if fluid == level.rules.vanilla.water
            || fluid == level.rules.vanilla.flowing_water
            || water_touches(level, pos)
        {
            level.set_block(
                pos,
                hardened(state).expect("concrete block"),
                flags::DEFAULT,
            );
        } else {
            (GRAVITY.on_write)(level, pos, state, old);
        }
    },
    reshape: |level, change| {
        if water_touches(level, change.pos) {
            hardened(change.state).expect("concrete block")
        } else {
            change.state
        }
    },
    ..GRAVITY
};
