//! The debug world: every block state there is on a grid above a floor of
//! barriers, and one of every entity on another across the origin from it.
//! The world stands still from the start, at noon.

use glowberry_anvil::{
    gamerules::{GameRules, RuleValue, find_rule},
    world_state::WorldClocks,
};
use glowberry_data::{
    BlockState, EntityTypeId, StaticRegistry, SyncedRegistry, block, spawns::category,
};
use glowberry_light::Height;
use glowberry_nbt::{Compound, Tag};

use super::{
    Dimension,
    chunk::{Chunk, ChunkPos},
    storage,
};

const FLOOR: i32 = 60;
const GRID: i32 = 70;
/// Blocks between two entities, and how far above a grown animal its young
/// one is.
const APART: i32 = 8;
const YOUNG: i32 = 6;

/// The types vanilla shows a young one of too, by path.
const WITH_YOUNG: &[&str] = &[
    "armadillo",
    "axolotl",
    "bee",
    "camel",
    "cat",
    "chicken",
    "cow",
    "dolphin",
    "donkey",
    "fox",
    "glow_squid",
    "goat",
    "happy_ghast",
    "hoglin",
    "horse",
    "llama",
    "mooshroom",
    "mule",
    "nautilus",
    "ocelot",
    "panda",
    "pig",
    "polar_bear",
    "rabbit",
    "sheep",
    "skeleton_horse",
    "sniffer",
    "squid",
    "strider",
    "sulfur_cube",
    "trader_llama",
    "turtle",
    "villager",
    "wandering_trader",
    "wolf",
    "zombie_horse",
];

/// Mobs that never count towards a spawn cap, so have no category.
const UNCOUNTED_MOBS: &[&str] = &["copper_golem", "iron_golem", "snow_golem", "villager"];

/// Types that leave their place on the grid empty in a saved world.
const NEVER_SAVED: &[&str] = &[
    "fishing_bobber",
    "item",
    "leash_knot",
    "lightning_bolt",
    "player",
];

/// The rules and the time a new debug world starts with.
pub(super) fn stand_still(rules: &mut GameRules, clocks: &mut WorldClocks) {
    for name in [
        "advance_time",
        "advance_weather",
        "spawn_wandering_traders",
        "tnt_explodes",
    ] {
        let rule = find_rule(name).expect("vanilla has the rule");
        rules.set(rule, RuleValue::Bool(false));
    }
    clocks.data.insert(
        "minecraft:overworld",
        Compound::new().with("total_ticks", 6000i64),
    );
}

#[derive(Clone, Debug)]
pub struct DebugGenerator {
    dimension: Dimension,
    height: Height,
    pub(super) biome: u16,
    /// Unlike a flat world, the debug world keeps the dimension's own.
    pub(super) sea_level: i32,
}

impl DebugGenerator {
    pub(super) fn new(dimension: Dimension) -> Self {
        let biomes = SyncedRegistry::get("minecraft:worldgen/biome").expect("vanilla has biomes");
        Self {
            dimension,
            height: dimension.height(),
            biome: biomes
                .id_of("minecraft:plains")
                .expect("vanilla has plains") as u16,
            sea_level: match dimension {
                Dimension::Overworld => 63,
                Dimension::Nether => 32,
                Dimension::End => 0,
            },
        }
    }

    pub(super) fn generate(&self, pos: ChunkPos, saved: &[u128]) -> Chunk {
        let mut chunk = Chunk::empty_in(self.height);
        for x in 0..16 {
            for z in 0..16 {
                chunk.set_block(x, FLOOR, z, block::BARRIER);
                let state = state_at(pos.x * 16 + x as i32, pos.z * 16 + z as i32);
                chunk.set_block(x, GRID, z, state);
            }
        }
        chunk.fill_biome(self.biome);
        chunk.prime_heightmaps([true; 4]);
        for entity in entities_at(self.dimension, pos) {
            // The entity region may have reached disk before the blocks.
            if !crate::entity::saved::read_uuid(&entity, "UUID")
                .is_some_and(|id| saved.contains(&id))
            {
                storage::add_proto_entity(&mut chunk, entity);
            }
        }
        chunk
    }
}

/// The state shown in a column: one in every odd column from the origin on,
/// by id, in rows along z.
pub(crate) fn state_at(x: i32, z: i32) -> BlockState {
    if x <= 0 || z <= 0 || x % 2 == 0 || z % 2 == 0 {
        return BlockState::AIR;
    }
    let count = glowberry_data::BLOCK_STATE_COUNT as usize;
    let side = (count as f64).sqrt().ceil() as usize;
    let (row, place) = (x as usize / 2, z as usize / 2);
    let id = row * side + place;
    if row < side && place < side && id < count {
        BlockState(id as u16)
    } else {
        BlockState::AIR
    }
}

/// The entities shown in a chunk: one type every eight blocks away from the
/// origin, by id, in rows towards negative z.
pub(crate) fn entities_at(dimension: Dimension, chunk: ChunkPos) -> impl Iterator<Item = Compound> {
    let types = StaticRegistry::get("minecraft:entity_type").expect("vanilla has entities");
    let count = types.entries.len();
    let side = (count as f64).sqrt().ceil() as i32;
    let places = move |chunk: i32| {
        (0..side).filter(move |place| (-APART * (place + 1)).div_euclid(16) == chunk)
    };
    places(chunk.x)
        .flat_map(move |row| places(chunk.z).map(move |place| (row, place)))
        .filter_map(move |(row, place)| {
            let id = (row * side + place) as usize;
            Some((row, place, id, *types.entries.get(id)?))
        })
        .flat_map(move |(row, place, id, name)| {
            let path = name.trim_start_matches("minecraft:");
            let ages: &[bool] = match path {
                _ if NEVER_SAVED.contains(&path) => &[],
                _ if WITH_YOUNG.contains(&path) => &[false, true],
                _ => &[false],
            };
            let mob = category(EntityTypeId(id as u16)).is_some() || UNCOUNTED_MOBS.contains(&path);
            let at = [-APART * (row + 1), GRID, -APART * (place + 1)];
            ages.iter().map(move |&young| {
                let uuid = uuid(dimension, id, young);
                let words = [96, 64, 32, 0].map(|shift| (uuid >> shift) as i32);
                entity(name, path, at, mob, young).with("UUID", Tag::int_array(words.to_vec()))
            })
        })
}

/// The same each time, so an entity that reached the disk before its chunk
/// did isn't there twice after a crash.
pub(crate) fn uuid(dimension: Dimension, id: usize, young: bool) -> u128 {
    // The two bits a random UUID always has.
    const RANDOM: u128 = 4 << 76 | 1 << 63;
    (dimension as u128) << 96 | RANDOM | (id as u128) << 1 | u128::from(young)
}

fn entity(name: &str, path: &str, [x, y, z]: [i32; 3], mob: bool, young: bool) -> Compound {
    let mut at = [x, if young { y + YOUNG } else { y }, z].map(f64::from);
    let mut nbt = Compound::new()
        .with("id", name)
        .with("Invulnerable", true)
        .with(
            "CustomName",
            Compound::new().with("translate", format!("entity.minecraft.{path}")),
        )
        .with("Motion", Tag::list(vec![Tag::Double(0.0); 3]))
        .with("Rotation", Tag::list(vec![Tag::Float(0.0); 2]));
    if mob {
        nbt.insert("NoAI", true);
    }
    if young {
        let age = match path {
            "sniffer" => -48_000,
            "wandering_trader" => 0,
            _ => -24_000,
        };
        nbt.insert("Age", age);
        nbt.insert("AgeLocked", true);
    }
    match path {
        // Both hang in their block's north side, facing south.
        "item_frame" | "glow_item_frame" | "painting" => {
            at = [at[0] + 0.5, at[1] + 0.5, at[2] + 0.031_25];
            nbt.insert("block_pos", Tag::int_array(vec![x, y, z]));
            if path == "painting" {
                nbt.insert("facing", 0i8);
                nbt.insert("variant", "minecraft:alban");
            } else {
                nbt.insert("Facing", 3i8);
            }
        }
        "cushion" => drop(nbt.insert("block_pos", Tag::int_array(vec![x, y, z]))),
        // Shulkers keep to the middle of their block.
        "shulker" => at = [at[0] + 0.5, at[1], at[2] + 0.5],
        _ => {}
    }
    nbt.with("Pos", Tag::list(at.map(Tag::Double).to_vec()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grids_match_vanilla() {
        // From a vanilla debug world's saved chunks.
        let shown = |x, z| state_at(x, z);
        assert_eq!(shown(1, 1), BlockState(0));
        assert_eq!(shown(1, 3), block::STONE);
        assert_eq!(shown(2, 3), BlockState::AIR);
        assert_eq!(shown(-1, 3), BlockState::AIR);

        let all: Vec<_> = (-8..0)
            .flat_map(|x| (-8..0).map(move |z| ChunkPos { x, z }))
            .flat_map(|pos| entities_at(Dimension::Overworld, pos))
            .collect();
        assert_eq!(all.len(), 194);
        for (name, at) in [
            ("acacia_boat", [-8.0, 70.0, -8.0]),
            ("birch_boat", [-8.0, 70.0, -104.0]),
            ("chicken", [-24.0, 70.0, -8.0]),
            ("chicken", [-24.0, 76.0, -8.0]),
            ("item_frame", [-47.5, 70.5, -95.96875]),
            ("painting", [-63.5, 70.5, -47.96875]),
            ("shulker", [-79.5, 70.0, -7.5]),
            ("zombified_piglin", [-104.0, 70.0, -40.0]),
        ] {
            let pos = Tag::list(at.map(Tag::Double).to_vec());
            let id = format!("minecraft:{name}");
            assert!(
                all.iter()
                    .any(|nbt| nbt.str("id") == Some(&id) && nbt.get("Pos") == Some(&pos)),
                "{name} at {at:?}"
            );
        }
        assert_eq!(
            all.iter()
                .filter(|nbt| nbt.bool("NoAI") == Some(true))
                .count(),
            127
        );
    }
}
