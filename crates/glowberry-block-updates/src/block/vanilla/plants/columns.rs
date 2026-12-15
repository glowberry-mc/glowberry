//! Plants that grow in one direction and keep their support across segments.

use std::cell::RefCell;

use glowberry_data::{
    BlockState, FluidId, block,
    property::{AGE, BERRIES, Direction, LEAVES, Leaves, STAGE},
};
use glowberry_protocol::{item::ItemStack, packets::block::BlockPos};

use super::{
    Behaviour, BlockWorld, LIVE, below, break_unsupported, flags, has, holds, meal_used,
    reshape_unsupported, schedule_unsupported, set, survives,
};
use crate::{
    block::{DirectionExt, HORIZONTAL, NeighbourChange, Support, UseResult, relative},
    rng::Rng,
};

thread_local! {
    static GROWTH_RANDOM: RefCell<Rng> = RefCell::new(Rng::new());
}

fn height(level: &BlockWorld<'_>, mut pos: BlockPos, cap: u8) -> u8 {
    let kind = level.block(pos).block();
    for n in 1..cap {
        pos.y -= 1;
        if level.block(pos).block() != kind {
            return n;
        }
    }
    cap
}

fn cane_or_cactus(level: &mut BlockWorld<'_>, pos: BlockPos, state: BlockState, rng: &mut Rng) {
    let above = relative(pos, Direction::Up);
    if above.y > level.max_y() || !level.block(above).data().is_air() {
        return;
    }
    let tall = height(level, pos, 3) == 3;
    let cactus = state.block() == block::CACTUS.block();
    if tall && !cactus {
        return;
    }
    match state.get(AGE).unwrap() {
        15 => {
            let fresh = state.block().default_state();
            if !tall && level.set_block(above, fresh, flags::DEFAULT) {
                level.set_block(pos, fresh, flags::SEND);
                if cactus && !survives(level, above, fresh) {
                    level.schedule_tick(above, 1);
                }
            }
        }
        age => {
            // A three-block cactus can still age and flower.
            if cactus && age == 8 && rng.below(if tall { 4 } else { 10 }) == 0 {
                level.set_block(above, block::CACTUS_FLOWER, flags::DEFAULT);
            }
            super::grow_one(level, pos, state);
        }
    }
}

static SUGAR_CANE: Behaviour = Behaviour {
    random_tick: cane_or_cactus,
    supported: |level, pos, state| {
        let base = relative(pos, Direction::Down);
        let ground = level.block(base);
        ground.block() == state.block()
            || tag!(SUPPORTS_SUGAR_CANE, ground)
                && HORIZONTAL.into_iter().any(|dir| {
                    let side = relative(base, dir);
                    level.is_water(side) || tag!(SUPPORTS_SUGAR_CANE_ADJACENTLY, level.block(side))
                })
    },
    schedule_neighbour_ticks: schedule_unsupported,
    scheduled_tick: break_unsupported,
    ..LIVE
};

static CACTUS: Behaviour = Behaviour {
    interior_effect: Some(|_| {
        Some(crate::block::InsideEffect::damage(
            glowberry_data::DamageKind::Cactus,
            1.,
        ))
    }),
    random_tick: cane_or_cactus,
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
    ..LIVE
};

static CACTUS_FLOWER: Behaviour = Behaviour {
    supported: |level, pos, _| {
        tag!(SUPPORT_OVERRIDE_CACTUS_FLOWER, below(level, pos))
            || holds(level, pos, Direction::Down, Support::Centre)
    },
    reshape: reshape_unsupported,
    ..LIVE
};

fn bamboo_support(level: &BlockWorld<'_>, pos: BlockPos, _: BlockState) -> bool {
    tag!(SUPPORTS_BAMBOO, below(level, pos))
}

fn bamboo_tick(level: &mut BlockWorld<'_>, pos: BlockPos, _: BlockState, rng: &mut Rng) {
    let next = relative(pos, Direction::Up);
    if rng.below(3) == 0 && level.block(next).data().is_air() && level.brightness(next) >= 9 {
        let size = height(level, pos, 16);
        extend_bamboo(level, pos, size, size >= 11 && rng.below(4) == 0);
    }
}

fn bamboo_meal(
    level: &mut BlockWorld<'_>,
    pos: BlockPos,
    state: BlockState,
    item: &ItemStack,
) -> Option<UseResult> {
    if item.item().name() != "minecraft:bone_meal" {
        return None;
    }
    let mut tip = pos;
    while tip.y - pos.y < 16
        && level.block(relative(tip, Direction::Up)).block() == block::BAMBOO.block()
    {
        tip.y += 1;
    }
    let size = height(level, tip, 16);
    let gain = if state == block::BAMBOO_SAPLING {
        1
    } else {
        1 + level.world_mut()?.rng.below(2) as u8
    };
    for n in size..size + gain {
        let stop = n >= 11 && level.world_mut()?.rng.below(4) == 0;
        if !extend_bamboo(level, tip, n, stop) {
            if n == size {
                return None;
            }
            break;
        }
        tip.y += 1;
    }
    Some(meal_used(level, pos))
}

fn extend_bamboo(level: &mut BlockWorld<'_>, tip: BlockPos, size: u8, stop: bool) -> bool {
    let state = level.block(tip);
    let next = relative(tip, Direction::Up);
    if size >= 16
        || state.get(STAGE) == Some(1)
        || next.y > level.max_y()
        || !level.block(next).data().is_air()
    {
        return false;
    }
    let below_tip = relative(tip, Direction::Down);
    let previous = level.block(below_tip);
    let lush = previous
        .get(LEAVES)
        .is_some_and(|leaves| leaves != Leaves::None);
    let thick = size >= 3 || state.get(AGE) == Some(1);
    let stalk = set(block::BAMBOO, AGE, u8::from(thick));
    let leafy = set(
        stalk,
        LEAVES,
        if lush { Leaves::Large } else { Leaves::Small },
    );
    let top = set(leafy, STAGE, u8::from(stop || size == 15));
    if !level.set_block(next, top, flags::DEFAULT) {
        return false;
    }
    // As the crown moves up, the former top keeps its leaves, then
    // one layer of small leaves follows and the rest of the stalk is bare.
    if lush && size >= 3 {
        for (at, leaves) in [
            (below_tip, Leaves::Small),
            (relative(below_tip, Direction::Down), Leaves::None),
        ] {
            let segment = level.block(at);
            if segment.get(LEAVES) != Some(leaves) {
                level.set_block(at, set(segment, LEAVES, leaves), flags::DEFAULT);
            }
        }
    }
    true
}

static BAMBOO: Behaviour = Behaviour {
    random_tick: bamboo_tick,
    use_item: bamboo_meal,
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
    random_tick: bamboo_tick,
    use_item: bamboo_meal,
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

pub(super) static GROWING_COLUMN: Behaviour = Behaviour {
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
    ..LIVE
};

fn extend_kelp(level: &mut BlockWorld<'_>, tip: BlockPos, state: BlockState) -> bool {
    let next = relative(tip, Direction::Up);
    if level.block(next).block() != block::WATER.block() {
        return false;
    }
    let age = (state.get(AGE).unwrap() + 1).min(25);
    level.set_block(next, set(state, AGE, age), flags::DEFAULT)
}

static KELP: Behaviour = Behaviour {
    random_tick: |level, pos, state, rng| {
        if state.get(AGE).unwrap() < 25 && rng.below(100) < 14 {
            extend_kelp(level, pos, state);
        }
    },
    ..KELP_BODY
};

static KELP_BODY: Behaviour = Behaviour {
    use_item: |level, pos, _, item| {
        if item.item().name() != "minecraft:bone_meal" {
            return None;
        }
        let mut tip = pos;
        while level.block(tip) == block::KELP_PLANT && tip.y < level.max_y() {
            tip.y += 1;
        }
        let state = level.block(tip);
        (state.block() == block::KELP.block() && extend_kelp(level, tip, state))
            .then(|| meal_used(level, pos))
    },
    ..GROWING_COLUMN
};

pub(super) fn family(name: &str) -> Option<&'static Behaviour> {
    Some(match name {
        "kelp" => &KELP,
        "kelp_plant" => &KELP_BODY,
        "cave_vines" => &super::berries::VINE,
        "cave_vines_plant" => &super::berries::VINE_BODY,
        "weeping_vines" | "twisting_vines" => &NETHER_TIP,
        "weeping_vines_plant" | "twisting_vines_plant" => &NETHER_STEM,
        "sugar_cane" => &SUGAR_CANE,
        "cactus" => &CACTUS,
        "cactus_flower" => &CACTUS_FLOWER,
        "bamboo" => &BAMBOO,
        "bamboo_sapling" => &BAMBOO_SAPLING,
        _ => return None,
    })
}

static NETHER_STEM: Behaviour = Behaviour {
    use_item: super::feed_plant,
    ..GROWING_COLUMN
};

static NETHER_TIP: Behaviour = Behaviour {
    random_tick: |level, pos, state, rng| {
        if state.get(AGE).unwrap() < 25 && rng.next_f32() < 0.1 {
            extend_vine(level, pos, state, 1);
        }
    },
    ..NETHER_STEM
};

pub(super) fn grow_vine(
    level: &mut BlockWorld<'_>,
    mut pos: BlockPos,
    state: BlockState,
    random: &mut glowberry_features::random::FeatureRandom,
) -> bool {
    let column = Column::of(state);
    while level.block(pos) == column.stem {
        pos = relative(pos, column.growth());
    }
    let tip = level.block(pos);
    if tip.block() != column.tip.block() {
        return false;
    }
    let mut gain = 0;
    let mut chance = 1.0;
    while random.next_f64() < chance {
        gain += 1;
        chance *= 0.826;
    }
    extend_vine(level, pos, tip, gain)
}

fn extend_vine(
    level: &mut BlockWorld<'_>,
    mut pos: BlockPos,
    mut tip: BlockState,
    gain: usize,
) -> bool {
    let direction = Column::of(tip).growth();
    for i in 0..gain {
        pos = relative(pos, direction);
        tip = set(tip, AGE, (tip.get(AGE).unwrap() + 1).min(25));
        if !level.block(pos).data().is_air() || !level.set_block(pos, tip, flags::DEFAULT) {
            return i != 0;
        }
    }
    true
}
