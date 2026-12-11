use std::{
    fs::File,
    io::{Cursor, Write},
    path::Path,
};

use flate2::{Compression, Crc, write::DeflateEncoder};
use glowberry_bake::zip::Archive;

use super::Server;

/// Writes a zip of `files`, deflating every second one, the way any zip
/// tool lays one out: local headers and data, then the directory.
pub fn write_zip(path: &Path, files: &[(&str, &str)]) {
    let mut out = Vec::new();
    let mut directory = Vec::new();
    for (index, (name, contents)) in files.iter().enumerate() {
        let (method, data) = if index % 2 == 0 {
            (0u16, contents.as_bytes().to_vec())
        } else {
            let mut encoder = DeflateEncoder::new(Vec::new(), Compression::default());
            encoder.write_all(contents.as_bytes()).unwrap();
            (8u16, encoder.finish().unwrap())
        };
        let offset = out.len() as u32;
        let mut crc = Crc::new();
        crc.update(contents.as_bytes());
        let mut header = Vec::new();
        header.extend(
            [20u16, 0, method, 0, 0]
                .into_iter()
                .flat_map(u16::to_le_bytes),
        );
        header.extend(
            [crc.sum(), data.len() as u32, contents.len() as u32]
                .into_iter()
                .flat_map(u32::to_le_bytes),
        );
        header.extend((name.len() as u16).to_le_bytes());
        header.extend(0u16.to_le_bytes());
        out.extend(b"PK\x03\x04");
        out.extend(&header);
        out.extend(name.as_bytes());
        out.extend(&data);
        directory.extend(b"PK\x01\x02");
        directory.extend(20u16.to_le_bytes());
        directory.extend(&header);
        directory.extend([0u8; 10]);
        directory.extend(offset.to_le_bytes());
        directory.extend(name.as_bytes());
    }
    let start = out.len() as u32;
    out.extend(&directory);
    out.extend(b"PK\x05\x06");
    out.extend([0u8; 4]);
    out.extend((files.len() as u16).to_le_bytes());
    out.extend((files.len() as u16).to_le_bytes());
    out.extend((directory.len() as u32).to_le_bytes());
    out.extend(start.to_le_bytes());
    out.extend(0u16.to_le_bytes());
    std::fs::write(path, out).unwrap();
}

/// Python's `zipfile` wrote this archive, so the reader is checked against
/// a zip it didn't lay out itself: `a.txt` stored and `b/c.txt` deflated.
const FOREIGN: &[u8] = include_bytes!("../fixture.zip");

#[test]
fn reads_stored_and_deflated_files() {
    let dir = std::env::temp_dir().join(format!("glowberry-zip-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let ours = dir.join("ours.zip");
    write_zip(
        &ours,
        &[("a.txt", "stored"), ("b/c.txt", "deflated deflated")],
    );
    let generated = std::fs::read(ours).unwrap();
    for bytes in [generated.as_slice(), FOREIGN] {
        let mut archive = Archive::open(Cursor::new(bytes)).unwrap();
        let names: Vec<_> = archive.names().filter(|n| !n.ends_with('/')).collect();
        assert_eq!(names, ["a.txt", "b/c.txt"]);
        assert_eq!(archive.read("a.txt", 64).unwrap().unwrap(), b"stored");
        assert_eq!(
            archive.read("b/c.txt", 64).unwrap().unwrap(),
            b"deflated deflated"
        );
        assert!(archive.read("missing", 64).unwrap().is_none());
        assert!(archive.read("b/c.txt", 4).is_err(), "over the size limit");
    }
    assert!(Archive::open(Cursor::new(b"plain text")).is_err());
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn rejects_duplicate_root_metadata() {
    let server = Server::new("zip-duplicate");
    let path = server.0.join("duplicate.zip");
    write_zip(
        &path,
        &[("pack.mcmeta", "first"), ("pack.mcmeta", "second")],
    );
    let error = Archive::open(File::open(&path).unwrap())
        .unwrap()
        .read("pack.mcmeta", 64)
        .unwrap_err();
    assert!(error.to_string().contains("duplicate"));
}

#[test]
fn rejects_bad_header_payload_size_and_crc() {
    let server = Server::new("zip-integrity");
    let path = server.0.join("integrity.zip");
    let original = include_bytes!("../fixture-descriptor.zip");
    let u32_at = |at| u32::from_le_bytes(original[at..at + 4].try_into().unwrap());
    let central = original
        .windows(4)
        .position(|sig| sig == b"PK\x01\x02")
        .unwrap();
    for (label, offset, value, message) in [
        (
            "truncated local header",
            central + 42,
            central as u32 - 1,
            "local header",
        ),
        (
            "payload overlaps directory",
            central + 20,
            central as u32,
            "payload",
        ),
        (
            "truncated deflate stream",
            central + 20,
            u32_at(central + 20) - 1,
            "deflate stream",
        ),
        (
            "false output length",
            central + 24,
            u32_at(central + 24) + 1,
            "size or CRC",
        ),
        (
            "false CRC",
            central + 16,
            u32_at(central + 16) ^ 1,
            "size or CRC",
        ),
    ] {
        let mut damaged = *original;
        damaged[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
        std::fs::write(&path, damaged).unwrap();
        let error = Archive::open(File::open(&path).unwrap())
            .unwrap()
            .read("pack.mcmeta", 256)
            .unwrap_err();
        assert!(error.to_string().contains(message), "{label}: {error}");
    }
}

#[test]
fn rejects_disagreement_between_local_and_central_headers() {
    let server = Server::new("zip-header-mismatch");
    let path = server.0.join("mismatch.zip");
    write_zip(&path, &[("pack.mcmeta", "metadata")]);
    let original = std::fs::read(&path).unwrap();
    for (offset, message) in [
        (8, "headers disagree"),
        (14, "sizes or CRC disagree"),
        (30, "file names disagree"),
    ] {
        let mut damaged = original.clone();
        damaged[offset] ^= 1;
        std::fs::write(&path, damaged).unwrap();
        let error = Archive::open(File::open(&path).unwrap())
            .unwrap()
            .read("pack.mcmeta", 64)
            .unwrap_err();
        assert!(error.to_string().contains(message), "{error}");
    }
}
