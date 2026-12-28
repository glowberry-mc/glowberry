use std::{
    collections::{BTreeMap, BTreeSet},
    env,
    fmt::Write as _,
    fs,
    io::{self, Read},
    os::unix::{fs::DirBuilderExt, process::CommandExt},
    path::{Path, PathBuf},
    process::Command,
};

use semver::{Version, VersionReq};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

mod build_process;
mod data;

use glowberry_data::VERSION_NAME;
use glowberry_mod_api::{BreakHandler, Mod, Registrar, TagKey};

use crate::content::AcceptedEula;
use data::{copy, files};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

pub struct LinkedBuild {
    pub key: &'static str,
    pub stock: &'static str,
    pub inputs_digest: [u8; 32],
    pub content: &'static [u8],
    pub content_digest: [u8; 20],
}

#[derive(Default)]
pub(crate) struct Registrations {
    pub clients: Vec<glowberry_mod_api::ClientHandler>,
    pub after_break: Vec<Box<dyn BreakHandler>>,
    listeners: Vec<(
        glowberry_data::BlockId,
        u8,
        glowberry_mod_api::GameEventHandler,
    )>,
    vibrations: Vec<(u16, u8)>,
}

impl Registrar for Registrations {
    fn on_client(
        &mut self,
        handler: glowberry_mod_api::ClientHandler,
    ) -> glowberry_mod_api::ClientHandle {
        let slot = self.clients.len();
        self.clients.push(handler);
        glowberry_mod_api::ClientHandle(slot)
    }
    fn tag(&self, registry: &str, name: &str) -> Option<TagKey> {
        let (registry, index) = glowberry_data::TagKey::lookup(registry, name)?.indices();
        Some(TagKey(registry, index))
    }

    fn listen(
        &mut self,
        block: &str,
        radius: u8,
        handler: glowberry_mod_api::GameEventHandler,
    ) -> std::result::Result<(), String> {
        let id = glowberry_data::BlockId::from_name(block)
            .ok_or_else(|| format!("unknown block {block}"))?;
        if !(1..=16).contains(&radius) {
            return Err(format!("invalid listener radius {radius}"));
        }
        self.listeners.push((id, radius, handler));
        Ok(())
    }

    fn vibration(&mut self, event: &str, frequency: u8) -> std::result::Result<(), String> {
        let id = glowberry_data::StaticRegistry::get("minecraft:game_event")
            .unwrap()
            .id_of(event)
            .ok_or_else(|| format!("unknown game event {event}"))?;
        if !(1..=15).contains(&frequency) {
            return Err(format!("invalid vibration frequency {frequency}"));
        }
        self.vibrations.push((id as u16, frequency));
        Ok(())
    }

    fn after_block_break(&mut self, handler: Box<dyn BreakHandler>) {
        self.after_break.push(handler);
    }
}

impl Registrations {
    pub fn install_events(&mut self, rules: &mut crate::block::Rules) {
        use glowberry_mod_api::{BlockPos, BlockState, GameEvent};
        for (event, frequency) in self.vibrations.drain(..) {
            rules.register_vibration(event, frequency);
        }
        let events = glowberry_data::StaticRegistry::get("minecraft:game_event")
            .unwrap()
            .entries;
        for (block, radius, handler) in self.listeners.drain(..) {
            rules.register_listener(block, move |_, _, pos, state, event| {
                if event.in_range(pos, radius) {
                    handler(GameEvent {
                        listener: BlockPos::new(pos.x, pos.y, pos.z),
                        state: BlockState(state.0),
                        event: events[usize::from(event.id)],
                        source: event.source,
                        sneaking: event.sneaking,
                        affected: event.affected.map(|s| BlockState(s.0)),
                    });
                }
            });
        }
    }

    pub fn load(mods: &[&Mod]) -> Result<Self> {
        let mut out = Self::default();
        let expected = glowberry_data::COMPILED_MOD_IDS;
        let ids = mods.iter().map(|entry| entry.id);
        if !ids.clone().eq(expected.iter().copied()) {
            return Err(format!(
                "expected linked mods {expected:?}, found {:?}",
                ids.collect::<Vec<_>>()
            )
            .into());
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
    digest: [u8; 32],
    manifest_digest: [u8; 32],
}

const EXPECTED_KEY: &str = "GLOWBERRY_EXPECTED_MOD_KEY";
const STOCK: &str = "stock";

/// Returns false when the build command has finished. On a cache hit the
/// launcher replaces itself before it opens any content image.
pub fn select(eula: AcceptedEula, linked: Option<&LinkedBuild>, build: bool) -> Result<bool> {
    if build && env::args_os().nth(2).is_some() {
        return Err("usage: glowberry build".into());
    }
    let directory = Path::new(crate::packs::MODS_DIR);
    let expected = env::var_os(EXPECTED_KEY);
    check_handoff(linked, expected.as_deref())?;
    let mods = installed(directory)?;
    if build && mods.is_empty() {
        println!("No compiled mods in mods/");
        return Ok(false);
    }

    if let Some(linked) = linked {
        if build || mods.is_empty() {
            return exec(Path::new(linked.stock), STOCK, expected.as_deref());
        }
        let key = mod_key(linked.inputs_digest, &mods);
        if linked.key != key {
            return Err(format!(
                "compiled mod key mismatch: binary has {}, installed mods require {key}. Start the stock launcher.",
                linked.key
            ).into());
        }
        return Ok(true);
    }
    if mods.is_empty() {
        return Ok(true);
    }

    let stock = env::current_exe()?;
    let inputs = BuildInputs::get(&stock)?;
    let key = mod_key(inputs.digest, &mods);
    let cache = directory.join(".build");
    let binary = cache.join("bin").join(format!("glowberry-{key}"));
    if !binary.is_file() {
        if !build
            && env::var("GLOWBERRY_AUTO_BUILD")
                .is_ok_and(|value| value.eq_ignore_ascii_case("false"))
        {
            return Err("No cached server for this mod set. Run glowberry build.".into());
        }
        build_server(eula, &cache, &mods, &key, &stock, &inputs, &binary)?;
    }
    if build {
        println!("{}", binary.display());
        Ok(false)
    } else {
        exec(&binary, &key, expected.as_deref())
    }
}

fn check_handoff(linked: Option<&LinkedBuild>, expected: Option<&std::ffi::OsStr>) -> Result<()> {
    let running = linked.map_or(STOCK, |linked| linked.key);
    if let Some(expected) = expected
        && expected != running
    {
        return Err(format!(
            "compiled mod key mismatch: expected {}, found {running}",
            expected.to_string_lossy()
        )
        .into());
    }
    Ok(())
}

fn exec(binary: &Path, key: &str, expected: Option<&std::ffi::OsStr>) -> Result<bool> {
    if let Some(expected) = expected {
        return Err(format!(
            "compiled mod key mismatch after switching executables: expected {}, now need {key}",
            expected.to_string_lossy()
        )
        .into());
    }
    Err(format!(
        "starting {}: {}",
        binary.display(),
        Command::new(binary)
            .env(EXPECTED_KEY, key)
            .args(env::args_os().skip(1))
            .exec()
    )
    .into())
}

fn installed(directory: &Path) -> Result<Vec<Installed>> {
    let entries = match fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(format!("{}: {error}", directory.display()).into()),
    };
    let mut mods: BTreeMap<String, Installed> = BTreeMap::new();
    for entry in entries {
        let entry = entry?;
        let path = entry.path();
        if matches!(
            entry.file_name().to_str(),
            Some(".build" | "mods.lock" | "Cargo.lock")
        ) {
            continue;
        }
        let file = path.join("Cargo.toml");
        // A link to the crate itself is fine. Snapshotting still refuses links inside it.
        if !file.is_file() {
            continue;
        }
        let manifest =
            fs::read_to_string(&file).map_err(|error| format!("{}: {error}", file.display()))?;

        let manifest_digest = Sha256::digest(manifest.as_bytes()).into();
        let parsed: toml::Table =
            toml::from_str(&manifest).map_err(|error| format!("{}: {error}", file.display()))?;
        let Some(package) = parsed.get("package") else {
            continue;
        };
        let Some(metadata) = package
            .get("metadata")
            .and_then(|value| value.get("glowberry"))
        else {
            continue;
        };
        let field = |name| {
            package
                .get(name)
                .and_then(toml::Value::as_str)
                .ok_or_else(|| format!("{}: package.{name} must be a plain string", file.display()))
        };
        let name = field("name")?.to_owned();
        let version = Version::parse(field("version")?)
            .map_err(|error| format!("{}: invalid mod version: {error}", file.display()))?;
        let manifest: ModManifest = metadata
            .clone()
            .try_into()
            .map_err(|error| format!("{}: {error}", file.display()))?;
        let id = &manifest.id;
        if !valid_mod_id(id) {
            return Err(format!("{}: invalid mod id {id:?}", file.display()).into());
        }
        if let Some(previous) = mods.get(id) {
            return Err(format!(
                "{}: mod id {id:?} is already used by {}",
                file.display(),
                previous.path.display()
            )
            .into());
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
            .get("dependencies")
            .and_then(|deps| deps.get("glowberry-mod-api"))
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
        let digest = content_hash(&path, IGNORE)?;
        mods.insert(
            id.clone(),
            Installed {
                package: name,
                version,
                manifest,
                path,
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

fn content_hash(path: &Path, ignore: &[&str]) -> Result<[u8; 32]> {
    let mut hash = Sha256::new();
    for file in files(path, ignore)? {
        let name = file.as_os_str().as_encoded_bytes();
        hash.update(name.len().to_le_bytes());
        hash.update(name);
        hash_file(&mut hash, &path.join(file))?;
    }
    Ok(hash.finalize().into())
}

fn mod_key(inputs: [u8; 32], mods: &[Installed]) -> String {
    let mut hash = Sha256::new();
    hash.update(inputs);
    hash.update(env!("GLOWBERRY_BUILD_TARGET").as_bytes());
    hash.update(glowberry_mod_api::VERSION.as_bytes());
    for entry in mods {
        hash.update(entry.digest);
    }
    hex(&hash.finalize())
}

fn hex(bytes: &[u8]) -> String {
    let mut key = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        write!(key, "{byte:02x}").unwrap();
    }
    key
}

struct BuildInputs {
    source: BuildSource,
    generated: Option<(PathBuf, [u8; 32])>,
    source_digest: Option<[u8; 32]>,
    digest: [u8; 32],
}

impl BuildInputs {
    fn get(stock: &Path) -> Result<Self> {
        let source = BuildSource::get()?;
        let source_digest = source.path().map(checkout_hash).transpose()?;
        let generated = env::var_os("GLOWBERRY_DATA_DIR")
            .map(PathBuf::from)
            .or_else(|| {
                source
                    .path()
                    .map(|root| root.join("data/generated"))
                    .filter(|dir| dir.is_dir())
            })
            .map(|path| {
                Ok::<_, Box<dyn std::error::Error>>((
                    path.canonicalize()?,
                    content_hash(&path, &[])?,
                ))
            })
            .transpose()?;
        let mut hash = Sha256::new();
        hash_file(&mut hash, stock)?;
        for digest in [source_digest, generated.as_ref().map(|(_, digest)| *digest)] {
            hash.update([u8::from(digest.is_some())]);
            if let Some(digest) = digest {
                hash.update(digest);
            }
        }
        Ok(Self {
            source,
            generated,
            source_digest,
            digest: hash.finalize().into(),
        })
    }
}

const SOURCE_CONFIG: &[(&str, &[u8])] = &[
    (
        "rust-toolchain.toml",
        include_bytes!("../../../rust-toolchain.toml"),
    ),
    ("Cargo.lock", include_bytes!("../../../Cargo.lock")),
    (
        ".cargo/config.toml",
        include_bytes!("../../../.cargo/config.toml"),
    ),
];
const ROOT_MANIFEST: &str = include_str!("../../../Cargo.toml");

fn checkout_hash(path: &Path) -> Result<[u8; 32]> {
    let mut hash = Sha256::new();
    hash_file(&mut hash, &path.join("Cargo.toml"))?;
    for (name, _) in SOURCE_CONFIG {
        hash_file(&mut hash, &path.join(name))?;
    }
    hash.update(content_hash(&path.join("crates"), &[])?);
    Ok(hash.finalize().into())
}

fn build_server(
    eula: AcceptedEula,
    cache: &Path,
    mods: &[Installed],
    key: &str,
    stock: &Path,
    build_inputs: &BuildInputs,
    binary: &Path,
) -> Result<()> {
    let source = &build_inputs.source;
    let stock = stock
        .to_str()
        .ok_or("the stock server path must be UTF-8")?;
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(cache)?;
    let cache = cache.canonicalize()?;
    fs::create_dir_all(cache.join("bin"))?;
    let process = build_process::BuildProcess::new()?;
    let lock = fs::File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(cache.join("build.lock"))?;
    process.lock(&lock)?;
    // A killed process cannot run destructors. Only one build stages files at a time.
    for entry in fs::read_dir(&cache)? {
        let entry = entry?;
        if entry.file_name().as_encoded_bytes().starts_with(b"stage-")
            && entry.file_type()?.is_dir()
        {
            fs::remove_dir_all(entry.path())?;
        }
    }
    if binary.is_file() {
        return Ok(());
    }
    let staging = tempfile::Builder::new()
        .prefix("stage-")
        .tempdir_in(&cache)?;
    let stage = staging.path();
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
        let snapshot = stage.join("mods").join(id);
        for file in files(&entry.path, IGNORE)? {
            copy(&entry.path.join(&file), &snapshot.join(file))?;
        }
        if content_hash(&snapshot, IGNORE)? != entry.digest {
            return Err(format!("{id} changed while preparing the build").into());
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

    let merged = stage.join("data");
    data::vanilla(eula, &process, build_inputs.generated.as_ref(), &merged)?;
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
    let mut stock_manifest = ROOT_MANIFEST.parse::<toml::Table>()?;
    let profile = stock_manifest
        .remove("profile")
        .map(toml::Value::try_into)
        .transpose()?
        .unwrap_or_default();
    let manifest = toml::to_string(&Workspace {
        workspace: BTreeMap::new(),
        package: GeneratedPackage {
            name: &name,
            version: "0.0.0",
            edition: "2024",
        },
        dependencies,
        profile,
        patch: BTreeMap::from([("crates-io", api)]),
    })?;
    let workspace = stage.join("workspace");
    fs::create_dir(&workspace)?;
    fs::write(workspace.join("Cargo.toml"), manifest)?;
    source.configure(&workspace)?;
    fs::create_dir(workspace.join("src"))?;
    fs::write(workspace.join("src/mod-content.zip"), overlay)?;
    let inputs_digest = build_inputs.digest;
    fs::write(
        workspace.join("src/main.rs"),
        format!(
            "fn main() -> std::process::ExitCode {{
            glowberry_server::launch(&[{linked}], Some(glowberry_server::LinkedBuild {{
                key: {key:?},
                stock: {stock:?},
                inputs_digest: {inputs_digest:?},
                content: include_bytes!(\"mod-content.zip\"),
                content_digest: {content_digest:?},
            }}))
        }}\n"
        ),
    )?;

    let target = cache.join("target");
    let triple = env!("GLOWBERRY_BUILD_TARGET");
    let mut cargo = Command::new("cargo");
    cargo
        .current_dir(&workspace)
        .env("GLOWBERRY_DATA_DIR", merged)
        .env_remove("GLOWBERRY_BUILD_SOURCE_URL")
        .env_remove("GLOWBERRY_BUILD_SOURCE_REV")
        .args(["build", "--release", "--target", triple, "--target-dir"])
        .arg(&target);
    let status = process.run(&mut cargo)?;
    if !status.success() {
        return Err(format!("building the server for this mod set failed with {status}").into());
    }
    let artifact = target.join(triple).join("release").join(&name);
    if let Some(path) = source.path()
        && Some(checkout_hash(path)?) != build_inputs.source_digest
    {
        return Err(format!("{} changed while building the server", path.display()).into());
    }
    let ready = stage.join("server");
    fs::copy(artifact, &ready)?;
    fs::File::open(&ready)?.sync_all()?;
    process.check()?;
    fs::rename(ready, binary)?;
    fs::File::open(cache.join("bin"))?.sync_all()?;
    Ok(())
}

#[derive(Serialize)]
struct Workspace<'a> {
    workspace: BTreeMap<String, String>,
    package: GeneratedPackage<'a>,
    dependencies: BTreeMap<String, Dependency<'a>>,
    patch: BTreeMap<&'a str, BTreeMap<&'a str, DependencySource>>,
    profile: toml::Table,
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
        for (name, bytes) in SOURCE_CONFIG {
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

#[cfg(test)]
mod tests {
    use super::*;

    fn crate_dir(root: &Path, id: &str, version: &str, dependencies: &str) -> PathBuf {
        let path = root.join(id);
        fs::create_dir(&path).unwrap();
        fs::write(
            path.join("Cargo.toml"),
            format!(
                "[package]\nname = {id:?}\n{version}\n\
                 [package.metadata.glowberry]\nid = {id:?}\nminecraft = {VERSION_NAME:?}\nclient = \"vanilla\"\n\
                 [package.metadata.glowberry.depends]\n{dependencies}\n\
                 [dependencies]\nglowberry-mod-api = {:?}\n",
                glowberry_mod_api::VERSION,
            ),
        )
        .unwrap();
        path
    }

    #[test]
    fn rejects_a_cache_entry_for_a_different_mod_key() {
        let linked = LinkedBuild {
            key: "old-key",
            stock: "/stock/glowberry",
            inputs_digest: [0; 32],
            content: &[],
            content_digest: [0; 20],
        };
        let error = check_handoff(Some(&linked), Some("new-key".as_ref())).unwrap_err();
        assert_eq!(
            error.to_string(),
            "compiled mod key mismatch: expected new-key, found old-key"
        );
        // A stock binary accidentally placed in the cache must stop too.
        assert!(check_handoff(None, Some("new-key".as_ref())).is_err());
        assert!(check_handoff(Some(&linked), Some("old-key".as_ref())).is_ok());
    }

    #[test]
    fn discovers_linked_crates_and_checks_only_mod_versions() {
        let dir = tempfile::tempdir().unwrap();
        let mods = dir.path().join("mods");
        fs::create_dir(&mods).unwrap();
        let other = mods.join("other");
        fs::create_dir(&other).unwrap();
        fs::write(
            other.join("Cargo.toml"),
            "[package]\nname = 'other'\nversion.workspace = true\n",
        )
        .unwrap();
        assert!(installed(&mods).unwrap().is_empty());

        let crate_path = crate_dir(dir.path(), "timber", "version = '0.1.0'", "");
        std::os::unix::fs::symlink(&crate_path, mods.join("timber")).unwrap();
        assert_eq!(installed(&mods).unwrap()[0].manifest.id, "timber");

        let invalid = crate_dir(&mods, "invalid", "version.workspace = true", "");
        let error = installed(&mods).err().unwrap().to_string();
        assert!(error.contains(&invalid.join("Cargo.toml").display().to_string()));
        assert!(error.contains("package.version must be a plain string"));
    }

    #[test]
    fn puts_dependencies_first_and_rejects_cycles() {
        let dir = tempfile::tempdir().unwrap();
        crate_dir(dir.path(), "alpha", "version = '0.1.0'", "beta = '0.1'");
        let beta = crate_dir(dir.path(), "beta", "version = '0.1.0'", "");
        let ordered = installed(dir.path()).unwrap();
        assert_eq!(ordered[0].manifest.id, "beta");
        assert_eq!(ordered[1].manifest.id, "alpha");
        fs::remove_dir_all(beta).unwrap();
        crate_dir(dir.path(), "beta", "version = '0.1.0'", "alpha = '0.1'");
        let error = installed(dir.path()).err().unwrap().to_string();
        assert!(error.contains("cyclic mod dependencies among [\"alpha\", \"beta\"]"));
    }

    #[test]
    fn rejects_reserved_and_invalid_mod_ids() {
        for id in [
            "",
            ".",
            "..",
            "minecraft",
            "UpperCase",
            "other/mod",
            "ümlaut",
        ] {
            assert!(!valid_mod_id(id), "{id}");
        }
        assert!(valid_mod_id("mod_1.test-example"));
    }

    #[test]
    fn hashes_mod_contents_and_ignores_root_build_output() {
        let dir = tempfile::tempdir().unwrap();
        let path = crate_dir(dir.path(), "timber", "version = '0.1.0'", "");
        let source = path.join("lib.rs");
        fs::write(&source, "a").unwrap();
        let key = || mod_key([0; 32], &installed(dir.path()).unwrap());
        let original = key();
        for name in IGNORE {
            fs::create_dir(path.join(name)).unwrap();
            fs::write(path.join(name).join("file"), "ignored").unwrap();
        }
        assert_eq!(key(), original);
        fs::write(source, "b").unwrap();
        assert_ne!(key(), original);
    }

    #[test]
    fn hashes_distinct_uncommitted_checkout_edits() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::write(root.join("Cargo.toml"), ROOT_MANIFEST).unwrap();
        for (name, bytes) in SOURCE_CONFIG {
            let file = root.join(name);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, bytes).unwrap();
        }
        let crates = root.join("crates");
        fs::create_dir(&crates).unwrap();
        let source = crates.join("lib.rs");
        let original = checkout_hash(root).unwrap();
        fs::write(&source, "a").unwrap();
        let first_edit = checkout_hash(root).unwrap();
        assert_ne!(first_edit, original);
        fs::write(&source, "b").unwrap();
        assert_ne!(checkout_hash(root).unwrap(), first_edit);
        fs::remove_file(source).unwrap();
        assert_eq!(checkout_hash(root).unwrap(), original);
    }
}
