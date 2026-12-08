//! Shape and support of fire, how it burns out and how it lights a portal
//! frame. Spread is a separate mechanic.

use std::sync::LazyLock;

use patinamc_data::{
    BlockState, block,
    property::{AGE, Direction, WATERLOGGED},
};
use patinamc_protocol::packets::block::BlockPos;

use super::{
    Behaviour, BlockWorld, block_tag, has,
    plants::{LIVE, face_name, holds, reshape_unsupported},
    portal::light_frame,
    set,
};
use crate::block::{NEIGHBOUR_ORDER, NeighbourChange, Support, flags, relative};

/// Fire with nothing to feed on dies at this age, and any fire at the last.
const STARVED_AGE: u8 = 4;
const LAST_AGE: u8 = 15;

static SOUL_BASE: LazyLock<&[u32]> = LazyLock::new(|| block_tag("minecraft:soul_fire_base_blocks"));
/// What fire burns on for ever: netherrack and magma.
static INFINIBURN: LazyLock<&[u32]> = LazyLock::new(|| block_tag("minecraft:infiniburn_overworld"));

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

fn reshape(level: &BlockWorld<'_>, change: NeighbourChange) -> BlockState {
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
}

/// The fire that would burn at `pos`, shaped to what is around it, or
/// `None` if nothing there holds a fire.
pub(super) fn burning_at(level: &BlockWorld<'_>, pos: BlockPos) -> Option<BlockState> {
    let fire = reshape(
        level,
        NeighbourChange {
            pos,
            state: block::FIRE,
            direction: Direction::Down,
            neighbour: level.block(relative(pos, Direction::Down)),
        },
    );
    (!fire.data().is_air()).then_some(fire)
}

/// A position and age scattered into a number, for fire's irregular ticks.
fn scatter(pos: BlockPos, age: u8) -> u32 {
    let mixed = (pos.x as u32).wrapping_mul(0x9E37_79B1)
        ^ (pos.y as u32).wrapping_mul(0x85EB_CA6B)
        ^ (pos.z as u32).wrapping_mul(0xC2B2_AE35)
        ^ u32::from(age).wrapping_mul(0x27D4_EB2F);
    mixed ^ (mixed >> 15)
}

pub(super) static FIRE: Behaviour = Behaviour {
    supported,
    reshape,
    on_write: |level, pos, state, old| {
        let age = state.get(AGE).unwrap_or(0);
        // Only a new fire lights a frame, not one that has been burning.
        if old.block() != state.block() && light_frame(level, pos) {
            return;
        }
        if !supported(level, pos, state) {
            level.set_block(pos, block::AIR, flags::DEFAULT);
            return;
        }
        // Vanilla's fire ticks every 30 to 39 ticks and ages by one on a
        // third of them. This one ages on every tick and ticks a third as
        // often, which burns as long on average without a random source.
        level.schedule_tick(pos, 3 * (30 + scatter(pos, age) % 10));
    },
    scheduled_tick: |level, pos, state| {
        let base = level.block(relative(pos, Direction::Down));
        if !supported(level, pos, state) {
            level.set_block(pos, block::AIR, flags::DEFAULT);
            return;
        }
        if has(*INFINIBURN, base) {
            return;
        }
        let age = state.get(AGE).unwrap_or(0);
        let fed = NEIGHBOUR_ORDER
            .into_iter()
            .any(|face| flammable(level.block(relative(pos, face))));
        if age >= LAST_AGE || !fed && age >= STARVED_AGE {
            level.set_block(pos, block::AIR, flags::DEFAULT);
            return;
        }
        // Clients don't draw a fire's age, so nobody is told. Writing it
        // asks for the next tick.
        level.set_block(pos, set(state, AGE, age + 1), flags::NO_RESHAPE);
    },
    ..LIVE
};

pub(super) static SOUL_FIRE: Behaviour = Behaviour {
    supported: |level, pos, _| has(*SOUL_BASE, level.block(relative(pos, Direction::Down))),
    reshape: reshape_unsupported,
    on_write: |level, pos, state, old| {
        let lit = old.block() != state.block() && light_frame(level, pos);
        if !lit && !(SOUL_FIRE.supported)(level, pos, state) {
            level.set_block(pos, block::AIR, flags::DEFAULT);
        }
    },
    ..LIVE
};
