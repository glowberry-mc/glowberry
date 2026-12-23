//! Chunk packets against vanilla's, from `tools/chunk-probe`: the probe
//! records the packets vanilla sends for an area as it generated it
//! (`fresh/`) and after a restart on the saved world (`saved/`). Glowberry
//! loads the same saved world and encodes the same chunks. Skipped unless
//! `GLOWBERRY_CHUNK_PACKETS` names the probe's directory.

use std::{fs, path::Path};

use bytes::BytesMut;
use glowberry_anvil::{Compression, RegionStorage};
use glowberry_light::Height;
use glowberry_protocol::Clientbound;

use super::{
    chunk::{ChunkPacket, ChunkPos},
    storage,
};

fn varint(buf: &mut &[u8]) -> u32 {
    let mut value = 0;
    for shift in (0..35).step_by(7) {
        let byte = buf[0];
        *buf = &buf[1..];
        value |= u32::from(byte & 0x7f) << shift;
        if byte & 0x80 == 0 {
            break;
        }
    }
    value
}

/// One paletted container: its bytes, and the 4,096 ids it holds.
pub(crate) fn container<'a>(buf: &mut &'a [u8]) -> (&'a [u8], Vec<u32>) {
    let start = *buf;
    let bits = buf[0];
    *buf = &buf[1..];
    if bits == 0 {
        let id = varint(buf);
        return (&start[..start.len() - buf.len()], vec![id; 4096]);
    }
    // Vanilla keeps a local palette up to 8 bits for blocks and biomes.
    let palette: Option<Vec<u32>> = (bits <= 8).then(|| {
        let len = varint(buf);
        (0..len).map(|_| varint(buf)).collect()
    });
    let per_word = 64 / usize::from(bits);
    let words: Vec<u64> = (0..4096usize.div_ceil(per_word))
        .map(|i| u64::from_be_bytes(buf[i * 8..i * 8 + 8].try_into().unwrap()))
        .collect();
    *buf = &buf[words.len() * 8..];
    let ids = (0..4096)
        .map(|i| {
            let shift = (i % per_word) * usize::from(bits);
            let raw = (words[i / per_word] >> shift) & ((1 << bits) - 1);
            palette.as_ref().map_or(raw as u32, |p| p[raw as usize])
        })
        .collect();
    (&start[..start.len() - buf.len()], ids)
}

/// Each section's block and biome containers from a packet body.
fn sections(mut body: &[u8]) -> Vec<[(&[u8], Vec<u32>); 2]> {
    let buf = &mut body;
    *buf = &buf[8..];
    for _ in 0..varint(buf) {
        varint(buf);
        let longs = varint(buf) as usize;
        *buf = &buf[longs * 8..];
    }
    let len = varint(buf) as usize;
    let mut data = &buf[..len];
    let mut sections = Vec::new();
    while !data.is_empty() {
        data = &data[4..];
        let blocks = container(&mut data);
        let biomes = container(&mut data);
        sections.push([blocks, biomes]);
    }
    sections
}

#[test]
fn biome_containers_match_vanilla_chunk_packets() {
    let Some(dir) = std::env::var_os("GLOWBERRY_CHUNK_PACKETS") else {
        eprintln!("GLOWBERRY_CHUNK_PACKETS unset: skipped");
        return;
    };
    let dir = Path::new(&dir);
    let regions = dir.join("world/dimensions/minecraft/overworld/region");
    let mut storage = RegionStorage::new(regions, Compression::default(), 4);
    for label in ["saved", "fresh"] {
        let (mut sections, mut mixed, mut same_bytes) = (0, 0, 0);
        for entry in fs::read_dir(dir.join(label)).unwrap() {
            let path = entry.unwrap().path();
            let name = path.file_stem().unwrap().to_str().unwrap().to_owned();
            let (x, z) = name.split_once('.').unwrap();
            let pos = ChunkPos {
                x: x.parse().unwrap(),
                z: z.parse().unwrap(),
            };
            let bytes = storage.read(pos.x, pos.z).unwrap().unwrap();
            let data = storage::read_data(&bytes).unwrap();
            let chunk = storage::load(data, Height::OVERWORLD).unwrap();
            let mut ours = BytesMut::new();
            ChunkPacket { pos, chunk: &chunk }.write(&mut ours);
            let theirs = fs::read(&path).unwrap();
            let (ours, theirs) = (self::sections(&ours), self::sections(&theirs));
            assert_eq!(ours.len(), theirs.len(), "{pos:?}");
            for (index, (ours, theirs)) in ours.iter().zip(&theirs).enumerate() {
                let ([_, (our_bytes, our_ids)], [_, (their_bytes, their_ids)]) = (ours, theirs);
                assert_eq!(our_ids, their_ids, "{label} {pos:?} section {index}");
                sections += 1;
                mixed += usize::from(their_bytes.len() > 2);
                same_bytes += usize::from(our_bytes == their_bytes);
                if label == "saved" {
                    assert_eq!(our_bytes, their_bytes, "{label} {pos:?} section {index}");
                }
            }
        }
        assert!(sections > 0, "no packets in {}", dir.join(label).display());
        eprintln!(
            "{label}: {sections} sections, {mixed} with mixed biomes, {same_bytes} byte for byte"
        );
    }
}
