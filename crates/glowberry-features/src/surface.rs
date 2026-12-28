//! Surface decoration measured with the vanilla feature probe.

mod lake;

use std::sync::OnceLock;

use glowberry_data::{
    BlockState,
    block::{
        BAMBOO, BAMBOO_SAPLING, BLUE_ICE, DIRT_PATH, ICE, PACKED_ICE, PODZOL, SNOW, VINE, WATER,
    },
};
use serde_json::Value;

use crate::{
    block::{self, Blocks, Direction},
    decoration::{FeatureWorld, Heightmap},
    feature::Registries,
    predicate::BlockPredicate,
    provider::StateProvider,
    random::FeatureRandom,
    value::IntProvider,
};

#[derive(Debug)]
pub enum Surface {
    Disk {
        radius: IntProvider,
        half_height: i32,
        target: BlockPredicate,
        fill: StateProvider,
    },
    Freeze,
    Vines,
    Pile(StateProvider),
    Bamboo(f32),
    Lake(Box<lake::Lake>),
    BlueIce,
    Spread {
        state: BlockState,
        neighbours: Blocks,
        replaceable: BlockPredicate,
        attempts: usize,
        horizontal: IntProvider,
        vertical: IntProvider,
    },
    Rock {
        state: BlockState,
        ground: BlockPredicate,
    },
    Spring {
        state: BlockState,
        valid: Blocks,
        below_required: bool,
        rock_count: usize,
        hole_count: usize,
    },
}

impl Surface {
    pub fn parse(kind: &str, json: &Value, registries: &Registries<'_>) -> Self {
        match kind {
            "minecraft:disk" => Self::Disk {
                radius: IntProvider::parse(&json["radius"]),
                half_height: json["half_height"].as_i64().expect("disk half height") as i32,
                target: BlockPredicate::parse(&json["target"]),
                fill: registries.provider(&json["state_provider"]),
            },
            "minecraft:freeze_top_layer" => Self::Freeze,
            "minecraft:vines" => Self::Vines,
            "minecraft:block_pile" => Self::Pile(registries.provider(&json["state_provider"])),
            "minecraft:bamboo" => {
                Self::Bamboo(json["probability"].as_f64().expect("bamboo probability") as f32)
            }
            "minecraft:lake" => Self::Lake(Box::new(lake::Lake::parse(json, registries))),
            "minecraft:blue_ice" => Self::BlueIce,
            "minecraft:random_neighbor_spread" => Self::Spread {
                state: block::state(&json["block"]),
                neighbours: Blocks::parse(&json["accepted_neighbors"]),
                replaceable: BlockPredicate::parse(&json["can_replace"]),
                attempts: json["attempts"].as_u64().expect("spread attempts") as usize,
                horizontal: IntProvider::parse(&json["xz_offset"]),
                vertical: IntProvider::parse(&json["y_offset"]),
            },
            "minecraft:block_blob" => Self::Rock {
                state: block::state(&json["state"]),
                ground: BlockPredicate::parse(&json["can_place_on"]),
            },
            "minecraft:spring_feature" => Self::Spring {
                // The config holds a fluid state. The spring sets the block's source state.
                state: block::state(&json["state"]["id"]),
                valid: Blocks::parse(&json["valid_blocks"]),
                below_required: json["requires_block_below"].as_bool().unwrap_or(true),
                rock_count: json["rock_count"].as_u64().unwrap_or(4) as usize,
                hole_count: json["hole_count"].as_u64().unwrap_or(1) as usize,
            },
            _ => unreachable!(),
        }
    }

    pub fn place(
        &self,
        level: &mut impl FeatureWorld,
        random: &mut FeatureRandom,
        [x, y, z]: [i32; 3],
    ) -> bool {
        match self {
            Self::Disk {
                radius,
                half_height,
                target,
                fill,
            } => {
                let radius = radius.sample(random);
                let mut placed = false;
                for dz in -radius..=radius {
                    for dx in -radius..=radius {
                        if dx * dx + dz * dz > radius * radius {
                            continue;
                        }
                        // A provider can look at the block above the cell it replaces.
                        let mut previous_written = false;
                        for yy in (y - half_height..=y + half_height).rev() {
                            let pos = [x + dx, yy, z + dz];
                            if target.test(level, pos)
                                && let Some(state) = fill.pick(level, random, pos)
                            {
                                level.set_block(pos[0], pos[1], pos[2], state);
                                if !previous_written {
                                    // A gap can leave unsupported blocks above the next run.
                                    mark_above(level, pos);
                                }
                                previous_written = true;
                                placed = true;
                            } else {
                                previous_written = false;
                            }
                        }
                    }
                }
                placed
            }
            Self::Freeze => freeze(level, x, z),
            Self::Vines => vines(level, [x, y, z]),
            Self::Pile(provider) => pile(level, random, [x, y, z], provider),
            Self::Bamboo(probability) => bamboo(level, random, [x, y, z], *probability),
            Self::Lake(lake) => lake.place(level, random, [x, y, z]),
            Self::BlueIce => blue_ice(level, random, [x, y, z]),
            Self::Spread {
                state,
                neighbours,
                replaceable,
                attempts,
                horizontal,
                vertical,
            } => {
                level.set_block(x, y, z, *state);
                for _ in 0..*attempts {
                    let at = [
                        x + horizontal.sample(random),
                        y + vertical.sample(random),
                        z + horizontal.sample(random),
                    ];
                    if replaceable.test(level, at)
                        && Direction::ALL
                            .into_iter()
                            .filter(|&face| neighbours.contains(neighbour(level, at, face)))
                            .count()
                            == 1
                    {
                        level.set_block(at[0], at[1], at[2], *state);
                    }
                }
                true
            }
            Self::Rock { state, ground } => rock(level, random, [x, y, z], *state, ground),
            Self::Spring {
                state,
                valid,
                below_required,
                rock_count,
                hole_count,
            } => {
                if !valid.contains(level.block(x, y + 1, z))
                    || *below_required && !valid.contains(level.block(x, y - 1, z))
                {
                    return false;
                }
                let current = level.block(x, y, z);
                if !current.data().is_air() && !valid.contains(current) {
                    return false;
                }
                let neighbours = [
                    level.block(x - 1, y, z),
                    level.block(x + 1, y, z),
                    level.block(x, y, z - 1),
                    level.block(x, y, z + 1),
                    level.block(x, y - 1, z),
                ];
                if neighbours.iter().filter(|&&s| valid.contains(s)).count() != *rock_count
                    || neighbours.iter().filter(|s| s.data().is_air()).count() != *hole_count
                {
                    return false;
                }
                level.set_block(x, y, z, *state);
                level.schedule_fluid_tick(x, y, z, state.data().fluid.kind());
                true
            }
        }
    }
}

fn mark_above(level: &mut impl FeatureWorld, [x, y, z]: [i32; 3]) {
    for above in y + 1..=y + 2 {
        if level.block(x, above, z).data().is_air() {
            break;
        }
        level.mark_post_processing(x, above, z);
    }
}

fn freeze(level: &mut impl FeatureWorld, x: i32, z: i32) -> bool {
    const WIDTH: i32 = 16;
    let bounds = level.bounds();
    for x in x..x + WIDTH {
        for z in z..z + WIDTH {
            let y = level.height(Heightmap::MotionBlocking, x, z);
            let biome = level.biome(x, y, z);
            let cold_below = level.is_cold(biome, [x, y - 1, z]);
            let cold_at = bounds.contains(y) && level.is_cold(biome, [x, y, z]);
            if !cold_below && !cold_at {
                continue;
            }
            let mut ground = level.block(x, y - 1, z);
            if cold_below && ground == WATER {
                level.set_block(x, y - 1, z, ICE);
                ground = ICE;
            }
            if !cold_at {
                continue;
            }
            let above = level.block(x, y, z);
            if !(above.data().is_air() || above.block() == SNOW.block()) || !supports_snow(ground) {
                continue;
            }
            level.set_block(x, y, z, SNOW);
            if let Some(snowy) = ground.with(glowberry_data::property::SNOWY, true) {
                level.set_block(x, y - 1, z, snowy);
            }
        }
    }
    true
}

pub(crate) fn supports_snow(state: BlockState) -> bool {
    static ALLOWED: OnceLock<Blocks> = OnceLock::new();
    static FORBIDDEN: OnceLock<Blocks> = OnceLock::new();
    static LEAVES: OnceLock<Blocks> = OnceLock::new();
    !FORBIDDEN
        .get_or_init(|| Blocks::tag("minecraft:cannot_support_snow_layer"))
        .contains(state)
        && (ALLOWED
            .get_or_init(|| Blocks::tag("minecraft:support_override_snow_layer"))
            .contains(state)
            || LEAVES
                .get_or_init(|| Blocks::tag("minecraft:leaves"))
                .contains(state)
            || block::supports_on(state, Direction::Up))
}

fn neighbour(level: &impl FeatureWorld, [x, y, z]: [i32; 3], face: Direction) -> BlockState {
    let [dx, dy, dz] = face.offset();
    level.block(x + dx, y + dy, z + dz)
}

fn vines(level: &mut impl FeatureWorld, [x, y, z]: [i32; 3]) -> bool {
    if !level.block(x, y, z).data().is_air() {
        return false;
    }
    for direction in Direction::ALL.into_iter().skip(1) {
        let support = neighbour(level, [x, y, z], direction);
        if block::supports_on(support, direction.opposite())
            || block::covers_face(support.data().collision.boxes(), direction.opposite())
        {
            let state = VINE.with_str(direction.name(), "true").unwrap();
            level.set_block(x, y, z, state);
            return true;
        }
    }
    false
}

fn blue_ice(
    level: &mut impl FeatureWorld,
    random: &mut FeatureRandom,
    [x, y, z]: [i32; 3],
) -> bool {
    if y > level.sea_level() - 1
        || !(level.block(x, y, z).block() == WATER.block()
            || level.block(x, y - 1, z).block() == WATER.block())
        || !Direction::ALL
            .into_iter()
            .skip(1)
            .any(|face| neighbour(level, [x, y, z], face) == PACKED_ICE)
    {
        return false;
    }
    level.set_block(x, y, z, BLUE_ICE);
    // Spreading lower in the water concentrates the draws around the same column.
    for _ in 0..200 {
        let dy = random.below(5) - random.below(6);
        let spread = 3 + dy.min(0) / 2;
        let dx = random.below(spread) - random.below(spread);
        let dz = random.below(spread) - random.below(spread);
        let at = [x + dx, y + dy, z + dz];
        let state = level.block(at[0], at[1], at[2]);
        if (state.data().is_air()
            || matches!(state, ICE | PACKED_ICE)
            || state.block() == WATER.block())
            && Direction::ALL
                .into_iter()
                .any(|face| neighbour(level, at, face) == BLUE_ICE)
        {
            level.set_block(at[0], at[1], at[2], BLUE_ICE);
        }
    }
    true
}

fn rock(
    level: &mut impl FeatureWorld,
    random: &mut FeatureRandom,
    [mut x, mut y, mut z]: [i32; 3],
    state: BlockState,
    ground: &BlockPredicate,
) -> bool {
    let bottom = level.bounds().min_y + 3;
    while y > bottom && !ground.test(level, [x, y - 1, z]) {
        y -= 1;
    }
    if y <= bottom {
        return false;
    }
    for _ in 0..3 {
        let width = random.below(2);
        let height = random.below(2);
        let depth = random.below(2);
        let radius = (width + height + depth) as f32 / 3.0 + 0.5;
        for dz in -depth..=depth {
            for dy in -height..=height {
                for dx in -width..=width {
                    if (dx * dx + dy * dy + dz * dz) as f32 <= radius * radius {
                        level.set_block(x + dx, y + dy, z + dz, state);
                    }
                }
            }
        }
        x += random.below(2) - 1;
        y -= random.below(2);
        z += random.below(2) - 1;
    }
    true
}

fn pile(
    level: &mut impl FeatureWorld,
    random: &mut FeatureRandom,
    [x, y, z]: [i32; 3],
    provider: &StateProvider,
) -> bool {
    if y < level.bounds().min_y + 5 {
        return false;
    }
    let width = random.below(2) + 2;
    let depth = random.below(2) + 2;
    for dz in -depth..=depth {
        for yy in y..=y + 1 {
            for dx in -width..=width {
                let threshold = random.next_f32() * 10.0 - random.next_f32() * 6.0;
                if (dx * dx + dz * dz) as f32 > threshold && random.next_f32() >= 0.031 {
                    continue;
                }
                let x = x + dx;
                let z = z + dz;
                if !level.block(x, yy, z).data().is_air() {
                    continue;
                }
                let support = level.block(x, yy - 1, z);
                let supported = if support.block() == DIRT_PATH.block() {
                    random.next_bool()
                } else {
                    block::supports_on(support, Direction::Up)
                };
                if supported && let Some(state) = provider.pick(level, random, [x, yy, z]) {
                    level.set_block(x, yy, z, state);
                }
            }
        }
    }
    true
}

fn bamboo(
    level: &mut impl FeatureWorld,
    random: &mut FeatureRandom,
    [x, y, z]: [i32; 3],
    probability: f32,
) -> bool {
    if !level.block(x, y, z).data().is_air() {
        return false;
    }
    if !crate::predicate::survives(BAMBOO_SAPLING, level, [x, y, z]) {
        return true;
    }
    let height = random.below(12) + 5;
    if random.next_f32() < probability {
        static REPLACEABLE: OnceLock<Blocks> = OnceLock::new();
        let replaceable =
            REPLACEABLE.get_or_init(|| Blocks::tag("minecraft:beneath_bamboo_podzol_replaceable"));
        let radius = random.below(4) + 1;
        for dx in -radius..=radius {
            for dz in -radius..=radius {
                if dx * dx + dz * dz > radius * radius {
                    continue;
                }
                let x = x + dx;
                let z = z + dz;
                let y = level.height(Heightmap::WorldSurface, x, z) - 1;
                if replaceable.contains(level.block(x, y, z)) {
                    level.set_block(x, y, z, PODZOL);
                }
            }
        }
    }

    let stem = BAMBOO.with_str("age", "1").unwrap();
    let mut top = y;
    while top < y + height && level.block(x, top, z).data().is_air() {
        level.set_block(x, top, z, stem);
        top += 1;
    }
    // The crown includes the first cell past the bare stem, even under a low roof.
    if top - y >= 3 && top <= level.bounds().max_y {
        let large = stem.with_str("leaves", "large").unwrap();
        level.set_block(x, top, z, large.with_str("stage", "1").unwrap());
        level.set_block(x, top - 1, z, large);
        level.set_block(x, top - 2, z, stem.with_str("leaves", "small").unwrap());
    }
    true
}

/// The supplied position picks a chunk. Shuffle its two axes separately,
/// then try a whole column of z positions for each x.
pub(crate) fn bonus_chest(
    level: &mut impl FeatureWorld,
    random: &mut FeatureRandom,
    [x, _, z]: [i32; 3],
) -> bool {
    use glowberry_data::block::{CHEST, TORCH};
    let mut axis = |at: i32| {
        let mut values: [i32; 16] = std::array::from_fn(|i| (at & !15) + i as i32);
        for i in (1..16).rev() {
            values.swap(i, random.below(i as i32 + 1) as usize);
        }
        values
    };
    let xs = axis(x);
    let zs = axis(z);
    for x in xs {
        for z in zs {
            let y = level.height(Heightmap::MotionBlockingNoLeaves, x, z);
            if !level.block(x, y, z).data().collision.boxes().is_empty() {
                continue;
            }
            // Vanilla accepts the first clear spot even above the ceiling,
            // where neither the chest nor its torches can be placed.
            if !level.bounds().contains(y) {
                return true;
            }
            level.set_block(x, y, z, CHEST);
            let data = glowberry_nbt::Compound::new()
                .with("LootTable", "minecraft:chests/spawn_bonus_chest")
                .with("LootTableSeed", random.next_i64());
            level.set_block_entity([x, y, z], "minecraft:chest", data);
            for [dx, dz] in [[0, -1], [1, 0], [0, 1], [-1, 0]] {
                if block::supports_torch(level.block(x + dx, y - 1, z + dz)) {
                    level.set_block(x + dx, y, z + dz, TORCH);
                }
            }
            return true;
        }
    }
    false
}
