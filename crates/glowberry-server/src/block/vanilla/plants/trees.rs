//! Live growth. The farm probe separates acceptance, the chance to advance
//! and the configured feature's own space and soil checks.

mod plot;
#[cfg(test)]
mod tests;

use std::sync::OnceLock;

use glowberry_data::{
    BlockId, BlockState, block,
    property::{AGE, Direction, HANGING, STAGE},
};
use glowberry_features::{Worldgen, feature::Feature, random::FeatureRandom};
use glowberry_protocol::{item::ItemStack, packets::block::BlockPos};

use super::{
    Behaviour, BlockWorld, UseResult, below, flags, grow_one, has, meal_used, relative, set,
    survives,
};
use crate::rng::Rng;

pub(in crate::block) static SAPLING: Behaviour = Behaviour {
    random_tick: tick,
    use_item: fertilise,
    ..super::super::VEGETATION
};

fn offset(pos: BlockPos, x: i32, y: i32, z: i32) -> BlockPos {
    BlockPos::new(pos.x + x, pos.y + y, pos.z + z)
}

fn square(origin: BlockPos) -> [BlockPos; 4] {
    [
        origin,
        offset(origin, 1, 0, 0),
        offset(origin, 0, 0, 1),
        offset(origin, 1, 0, 1),
    ]
}

fn corner(pos: BlockPos, kind: BlockId, read: impl Fn(BlockPos) -> BlockState) -> Option<BlockPos> {
    [
        pos,
        offset(pos, 0, 0, -1),
        offset(pos, -1, 0, 0),
        offset(pos, -1, 0, -1),
    ]
    .into_iter()
    .find(|&origin| square(origin).iter().all(|&at| read(at).block() == kind))
}

fn flowers(plot: &plot::Plot<'_, '_>, pos: BlockPos) -> bool {
    (-2..=2)
        .any(|x| (-2..=2).any(|z| (-1..=1).any(|y| tag!(FLOWERS, plot.read(offset(pos, x, y, z))))))
}

pub(super) fn tick(level: &mut BlockWorld<'_>, pos: BlockPos, plant: BlockState, rng: &mut Rng) {
    if plant.get(HANGING) == Some(true) {
        grow_one(level, pos, plant);
    } else if (plant.block() == block::MANGROVE_PROPAGULE.block()
        || level.ambient_brightness(relative(pos, Direction::Up)) >= 9)
        && rng.below(7) == 0
    {
        advance(level, pos, plant, rng.next_u64() as i64);
    }
}

/// None means the click leaves the bone meal in hand, even in survival.
fn meal_chance(level: &BlockWorld<'_>, pos: BlockPos, plant: BlockState) -> Option<f32> {
    let kind = plant.block();
    match kind.name() {
        "minecraft:dark_oak_sapling" | "minecraft:pale_oak_sapling" => {
            corner(pos, kind, |at| level.block(at)).map(|_| 0.45)
        }
        "minecraft:mangrove_leaves" => below(level, pos).data().is_air().then_some(1.0),
        "minecraft:mangrove_propagule" if plant.get(HANGING) == Some(true) => {
            (plant.get(AGE)? < 4).then_some(1.0)
        }
        "minecraft:azalea" | "minecraft:flowering_azalea" => level
            .block(relative(pos, Direction::Up))
            .data()
            .fluid
            .is_empty()
            .then_some(0.45),
        "minecraft:brown_mushroom" | "minecraft:red_mushroom" => Some(0.4),
        "minecraft:crimson_fungus" => {
            (below(level, pos).block() == block::CRIMSON_NYLIUM.block()).then_some(0.4)
        }
        "minecraft:warped_fungus" => {
            (below(level, pos).block() == block::WARPED_NYLIUM.block()).then_some(0.4)
        }
        _ => Some(0.45),
    }
}

pub(in crate::block::vanilla) fn fertilise(
    level: &mut BlockWorld<'_>,
    pos: BlockPos,
    plant: BlockState,
    item: &ItemStack,
) -> Option<UseResult> {
    if item.item().name() != "minecraft:bone_meal" {
        return None;
    }
    let chance = meal_chance(level, pos, plant)?;
    let rng = &mut level.world_mut()?.rng;
    if chance == 1.0 || rng.next_f32() < chance {
        let seed = rng.next_u64() as i64;
        advance(level, pos, plant, seed);
    }
    Some(meal_used(level, pos))
}

// Load only these definitions, once, on the first attempt to grow a feature.
// The temporary worldgen JSON can then go, just as after building a generator.
macro_rules! plant_features {
    ($($name:ident),+ $(,)?) => {
        struct Features { $($name: Feature),+ }
        fn features() -> &'static Features {
            static FEATURES: OnceLock<Features> = OnceLock::new();
            FEATURES.get_or_init(|| {
                let data = Worldgen::load();
                Features { $($name: data.configured_feature(concat!("minecraft:", stringify!($name)))),+ }
            })
        }
    };
}

plant_features! {
    oak, fancy_oak, oak_bees_005, fancy_oak_bees_005, birch, birch_bees_005,
    spruce, mega_spruce, mega_pine, jungle_tree_no_vine, mega_jungle_tree,
    acacia, dark_oak, pale_oak_bonemeal, cherry, cherry_bees_005,
    red_poplar, orange_poplar, yellow_poplar, mangrove, tall_mangrove, azalea_tree,
    huge_brown_mushroom, huge_red_mushroom, crimson_fungus_planted, warped_fungus_planted,
}

fn advance(level: &mut BlockWorld<'_>, pos: BlockPos, plant: BlockState, seed: i64) {
    if plant.block() == block::MANGROVE_LEAVES.block() {
        let bud = set(block::MANGROVE_PROPAGULE, HANGING, true);
        level.set_block(relative(pos, Direction::Down), bud, flags::DEFAULT);
        return;
    }
    if plant.get(HANGING) == Some(true) {
        grow_one(level, pos, plant);
        return;
    }
    if plant.get(STAGE) == Some(0) {
        level.set_block(pos, set(plant, STAGE, 1), flags::SEND);
        return;
    }

    // The standalone block simulator has no content images.
    #[cfg(feature = "block-updates")]
    if level.world().is_some_and(|world| world.bounds.is_some()) {
        return;
    }
    let mut random = FeatureRandom::new(seed);
    let plot = plot::Plot::new(level);
    let kind = plant.block();
    let f = features();
    // A single-entry pool still spends a draw. Spruce and jungle draw for
    // a large tree before checking the square, then again for a single.
    let mut pick =
        |options: &[&'static Feature]| options[random.below(options.len() as i32) as usize];
    let large = match kind.name() {
        "minecraft:spruce_sapling" => Some(pick(&[&f.mega_spruce, &f.mega_pine])),
        "minecraft:jungle_sapling" => Some(pick(&[&f.mega_jungle_tree])),
        "minecraft:dark_oak_sapling" => Some(pick(&[&f.dark_oak])),
        "minecraft:pale_oak_sapling" => Some(pick(&[&f.pale_oak_bonemeal])),
        _ => None,
    };
    if let Some(feature) = large
        && let Some(origin) = corner(pos, kind, |at| plot.read(at))
    {
        plot.grow(feature, &mut random, &square(origin));
        return;
    }
    let feature = match kind.name() {
        "minecraft:oak_sapling" => match (random.below(10) == 9, flowers(&plot, pos)) {
            (false, false) => &f.oak,
            (true, false) => &f.fancy_oak,
            (false, true) => &f.oak_bees_005,
            (true, true) => &f.fancy_oak_bees_005,
        },
        "minecraft:poplar_sapling" => pick(&[&f.red_poplar, &f.orange_poplar, &f.yellow_poplar]),
        "minecraft:mangrove_propagule" => {
            if random.below(100) < 15 {
                &f.mangrove
            } else {
                &f.tall_mangrove
            }
        }
        "minecraft:birch_sapling" if flowers(&plot, pos) => pick(&[&f.birch_bees_005]),
        "minecraft:birch_sapling" => pick(&[&f.birch]),
        "minecraft:cherry_sapling" if flowers(&plot, pos) => pick(&[&f.cherry_bees_005]),
        "minecraft:cherry_sapling" => pick(&[&f.cherry]),
        "minecraft:spruce_sapling" => pick(&[&f.spruce]),
        "minecraft:jungle_sapling" => pick(&[&f.jungle_tree_no_vine]),
        "minecraft:acacia_sapling" => pick(&[&f.acacia]),
        "minecraft:azalea" | "minecraft:flowering_azalea" => pick(&[&f.azalea_tree]),
        "minecraft:red_mushroom" => &f.huge_red_mushroom,
        "minecraft:brown_mushroom" => &f.huge_brown_mushroom,
        "minecraft:crimson_fungus" => &f.crimson_fungus_planted,
        "minecraft:warped_fungus" => &f.warped_fungus_planted,
        _ => return,
    };
    plot.grow(feature, &mut random, &[pos]);
}

/// A successful tick tries five steps, moving the starting point only
/// when the previous candidate can support another mushroom.
pub(super) fn spread(level: &mut BlockWorld<'_>, pos: BlockPos, plant: BlockState, seed: i64) {
    let mut random = FeatureRandom::new(seed);
    if random.below(25) != 0 {
        return;
    }
    let mut count = 0;
    for y in -1..=1 {
        for z in -4..=4 {
            for x in -4..=4 {
                if level.block(offset(pos, x, y, z)).block() == plant.block() {
                    count += 1;
                    if count == 5 {
                        return;
                    }
                }
            }
        }
    }
    let mut from = pos;
    for step in 0..5 {
        let at = offset(
            from,
            random.below(3) - 1,
            random.below(2) - random.below(2),
            random.below(3) - 1,
        );
        if level.block(at).data().is_air()
            && survives(level, at, plant)
            && (tag!(OVERRIDES_MUSHROOM_LIGHT_REQUIREMENT, below(level, at))
                || level.brightness(at) < 13)
        {
            if step == 4 {
                level.set_block(at, plant, flags::DEFAULT);
            }
            from = at;
        }
    }
}
