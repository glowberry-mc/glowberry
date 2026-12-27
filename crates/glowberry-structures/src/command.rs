//! What `/place structure` and `/place jigsaw` lay out: the same pieces a
//! generated structure starts with, wherever the command names.

use glowberry_features::random::CarverRandom;

use crate::{
    bake,
    pieces::{self, jigsaw},
    placement::Terrain,
    start::Piece,
};

/// A structure or a jigsaw assembly to work out.
#[derive(Clone, Debug, PartialEq)]
pub enum Plan {
    /// A structure of the registry, started in this chunk whatever its
    /// biome or dimension.
    Structure(u16, (i32, i32)),
    Jigsaw {
        pool: &'static str,
        target: String,
        depth: u8,
        pos: [i32; 3],
    },
}

impl Plan {
    /// The plan for a structure by its id, or `None` if its pieces can't be
    /// placed yet.
    pub fn structure(id: &str, chunk: (i32, i32)) -> Option<Self> {
        let index = bake::structures().position(|structure| structure.id() == id)?;
        let built = bake::structure(index).kind().is_placed();
        built.then_some(Self::Structure(index as u16, chunk))
    }

    /// The End currently supports layouts registered for its biomes.
    pub fn supported_in_end(&self) -> bool {
        use crate::definition::Biomes;

        let Self::Structure(index, _) = *self else {
            return false;
        };
        match bake::structure(usize::from(index)).biomes() {
            Biomes::Tag(tag) => crate::placement::in_end(tag),
            Biomes::List(list) => {
                let biomes =
                    glowberry_data::SyncedRegistry::get("minecraft:worldgen/biome").unwrap();
                list.names()
                    .filter_map(|name| biomes.id_of(name))
                    .any(|id| glowberry_data::tags::worldgen_biome::IS_END.contains(id as u16))
            }
        }
    }

    /// The pieces, or `None` where vanilla finds no way to start.
    pub fn lay_out(&self, terrain: &impl Terrain, seed: i64) -> Option<Vec<Piece>> {
        let mut random = CarverRandom::default();
        let begun = match *self {
            Self::Structure(index, chunk) => {
                random.chunk_seed(seed, chunk.0, chunk.1);
                let kind = bake::structure(usize::from(index)).kind();
                pieces::begin(&kind, terrain, &mut random, chunk, seed, |_| true)
            }
            Self::Jigsaw {
                pool,
                ref target,
                depth,
                pos,
            } => {
                random.chunk_seed(seed, pos[0] >> 4, pos[2] >> 4);
                jigsaw::from_pool(terrain, &mut random, pos, seed, pool, target, depth)
            }
        }?;
        (!begun.pieces.is_empty()).then_some(begun.pieces)
    }
}

/// Every template pool's id, in order.
pub fn pools() -> impl Iterator<Item = &'static str> {
    bake::pool_names()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn end_plans_follow_registered_biomes() {
        let allowed = |name| Plan::structure(name, (0, 0)).unwrap().supported_in_end();
        assert!(allowed("minecraft:end_city"));
        assert!(!allowed("minecraft:stronghold"));
        assert!(!allowed("minecraft:fortress"));
    }
}
