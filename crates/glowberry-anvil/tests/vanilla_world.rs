//! Every chunk of a world saved by vanilla 26.4 survives NBT to model to NBT.
//!
//! Vanilla worlds can't be committed, so this reads the world folder named by
//! `GLOWBERRY_VANILLA_WORLD` and is skipped without it. To make one, run the
//! vanilla server with a fixed seed, `forceload` an area, then stop it. Set
//! `region-file-compression=lz4` for a second run to cover vanilla's LZ4.

use std::{fs, path::PathBuf};

use glowberry_anvil::{ChunkData, EntityChunk, RegionFile, entities::overworld_folder};
use glowberry_nbt::{Limits, Tag};

fn world() -> Option<PathBuf> {
    let Some(world) = std::env::var_os("GLOWBERRY_VANILLA_WORLD") else {
        eprintln!("GLOWBERRY_VANILLA_WORLD is not set, skipping");
        return None;
    };
    Some(PathBuf::from(world))
}

#[test]
fn every_chunk_round_trips_losslessly() {
    let Some(world) = world() else { return };
    let dir = world.join("dimensions/minecraft/overworld/region");
    let mut chunks = 0;
    for entry in fs::read_dir(&dir).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_none_or(|e| e != "mca") {
            continue;
        }
        let name = path.file_stem().unwrap().to_str().unwrap().to_owned();
        let mut parts = name.split('.').skip(1).map(|n| n.parse::<i32>().unwrap());
        let (rx, rz) = (parts.next().unwrap(), parts.next().unwrap());
        let region = RegionFile::open(&path, false).unwrap().unwrap();
        for i in 0..1024 {
            let (x, z) = (rx * 32 + i % 32, rz * 32 + i / 32);
            let Some(bytes) = region.read(x, z).unwrap() else {
                continue;
            };
            let original =
                glowberry_nbt::read_disk_compound_slice(&mut &bytes[..], Limits::unlimited())
                    .unwrap();
            let chunk = ChunkData::from_nbt(original.clone())
                .unwrap_or_else(|e| panic!("chunk {x} {z}: {e}"));
            assert_eq!((chunk.x, chunk.z), (x, z));
            let rebuilt = chunk.clone().into_nbt();
            assert!(
                rebuilt == original,
                "chunk {x} {z} changed in the round trip"
            );

            // And through bytes, as the server saves it.
            let reread = ChunkData::from_bytes(&chunk.to_bytes().unwrap()).unwrap();
            assert!(Tag::compound(reread.into_nbt()) == Tag::compound(original));
            chunks += 1;
        }
    }
    assert!(chunks > 0, "no chunks in {}", dir.display());
    eprintln!("{chunks} chunks round tripped");
}

#[test]
fn every_entity_chunk_round_trips_losslessly() {
    let Some(world) = world() else { return };
    let dir = overworld_folder(&world);
    if !dir.exists() {
        eprintln!("no entity regions in {}, skipping", dir.display());
        return;
    }
    let mut chunks = 0;
    for entry in fs::read_dir(&dir).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_none_or(|e| e != "mca") {
            continue;
        }
        let name = path.file_stem().unwrap().to_str().unwrap();
        let mut parts = name.split('.').skip(1).map(|n| n.parse::<i32>().unwrap());
        let (rx, rz) = (parts.next().unwrap(), parts.next().unwrap());
        let region = RegionFile::open(&path, false).unwrap().unwrap();
        for i in 0..1024 {
            let (x, z) = (rx * 32 + i % 32, rz * 32 + i / 32);
            let Some(bytes) = region.read(x, z).unwrap() else {
                continue;
            };
            let original =
                glowberry_nbt::read_disk_compound_slice(&mut &bytes[..], Limits::unlimited())
                    .unwrap();
            let chunk = EntityChunk::from_bytes(&bytes).unwrap();
            assert_eq!(chunk.position, [x, z]);
            let rebuilt = chunk.to_bytes().unwrap();
            let again =
                glowberry_nbt::read_disk_compound_slice(&mut &rebuilt[..], Limits::unlimited())
                    .unwrap();
            assert_eq!(again, original, "entity chunk {x} {z}");
            chunks += 1;
        }
    }
    eprintln!("{chunks} entity chunks round tripped");
}
