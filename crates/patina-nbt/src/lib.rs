//! Named Binary Tag (NBT) reader and writer for Minecraft Java Edition 26.3.
//!
//! Supports both root encodings:
//! - **Disk** (`read_disk`, `write_disk` and compressed helpers): root type
//!   byte, modified UTF-8 root name, payload.
//! - **Network** (`read_network`, `write_network` and slice/`BufMut` helpers):
//!   root type byte, payload, with no root name (as since 1.20.2). A root type
//!   byte of `0` (`TAG_End`) denotes an absent optional tag.
//!
//! ## Limits
//!
//!
//! ## Modified UTF-8
//!
//! Strings use Java's modified UTF-8 (NUL as `C0 80`, supplementary characters
//! as surrogate pairs, `u16` byte length prefix). Encoding strings over 65,535
//! MUTF-8 bytes returns [`Error::StringTooLong`] rather than truncating. Lone
//! surrogates on read are rejected with [`Error::InvalidMutf8`].

mod error;
mod io;
mod limits;
pub mod mutf8;
mod tag;

pub use error::Error;
pub use io::{
    read_disk, read_disk_compound, read_disk_compound_slice, read_disk_gzip, read_disk_slice,
    read_disk_slice_with_accounter, read_disk_with_accounter, read_disk_zlib, read_file,
    read_gzip_file, read_network, read_network_optional, read_network_optional_slice,
    read_network_optional_slice_with_accounter, read_network_optional_with_accounter,
    read_network_slice, read_network_slice_with_accounter, read_network_with_accounter,
    read_zlib_file, to_disk_bytes, to_network_bytes, write_disk, write_disk_buf, write_disk_gzip,
    write_disk_zlib, write_file, write_gzip_file, write_network, write_network_buf,
    write_network_optional, write_network_optional_buf, write_zlib_file,
};
pub use limits::{Accounter, Limits};
pub use tag::{Compound, Tag, TagKind};
