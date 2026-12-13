use std::io::{Read, Write};

use flate2::{
    Compress, FlushCompress, Status,
    read::{GzDecoder, ZlibDecoder},
    write::{GzEncoder, ZlibEncoder},
};

use crate::{Error, Result, lz4};

/// Anvil compression identifiers for region chunk NBT.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Compression {
    /// Read but never written by vanilla.
    Gzip,
    /// Zlib, vanilla's default.
    #[default]
    Deflate,
    Uncompressed,
    Lz4,
}

impl Compression {
    pub const fn id(self) -> u8 {
        match self {
            Self::Gzip => 1,
            Self::Deflate => 2,
            Self::Uncompressed => 3,
            Self::Lz4 => 4,
        }
    }

    /// Vanilla also reserves 127 for named custom schemes, which it can't read
    /// either.
    pub const fn from_id(id: u8) -> Option<Self> {
        match id {
            1 => Some(Self::Gzip),
            2 => Some(Self::Deflate),
            3 => Some(Self::Uncompressed),
            4 => Some(Self::Lz4),
            _ => None,
        }
    }

    /// The `region-file-compression` values `server.properties` accepts.
    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "deflate" => Some(Self::Deflate),
            "none" => Some(Self::Uncompressed),
            "lz4" => Some(Self::Lz4),
            _ => None,
        }
    }

    pub fn compress(self, data: &[u8]) -> Vec<u8> {
        // Java's streams use zlib's default level, as these do.
        let level = flate2::Compression::default();
        match self {
            Self::Gzip => {
                let mut encoder = GzEncoder::new(Vec::new(), level);
                encoder.write_all(data).expect("writing to a Vec");
                encoder.finish().expect("writing to a Vec")
            }
            Self::Deflate => {
                let mut encoder = ZlibEncoder::new(Vec::new(), level);
                encoder.write_all(data).expect("writing to a Vec");
                encoder.finish().expect("writing to a Vec")
            }
            Self::Uncompressed => data.to_vec(),
            Self::Lz4 => lz4::compress(data),
        }
    }

    pub fn decompress(self, data: &[u8]) -> Result<Vec<u8>> {
        let mut out = Vec::new();
        let read = match self {
            Self::Gzip => GzDecoder::new(data).read_to_end(&mut out),
            Self::Deflate => ZlibDecoder::new(data).read_to_end(&mut out),
            Self::Uncompressed => return Ok(data.to_vec()),
            Self::Lz4 => return lz4::decompress(data),
        };
        read.map_err(|e| Error::corrupt(format!("{self:?} stream: {e}")))?;
        Ok(out)
    }
}

/// Reusable chunk compressor that keeps its deflate state across consecutive
/// chunk saves instead of allocating a fresh ~256 KiB compressor per chunk.
pub struct Compressor {
    scheme: Compression,
    zlib: Option<Compress>,
}

impl Compressor {
    pub fn new(scheme: Compression) -> Self {
        let zlib = matches!(scheme, Compression::Deflate)
            .then(|| Compress::new(flate2::Compression::default(), true));
        Self { scheme, zlib }
    }

    pub fn scheme(&self) -> Compression {
        self.scheme
    }

    pub fn compress(&mut self, data: &[u8]) -> Vec<u8> {
        let Some(zlib) = &mut self.zlib else {
            return self.scheme.compress(data);
        };
        zlib.reset();
        let mut out = Vec::with_capacity((data.len() / 2).max(64));
        let mut consumed = 0;
        loop {
            if out.len() == out.capacity() {
                out.reserve(out.capacity().max(4096));
            }
            let before_in = zlib.total_in();
            let status = zlib
                .compress_vec(&data[consumed..], &mut out, FlushCompress::Finish)
                .expect("zlib deflate into Vec");
            consumed += (zlib.total_in() - before_in) as usize;
            match status {
                Status::StreamEnd => return out,
                Status::Ok | Status::BufError => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reusable_compressor_matches_one_shot() {
        let small = b"hello world".repeat(16);
        let large: Vec<u8> = (0..100_000u32).map(|i| (i * 7 % 13) as u8).collect();
        for scheme in [
            Compression::Gzip,
            Compression::Deflate,
            Compression::Uncompressed,
            Compression::Lz4,
        ] {
            let mut compressor = Compressor::new(scheme);
            for input in [&b""[..], &small[..], &large[..]] {
                let packed = compressor.compress(input);
                assert_eq!(packed, scheme.compress(input), "{scheme:?}");
                assert_eq!(scheme.decompress(&packed).unwrap(), input, "{scheme:?}");
            }
        }
    }

    #[test]
    fn every_scheme_round_trips() {
        let data: Vec<u8> = (0..100_000u32).map(|i| (i * 7 % 13) as u8).collect();
        for scheme in [
            Compression::Gzip,
            Compression::Deflate,
            Compression::Uncompressed,
            Compression::Lz4,
        ] {
            let packed = scheme.compress(&data);
            assert_eq!(scheme.decompress(&packed).unwrap(), data, "{scheme:?}");
            assert_eq!(Compression::from_id(scheme.id()), Some(scheme));
        }
    }

    #[test]
    fn stream_headers_match_java() {
        // GZIPOutputStream starts 1f 8b, DeflaterOutputStream 78 9c.
        assert_eq!(Compression::Gzip.compress(b"x")[..2], [0x1f, 0x8b]);
        assert_eq!(Compression::Deflate.compress(b"x")[..2], [0x78, 0x9c]);
        assert!(Compression::Deflate.decompress(b"not zlib").is_err());
    }
}
