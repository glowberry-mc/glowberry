//! Superflat worlds: layers of blocks, the same in every column.
//!
//! Built to the settings, heights, structure sets and feature lists that
//! `tools/preset-probe` recorded. Layers that don't block motion, such as
//! short grass, aren't terrain. They go on as a feature, after the biome's
//! own.

use std::sync::Arc;

use glowberry_data::{BlockId, BlockState, SyncedRegistry, block};
use glowberry_light::Height;
use glowberry_nbt::{Compound, Tag};
use glowberry_terrain::Estimate;
use serde_json::{Map, Value};

use super::{
    chunk::{Chunk, LIGHT_HEIGHT, Section},
    palette::{Biomes, Blocks},
};

/// The tallest one layer can be.
const TALLEST: i32 = 4064;
/// Where the sea would be, whatever the layers hold.
pub(super) const SEA_LEVEL: i32 = -63;

#[derive(Clone, Debug, PartialEq)]
pub struct FlatGenerator {
    /// Layers from the bottom of the world up with their heights, just as
    /// the settings list them. They can reach past the top of the world.
    layers: Arc<[(BlockState, u16)]>,
    pub(super) biome: u16,
    /// Whether chunks get their biome's features.
    pub(super) features: bool,
    pub(super) lakes: bool,
    /// The only structure sets to use. Any the biome allows when `None`.
    pub(super) sets: Option<Arc<[Box<str>]>>,
    pub(super) height: Height,
}

fn biomes() -> &'static SyncedRegistry {
    SyncedRegistry::get("minecraft:worldgen/biome").expect("vanilla has biomes")
}

/// An id with its namespace.
fn full_id(id: &str) -> std::borrow::Cow<'_, str> {
    if id.contains(':') {
        id.into()
    } else {
        format!("minecraft:{id}").into()
    }
}

/// A number as Java makes an int of it: fractions go, and one that is too
/// big wraps round.
fn java_int(value: &Value) -> Option<i32> {
    let number = value.as_number()?;
    if let Some(int) = number.as_i64() {
        return Some(int as i32);
    }
    Some((number.as_f64()?.trunc() % 2f64.powi(32)) as i64 as i32)
}

impl FlatGenerator {
    /// Bedrock, two dirt, grass, in plains: vanilla's "Classic Flat".
    pub fn classic() -> Self {
        Self {
            sets: Some(
                ["minecraft:strongholds", "minecraft:villages"]
                    .map(Box::from)
                    .into(),
            ),
            ..Self::plain(
                "minecraft:plains",
                &[
                    (block::BEDROCK, 1),
                    (block::DIRT, 2),
                    (block::GRASS_BLOCK, 1),
                ],
                LIGHT_HEIGHT,
            )
        }
    }

    /// Layers and nothing else, in a dimension of this height.
    pub(super) fn plain(biome: &str, layers: &[(BlockState, u16)], height: Height) -> Self {
        Self {
            layers: layers.into(),
            biome: biomes().id_of(biome).expect("a known biome") as u16,
            features: false,
            lakes: false,
            sets: None,
            height,
        }
    }

    /// Reads `generator-settings`. As in vanilla nothing here is an error:
    /// without a list of layers the world is classic flat, a layer that
    /// makes no sense is left out and an unknown biome becomes plains.
    pub fn from_json(settings: &Map<String, Value>) -> Self {
        let Some(layers) = settings.get("layers").and_then(Value::as_array) else {
            if !settings.is_empty() {
                tracing::warn!("generator-settings has no list of layers, using classic flat");
            }
            return Self::classic();
        };
        let layers = layers
            .iter()
            .filter_map(|layer| {
                let read = Self::layer(layer);
                if read.is_none() {
                    tracing::warn!(%layer, "leaving out a flat layer that makes no sense");
                }
                read
            })
            .collect();
        let named = settings.get("biome").and_then(Value::as_str);
        let biome = named
            .and_then(|name| biomes().id_of(&full_id(name)))
            .unwrap_or_else(|| {
                tracing::warn!(biome = ?settings.get("biome"), "unknown biome, using plains");
                biomes()
                    .id_of("minecraft:plains")
                    .expect("vanilla has plains")
            });
        let on = |key: &str| settings.get(key) == Some(&Value::Bool(true));
        let set = |value: &Value| -> Option<Box<str>> {
            let id = full_id(value.as_str()?);
            glowberry_structures::is_set(&id).then(|| id.into())
        };
        let sets = match settings.get("structure_overrides") {
            Some(Value::Array(list)) => list.iter().map(set).collect(),
            Some(one) => set(one).map(|id| [id].into()),
            None => None,
        };
        Self {
            layers,
            biome: biome as u16,
            features: on("features"),
            lakes: on("lakes"),
            sets,
            height: LIGHT_HEIGHT,
        }
    }

    fn layer(layer: &Value) -> Option<(BlockState, u16)> {
        let block = BlockId::from_name(&full_id(layer.get("block")?.as_str()?))?;
        let height = java_int(layer.get("height")?)?;
        (0..=TALLEST)
            .contains(&height)
            .then(|| (block.default_state(), height as u16))
    }

    /// Reads the `settings` of a `minecraft:flat` generator in
    /// `world_gen_settings.dat`, for a dimension of this height.
    pub fn from_settings(settings: &Compound, height: Height) -> Result<Self, String> {
        let name = settings.str("biome").unwrap_or("minecraft:plains");
        let biome = biomes()
            .id_of(name)
            .ok_or_else(|| format!("unknown biome {name:?}"))? as u16;
        let layers = settings
            .list("layers")
            .unwrap_or_default()
            .iter()
            .map(|layer| {
                let layer = layer.as_compound().ok_or("a layer is not a compound")?;
                let name = layer.str("block").ok_or("a layer has no block")?;
                let block =
                    BlockId::from_name(name).ok_or_else(|| format!("unknown block {name:?}"))?;
                let height = layer.int("height").unwrap_or(1);
                if !(0..=TALLEST).contains(&height) {
                    return Err(format!("a layer of {name} can't be {height} blocks tall"));
                }
                Ok((block.default_state(), height as u16))
            })
            .collect::<Result<_, String>>()?;
        let set = |id: &str| -> Result<Box<str>, String> {
            glowberry_structures::is_set(id)
                .then(|| id.into())
                .ok_or_else(|| format!("unknown structure set {id:?}"))
        };
        let sets = match settings.get("structure_overrides") {
            None => None,
            Some(Tag::String(id)) => Some([set(id)?].into()),
            Some(_) => {
                let list = settings.list("structure_overrides");
                let ids = list
                    .ok_or("structure_overrides is not a list")?
                    .iter()
                    .map(|id| set(id.as_str().ok_or("a structure set is not an id")?))
                    .collect::<Result<_, _>>()?;
                Some(ids)
            }
        };
        Ok(Self {
            layers,
            biome,
            features: settings.bool("features").unwrap_or(false),
            lakes: settings.bool("lakes").unwrap_or(false),
            sets,
            height,
        })
    }

    /// The `minecraft:flat` generator compound vanilla writes for these
    /// layers.
    pub fn settings(&self) -> Compound {
        let layers: Vec<Tag> = self
            .layers
            .iter()
            .map(|&(state, height)| {
                Tag::compound(
                    Compound::new()
                        .with("block", state.block().name())
                        .with("height", i32::from(height)),
                )
            })
            .collect();
        let mut settings = Compound::new()
            .with("features", self.features)
            .with("biome", biomes().entries[usize::from(self.biome)])
            .with("layers", layers)
            .with("lakes", self.lakes);
        if let Some(sets) = &self.sets {
            // Vanilla saves a single set without a list around it.
            let tag = match &**sets {
                [id] => Tag::string(&**id),
                ids => Tag::list(ids.iter().map(|id| Tag::string(&**id)).collect::<Vec<_>>()),
            };
            settings.insert("structure_overrides", tag);
        }
        Compound::new()
            .with("settings", settings)
            .with("type", "minecraft:flat")
    }

    /// Every layer that isn't air, as the range of heights it covers above
    /// the bottom of the world.
    fn solid_layers(&self) -> impl Iterator<Item = (BlockState, std::ops::Range<i32>)> {
        let mut top = 0;
        self.layers.iter().filter_map(move |&(state, height)| {
            let bottom = top;
            top = i32::saturating_add(top, i32::from(height));
            (height > 0 && !state.data().is_air()).then_some((state, bottom..top))
        })
    }

    /// The layers to lay as a feature, block by block, by height above the
    /// bottom of the world.
    pub(super) fn plants(&self) -> impl Iterator<Item = (i32, BlockState)> {
        let depth = self.depth();
        self.solid_layers()
            .filter(|(state, _)| !state.data().is_motion_blocking())
            .flat_map(move |(state, layer)| {
                (layer.start..layer.end.min(depth)).map(move |height| (height, state))
            })
    }

    fn depth(&self) -> i32 {
        self.height.max_y() - self.height.min_y
    }

    /// One above the top layer, air included, where a player who finds no
    /// ground to stand on starts.
    pub fn spawn_height(&self) -> i32 {
        let total = self.layers.iter().fold(0, |total, &(_, height)| {
            i32::saturating_add(total, i32::from(height))
        });
        self.height.min_y + total.min(self.depth())
    }

    /// One above the highest block, or the highest that isn't fluid. A
    /// structure is told this even when it is above the top of the world.
    pub(super) fn base_height(&self, count_fluid: bool) -> i32 {
        let top = self
            .solid_layers()
            .filter(|(state, _)| count_fluid || fluid_of(*state).is_none())
            .last();
        self.height.min_y + top.map_or(0, |(_, layer)| layer.end)
    }

    /// The whole of a column, as structures ask about it.
    pub(super) fn column(&self) -> Box<[Estimate]> {
        let depth = self.depth();
        let mut column = vec![Estimate::Air; depth as usize];
        for (state, layer) in self.solid_layers() {
            let layer = layer.start.min(depth) as usize..layer.end.min(depth) as usize;
            column[layer].fill(fluid_of(state).unwrap_or(Estimate::Solid));
        }
        column.into_boxed_slice()
    }

    pub fn generate(&self) -> Chunk {
        let mut chunk = Chunk::empty_in(self.height);
        let mut blocks = vec![BlockState::AIR; self.depth() as usize];
        for (state, layer) in self.solid_layers() {
            if state.data().is_motion_blocking() {
                let depth = blocks.len() as i32;
                blocks[layer.start.min(depth) as usize..layer.end.min(depth) as usize].fill(state);
            }
        }
        for (index, layers) in blocks.as_chunks::<16>().0.iter().enumerate() {
            if layers.iter().all(|state| *state == layers[0]) {
                if layers[0] != BlockState::AIR {
                    chunk.sections[index] =
                        Section::new(Blocks::Uniform(layers[0]), Biomes::Uniform(0));
                }
                continue;
            }
            let bottom = self.height.min_y + index as i32 * 16;
            for (y, &state) in (bottom..).zip(layers) {
                for x in 0..16 {
                    for z in 0..16 {
                        chunk.set_block(x, y, z, state);
                    }
                }
            }
        }
        chunk.fill_biome(self.biome);
        chunk.prime_heightmaps([true; 4]);
        chunk
    }
}

fn fluid_of(state: BlockState) -> Option<Estimate> {
    if state.block() == block::WATER.block() {
        Some(Estimate::Water)
    } else if state.block() == block::LAVA.block() {
        Some(Estimate::Lava)
    } else {
        None
    }
}
