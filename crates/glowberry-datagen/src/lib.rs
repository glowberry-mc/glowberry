//! Build inputs shared by source builds and the compiled mod launcher.
//! Both callers verify the server jar before running it.

use std::{
    env, fs,
    io::{self, Read},
    path::{Path, PathBuf},
    process::{Command, ExitStatus},
};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

/// Changes to either half of the generator invalidate cached mod inputs.
pub const FINGERPRINT: &str = env!("GLOWBERRY_BAKE_FINGERPRINT");

pub struct Pin {
    pub url: String,
    pub sha1: String,
    pub size: u64,
}

/// Write a fresh `generated` tree. The caller supplies absolute paths and
/// runs the subprocesses so a cancelled mod build can stop Java as well.
pub fn generate(
    jar: &Path,
    data_dir: &Path,
    Pin { url, sha1, size }: Pin,
    mut run: impl FnMut(&mut Command) -> Result<ExitStatus>,
) -> Result<()> {
    let generated = data_dir.join("generated");
    println!("running the vanilla data generator");
    // The generator writes logs and caches into the working directory.
    let work_dir = data_dir.join("datagen-work");
    fs::create_dir_all(&work_dir)?;
    let status = run(Command::new("java")
        .current_dir(&work_dir)
        .arg("-DbundlerMainClass=net.minecraft.data.Main")
        .arg("-jar")
        .arg(jar)
        .args(["--server", "--reports", "--output"])
        .arg(&generated))?;
    if !status.success() {
        return Err(format!("data generator exited with {status}").into());
    }

    // version.json carries the protocol number and pack versions.
    let mut archive = zip::ZipArchive::new(fs::File::open(jar)?)?;
    let mut version = String::new();
    archive
        .by_name("version.json")?
        .read_to_string(&mut version)?;
    let jars = bundled_jars(&mut archive, &work_dir)?;
    extract_block_data(&jars, &work_dir, &generated, run)?;
    extract_resources(&jars[0], &generated)?;
    fs::write(generated.join("version.json"), version)?;
    fs::write(
        generated.join("glowberry/server_jar.json"),
        serde_json::to_vec(&serde_json::json!({ "url": url, "sha1": sha1, "size": size }))?,
    )?;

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

/// Every structure template, by folder, and the empty one beside them. The data
/// generator doesn't export templates, so they come straight from the
/// server's jar, laid out as in a data pack.
const TEMPLATES: &str = "data/minecraft/structure/";
const TEMPLATE_FOLDERS: &[&str] = &[
    "abandoned_camp",
    "ancient_city",
    "bastion",
    "desert_well",
    "empty.nbt",
    "end_city",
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

fn extract_block_data(
    jars: &[PathBuf],
    work_dir: &Path,
    generated: &Path,
    mut run: impl FnMut(&mut Command) -> Result<ExitStatus>,
) -> Result<()> {
    let mut jars = jars.to_vec();
    let classes = work_dir.join("glowberry-extractor");
    fs::create_dir_all(&classes)?;
    let source = work_dir.join("Extract.java");
    fs::write(&source, include_str!("../Extract.java"))?;
    let names = work_dir.join("CharacterNames.java");
    fs::write(&names, include_str!("../CharacterNames.java"))?;
    println!("compiling the Glowberry data extractor");
    let status = run(Command::new("javac")
        .arg("-cp")
        .arg(env::join_paths(&jars)?)
        .arg("-d")
        .arg(&classes)
        .arg(source)
        .arg(names))?;
    if !status.success() {
        return Err(format!("compiling the data extractor exited with {status}").into());
    }

    jars.insert(0, classes);
    println!("extracting vanilla block and item data");
    let status = run(Command::new("java")
        .current_dir(work_dir)
        .arg("-cp")
        .arg(env::join_paths(&jars)?)
        .arg("Extract")
        .arg(generated))?;
    if !status.success() {
        return Err(format!("data extractor exited with {status}").into());
    }
    Ok(())
}
