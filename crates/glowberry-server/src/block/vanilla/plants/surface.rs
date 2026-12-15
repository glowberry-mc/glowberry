//! Cover and light checks on random ticks, and vegetation grown with bone meal.

use std::sync::OnceLock;

use glowberry_data::{
    BlockState, block,
    property::{DOUBLE_BLOCK_HALF, Direction, FLOWER_AMOUNT, SNOWY, TallHalf},
};
use glowberry_features::{
    Worldgen,
    decoration::FeatureWorld,
    feature::{Feature, Flowers},
    random::FeatureRandom,
};
use glowberry_protocol::{item::ItemStack, packets::block::BlockPos};

use super::{
    Behaviour, BlockWorld, HORIZONTAL, UseResult, columns, dripleaf, faces, flags, has, meal_used,
    plot::Plot, relative, set, survives,
};
use crate::block::Effect;

pub(in crate::block::vanilla) static TURF: Behaviour = Behaviour {
    family: glowberry_block_updates::block::vanilla::Family::Turf,
    random_tick: |level, pos, state, rng| spread(level, pos, state, rng.next_u64() as i64),
    use_item: fertilise,
    ..Behaviour::SNOWY
};

pub(in crate::block::vanilla) static GROUND: Behaviour = Behaviour {
    family: glowberry_block_updates::block::vanilla::Family::Ground,
    use_item: fertilise,
    ..Behaviour::DEFAULT
};

pub(in crate::block::vanilla) static NYLIUM: Behaviour = Behaviour {
    family: glowberry_block_updates::block::vanilla::Family::Nylium,
    random_tick: |level, pos, _, _| {
        if glowberry_light::covers_surface(level.block(relative(pos, Direction::Up))) {
            level.set_block(pos, block::NETHERRACK, flags::DEFAULT);
        }
    },
    ..GROUND
};

fn exposed(cover: BlockState) -> bool {
    cover == block::SNOW
        || cover.data().fluid.amount() < 8 && !glowberry_light::covers_surface(cover)
}

pub(super) fn spread(level: &mut BlockWorld<'_>, pos: BlockPos, state: BlockState, seed: i64) {
    let above = relative(pos, Direction::Up);
    if !exposed(level.block(above)) {
        level.set_block(pos, block::DIRT, flags::DEFAULT);
    } else if level.ambient_brightness(above) >= 9 {
        let mut random = FeatureRandom::new(seed);
        for _ in 0..4 {
            let at = BlockPos::new(
                pos.x + random.between(-1, 1),
                pos.y + random.between(-3, 1),
                pos.z + random.between(-1, 1),
            );
            if level.block(at) == block::DIRT {
                let top = level.block(relative(at, Direction::Up));
                if exposed(top) && !top.data().fluid.is_water() {
                    level.set_block(at, set(state, SNOWY, tag!(SNOW, top)), flags::DEFAULT);
                }
            }
        }
    }
}

pub(in crate::block::vanilla) fn fertilise(
    level: &mut BlockWorld<'_>,
    pos: BlockPos,
    state: BlockState,
    item: &ItemStack,
) -> Option<UseResult> {
    if item.item().name() != "minecraft:bone_meal" {
        return None;
    }
    let seed = level.world_mut()?.rng.next_u64() as i64;
    apply(level, pos, state, seed).then(|| meal_used(level, pos))
}

pub(super) fn shuffled<const N: usize>(
    mut sides: [Direction; N],
    random: &mut FeatureRandom,
) -> [Direction; N] {
    for i in (1..N).rev() {
        sides.swap(i, random.below(i as i32 + 1) as usize);
    }
    sides
}

pub(super) fn apply(
    level: &mut BlockWorld<'_>,
    pos: BlockPos,
    state: BlockState,
    seed: i64,
) -> bool {
    let above = relative(pos, Direction::Up);
    let mut random = FeatureRandom::new(seed);
    match state.block().name() {
        "minecraft:grass_block"
        | "minecraft:crimson_nylium"
        | "minecraft:warped_nylium"
        | "minecraft:moss_block"
        | "minecraft:pale_moss_block" => {
            if above.y > level.max_y() || !level.block(above).data().is_air() {
                return false;
            }
            scatter(Plot::new(level), above, state, &mut random);
        }
        "minecraft:netherrack" => {
            if glowberry_light::covers_surface(level.block(above)) {
                return false;
            }
            let mut crimson = false;
            let mut warped = false;
            for y in pos.y - 1..=pos.y + 1 {
                for z in pos.z - 1..=pos.z + 1 {
                    for x in pos.x - 1..=pos.x + 1 {
                        let neighbour = level.block(BlockPos::new(x, y, z));
                        crimson |= neighbour == block::CRIMSON_NYLIUM;
                        warped |= neighbour == block::WARPED_NYLIUM;
                    }
                }
            }
            if !crimson && !warped {
                return false;
            }
            let next = if crimson && (!warped || !random.next_bool()) {
                block::CRIMSON_NYLIUM
            } else {
                block::WARPED_NYLIUM
            };
            level.set_block(pos, next, flags::DEFAULT);
        }
        "minecraft:rooted_dirt" | "minecraft:pale_hanging_moss" => {
            let moss = state.block() == block::PALE_HANGING_MOSS.block();
            let mut next = relative(pos, Direction::Down);
            while moss && next.y >= level.min_y() && level.block(next).block() == state.block() {
                next.y -= 1;
            }
            let plant = if moss {
                block::PALE_HANGING_MOSS
            } else {
                block::HANGING_ROOTS
            };
            return next.y >= level.min_y()
                && level.block(next).data().is_air()
                && level.set_block(next, plant, flags::DEFAULT);
        }
        "minecraft:big_dripleaf" | "minecraft:big_dripleaf_stem" | "minecraft:small_dripleaf" => {
            return dripleaf::grow(level, pos, state, &mut random);
        }
        "minecraft:twisting_vines"
        | "minecraft:weeping_vines"
        | "minecraft:twisting_vines_plant"
        | "minecraft:weeping_vines_plant" => {
            return columns::grow_vine(level, pos, state, &mut random);
        }
        "minecraft:glow_lichen" => return faces::grow_lichen(level, pos, state, &mut random),
        "minecraft:pale_moss_carpet" => return super::grow_carpet(level, pos, state),
        "minecraft:shelf_mushroom" => return super::grow_one(level, pos, state),
        "minecraft:short_dry_grass" => {
            return level.set_block(pos, block::TALL_DRY_GRASS, flags::DEFAULT);
        }
        "minecraft:short_grass" | "minecraft:fern" => {
            let tall = if state == block::FERN {
                block::LARGE_FERN
            } else {
                block::TALL_GRASS
            };
            if above.y > level.max_y()
                || !level.block(above).data().is_air()
                || !survives(level, pos, tall)
            {
                return false;
            }
            level.set_block(pos, tall, flags::SEND);
            level.set_block(
                above,
                set(tall, DOUBLE_BLOCK_HALF, TallHalf::Upper),
                flags::SEND,
            );
        }
        "minecraft:bush"
        | "minecraft:firefly_bush"
        | "minecraft:red_shrub"
        | "minecraft:tall_dry_grass" => {
            let plant = if state == block::TALL_DRY_GRASS {
                block::SHORT_DRY_GRASS
            } else {
                state
            };
            return shuffled(HORIZONTAL, &mut random).into_iter().any(|side| {
                let at = relative(pos, side);
                level.block(at).data().is_air()
                    && survives(level, at, plant)
                    && level.set_block(at, plant, flags::DEFAULT)
            });
        }
        "minecraft:pink_petals" | "minecraft:wildflowers" => {
            let count = state.get(FLOWER_AMOUNT).unwrap();
            if count < 4 {
                level.set_block(pos, set(state, FLOWER_AMOUNT, count + 1), flags::DEFAULT);
            } else {
                duplicate(level, pos, state);
            }
        }
        "minecraft:sunflower" | "minecraft:rose_bush" | "minecraft:lilac" | "minecraft:peony" => {
            duplicate(level, pos, state)
        }
        _ => return false,
    }
    true
}

fn duplicate(level: &mut BlockWorld<'_>, pos: BlockPos, state: BlockState) {
    if level
        .world()
        .is_none_or(|world| world.game_rules().get_bool("minecraft:block_drops", true))
    {
        level.effects.push(Effect::DropItem {
            pos,
            stack: ItemStack::new(state.block().as_item(), 1, None),
        });
    }
}

struct Plants {
    grass: Feature,
    flowers: Flowers,
    nylium: Feature,
    moss: Feature,
    pale_moss: Feature,
}

fn scatter(mut plot: Plot<'_, '_>, above: BlockPos, state: BlockState, random: &mut FeatureRandom) {
    static PLANTS: OnceLock<Plants> = OnceLock::new();
    let plants = PLANTS.get_or_init(|| {
        let data = Worldgen::load();
        Plants {
            grass: data.configured_feature("minecraft:grass"),
            flowers: data.flowers(),
            nylium: data.configured_feature("minecraft:nylium_bonemeal"),
            moss: data.configured_feature("minecraft:moss_patch_bonemeal"),
            pale_moss: data.configured_feature("minecraft:pale_moss_patch_bonemeal"),
        }
    });
    if state.block() == block::GRASS_BLOCK.block() {
        plants.sow(&mut plot, above, random);
    } else {
        let feature = match state {
            block::MOSS_BLOCK => &plants.moss,
            block::PALE_MOSS_BLOCK => &plants.pale_moss,
            _ => &plants.nylium,
        };
        feature.place(&mut plot, random, [above.x, above.y, above.z], &|_, _| true);
    }
    plot.publish(&[]);
}

impl Plants {
    fn sow(&self, plot: &mut Plot<'_, '_>, origin: BlockPos, random: &mut FeatureRandom) {
        // Each group of sixteen attempts takes one more step. A walk ends
        // as soon as it leaves grass or runs into a solid cube.
        'walk: for attempt in 0..128 {
            let BlockPos {
                mut x,
                mut y,
                mut z,
            } = origin;
            for _ in 0..attempt / 16 {
                x += random.between(-1, 1);
                y += random.between(-1, 1) * random.below(3) / 2;
                z += random.between(-1, 1);
                if plot.block(x, y - 1, z).block() != block::GRASS_BLOCK.block() {
                    continue 'walk;
                }
                let boxes = plot.block(x, y, z).data().collision.boxes();
                if !boxes.is_empty() && crate::block::is_full_block(boxes) {
                    continue 'walk;
                }
            }
            let here = plot.block(x, y, z);
            if here == block::SHORT_GRASS
                && random.next_f32() < 0.1
                && y < plot.bounds().max_y
                && plot.block(x, y + 1, z).data().is_air()
            {
                plot.set_block(x, y, z, block::TALL_GRASS);
                plot.set_block(
                    x,
                    y + 1,
                    z,
                    set(block::TALL_GRASS, DOUBLE_BLOCK_HALF, TallHalf::Upper),
                );
            } else if here.data().is_air() {
                let choice = if random.below(8) == 0 {
                    let Some(flower) = self.flowers.pick(plot.biome(x, y, z), random) else {
                        continue;
                    };
                    flower
                } else {
                    &self.grass
                };
                choice.place(plot, random, [x, y, z], &|_, _| true);
            }
        }
    }
}
