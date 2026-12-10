//! Content images: Minecraft's data, baked at run time from the server jar
//! (or the data generator's output in a checkout) into flat files of `Pod`
//! records, then mapped read only for the life of the process.
//!
//! This crate knows nothing about Minecraft's content. Each content crate
//! keeps its own baker in `src/bake.rs`, beside the record layouts it writes,
//! and reaches its image through [`open`].
//!
//! - [`Writer`] lays records out and [`Image`] reads them back through
//!   [`Span`]s, checked against the image's bounds, so a damaged image can
//!   panic or read wrong data but never cause undefined behaviour.
//! - [`Source`] is where a baker reads files: a directory now, the jar later.
//! - [`build`] is for build scripts: it hashes the files that decide an
//!   image's layout into the crate's fingerprint.

pub mod build;
mod image;
mod source;
mod store;
mod writer;

pub use bytemuck::{Pod, Zeroable};
pub use image::{Image, RawSpan, Span, Str, View};
pub use source::{DirSource, Source};
pub use store::{Bake, Content, Spec, configure, fingerprint, fold, open};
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
