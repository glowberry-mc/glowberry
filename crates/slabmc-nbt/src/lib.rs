//! Named Binary Tag (NBT) reader and writer for Minecraft Java Edition 26.3.
//!
//!
//! ## Limits
//!
//!
//! ## Modified UTF-8
//!

mod error;
mod io;
mod limits;
pub mod mutf8;
mod tag;

pub use error::Error;
pub use io::{
    read_disk, read_disk_compound, read_disk_compound_slice,
    read_disk_compound_slice_with_accounter, read_disk_compound_with_accounter, read_disk_gzip,
    read_disk_optional, read_disk_optional_slice, read_disk_optional_slice_with_accounter,
    read_disk_optional_with_accounter, read_disk_slice, read_disk_slice_with_accounter,
    read_disk_with_accounter, read_disk_zlib, read_file, read_gzip_file, read_network,
    read_network_optional, read_network_optional_slice, read_network_optional_slice_with_accounter,
    read_network_optional_with_accounter, read_network_slice, read_network_slice_with_accounter,
    read_network_with_accounter, read_zlib_file, to_disk_bytes, to_network_bytes, write_disk,
    write_disk_buf, write_disk_gzip, write_disk_zlib, write_file, write_gzip_file, write_network,
    write_network_buf, write_network_optional, write_network_optional_buf, write_zlib_file,
};
pub use limits::{Accounter, Limits};
pub use tag::{Compound, Tag, TagKind};
