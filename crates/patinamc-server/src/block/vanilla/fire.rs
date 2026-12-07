//! Shape and support of existing fire. Spread is a separate mechanic.

use std::sync::LazyLock;

use patinamc_data::{
    BlockState, block,
    property::{AGE, Direction, WATERLOGGED},
};
use patinamc_protocol::packets::block::BlockPos;

use super::{
    Behaviour, BlockWorld, block_tag, has,
    plants::{LIVE, face_name, holds, reshape_unsupported},
    set,
};
use crate::block::{NEIGHBOUR_ORDER, Support, relative};

static SOUL_BASE: LazyLock<&[u32]> = LazyLock::new(|| block_tag("minecraft:soul_fire_base_blocks"));

fn flammable(state: BlockState) -> bool {
    if state.get(WATERLOGGED) == Some(true) {
        return false;
    }
    static TAGS: LazyLock<[&[u32]; 7]> = LazyLock::new(|| {
        [
            "minecraft:logs_that_burn",
            "minecraft:leaves",
            "minecraft:small_flowers",
            "minecraft:wool",
            "minecraft:wool_carpets",
            "minecraft:wool_slabs",
            "minecraft:wool_stairs",
        ]
        .map(block_tag)
    });
    let name = state
        .block()
        .name()
        .strip_prefix("minecraft:")
        .unwrap_or("");
    if TAGS.iter().any(|tag| has(tag, state)) {
        return true;
    }
    let wooden = !name.starts_with("crimson_")
        && !name.starts_with("warped_")
        && ["_planks", "_fence", "_fence_gate", "_shelf"]
            .into_iter()
            .any(|suffix| name.ends_with(suffix) && name != "nether_brick_fence")
        || [
            "oak",
            "spruce",
            "birch",
            "jungle",
            "acacia",
            "cherry",
            "dark_oak",
            "pale_oak",
            "poplar",
            "mangrove",
            "bamboo",
            "bamboo_mosaic",
        ]
        .into_iter()
        .any(|wood| matches!(name.strip_prefix(wood), Some("_slab" | "_stairs")));
    wooden
        || matches!(
            name,
            "azalea"
                | "bamboo"
                | "bamboo_block"
                | "bamboo_mosaic"
                | "bee_nest"
                | "beehive"
                | "big_dripleaf"
                | "big_dripleaf_stem"
                | "bookshelf"
                | "bush"
                | "cactus_flower"
                | "cave_vines"
                | "cave_vines_plant"
                | "coal_block"
                | "composter"
                | "dead_bush"
                | "dried_kelp_block"
                | "fern"
                | "firefly_bush"
                | "flowering_azalea"
                | "glow_lichen"
                | "hanging_roots"
                | "hay_block"
                | "large_fern"
                | "leaf_litter"
                | "lectern"
                | "lilac"
                | "mangrove_roots"
                | "pale_hanging_moss"
                | "pale_moss_block"
                | "pale_moss_carpet"
                | "peony"
                | "pink_petals"
                | "pitcher_plant"
                | "red_shrub"
                | "rose_bush"
                | "scaffolding"
                | "short_dry_grass"
                | "short_grass"
                | "small_dripleaf"
                | "spore_blossom"
                | "straw_bed"
                | "stripped_bamboo_block"
                | "sunflower"
                | "sweet_berry_bush"
                | "tall_dry_grass"
                | "tall_grass"
                | "target"
                | "tnt"
                | "vine"
                | "wildflowers"
        )
}

fn supported(level: &BlockWorld<'_>, pos: BlockPos, _: BlockState) -> bool {
    holds(level, pos, Direction::Down, Support::Full)
        || NEIGHBOUR_ORDER
            .into_iter()
            .any(|face| flammable(level.block(relative(pos, face))))
}

pub(super) static FIRE: Behaviour = Behaviour {
    supported,
    reshape: |level, change| {
        if !supported(level, change.pos, change.state) {
            return block::AIR;
        }
        let base = level.block(relative(change.pos, Direction::Down));
        if has(*SOUL_BASE, base) {
            return block::SOUL_FIRE;
        }
        let state = set(block::FIRE, AGE, change.state.get(AGE).unwrap());
        if flammable(base) || holds(level, change.pos, Direction::Down, Support::Full) {
            return state;
        }
        NEIGHBOUR_ORDER
            .into_iter()
            .filter(|&face| face != Direction::Down)
            .fold(state, |state, face| {
                let value = flammable(level.block(relative(change.pos, face)));
                state
                    .with_str(face_name(face), if value { "true" } else { "false" })
                    .unwrap()
            })
    },
    ..LIVE
};

pub(super) static SOUL_FIRE: Behaviour = Behaviour {
    supported: |level, pos, _| has(*SOUL_BASE, level.block(relative(pos, Direction::Down))),
    reshape: reshape_unsupported,
    ..LIVE
};
