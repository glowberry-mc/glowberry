//! Plants that grow in one direction and keep their support across segments.

use crate::block::Host;

use glowberry_data::{
    BlockState, FluidId, block,
    property::{AGE, BERRIES, Direction},
};
use glowberry_protocol::packets::block::BlockPos;

use super::{
    Behaviour, BlockWorld, below, break_unsupported, has, holds, reshape_unsupported,
    schedule_unsupported, set, survives,
};
use crate::block::{DirectionExt, HORIZONTAL, NeighbourChange, Support, relative};

impl<W: Host> Behaviour<W> {
    pub const SUGAR_CANE: Self = Behaviour {
        supported: |level, pos, state| {
            let base = relative(pos, Direction::Down);
            let ground = level.block(base);
            ground.block() == state.block()
                || tag!(SUPPORTS_SUGAR_CANE, ground)
                    && HORIZONTAL.into_iter().any(|dir| {
                        let side = level.block(relative(base, dir));
                        glowberry_data::tags::fluid::SUPPORTS_SUGAR_CANE_ADJACENTLY
                            .contains(side.data().fluid.kind().0)
                            || tag!(SUPPORTS_SUGAR_CANE_ADJACENTLY, side)
                    })
        },
        schedule_neighbour_ticks: schedule_unsupported,
        scheduled_tick: break_unsupported,
        ..Behaviour::LIVE
    };
}

impl<W: Host> Behaviour<W> {
    pub const CACTUS: Self = Behaviour {
        interior_effect: Some(|_| {
            Some(crate::block::InsideEffect::damage(
                glowberry_data::DamageKind::Cactus,
                1.,
            ))
        }),
        supported: |level, pos, state| {
            let base = below(level, pos);
            let above = level.block(relative(pos, Direction::Up));
            (base.block() == state.block() || tag!(SUPPORTS_CACTUS, base))
                && above.block() != block::WATER.block()
                && above.block() != block::LAVA.block()
                && HORIZONTAL.into_iter().all(|dir| {
                    let side = level.block(relative(pos, dir));
                    !side.data().is_solid() && !side.data().fluid.is_lava()
                })
        },
        schedule_neighbour_ticks: schedule_unsupported,
        scheduled_tick: break_unsupported,
        ..Behaviour::LIVE
    };
}

impl<W: Host> Behaviour<W> {
    pub const CACTUS_FLOWER: Self = Behaviour {
        supported: |level, pos, _| {
            tag!(SUPPORT_OVERRIDE_CACTUS_FLOWER, below(level, pos))
                || holds(level, pos, Direction::Down, Support::Centre)
        },
        reshape: reshape_unsupported,
        ..Behaviour::LIVE
    };
}

fn bamboo_support<W: Host>(level: &BlockWorld<'_, W>, pos: BlockPos, _: BlockState) -> bool {
    tag!(SUPPORTS_BAMBOO, below(level, pos))
}

impl<W: Host> Behaviour<W> {
    pub const BAMBOO: Self = Behaviour {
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
        ..Behaviour::LIVE
    };
}

impl<W: Host> Behaviour<W> {
    pub const BAMBOO_SAPLING: Self = Behaviour {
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
        ..Behaviour::LIVE
    };
}

pub struct Column {
    pub tip: BlockState,
    pub stem: BlockState,
    upwards: bool,
}

impl Column {
    pub fn of(state: BlockState) -> Self {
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

    pub fn growth(&self) -> Direction {
        if self.upwards {
            Direction::Up
        } else {
            Direction::Down
        }
    }

    fn contains(&self, state: BlockState) -> bool {
        state.block() == self.tip.block() || state.block() == self.stem.block()
    }

    fn tip<W: Host>(&self) -> BlockState {
        let age = W::tip_age();
        set(self.tip, AGE, age)
    }

    fn switches<W: Host>(&self, level: &BlockWorld<'_, W>, change: NeighbourChange) -> bool {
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

    fn reshape<W: Host>(&self, level: &BlockWorld<'_, W>, change: NeighbourChange) -> BlockState {
        if !self.switches(level, change) {
            return change.state;
        }
        let replacement = if change.state.block() == self.stem.block() {
            self.tip::<W>()
        } else {
            self.stem
        };
        match change.state.get(BERRIES) {
            Some(berries) => set(replacement, BERRIES, berries),
            None => replacement,
        }
    }
}

impl<W: Host> Behaviour<W> {
    pub const KELP_COLUMN: Self = Behaviour {
        wakes_beside_bubble: true,
        ..Behaviour::GROWING_COLUMN
    };

    pub const GROWING_COLUMN: Self = Behaviour {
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
                    column.tip::<W>()
                },
            )
        },
        supported: |level, pos, state| {
            let column = Column::of(state);
            let towards = column.growth().opposite();
            let base = level.block(relative(pos, towards));
            !(column.tip == block::KELP && tag!(CANNOT_SUPPORT_KELP, base))
                && (column.contains(base) || holds(level, pos, towards, Support::Full))
        },
        reshape: |level, change| Column::of(change.state).reshape(level, change),
        schedule_neighbour_ticks: |level, change| {
            let column = Column::of(change.state);
            if change.direction == column.growth().opposite() {
                schedule_unsupported(level, change);
            }
            if column.tip == block::KELP && !column.switches(level, change) {
                level.schedule_fluid(change.pos, FluidId::WATER, 5);
            }
        },
        scheduled_tick: break_unsupported,
        ..Behaviour::LIVE
    };
}
