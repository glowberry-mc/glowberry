use std::{
    env,
    fs::{self, File},
    io,
    io::Write as _,
    path::Path,
    process::Command,
};

use flate2::{Compression, write::GzEncoder};
use zip::{ZipWriter, write::SimpleFileOptions};

fn main() {
    println!(
        "cargo:rustc-env=GLOWBERRY_BUILD_TARGET={}",
        env::var("TARGET").unwrap()
    );
    println!("cargo:rerun-if-env-changed=GLOWBERRY_BUILD_SOURCE_URL");
    println!("cargo:rerun-if-env-changed=GLOWBERRY_BUILD_SOURCE_REV");
    println!("cargo:rerun-if-env-changed=GLOWBERRY_DATA_DIR");
    let out = env::var_os("OUT_DIR").unwrap();
    let archive = Path::new(&out).join("mod-build-facts.zip.gz");
    let file = File::create(&archive).unwrap();
    let url = env::var("GLOWBERRY_BUILD_SOURCE_URL").ok();
    let revision = env::var("GLOWBERRY_BUILD_SOURCE_REV").ok();
    // A prebuilt benchmark can be run from a different checkout.
    if let Some(commit) = revision.clone().or_else(checkout_revision) {
        println!("cargo:rustc-env=GLOWBERRY_REVISION={commit}");
    }
    assert_eq!(
        url.is_some(),
        revision.is_some(),
        "release builds need a source URL and revision"
    );
    if url.is_some() {
        let dir = env::var_os("GLOWBERRY_DATA_DIR").expect("release builds need generated facts");
        let dir = Path::new(&dir);
        let mut zip = ZipWriter::new(io::Cursor::new(Vec::new()));
        for name in [
            "version.json",
            "reports/blocks.json",
            "reports/registries.json",
            "reports/packets.json",
            "reports/datapack.json",
            "reports/minecraft/components/item",
            "reports/biome_parameters/minecraft",
            "glowberry",
        ] {
            pack(&mut zip, dir, Path::new(name)).unwrap();
        }
        let mut encoder = GzEncoder::new(file, Compression::default());
        encoder
            .write_all(&zip.finish().unwrap().into_inner())
            .unwrap();
        encoder.finish().unwrap();
    }
}

fn pack(zip: &mut ZipWriter<io::Cursor<Vec<u8>>>, root: &Path, relative: &Path) -> io::Result<()> {
    let path = root.join(relative);
    println!("cargo:rerun-if-changed={}", path.display());
    if path.is_dir() {
        let mut entries = fs::read_dir(&path)?.collect::<Result<Vec<_>, _>>()?;
        entries.sort_unstable_by_key(|entry| entry.file_name());
        for entry in entries {
            pack(zip, root, &relative.join(entry.file_name()))?;
        }
    } else {
        zip.start_file(relative.to_str().unwrap(), SimpleFileOptions::default())?;
        io::copy(&mut File::open(path)?, zip)?;
    }
    Ok(())
}

fn checkout_revision() -> Option<String> {
    let git = |args: &[&str]| {
        let output = Command::new("git").args(args).output().ok()?;
        output
            .status
            .success()
            .then(|| String::from_utf8_lossy(&output.stdout).trim().to_owned())
    };
    // HEAD changes on checkout. A commit moves the branch it points to.
    let head = git(&["rev-parse", "--git-path", "HEAD"])?;
    println!("cargo:rerun-if-changed={head}");
    if let Some(branch) = git(&["symbolic-ref", "-q", "HEAD"]) {
        // A commit on a packed branch creates a new loose ref. Its
        // previously missing path cannot be watched, but the reflog moves too.
        for name in [branch.as_str(), "packed-refs", "logs/HEAD"] {
            let path = git(&["rev-parse", "--git-path", name])?;
            if Path::new(&path).is_file() {
                println!("cargo:rerun-if-changed={path}");
            }
        }
    }
    git(&["rev-parse", "--verify", "HEAD"])
}
