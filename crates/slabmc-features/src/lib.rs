//! Carvers and features: what vanilla adds to the overworld and the Nether
//! after terrain.
//!

pub mod block;
pub mod block_entity;
pub mod carver;
pub mod carving;
mod cave;
mod data;
pub mod decoration;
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
mod spike;
mod surface;
mod template;
mod tree;
mod trig;
mod underground;
pub mod value;

pub use predicate::{mushroom_survives, survives};
