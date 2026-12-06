//! Developer tasks. Run with `cargo xtask <task>`.
//!
//! `datagen` downloads Mojang's server jar for the version Patina targets, runs
//! the vanilla data generator, and leaves the output in `data/generated`. The
//! `patina-data` build script turns that output into Rust. None of it is ever
//! committed: it is Mojang's data, covered by their EULA, not our MIT licence.

use std::{
    env, fs,
    io::Read,
    path::{Path, PathBuf},
    process::{Command, ExitCode},
};

use serde_json::Value;

/// The Minecraft release Patina targets. Bump this, rerun `cargo xtask datagen`
/// and fix whatever the generated code breaks.
const MC_VERSION: &str = "26.3";
const MANIFEST_URL: &str = "https://piston-meta.mojang.com/mc/game/version_manifest_v2.json";

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

fn main() -> ExitCode {
    let task = env::args().nth(1);
    let result = match task.as_deref() {
        Some("datagen") => datagen(),
        _ => {
            eprintln!("usage: cargo xtask datagen");
            return ExitCode::FAILURE;
        }
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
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

fn datagen() -> Result<()> {
    let data_dir = workspace_root().join("data");
    fs::create_dir_all(&data_dir)?;

    let jar = data_dir.join(format!("server-{MC_VERSION}.jar"));
    let (url, sha1) = server_jar_download()?;
    if !jar.exists() || file_sha1(&jar)? != sha1 {
        println!("downloading {MC_VERSION} server jar");
        let bytes = ureq::get(&url)
            .call()?
            .body_mut()
            .with_config()
            .limit(256 * 1024 * 1024)
            .read_to_vec()?;
        if sha1_smol::Sha1::from(&bytes).digest().to_string() != sha1 {
            return Err("server jar checksum mismatch".into());
        }
        fs::write(&jar, bytes)?;
    }

    let generated = data_dir.join("generated");
    if generated.exists() {
        fs::remove_dir_all(&generated)?;
    }
    println!("running the vanilla data generator");
    // The generator writes logs and caches into the working directory.
    let work_dir = data_dir.join("datagen-work");
    fs::create_dir_all(&work_dir)?;
    let status = Command::new("java")
        .current_dir(&work_dir)
        .arg("-DbundlerMainClass=net.minecraft.data.Main")
        .arg("-jar")
        .arg(&jar)
        .args(["--server", "--reports", "--output"])
        .arg(&generated)
        .status()?;
    if !status.success() {
        return Err(format!("data generator exited with {status}").into());
    }

    // version.json carries the protocol number and pack versions.
    let mut archive = zip::ZipArchive::new(fs::File::open(&jar)?)?;
    let mut version = String::new();
    archive
        .by_name("version.json")?
        .read_to_string(&mut version)?;
    fs::write(generated.join("version.json"), version)?;

    println!("done: {}", generated.display());
    Ok(())
}

/// Looks up the server jar's URL and SHA-1 in Mojang's version manifest.
fn server_jar_download() -> Result<(String, String)> {
    let manifest: Value = ureq::get(MANIFEST_URL).call()?.body_mut().read_json()?;
    let version_url = manifest["versions"]
        .as_array()
        .and_then(|versions| versions.iter().find(|v| v["id"] == MC_VERSION))
        .and_then(|v| v["url"].as_str())
        .ok_or_else(|| format!("{MC_VERSION} is not in the version manifest"))?;
    let version: Value = ureq::get(version_url).call()?.body_mut().read_json()?;
    let server = &version["downloads"]["server"];
    match (server["url"].as_str(), server["sha1"].as_str()) {
        (Some(url), Some(sha1)) => Ok((url.to_owned(), sha1.to_owned())),
        _ => Err("version metadata has no server download".into()),
    }
}

fn file_sha1(path: &Path) -> Result<String> {
    Ok(sha1_smol::Sha1::from(fs::read(path)?).digest().to_string())
}
