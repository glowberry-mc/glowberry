use std::io::{Read, Write};

use flate2::{
    Compress, Decompress, FlushCompress, FlushDecompress, Status,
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

/// Allocates deflate state on the first write and reuses it across chunk saves.
pub struct Compressor {
    scheme: Compression,
    zlib: Option<Compress>,
}

impl Compressor {
    pub fn new(scheme: Compression) -> Self {
        Self { scheme, zlib: None }
    }

    pub fn scheme(&self) -> Compression {
        self.scheme
    }

    pub fn compress(&mut self, data: &[u8]) -> Vec<u8> {
        if self.scheme != Compression::Deflate {
            return self.scheme.compress(data);
        }
        let zlib = self
            .zlib
            .get_or_insert_with(|| Compress::new(flate2::Compression::default(), true));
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

/// Reusable scratch buffers and zlib inflate state for chunk reads, so
/// reloading chunks does not interleave temporary sector and NBT buffers with
/// permanent chunk allocations.
#[derive(Default)]
pub struct ReadScratch {
    pub(crate) sectors: Vec<u8>,
    pub(crate) out: Vec<u8>,
    zlib: Option<Decompress>,
}

impl ReadScratch {
    pub fn new() -> Self {
        Self::default()
    }

    /// Drops retained scratch buffers and inflate state when the reader goes idle.
    pub fn clear(&mut self) {
        self.sectors = Vec::new();
        self.out = Vec::new();
        self.zlib = None;
    }

    /// The decompressed NBT bytes from the last successful read.
    pub fn bytes(&self) -> &[u8] {
        &self.out
    }

    /// Copies already decompressed bytes into the output buffer (for in-memory stores).
    pub fn set_bytes(&mut self, data: &[u8]) {
        self.out.clear();
        self.out.extend_from_slice(data);
    }

    /// Decompresses `data` into `self.out`, reusing existing capacity and zlib
    /// inflate state.
    pub fn decompress_into(&mut self, scheme: Compression, data: &[u8]) -> Result<()> {
        decompress_into_buf(scheme, data, &mut self.out, &mut self.zlib)
    }

    pub(crate) fn decompress_sectors(
        &mut self,
        scheme: Compression,
        range: std::ops::Range<usize>,
    ) -> Result<()> {
        decompress_into_buf(scheme, &self.sectors[range], &mut self.out, &mut self.zlib)
    }
}

fn decompress_into_buf(
    scheme: Compression,
    data: &[u8],
    out: &mut Vec<u8>,
    zlib_slot: &mut Option<Decompress>,
) -> Result<()> {
    out.clear();
    match scheme {
        Compression::Uncompressed => {
            out.extend_from_slice(data);
            Ok(())
        }
        Compression::Lz4 => lz4::decompress_into(data, out),
        Compression::Gzip => GzDecoder::new(data)
            .read_to_end(out)
            .map(|_| ())
            .map_err(|e| Error::corrupt(format!("{scheme:?} stream: {e}"))),
        Compression::Deflate => {
            let zlib = zlib_slot.get_or_insert_with(|| Decompress::new(true));
            zlib.reset(true);
            let mut consumed = 0usize;
            if out.capacity() < (data.len().saturating_mul(2)).max(4096) {
                out.reserve((data.len().saturating_mul(2)).max(4096));
            }
            loop {
                if out.len() == out.capacity() {
                    out.reserve(out.capacity().max(4096));
                }
                let before_in = zlib.total_in();
                let before_out = zlib.total_out();
                let status = zlib
                    .decompress_vec(&data[consumed..], out, FlushDecompress::None)
                    .map_err(|e| Error::corrupt(format!("{scheme:?} stream: {e}")))?;
                let advanced_in = (zlib.total_in() - before_in) as usize;
                let advanced_out = (zlib.total_out() - before_out) as usize;
                consumed += advanced_in;
                match status {
                    Status::StreamEnd => return Ok(()),
                    Status::Ok | Status::BufError => {
                        if advanced_in == 0 && advanced_out == 0 && consumed >= data.len() {
                            return Err(Error::corrupt(format!(
                                "{scheme:?} stream: unexpected EOF"
                            )));
                        }
                    }
                }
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

    #[test]
    fn read_scratch_reuses_buffers_across_all_schemes() {
        let small = b"hello world".repeat(16);
        let large: Vec<u8> = (0..100_000u32).map(|i| (i * 7 % 13) as u8).collect();
        let mut scratch = ReadScratch::new();
        for scheme in [
            Compression::Gzip,
            Compression::Deflate,
            Compression::Uncompressed,
            Compression::Lz4,
        ] {
            for input in [&b""[..], &small[..], &large[..]] {
                let packed = scheme.compress(input);
                scratch.decompress_into(scheme, &packed).unwrap();
                assert_eq!(scratch.bytes(), input, "{scheme:?}");
            }
        }
        // Reject corrupt and truncated deflate streams.
        assert!(
            scratch
                .decompress_into(Compression::Deflate, b"not zlib")
                .is_err()
        );
        let packed = Compression::Deflate.compress(&large);
        assert!(
            scratch
                .decompress_into(Compression::Deflate, &packed[..packed.len() / 2])
                .is_err()
        );
        scratch.clear();
        assert!(scratch.bytes().is_empty());
    }
}
