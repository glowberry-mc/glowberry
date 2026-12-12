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
//! away. It is a strict test client: see the rig section in AGENTS.md.

use std::{
    env, fs,
    io::{self, Read},
    path::{Path, PathBuf},
    process::{Command, ExitCode},
};

use serde_json::Value;

mod client;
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
    let task = env::args().nth(1);
    let result = match task.as_deref() {
        Some("datagen") => datagen(),
        Some("client") => client::run(env::args().skip(2).collect()),
        Some("ram") => ram::run(env::args().skip(2)),
        Some("worlddiff") => worlddiff::run(env::args().skip(2)),
        Some("worldgen-bench") => worldgen_bench::run(env::args().skip(2)),
        Some("pregen-bench") => worldgen_bench::run_pregen(env::args().skip(2)),
        Some("redstone-bench") => redstone_bench::run(env::args().skip(2)),
        _ => {
            eprintln!(
                "usage: cargo xtask datagen | client <address> [username] | ram [options] | worlddiff [options] | worldgen-bench [options] | pregen-bench [options] | redstone-bench [options]"
            );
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
    let jars = bundled_jars(&mut archive, &work_dir)?;
    extract_block_data(&jars, &work_dir, &generated)?;
    extract_resources(&jars[0], &generated)?;
    fs::write(generated.join("version.json"), version)?;
    fs::write(
        generated.join("glowberry/server_jar.json"),
        serde_json::to_vec(&serde_json::json!({ "url": url, "sha1": sha1, "size": size }))?,
    )?;

    println!("done: {}", generated.display());
    Ok(())
}

/// The jars the bundler extracted into `work_dir` when the data generator
/// ran: the server's own first, then its libraries.
fn bundled_jars(archive: &mut zip::ZipArchive<fs::File>, work_dir: &Path) -> Result<Vec<PathBuf>> {
    // The bundler records the exact jars it extracted, including nested library paths.
    let mut jars = Vec::new();
    for directory in ["versions", "libraries"] {
        let mut entries = String::new();
        archive
            .by_name(&format!("META-INF/{directory}.list"))?
            .read_to_string(&mut entries)?;
        for entry in entries.lines().filter(|line| !line.is_empty()) {
            let path = entry
                .split('\t')
                .nth(2)
                .ok_or_else(|| format!("invalid bundler {directory}.list entry: {entry}"))?;
            let path = work_dir.join(directory).join(path);
            if !path.is_file() {
                return Err(format!("bundler did not extract {}", path.display()).into());
            }
            jars.push(path);
        }
    }
    Ok(jars)
}

/// The structure templates features and structures place, by folder: fossils
/// and springs for `glowberry-features`, the rest for `glowberry-structures`. The data
/// generator doesn't export templates, so they come straight from the
/// server's jar, laid out as in a data pack.
const TEMPLATES: &str = "data/minecraft/structure/";
const TEMPLATE_FOLDERS: &[&str] = &[
    "abandoned_camp",
    "ancient_city",
    "bastion",
    "fossil",
    "igloo",
    "nether_fossils",
    "pillager_outpost",
    "ruined_portal",
    "shipwreck",
    "spring",
    "trail_ruins",
    "trial_chambers",
    "underwater_ruin",
    "village",
    "woodland_mansion",
];

fn extract_resources(server_jar: &Path, generated: &Path) -> Result<()> {
    println!("extracting the structure templates and server language file");
    let mut server = zip::ZipArchive::new(fs::File::open(server_jar)?)?;
    const LANGUAGE: &str = "assets/minecraft/lang/en_us.json";
    let language = generated.join(LANGUAGE);
    fs::create_dir_all(language.parent().unwrap())?;
    io::copy(
        &mut server.by_name(LANGUAGE)?,
        &mut fs::File::create(language)?,
    )?;

    let mut counts = [0; TEMPLATE_FOLDERS.len()];
    for index in 0..server.len() {
        let mut entry = server.by_index(index)?;
        let Some(path) = entry.enclosed_name() else {
            continue;
        };
        let Some(folder) = path.strip_prefix(TEMPLATES).ok().and_then(|inner| {
            TEMPLATE_FOLDERS
                .iter()
                .position(|folder| inner.starts_with(folder))
        }) else {
            continue;
        };
        if !entry.is_file() {
            continue;
        }
        let out = generated.join(path);
        fs::create_dir_all(out.parent().expect("a template is in a directory"))?;
        io::copy(&mut entry, &mut fs::File::create(out)?)?;
        counts[folder] += 1;
    }
    if let Some(missing) = counts.iter().position(|&count| count == 0) {
        let folder = TEMPLATE_FOLDERS[missing];
        return Err(format!(
            "no templates under {TEMPLATES}{folder} in {}",
            server_jar.display()
        )
        .into());
    }
    Ok(())
}

fn extract_block_data(jars: &[PathBuf], work_dir: &Path, generated: &Path) -> Result<()> {
    let mut jars = jars.to_vec();
    let classes = work_dir.join("glowberry-extractor");
    fs::create_dir_all(&classes)?;
    let source = workspace_root().join("xtask/extractor/Extract.java");
    println!("compiling the Glowberry data extractor");
    let status = Command::new("javac")
        .arg("-cp")
        .arg(env::join_paths(&jars)?)
        .arg("-d")
        .arg(&classes)
        .arg(source)
        .status()?;
    if !status.success() {
        return Err(format!("compiling the data extractor exited with {status}").into());
    }

    jars.insert(0, classes);
    println!("extracting vanilla block and item data");
    let status = Command::new("java")
        .current_dir(work_dir)
        .arg("-cp")
        .arg(env::join_paths(&jars)?)
        .arg("Extract")
        .arg(generated)
        .status()?;
    if !status.success() {
        return Err(format!("data extractor exited with {status}").into());
    }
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
