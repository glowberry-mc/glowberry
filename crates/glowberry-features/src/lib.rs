//! Carvers and features added after terrain in all three dimensions.
//!
//! Parity tests use vanilla's data and observations from `tools/feature-probe`.
//! Kinds of feature, placer, decorator or provider still to be implemented
//! parse as `Unsupported` and place nothing. Every feature has its own seed,
//! so the others still draw as vanilla's do.

mod bake;
pub mod block;
pub mod block_entity;
pub mod carver;
pub mod carving;
mod cave;
mod crevasse;
mod data;
pub mod decoration;
pub mod end;
pub mod feature;
mod fossil;
mod iceberg;
mod mushroom;
mod nether;
mod noise;
mod ocean;
mod ore;
mod placement;
mod predicate;
#[cfg(test)]
mod probe_test;
mod provider;
pub mod random;
pub mod sculk;
mod spike;
mod surface;
mod template;
mod tree;
mod trig;
mod underground;
pub mod value;

pub use bake::{IMAGE, templates as template_source};
pub use data::Worldgen;
pub use predicate::survives;
