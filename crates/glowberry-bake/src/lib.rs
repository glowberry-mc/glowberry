//! Content images: Minecraft's data, baked at run time from the server jar
//! (or the data generator's output in a checkout) into flat files of `Pod`
//! records, checked at startup, then read into memory when first used and
//! kept for the life of the process.
//!
//! This crate knows nothing about Minecraft's content beyond the jar's
//! `data/<namespace>/` layout. Each content crate keeps its own baker in
//! `src/bake.rs`, beside the record layouts it writes, and reaches its image
//! through a [`Content`].
//!
//! - [`Writer`] lays records out and [`Image`] reads them back through
//!   [`Span`]s, checked against the image's bounds, so a damaged image can
//!   panic or read wrong data but never cause undefined behaviour.
//! - [`Source`] supplies files from a directory, a jar or memory. An image
//!   records its inputs so changes in a directory trigger a rebake.
//! - [`open_memory`] bakes from any source without a filesystem cache.
//! - [`build`] is for build scripts: it hashes the files that decide an
//!   image's layout into the crate's fingerprint.

pub mod build;
mod image;
mod source;
mod store;
mod writer;
pub mod zip;

pub use bytemuck::{Pod, Zeroable};
pub use image::{Image, RawSpan, Section, SectionData, Span, Str, View};
pub use source::{
    Capture, DirSource, JarSource, LayeredSource, MemorySource, Resource, Source, merge_tags,
    resource_path,
};
pub use store::{
    Bake, Content, Loose, Spec, bake_loose, build_key, check, check_pinned, fingerprint, fold,
    open_memory,
};
pub use writer::Writer;

/// Why content couldn't be read, baked or opened. The message is meant for
/// the person running the server.
#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct Error(String);

impl Error {
    pub fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }
}
