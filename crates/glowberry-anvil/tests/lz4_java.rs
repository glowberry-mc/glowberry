//! Interop with lz4-java 1.10.1, the library vanilla 26.3 ships.
//!
//! `data/lz4-java.bin` is what vanilla's stream stack for region compression
//! type 4 (`BufferedOutputStream` over `LZ4BlockOutputStream`) wrote for
//! [`input`]: one 64 KiB block that compresses and a short random tail that
//! is stored raw.

use glowberry_anvil::Compression;

const JAVA: &[u8] = include_bytes!("data/lz4-java.bin");

/// The same bytes the Java harness generated.
fn input() -> Vec<u8> {
    let mut seed: u64 = 1;
    (0..66_000usize)
        .map(|i| {
            if i < 65_536 {
                ((i * 7) % 13 + i / 1000) as u8
            } else {
                seed = seed
                    .wrapping_mul(6_364_136_223_846_793_005)
                    .wrapping_add(1_442_695_040_888_963_407);
                (seed >> 56) as u8
            }
        })
        .collect()
}

#[test]
fn reads_what_lz4_java_wrote() {
    assert_eq!(Compression::Lz4.decompress(JAVA).unwrap(), input());
}

/// A block's header without its body length, and its body if stored raw.
fn blocks(mut stream: &[u8]) -> Vec<([u8; 17], Option<&[u8]>)> {
    let mut out = Vec::new();
    while !stream.is_empty() {
        let len = u32::from_le_bytes(stream[9..13].try_into().unwrap()) as usize;
        let mut header = [0; 17];
        header[..9].copy_from_slice(&stream[..9]);
        header[9..].copy_from_slice(&stream[13..21]);
        let raw = stream[8] & 0xF0 == 0x10;
        out.push((header, raw.then(|| &stream[21..21 + len])));
        stream = &stream[21 + len..];
    }
    out
}

/// Block for block the same framing, checksums and raw blocks. The LZ4
/// bodies themselves differ: lz4-java calls native liblz4, whose match
/// finder isn't lz4_flex's, and both decode to the same bytes.
#[test]
fn writes_lz4_java_framing() {
    let ours = Compression::Lz4.compress(&input());
    assert_eq!(blocks(&ours), blocks(JAVA));
}
