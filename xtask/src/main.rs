//! Developer tasks. Run with `cargo xtask <task>`.
//!
//! `datagen` downloads Mojang's server jar for the version Glowberry targets, runs
//! the vanilla data generator and the block and item extractor, copies the
//! structure templates and English language file out of the jar, and leaves it all in
//! `data/generated`. The `glowberry-data`, `glowberry-features` and
//! `glowberry-structures` build scripts turn that output into Rust. None of it is ever committed: it is Mojang's
//! data, covered by their EULA, not our MIT licence.
//!
//! `client <address> [username]` downloads the vanilla client into
//! `data/client` and launches it in offline mode, joining `address` straight
//! away. It is a strict test client: see Test clients in AGENTS.md.

use std::{
    env, fs,
    path::{Path, PathBuf},
    process::ExitCode,
};

use serde_json::Value;

mod bench;
mod client;
mod process;
mod ram;
mod redstone_bench;
mod worlddiff;
mod worldgen_bench;

/// The Minecraft release Glowberry targets. Bump this, rerun `cargo xtask datagen`
/// and fix whatever the generated code breaks.
const MC_VERSION: &str = "26.4";
const MANIFEST_URL: &str = "https://piston-meta.mojang.com/mc/game/version_manifest_v2.json";

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

fn main() -> ExitCode {
    // Use the server's TLS provider for both manifest and asset downloads.
    #[allow(deprecated)]
    rustls::crypto::ring::default_provider()
        .install_default()
        .expect("xtask sets the TLS provider once at startup");

    let task = env::args().nth(1);
    let result: Result<ExitCode> = match task.as_deref() {
        Some("datagen") => datagen().map(|()| ExitCode::SUCCESS),
        Some("client") => client::run(env::args().skip(2).collect()).map(|()| ExitCode::SUCCESS),
        Some("ram") => ram::run(env::args().skip(2)).map(|()| ExitCode::SUCCESS),
        Some("bench") => bench::run(env::args().skip(2)),
        Some("worlddiff") => worlddiff::run(env::args().skip(2)).map(|()| ExitCode::SUCCESS),
        Some("worldgen-bench") => {
            worldgen_bench::run(env::args().skip(2)).map(|()| ExitCode::SUCCESS)
        }
        Some("pregen-bench") => {
            worldgen_bench::run_pregen(env::args().skip(2)).map(|()| ExitCode::SUCCESS)
        }
        Some("redstone-bench") => {
            redstone_bench::run(env::args().skip(2)).map(|()| ExitCode::SUCCESS)
        }
        _ => {
            eprintln!(
                "usage: cargo xtask datagen | client <address> [username] | ram [options] | bench [options] | worlddiff [options] | worldgen-bench [options] | pregen-bench [options] | redstone-bench [options]"
            );
            return ExitCode::FAILURE;
        }
    };
    match result {
        Ok(code) => code,
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::FAILURE
        }
    }
}

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .to_path_buf()
}

fn generated_data_dir() -> Result<PathBuf> {
    let path = std::env::var_os("GLOWBERRY_DATA_DIR")
        .map_or_else(|| workspace_root().join("data/generated"), PathBuf::from);
    Ok(path.canonicalize().map_err(|e| {
        format!(
            "{}: {e}. Run cargo xtask datagen or set GLOWBERRY_DATA_DIR.",
            path.display()
        )
    })?)
}

fn datagen() -> Result<()> {
    let data_dir = workspace_root().join("data");
    fs::create_dir_all(&data_dir)?;

    let jar = data_dir.join(format!("server-{MC_VERSION}.jar"));
    let (url, sha1, size) = server_jar_download()?;
    if !jar.exists() || fs::metadata(&jar)?.len() != size || file_sha1(&jar)? != sha1 {
        println!("downloading {MC_VERSION} server jar");
        let bytes = ureq::get(&url)
            .call()?
            .body_mut()
            .with_config()
            .limit(256 * 1024 * 1024)
            .read_to_vec()?;
        if bytes.len() as u64 != size || sha1_smol::Sha1::from(&bytes).digest().to_string() != sha1
        {
            return Err("server jar size or checksum mismatch".into());
        }
        fs::write(&jar, bytes)?;
    }

    let generated = data_dir.join("generated");
    if generated.exists() {
        fs::remove_dir_all(&generated)?;
    }
    let pin = glowberry_datagen::Pin { url, sha1, size };
    glowberry_datagen::generate(&jar, &data_dir, pin, |command| Ok(command.status()?))?;
    println!("done: {}", generated.display());
    Ok(())
}

/// Fetches the metadata for `MC_VERSION` from Mojang's version manifest:
/// downloads, libraries, launch arguments and the asset index.
fn version_metadata() -> Result<Value> {
    let manifest: Value = ureq::get(MANIFEST_URL).call()?.body_mut().read_json()?;
    let version_url = manifest["versions"]
        .as_array()
        .and_then(|versions| versions.iter().find(|v| v["id"] == MC_VERSION))
        .and_then(|v| v["url"].as_str())
        .ok_or_else(|| format!("{MC_VERSION} is not in the version manifest"))?;
    Ok(ureq::get(version_url).call()?.body_mut().read_json()?)
}

/// Looks up the server jar's URL, SHA-1 and size in Mojang's version manifest.
fn server_jar_download() -> Result<(String, String, u64)> {
    let version = version_metadata()?;
    let server = &version["downloads"]["server"];
    match (
        server["url"].as_str(),
        server["sha1"].as_str(),
        server["size"].as_u64(),
    ) {
        (Some(url), Some(sha1), Some(size)) => Ok((url.to_owned(), sha1.to_owned(), size)),
        _ => Err("version metadata has no server download".into()),
    }
}

fn file_sha1(path: &Path) -> Result<String> {
    Ok(sha1_smol::Sha1::from(fs::read(path)?).digest().to_string())
}
