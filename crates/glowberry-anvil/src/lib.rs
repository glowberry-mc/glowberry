//! Vanilla's Anvil world storage for Minecraft Java Edition 26.4.
//!
//! - [`region`]: `.mca` region files, their 4 KiB sectors and the external
//!   `.mcc` files that hold oversized chunks.
//! - [`Compression`]: every per-chunk compression scheme, including lz4-java's
//!   block framing.
//! - [`chunk`]: chunk NBT to and from a plain data model. Anything the model
//!   doesn't cover is kept as raw NBT and written back unchanged.
//! - [`entities`]: the parallel entity region files.
//! - [`level`]: the world's `level.dat`.
//! - [`gen_settings`]: `world_gen_settings.dat`, the seed and generators.
//! - [`player`]: each player's `players/data/<uuid>.dat`.
//!
//! The crate knows nothing about Glowberry's server types, so block states and
//! biomes stay as names here and the server maps them to ids.

pub mod chunk;
mod compression;
pub mod entities;
pub mod gamerules;
pub mod gen_settings;
pub mod level;
mod lz4;
pub mod player;
pub mod region;
pub mod world_state;

pub use chunk::{BlockStateEntry, ChunkData, Paletted, SectionData};
pub use compression::{Compression, Compressor, ReadScratch};
pub use entities::EntityChunk;
pub use gamerules::{GameRules, RuleDef, RuleKind, RuleValue, VANILLA_RULES};
pub use gen_settings::WorldGenSettings;
pub use level::{Difficulty, LevelData};
pub use player::{PlayerData, RespawnPoint};
pub use region::{RegionFile, RegionOptions, RegionStorage};
pub use world_state::{ClockState, WeatherData, WorldClocks};

/// Anything that stops a chunk or world file from being read or written.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Nbt(#[from] glowberry_nbt::Error),
    #[error("unknown chunk compression type {0}")]
    UnknownCompression(u8),
    /// The bytes are there but don't make sense: a damaged region file, a
    /// broken compressed stream, or chunk NBT that doesn't match the format.
    #[error("{0}")]
    Corrupt(String),
}

impl Error {
    fn corrupt(message: impl Into<String>) -> Self {
        Self::Corrupt(message.into())
    }
}

pub type Result<T, E = Error> = std::result::Result<T, E>;
