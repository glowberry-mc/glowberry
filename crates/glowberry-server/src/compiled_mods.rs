use std::{
    collections::{BTreeMap, BTreeSet},
    env,
    fmt::Write as _,
    fs,
    io::{self, Read},
    os::unix::{fs::DirBuilderExt, process::CommandExt},
    path::{Component, Path, PathBuf},
    process::Command,
};

use semver::{Version, VersionReq};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

mod data;

use glowberry_data::VERSION_NAME;
use glowberry_mod_api::{BreakHandler, Mod, Registrar, TagKey};

use crate::content::AcceptedEula;
use data::{copy, files};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

pub struct LinkedBuild {
    pub key: &'static str,
    pub stock: &'static str,
    pub stock_digest: [u8; 32],
    pub content: &'static [u8],
    pub content_digest: [u8; 20],
}

#[derive(Default)]
pub(crate) struct Registrations(pub Vec<Box<dyn BreakHandler>>);

impl Registrar for Registrations {
    fn tag(&self, registry: &str, name: &str) -> Option<TagKey> {
        let (registry, index) = glowberry_data::TagKey::lookup(registry, name)?.indices();
        Some(TagKey(registry, index))
    }

    fn after_block_break(&mut self, handler: Box<dyn BreakHandler>) {
        self.0.push(handler);
    }
}

impl Registrations {
    pub fn load(mods: &[&Mod]) -> Result<Self> {
        let mut out = Self::default();
        let ids = mods.iter().map(|entry| entry.id);
        if !ids.eq(glowberry_data::COMPILED_MOD_IDS.iter().copied()) {
            return Err("linked mods do not match the compiled facts".into());
        }
        for entry in mods {
            (entry.register)(&mut out).map_err(|error| format!("{}: {error}", entry.id))?;
        }
        Ok(out)
    }
}

fn valid_mod_id(id: &str) -> bool {
    !matches!(id, "" | "." | ".." | "minecraft")
        && id.bytes().all(|c| {
            c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, b'_' | b'-' | b'.')
        })
}

#[derive(Deserialize)]
struct Manifest {
    package: Option<Package>,
    #[serde(default)]
    dependencies: BTreeMap<String, toml::Value>,
}

#[derive(Deserialize)]
struct Package {
    name: String,
    version: String,
    #[serde(default)]
    metadata: Metadata,
}

#[derive(Default, Deserialize)]
struct Metadata {
    glowberry: Option<ModManifest>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ModManifest {
    id: String,
    minecraft: String,
    client: String,
    #[serde(default)]
    depends: BTreeMap<String, String>,
}

struct Installed {
    package: String,
    version: Version,
    manifest: ModManifest,
    path: PathBuf,
    archive: bool,
    digest: [u8; 32],
    manifest_digest: [u8; 32],
}

/// Returns false when the build command has finished. On a cache hit the
/// launcher replaces itself before it opens any content image.
pub fn select(eula: AcceptedEula, linked: Option<&LinkedBuild>, build: bool) -> Result<bool> {
    if build && env::args_os().nth(2).is_some() {
        return Err("usage: glowberry build".into());
    }
    let directory = Path::new(crate::packs::MODS_DIR);
    let mods = installed(directory)?;
    if mods.is_empty() {
        if build {
            println!("No compiled mods in mods/");
            return Ok(false);
        }
        return match linked {
            Some(linked) => exec(Path::new(linked.stock)),
            None => Ok(true),
        };
    }

    let stock = match linked {
        Some(linked) => PathBuf::from(linked.stock),
        None => env::current_exe()?,
    };
    let stock_digest = match linked {
        Some(linked) => linked.stock_digest,
        None => {
            let mut hash = Sha256::new();
            hash_file(&mut hash, &stock)?;
            hash.finalize().into()
        }
    };
    let mut hash = Sha256::new();
    hash.update(stock_digest);
    let target = env!("GLOWBERRY_BUILD_TARGET");
    hash.update(target.as_bytes());
    hash.update(glowberry_mod_api::VERSION.as_bytes());
    for entry in &mods {
        hash.update(entry.digest);
    }
    let mut key = String::with_capacity(64);
    for byte in hash.finalize() {
        write!(key, "{byte:02x}").unwrap();
    }
    if let Some(linked) = linked {
        if !build && linked.key == key {
            return Ok(true);
        }
        return exec(&stock);
    }

    let cache = directory.join(".build");
    let binary = cache.join("bin").join(format!("glowberry-{key}"));
    if !binary.is_file() {
        if !build
            && env::var("GLOWBERRY_AUTO_BUILD")
                .is_ok_and(|value| value.eq_ignore_ascii_case("false"))
        {
            return Err("No cached server for this mod set. Run glowberry build.".into());
        }
        build_server(eula, &cache, &mods, &key, &stock, stock_digest, &binary)?;
    }
    if build {
        println!("{}", binary.display());
        Ok(false)
    } else {
        exec(&binary)
    }
}

fn exec(binary: &Path) -> Result<bool> {
    Err(format!(
        "starting {}: {}",
        binary.display(),
        Command::new(binary).args(env::args_os().skip(1)).exec()
    )
    .into())
}

fn installed(directory: &Path) -> Result<Vec<Installed>> {
    let entries = match fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(format!("{}: {error}", directory.display()).into()),
    };
    let mut mods = BTreeMap::new();
    for entry in entries {
        let entry = entry?;
        let path = entry.path();
        let kind = entry.file_type()?;
        let archive = kind.is_file() && path.extension().is_some_and(|ext| ext == "pmod");
        if matches!(
            entry.file_name().to_str(),
            Some(".build" | "mods.lock" | "Cargo.lock")
        ) {
            continue;
        }
        let manifest = if archive {
            archive_manifest(&path)?
        } else if kind.is_dir() && path.join("Cargo.toml").is_file() {
            fs::read_to_string(path.join("Cargo.toml"))?
        } else if path.extension().is_some_and(|ext| ext == "jar") {
            return Err(format!(
                "{} is a Java mod and needs a Glowberry port",
                path.display()
            )
            .into());
        } else {
            continue;
        };

        let manifest_digest = Sha256::digest(manifest.as_bytes()).into();
        let parsed: Manifest = toml::from_str(&manifest)
            .map_err(|error| format!("{}/Cargo.toml: {error}", path.display()))?;
        let Some(Package {
            name,
            version,
            metadata: Metadata {
                glowberry: Some(manifest),
            },
        }) = parsed.package
        else {
            continue;
        };
        let id = &manifest.id;
        if !valid_mod_id(id) || mods.contains_key(id) {
            return Err(format!("{}: invalid or duplicate mod id {id:?}", path.display()).into());
        }
        if manifest.minecraft != VERSION_NAME {
            return Err(format!(
                "{id} targets Minecraft {}, this server targets {VERSION_NAME}",
                manifest.minecraft
            )
            .into());
        }
        if manifest.client != "vanilla" {
            return Err(format!(
                "{id} requires client tier {}, only vanilla clients are supported",
                manifest.client
            )
            .into());
        }
        let requirement = parsed
            .dependencies
            .get("glowberry-mod-api")
            .and_then(|dep| {
                dep.as_str().or_else(|| {
                    let table = dep.as_table()?;
                    if ["path", "git", "registry", "package", "workspace"]
                        .iter()
                        .any(|name| table.contains_key(*name))
                    {
                        return None;
                    }
                    table.get("version")?.as_str()
                })
            });
        let requirement = requirement
            .ok_or_else(|| format!("{id} needs a versioned glowberry-mod-api dependency"))?;
        let api = glowberry_mod_api::VERSION;
        if !VersionReq::parse(requirement)
            .map_err(|error| format!("{id}: invalid mod API requirement: {error}"))?
            .matches(&Version::parse(api)?)
        {
            return Err(format!("{id} needs mod API {requirement}, this server has {api}").into());
        }
        let version = Version::parse(&version)
            .map_err(|error| format!("{id}: invalid mod version: {error}"))?;
        let digest = content_hash(&path, archive)?;
        mods.insert(
            id.clone(),
            Installed {
                package: name,
                version,
                manifest,
                path,
                archive,
                digest,
                manifest_digest,
            },
        );
    }

    for (id, entry) in &mods {
        for (dependency, requirement) in &entry.manifest.depends {
            let target = mods
                .get(dependency)
                .ok_or_else(|| format!("{id} needs missing mod {dependency}"))?;
            if !VersionReq::parse(requirement)
                .map_err(|error| {
                    format!("{id}: invalid version requirement for {dependency}: {error}")
                })?
                .matches(&target.version)
            {
                return Err(format!(
                    "{id} needs {dependency} {requirement}, found {}",
                    target.version
                )
                .into());
            }
        }
    }
    let mut done = BTreeSet::new();
    let mut ordered = Vec::with_capacity(mods.len());
    while !mods.is_empty() {
        let id = mods
            .iter()
            .find(|(_, entry)| entry.manifest.depends.keys().all(|dep| done.contains(dep)))
            .map(|(id, _)| id.clone())
            .ok_or_else(|| format!("cyclic mod dependencies among {:?}", mods.keys()))?;
        ordered.push(mods.remove(&id).unwrap());
        done.insert(id);
    }
    Ok(ordered)
}

fn hash_file(hash: &mut Sha256, file: &Path) -> Result<()> {
    let mut input = fs::File::open(file).map_err(|error| format!("{}: {error}", file.display()))?;
    hash.update(input.metadata()?.len().to_le_bytes());
    let mut buffer = [0; 32 * 1024];
    loop {
        let count = input.read(&mut buffer)?;
        if count == 0 {
            return Ok(());
        }
        hash.update(&buffer[..count]);
    }
}

const IGNORE: &[&str] = &[".git", "target"];

fn content_hash(path: &Path, archive: bool) -> Result<[u8; 32]> {
    let mut hash = Sha256::new();
    if archive {
        hash_file(&mut hash, path)?;
    } else {
        for file in files(path, IGNORE)? {
            let name = file.as_os_str().as_encoded_bytes();
            hash.update(name.len().to_le_bytes());
            hash.update(name);
            hash_file(&mut hash, &path.join(file))?;
        }
    }
    Ok(hash.finalize().into())
}

/// Cargo packages have a single enclosing directory and only regular files.
fn archive_files(
    path: &Path,
    mut visit: impl FnMut(&Path, &mut dyn Read) -> Result<()>,
) -> Result<()> {
    let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(fs::File::open(path)?));
    let mut root = None;
    for entry in archive.entries()? {
        let mut entry = entry?;
        let file = entry.path()?.into_owned();
        let mut components = file.components();
        let Some(Component::Normal(first)) = components.next() else {
            return Err(format!("{} contains an invalid path", path.display()).into());
        };
        let expected = root.get_or_insert_with(|| first.to_owned());
        if expected != first
            || components
                .clone()
                .any(|part| !matches!(part, Component::Normal(_)))
        {
            return Err(format!(
                "{} contains an invalid path {}",
                path.display(),
                file.display()
            )
            .into());
        }
        let kind = entry.header().entry_type();
        if kind.is_dir() {
            continue;
        }
        let relative = components.as_path();
        if !kind.is_file() || relative.as_os_str().is_empty() {
            return Err(format!(
                "{} contains a non-regular file {}",
                path.display(),
                file.display()
            )
            .into());
        }
        visit(relative, &mut entry)?;
    }
    Ok(())
}

fn archive_manifest(path: &Path) -> Result<String> {
    let mut manifest = None;
    archive_files(path, |file, bytes| {
        if file == Path::new("Cargo.toml") {
            if manifest.is_some() {
                return Err(format!("{} contains multiple manifests", path.display()).into());
            }
            let mut text = String::new();
            bytes.read_to_string(&mut text)?;
            manifest = Some(text);
        }
        Ok(())
    })?;
    manifest.ok_or_else(|| format!("{} has no Cargo.toml", path.display()).into())
}

struct Staging(PathBuf);

impl Drop for Staging {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn build_server(
    eula: AcceptedEula,
    cache: &Path,
    mods: &[Installed],
    key: &str,
    stock: &Path,
    stock_digest: [u8; 32],
    binary: &Path,
) -> Result<()> {
    let source = BuildSource::get()?;
    let stock = stock
        .to_str()
        .ok_or("the stock server path must be UTF-8")?;
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(cache)?;
    let cache = cache.canonicalize()?;
    fs::create_dir_all(cache.join("bin"))?;
    let lock = fs::File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(cache.join("bin").join(format!("{key}.lock")))?;
    lock.lock()?;
    if binary.is_file() {
        return Ok(());
    }
    let staging = Staging(cache.join(format!("stage-{}", uuid::Uuid::new_v4())));
    fs::create_dir(&staging.0)?;
    let mut dependencies = BTreeMap::new();
    let mut inputs = Vec::new();
    let mut linked = String::new();
    for (index, entry) in mods.iter().enumerate() {
        let id = &entry.manifest.id;
        println!(
            "Building with {id} {} from {}",
            entry.version,
            entry.path.display()
        );
        let snapshot = staging.0.join("mods").join(id);
        if entry.archive {
            let archive = staging.0.join(format!("{index}.pmod"));
            copy(&entry.path, &archive)?;
            if content_hash(&archive, true)? != entry.digest {
                return Err(format!("{id} changed while preparing the build").into());
            }
            archive_files(&archive, |file, bytes| {
                let output = snapshot.join(file);
                fs::create_dir_all(output.parent().expect("file has a parent"))?;
                io::copy(bytes, &mut fs::File::create_new(output)?)?;
                Ok(())
            })?;
        } else {
            for file in files(&entry.path, IGNORE)? {
                copy(&entry.path.join(&file), &snapshot.join(file))?;
            }
            if content_hash(&snapshot, false)? != entry.digest {
                return Err(format!("{id} changed while preparing the build").into());
            }
        }
        let manifest_digest: [u8; 32] =
            Sha256::digest(fs::read(snapshot.join("Cargo.toml"))?).into();
        if manifest_digest != entry.manifest_digest {
            return Err(format!("{id} changed while reading its manifest").into());
        }
        inputs.push((id.as_str(), snapshot.join("data")));
        let alias = format!("linked_mod_{index}");
        dependencies.insert(
            alias.clone(),
            Dependency {
                source: DependencySource::Path { path: snapshot },
                package: &entry.package,
                default_features: true,
            },
        );
        write!(linked, "&{alias}::MOD, ")?;
    }

    let merged = staging.0.join("data");
    data::vanilla(eula, source.path(), &merged)?;
    let overlay = data::merge(&merged, &inputs)?;
    let content_digest: [u8; 20] = Sha256::digest(&overlay)[..20].try_into().unwrap();

    let name = format!("glowberry-{key}");
    dependencies.insert(
        "glowberry_server".into(),
        Dependency {
            source: source.dependency("glowberry-server"),
            package: "glowberry-server",
            default_features: cfg!(feature = "plugins"),
        },
    );
    let api = BTreeMap::from([("glowberry-mod-api", source.dependency("glowberry-mod-api"))]);
    let manifest = toml::to_string(&Workspace {
        workspace: BTreeMap::new(),
        package: GeneratedPackage {
            name: &name,
            version: "0.0.0",
            edition: "2024",
        },
        dependencies,
        patch: BTreeMap::from([("crates-io", api)]),
    })?;
    let workspace = staging.0.join("workspace");
    fs::create_dir(&workspace)?;
    fs::write(workspace.join("Cargo.toml"), manifest)?;
    source.configure(&workspace)?;
    fs::create_dir(workspace.join("src"))?;
    fs::write(workspace.join("src/mod-content.zip"), overlay)?;
    fs::write(
        workspace.join("src/main.rs"),
        format!(
            "fn main() -> std::process::ExitCode {{
            glowberry_server::launch(&[{linked}], Some(glowberry_server::LinkedBuild {{
                key: {key:?},
                stock: {stock:?},
                stock_digest: {stock_digest:?},
                content: include_bytes!(\"mod-content.zip\"),
                content_digest: {content_digest:?},
            }}))
        }}\n"
        ),
    )?;

    let target = cache.join("target");
    let triple = env!("GLOWBERRY_BUILD_TARGET");
    let status = Command::new("cargo")
        .current_dir(&workspace)
        .env("GLOWBERRY_DATA_DIR", merged)
        .env_remove("GLOWBERRY_BUILD_SOURCE_URL")
        .env_remove("GLOWBERRY_BUILD_SOURCE_REV")
        .args(["build", "--release", "--target", triple, "--target-dir"])
        .arg(&target)
        .status()
        .map_err(|error| format!("building this mod set needs Cargo on PATH: {error}"))?;
    if !status.success() {
        return Err(format!("building the server for this mod set failed with {status}").into());
    }
    let artifact = target.join(triple).join("release").join(&name);
    let ready = staging.0.join("server");
    fs::copy(artifact, &ready)?;
    fs::rename(ready, binary)?;
    Ok(())
}

#[derive(Serialize)]
struct Workspace<'a> {
    workspace: BTreeMap<String, String>,
    package: GeneratedPackage<'a>,
    dependencies: BTreeMap<String, Dependency<'a>>,
    patch: BTreeMap<&'a str, BTreeMap<&'a str, DependencySource>>,
}

#[derive(Serialize)]
struct GeneratedPackage<'a> {
    name: &'a str,
    version: &'a str,
    edition: &'a str,
}

#[derive(Serialize)]
struct Dependency<'a> {
    #[serde(flatten)]
    source: DependencySource,
    package: &'a str,
    #[serde(rename = "default-features")]
    default_features: bool,
}

#[derive(Serialize)]
#[serde(untagged)]
enum DependencySource {
    Path {
        path: PathBuf,
    },
    Git {
        git: &'static str,
        rev: &'static str,
    },
}

enum BuildSource {
    Path(PathBuf),
    Git {
        url: &'static str,
        revision: &'static str,
    },
}

impl BuildSource {
    fn get() -> Result<Self> {
        if let Some(path) = env::var_os("GLOWBERRY_SOURCE") {
            let path = fs::canonicalize(path)?;
            if !path.join("crates/glowberry-server/Cargo.toml").is_file() {
                return Err(format!("{} is not a Glowberry checkout", path.display()).into());
            }
            return Ok(Self::Path(path));
        }
        match (
            option_env!("GLOWBERRY_BUILD_SOURCE_URL"),
            option_env!("GLOWBERRY_BUILD_SOURCE_REV"),
        ) {
            (Some(url), Some(revision)) => Ok(Self::Git { url, revision }),
            _ => Err(
                "Set GLOWBERRY_SOURCE to the Glowberry checkout used to build this server.".into(),
            ),
        }
    }

    fn path(&self) -> Option<&Path> {
        match self {
            Self::Path(path) => Some(path),
            Self::Git { .. } => None,
        }
    }

    fn configure(&self, workspace: &Path) -> Result<()> {
        for (name, bytes) in [
            (
                "rust-toolchain.toml",
                include_bytes!("../../../rust-toolchain.toml").as_slice(),
            ),
            (
                "Cargo.lock",
                include_bytes!("../../../Cargo.lock").as_slice(),
            ),
            (
                ".cargo/config.toml",
                include_bytes!("../../../.cargo/config.toml").as_slice(),
            ),
        ] {
            let out = workspace.join(name);
            match self.path() {
                Some(source) => copy(&source.join(name), &out)?,
                None => {
                    fs::create_dir_all(out.parent().unwrap())?;
                    fs::write(out, bytes)?;
                }
            }
        }
        Ok(())
    }

    fn dependency(&self, name: &str) -> DependencySource {
        match self {
            Self::Path(path) => DependencySource::Path {
                path: path.join("crates").join(name),
            },
            Self::Git { url, revision } => DependencySource::Git {
                git: url,
                rev: revision,
            },
        }
    }
}
