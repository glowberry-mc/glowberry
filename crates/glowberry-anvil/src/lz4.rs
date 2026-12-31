//! lz4-java's `LZ4BlockOutputStream` framing, which vanilla uses for region
//! compression type 4. It is not the standard LZ4 frame format.
//!
//! Each block is a 21 byte header followed by its body:
//!
//! | Bytes | Field |
//! | --- | --- |
//! | 8 | `LZ4Block` |
//! | 1 | method (`0x10` raw, `0x20` LZ4) ORed with the level, `log2(block size) - 10` |
//! | 4 | body length, little endian |
//! | 4 | decompressed length, little endian |
//! | 4 | XXH32 of the decompressed bytes with seed `0x9747b28c`, masked to 28 bits |
//!
//! Vanilla uses the default 64 KiB block size, so the level is 6. A block that
//! doesn't shrink is stored raw. The stream ends with an empty raw block.

use lz4_flex::block::{
    compress_into, decompress_into as block_decompress_into, get_maximum_output_size,
};
use xxhash_rust::xxh32::xxh32;

use crate::{Error, Result};

const MAGIC: &[u8; 8] = b"LZ4Block";
const HEADER_LEN: usize = MAGIC.len() + 13;
const METHOD_RAW: u8 = 0x10;
const METHOD_LZ4: u8 = 0x20;
const LEVEL_BASE: u32 = 10;
const BLOCK_SIZE: usize = 1 << 16;
const LEVEL: u8 = (BLOCK_SIZE.ilog2() - LEVEL_BASE) as u8;
const SEED: u32 = 0x9747_b28c;

fn checksum(data: &[u8]) -> u32 {
    xxh32(data, SEED) & 0x0FFF_FFFF
}

fn put_header(out: &mut Vec<u8>, method: u8, body_len: usize, len: usize, check: u32) {
    out.extend_from_slice(MAGIC);
    out.push(method | LEVEL);
    out.extend_from_slice(&(body_len as u32).to_le_bytes());
    out.extend_from_slice(&(len as u32).to_le_bytes());
    out.extend_from_slice(&check.to_le_bytes());
}

pub fn compress(input: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(input.len() / 2 + HEADER_LEN * 2);
    let mut scratch = vec![0; get_maximum_output_size(BLOCK_SIZE)];
    for block in input.chunks(BLOCK_SIZE) {
        let len = compress_into(block, &mut scratch).expect("scratch fits a whole block");
        let check = checksum(block);
        if len >= block.len() {
            put_header(&mut out, METHOD_RAW, block.len(), block.len(), check);
            out.extend_from_slice(block);
        } else {
            put_header(&mut out, METHOD_LZ4, len, block.len(), check);
            out.extend_from_slice(&scratch[..len]);
        }
    }
    put_header(&mut out, METHOD_RAW, 0, 0, 0);
    out
}

/// Decodes one stream, applying the same checks as lz4-java's
/// `LZ4BlockInputStream`, which stops at the first empty block.
pub fn decompress(input: &[u8]) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    decompress_into(input, &mut out)?;
    Ok(out)
}

/// Decodes one stream into `out`, clearing any previous contents first.
pub fn decompress_into(mut input: &[u8], out: &mut Vec<u8>) -> Result<()> {
    let corrupt = |what: &str| Error::corrupt(format!("LZ4 stream: {what}"));
    out.clear();
    loop {
        let Some((header, rest)) = input.split_first_chunk::<HEADER_LEN>() else {
            return Err(corrupt("ended without its end block"));
        };
        if !header.starts_with(MAGIC) {
            return Err(corrupt("bad block magic"));
        }
        let token = header[8];
        let method = token & 0xF0;
        let max_len = 1usize << (LEVEL_BASE + u32::from(token & 0x0F));
        let int_at = |at: usize| {
            u32::from_le_bytes(header[at..at + 4].try_into().expect("four bytes")) as usize
        };
        let (body_len, len, check) = (int_at(9), int_at(13), int_at(17) as u32);
        let valid = (method == METHOD_RAW || method == METHOD_LZ4)
            && len <= max_len
            && body_len <= i32::MAX as usize
            && (len == 0) == (body_len == 0)
            && (method != METHOD_RAW || len == body_len);
        if !valid {
            return Err(corrupt("bad block header"));
        }
        if len == 0 {
            if check != 0 {
                return Err(corrupt("end block has a checksum"));
            }
            return Ok(());
        }
        let Some((body, rest)) = rest.split_at_checked(body_len) else {
            return Err(corrupt("block is truncated"));
        };
        let start = out.len();
        if method == METHOD_RAW {
            out.extend_from_slice(body);
        } else {
            out.resize(start + len, 0);
            match block_decompress_into(body, &mut out[start..]) {
                Ok(written) if written == len => {}
                _ => return Err(corrupt("block doesn't decompress")),
            }
        }
        if checksum(&out[start..]) != check {
            return Err(corrupt("checksum mismatch"));
        }
        input = rest;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_input_is_only_the_end_block() {
        let mut expected = b"LZ4Block\x16".to_vec();
        expected.extend([0; 12]);
        assert_eq!(compress(&[]), expected);
        assert_eq!(decompress(&expected).unwrap(), b"");
    }

    #[test]
    fn blocks_split_at_64_kib_and_round_trip() {
        let input: Vec<u8> = (0..200_000u32).map(|i| (i % 251) as u8).collect();
        let stream = compress(&input);
        assert_eq!(decompress(&stream).unwrap(), input);
        // Four blocks and the end block.
        assert_eq!(stream.windows(8).filter(|w| w == MAGIC).count(), 5);
    }

    #[test]
    fn rejects_a_flipped_bit() {
        let mut stream = compress(b"the quick brown fox jumps over the lazy dog");
        stream[HEADER_LEN + 3] ^= 1;
        assert!(decompress(&stream).is_err());
    }
}
