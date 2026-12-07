//! Plants that grow in one direction and keep their support across segments.

use std::{cell::RefCell, sync::LazyLock};

use patinamc_data::{
    BlockState, block,
    property::{AGE, BERRIES, Direction},
};
use patinamc_protocol::packets::block::BlockPos;

use super::{
    Behaviour, BlockWorld, LIVE, below, block_tag, break_unsupported, has, holds,
    reshape_unsupported, schedule_unsupported, set, survives,
};
use crate::{
    block::{DirectionExt, HORIZONTAL, NeighbourChange, Support, relative},
    rng::Rng,
};

thread_local! {
    static GROWTH_RANDOM: RefCell<Rng> = RefCell::new(Rng::new());
}

static SUGAR_CANE: Behaviour = Behaviour {
    supported: |level, pos, state| {
        let base = relative(pos, Direction::Down);
        let ground = level.block(base);
        ground.block() == state.block()
            || tag!("supports_sugar_cane", ground)
                && HORIZONTAL.into_iter().any(|dir| {
                    let side = relative(base, dir);
                    level.is_water(side)
                        || tag!("supports_sugar_cane_adjacently", level.block(side))
                })
    },
    schedule_neighbour_ticks: schedule_unsupported,
    scheduled_tick: break_unsupported,
    ..LIVE
};

static CACTUS: Behaviour = Behaviour {
    supported: |level, pos, state| {
        let base = below(level, pos);
        let above = level.block(relative(pos, Direction::Up));
        (base.block() == state.block() || tag!("supports_cactus", base))
            && above.block() != block::WATER.block()
            && above.block() != block::LAVA.block()
            && HORIZONTAL.into_iter().all(|dir| {
                let side = level.block(relative(pos, dir));
                !side.data().is_solid()
                    && !matches!(
                        side.data().fluid.kind().name(),
                        "minecraft:lava" | "minecraft:flowing_lava"
                    )
            })
    },
    schedule_neighbour_ticks: schedule_unsupported,
    scheduled_tick: break_unsupported,
    ..LIVE
};

static CACTUS_FLOWER: Behaviour = Behaviour {
    supported: |level, pos, _| {
        tag!("support_override_cactus_flower", below(level, pos))
            || holds(level, pos, Direction::Down, Support::Centre)
    },
    reshape: reshape_unsupported,
    ..LIVE
};

fn bamboo_support(level: &BlockWorld<'_>, pos: BlockPos, _: BlockState) -> bool {
    tag!("supports_bamboo", below(level, pos))
}

static BAMBOO: Behaviour = Behaviour {
    placement: |context, _| {
        let pos = context.pos();
        if !context.block(pos).data().fluid.is_empty() {
            return None;
        }
        let base = below(context.level, pos);
        let above = context.block(relative(pos, Direction::Up));
        Some(match base.block() {
            b if b == block::BAMBOO_SAPLING.block() => block::BAMBOO,
            b if b == block::BAMBOO.block() => block::BAMBOO.with(AGE, base.get(AGE)?)?,
            _ if above.block() == block::BAMBOO.block() => {
                block::BAMBOO.with(AGE, above.get(AGE)?)?
            }
            _ => block::BAMBOO_SAPLING,
        })
    },
    supported: bamboo_support,
    reshape: |_, change| {
        if change.direction == Direction::Up
            && change.neighbour.block() == block::BAMBOO.block()
            && change.neighbour.get(AGE) == Some(1)
        {
            set(change.state, AGE, 1)
        } else {
            change.state
        }
    },
    schedule_neighbour_ticks: schedule_unsupported,
    scheduled_tick: break_unsupported,
    ..LIVE
};

static BAMBOO_SAPLING: Behaviour = Behaviour {
    supported: bamboo_support,
    reshape: |level, change| {
        if !bamboo_support(level, change.pos, change.state) {
            block::AIR
        } else if change.direction == Direction::Up
            && change.neighbour.block() == block::BAMBOO.block()
        {
            block::BAMBOO
        } else {
            change.state
        }
    },
    ..LIVE
};

struct Column {
    tip: BlockState,
    stem: BlockState,
    upwards: bool,
}

impl Column {
    fn of(state: BlockState) -> Self {
        let (tip, stem, upwards) = match state.block().name() {
            "minecraft:kelp" | "minecraft:kelp_plant" => (block::KELP, block::KELP_PLANT, true),
            "minecraft:twisting_vines" | "minecraft:twisting_vines_plant" => {
                (block::TWISTING_VINES, block::TWISTING_VINES_PLANT, true)
            }
            "minecraft:weeping_vines" | "minecraft:weeping_vines_plant" => {
                (block::WEEPING_VINES, block::WEEPING_VINES_PLANT, false)
            }
            _ => (block::CAVE_VINES, block::CAVE_VINES_PLANT, false),
        };
        Self { tip, stem, upwards }
    }

    fn growth(&self) -> Direction {
        if self.upwards {
            Direction::Up
        } else {
            Direction::Down
        }
    }

    fn contains(&self, state: BlockState) -> bool {
        state.block() == self.tip.block() || state.block() == self.stem.block()
    }

    fn tip(&self) -> BlockState {
        let age = GROWTH_RANDOM.with_borrow_mut(|random| random.below(25) as u8);
        set(self.tip, AGE, age)
    }

    fn switches(&self, level: &BlockWorld<'_>, change: NeighbourChange) -> bool {
        let growth = self.growth();
        if change.state.block() == self.stem.block() {
            change.direction == growth && !self.contains(change.neighbour)
        } else {
            (change.direction == growth && self.contains(change.neighbour))
                || (change.direction == growth.opposite()
                    && survives(level, change.pos, change.state)
                    && self.contains(level.block(relative(change.pos, growth))))
        }
    }

    fn reshape(&self, level: &BlockWorld<'_>, change: NeighbourChange) -> BlockState {
        if !self.switches(level, change) {
            return change.state;
        }
        let replacement = if change.state.block() == self.stem.block() {
            self.tip()
        } else {
            self.stem
        };
        match change.state.get(BERRIES) {
            Some(berries) => set(replacement, BERRIES, berries),
            None => replacement,
        }
    }
}

static GROWING_COLUMN: Behaviour = Behaviour {
    placement: |context, block| {
        let column = Column::of(block.default_state());
        if column.tip == block::KELP {
            let fluid = context.block(context.pos()).data().fluid;
            if !context.level.is_water(context.pos()) || fluid.amount() != 8 {
                return None;
            }
        }
        Some(
            if column.contains(context.block(relative(context.pos(), column.growth()))) {
                column.stem
            } else {
                column.tip()
            },
        )
    },
    supported: |level, pos, state| {
        let column = Column::of(state);
        let towards = column.growth().opposite();
        let base = level.block(relative(pos, towards));
        !(column.tip == block::KELP && tag!("cannot_support_kelp", base))
            && (column.contains(base) || holds(level, pos, towards, Support::Full))
    },
    reshape: |level, change| Column::of(change.state).reshape(level, change),
    schedule_neighbour_ticks: |level, change| {
        let column = Column::of(change.state);
        if change.direction == column.growth().opposite() {
            schedule_unsupported(level, change);
        }
        if column.tip == block::KELP && !column.switches(level, change) {
            level.schedule_fluid(change.pos, level.rules.vanilla.water, 5);
        }
    },
    scheduled_tick: break_unsupported,
    ..LIVE
};

pub(super) fn family(name: &str) -> Option<&'static Behaviour> {
    Some(match name {
        "kelp"
        | "kelp_plant"
        | "cave_vines"
        | "cave_vines_plant"
        | "weeping_vines"
        | "weeping_vines_plant"
        | "twisting_vines"
        | "twisting_vines_plant" => &GROWING_COLUMN,
        "sugar_cane" => &SUGAR_CANE,
        "cactus" => &CACTUS,
        "cactus_flower" => &CACTUS_FLOWER,
        "bamboo" => &BAMBOO,
        "bamboo_sapling" => &BAMBOO_SAPLING,
        _ => return None,
    })
}
