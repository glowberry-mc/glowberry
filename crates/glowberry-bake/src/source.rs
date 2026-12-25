//! Where bakers read Minecraft's files from.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    fs, io,
    io::{Read, Seek, Write as _},
    path::{Path, PathBuf},
    sync::Mutex,
};

use flate2::{Compression, read::DeflateDecoder, write::DeflateEncoder};
use serde_json::Value;
use xxhash_rust::xxh3::{Xxh3, xxh3_128};

use crate::{Error, zip::Archive};

/// A tree of files laid out as in the server jar, so paths start with
/// `data/<namespace>/`.
pub trait Source: Send + Sync {
    /// Identity for image keys. It can name an immutable source by its
    /// contents, or a mutable source by its location. Mutable sources are
    /// checked against the recorded inputs when an image opens.
    fn id(&self) -> [u8; 20];

    /// For messages.
    fn describe(&self) -> String;

    fn read(&self, path: &str) -> io::Result<Vec<u8>>;

    /// Every file under `dir`, relative to it with `/` separators, sorted.
    fn list(&self, dir: &str) -> io::Result<Vec<String>>;

    /// The namespaces under `data/`, sorted.
    fn namespaces(&self) -> io::Result<Vec<String>>;

    fn json(&self, path: &str) -> Result<Value, Error> {
        let bytes = self
            .read(path)
            .map_err(|e| Error::new(format!("{path} in {}: {e}", self.describe())))?;
        // Through `str`, as the generators parse their JSON, so the server
        // carries one copy of the parser.
        let text = std::str::from_utf8(&bytes)
            .map_err(|e| Error::new(format!("{path} in {}: {e}", self.describe())))?;
        serde_json::from_str(text)
            .map_err(|e| Error::new(format!("{path} in {}: {e}", self.describe())))
    }

    /// Every JSON file of one kind (`recipe`, `worldgen/noise`) in every
    /// namespace, sorted by id. Folders below the kind's are part of the
    /// id, as in vanilla. Bakers only ask for kinds vanilla always has, so
    /// a tree without `data/minecraft/<kind>` is partial and fails here,
    /// not as a missing entry later.
    fn resources(&self, kind: &str) -> Result<Vec<Resource>, Error> {
        self.resources_with_suffix(kind, ".json")
    }

    /// Like `resources`, for resource files with a different suffix.
    fn resources_with_suffix(&self, kind: &str, suffix: &str) -> Result<Vec<Resource>, Error> {
        let out = self.any_resources(kind, suffix)?;
        if !out.iter().any(|file| file.id.starts_with("minecraft:")) {
            return Err(Error::new(format!(
                "{} is missing the required folder data/minecraft/{kind}",
                self.describe()
            )));
        }
        Ok(out)
    }

    /// Like `resources_with_suffix`, for a kind vanilla may have none of.
    fn any_resources(&self, kind: &str, suffix: &str) -> Result<Vec<Resource>, Error> {
        let failed = |what: &str, e: io::Error| {
            Error::new(format!("listing {what} in {}: {e}", self.describe()))
        };
        let mut out = Vec::new();
        for namespace in self.namespaces().map_err(|e| failed("data", e))? {
            let dir = format!("data/{namespace}/{kind}");
            let files = match self.list(&dir) {
                Ok(files) => files,
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                Err(e) => return Err(failed(&dir, e)),
            };
            out.extend(files.iter().filter_map(|file| {
                let name = file.strip_suffix(suffix)?;
                Some(Resource {
                    id: format!("{namespace}:{name}"),
                    path: format!("{dir}/{file}"),
                })
            }));
        }
        out.sort_unstable_by(|a, b| a.id.cmp(&b.id));
        Ok(out)
    }
}

/// A snapshot of files keyed by jar path, such as `data/minecraft/recipe/stick.json`.
pub struct MemorySource {
    files: BTreeMap<String, Vec<u8>>,
    id: [u8; 20],
}

impl MemorySource {
    /// Ignores directory entries from archives, whose paths end in `/`.
    pub fn new(files: impl IntoIterator<Item = (String, Vec<u8>)>) -> Self {
        let files: BTreeMap<_, _> = files
            .into_iter()
            .filter(|(path, _)| !path.ends_with('/'))
            .collect();
        // Hash in path order so insertion order cannot change the image key.
        let mut hash = Xxh3::new();
        for (path, bytes) in &files {
            feed(&mut hash, path, Ok(bytes));
        }
        let mut id = [0; 20];
        id[..16].copy_from_slice(&hash.digest128().to_le_bytes());
        id[16..].copy_from_slice(b"mem\0");
        Self { files, id }
    }

    /// The files as one deflated block, for [`MemorySource::unpack`].
    pub fn pack(&self) -> Vec<u8> {
        let mut out = DeflateEncoder::new(Vec::new(), Compression::best());
        for (path, bytes) in &self.files {
            for len in [path.len(), bytes.len()] {
                let len = u32::try_from(len).expect("a resource is under 4 GiB");
                out.write_all(&len.to_le_bytes()).expect("writing to a Vec");
            }
            out.write_all(path.as_bytes()).expect("writing to a Vec");
            out.write_all(bytes).expect("writing to a Vec");
        }
        out.finish().expect("writing to a Vec")
    }

    pub fn unpack(packed: &[u8]) -> io::Result<Self> {
        let mut bytes = Vec::new();
        DeflateDecoder::new(packed).read_to_end(&mut bytes)?;
        let mut rest = &bytes[..];
        let mut take = |len: usize| {
            let (taken, after) = rest
                .split_at_checked(len)
                .ok_or(io::ErrorKind::UnexpectedEof)?;
            rest = after;
            Ok::<_, io::Error>(taken)
        };
        let mut files = Vec::new();
        while let Ok(path_len) = take(4) {
            let path_len = u32::from_le_bytes(path_len.try_into().unwrap()) as usize;
            let len = u32::from_le_bytes(take(4)?.try_into().unwrap()) as usize;
            let path = String::from_utf8(take(path_len)?.to_vec())
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
            files.push((path, take(len)?.to_vec()));
        }
        Ok(Self::new(files))
    }

    pub fn into_files(self) -> BTreeMap<String, Vec<u8>> {
        self.files
    }

    fn under<'a>(&'a self, prefix: &'a str) -> impl Iterator<Item = &'a str> {
        self.files
            .range(prefix.to_owned()..)
            .map_while(move |(path, _)| path.strip_prefix(prefix))
    }
}

/// Passes reads through and keeps a copy of each file read, so what a baker
/// was given can be stored beside what it made of it.
pub struct Capture<'a> {
    source: &'a dyn Source,
    files: Mutex<BTreeMap<String, Vec<u8>>>,
}

impl<'a> Capture<'a> {
    pub fn new(source: &'a dyn Source) -> Self {
        Self {
            source,
            files: Mutex::default(),
        }
    }

    pub fn finish(self) -> MemorySource {
        MemorySource::new(self.files.into_inner().unwrap())
    }
}

impl Source for Capture<'_> {
    fn id(&self) -> [u8; 20] {
        self.source.id()
    }

    fn describe(&self) -> String {
        self.source.describe()
    }

    fn read(&self, path: &str) -> io::Result<Vec<u8>> {
        let bytes = self.source.read(path)?;
        let mut files = self.files.lock().unwrap();
        files.insert(path.to_owned(), bytes.clone());
        Ok(bytes)
    }

    fn list(&self, dir: &str) -> io::Result<Vec<String>> {
        self.source.list(dir)
    }

    fn namespaces(&self) -> io::Result<Vec<String>> {
        self.source.namespaces()
    }
}

impl Source for MemorySource {
    fn id(&self) -> [u8; 20] {
        self.id
    }

    fn describe(&self) -> String {
        "in-memory resources".into()
    }

    fn read(&self, path: &str) -> io::Result<Vec<u8>> {
        self.files
            .get(path)
            .cloned()
            .ok_or(io::ErrorKind::NotFound.into())
    }

    fn list(&self, dir: &str) -> io::Result<Vec<String>> {
        let paths: Vec<_> = self.under(&format!("{dir}/")).map(str::to_owned).collect();
        if paths.is_empty() {
            return Err(io::ErrorKind::NotFound.into());
        }
        Ok(paths)
    }

    fn namespaces(&self) -> io::Result<Vec<String>> {
        Ok(namespaces(self.under("data/")))
    }
}

fn namespaces<'a>(paths: impl Iterator<Item = &'a str>) -> Vec<String> {
    let names: BTreeSet<_> = paths
        .filter_map(|path| path.split_once('/').map(|(namespace, _)| namespace))
        .collect();
    names.into_iter().map(str::to_owned).collect()
}

/// The inner server jar. The caller supplies the verified outer jar's
/// digest, which covers every file the baker can read here.
pub struct JarSource<R> {
    archive: Mutex<Archive<R>>,
    description: String,
    id: [u8; 20],
}

impl<R: Read + Seek> JarSource<R> {
    /// The jar digest identifies the input bytes. Tag their identity as a
    /// jar source so other source kinds can use the same key space.
    pub fn identity(digest: [u8; 20]) -> [u8; 20] {
        let mut id = [0; 20];
        id[..16].copy_from_slice(&xxh3_128(&digest).to_le_bytes());
        id[16..].copy_from_slice(b"jar\0");
        id
    }

    pub fn new(reader: R, description: String, digest: [u8; 20]) -> io::Result<Self> {
        Ok(Self {
            archive: Mutex::new(Archive::open(reader)?),
            description,
            id: Self::identity(digest),
        })
    }
}

impl<R: Read + Seek + Send> Source for JarSource<R> {
    fn id(&self) -> [u8; 20] {
        self.id
    }

    fn describe(&self) -> String {
        self.description.clone()
    }

    fn read(&self, path: &str) -> io::Result<Vec<u8>> {
        self.archive
            .lock()
            .unwrap()
            .read(path, 32 << 20)?
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no such entry in the jar"))
    }

    fn list(&self, dir: &str) -> io::Result<Vec<String>> {
        let prefix = format!("{dir}/");
        let archive = self.archive.lock().unwrap();
        let mut paths = archive.under(&prefix).peekable();
        if paths.peek().is_none() {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "no such directory in the jar",
            ));
        }
        Ok(paths
            .filter(|path| !path.is_empty() && !path.ends_with('/'))
            .map(str::to_owned)
            .collect())
    }

    fn namespaces(&self) -> io::Result<Vec<String>> {
        let archive = self.archive.lock().unwrap();
        Ok(namespaces(archive.under("data/")))
    }
}

/// One file found by [`Source::resources`].
#[derive(Debug, PartialEq, Eq)]
pub struct Resource {
    /// `namespace:path`.
    pub id: String,
    /// Where the source keeps it.
    pub path: String,
}

/// Where the source keeps the resource `id` of `kind`. An id without a
/// namespace is vanilla's, as Minecraft reads it.
pub fn resource_path(kind: &str, id: &str) -> String {
    let (namespace, path) = id.split_once(':').unwrap_or(("minecraft", id));
    format!("data/{namespace}/{kind}/{path}.json")
}

/// The data generator's output directory, as `cargo xtask datagen` leaves
/// it in `data/generated`. A developer's source.
pub struct DirSource {
    root: PathBuf,
    id: [u8; 20],
}

impl DirSource {
    /// The directory's identity is where it is. Its files can change in
    /// place, which the record each image keeps of its reads catches.
    pub fn new(root: &Path) -> Result<Self, Error> {
        let missing = || {
            Error::new(format!(
                "no vanilla data at {}. Run `cargo xtask datagen` first.",
                root.display()
            ))
        };
        if !root.join("version.json").is_file() {
            return Err(missing());
        }
        let canonical = fs::canonicalize(root).map_err(|_| missing())?;
        let mut id = [0; 20];
        id[..16].copy_from_slice(&xxh3_128(canonical.as_os_str().as_encoded_bytes()).to_le_bytes());
        Ok(Self {
            root: root.to_owned(),
            id,
        })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }
}

impl Source for DirSource {
    fn id(&self) -> [u8; 20] {
        self.id
    }

    fn describe(&self) -> String {
        self.root.display().to_string()
    }

    fn read(&self, path: &str) -> io::Result<Vec<u8>> {
        fs::read(self.root.join(path))
    }

    fn list(&self, dir: &str) -> io::Result<Vec<String>> {
        fn walk(dir: &Path, prefix: &str, out: &mut Vec<String>) -> io::Result<()> {
            for entry in fs::read_dir(dir)? {
                let entry = entry?;
                let name = entry.file_name();
                let name = name
                    .to_str()
                    .ok_or_else(|| io::Error::other("a file name isn't UTF-8"))?;
                if is_dir(&entry)? {
                    walk(&entry.path(), &format!("{prefix}{name}/"), out)?;
                } else {
                    out.push(format!("{prefix}{name}"));
                }
            }
            Ok(())
        }
        let mut out = Vec::new();
        walk(&self.root.join(dir), "", &mut out)?;
        out.sort_unstable();
        Ok(out)
    }

    fn namespaces(&self) -> io::Result<Vec<String>> {
        let mut out = Vec::new();
        for entry in fs::read_dir(self.root.join("data"))? {
            let entry = entry?;
            if is_dir(&entry)? {
                let name = entry.file_name().into_string();
                out.push(name.map_err(|_| io::Error::other("a namespace isn't UTF-8"))?);
            }
        }
        out.sort_unstable();
        Ok(out)
    }
}

/// Whether an entry is a directory, following a symbolic link as reading
/// a file through it would. A dangling link is an error, but not
/// `NotFound`, which would read as a kind the tree doesn't have.
fn is_dir(entry: &fs::DirEntry) -> io::Result<bool> {
    let kind = entry.file_type()?;
    if !kind.is_symlink() {
        return Ok(kind.is_dir());
    }
    let path = entry.path();
    fs::metadata(&path)
        .map(|meta| meta.is_dir())
        .map_err(|e| io::Error::other(format!("{}: {e}", path.display())))
}

/// A source that remembers every call a baker makes and hashes what each
/// returned, so an image can name exactly what it was baked from. Calls
/// are `read:<path>`, `list:<dir>` and `namespaces:`, each kept once: the
/// recipe book reads some tags hundreds of times. A call made again must
/// answer as it did the first time, or the image would mix two versions of
/// a file under one record.
pub(crate) struct Recorder<'a> {
    source: &'a dyn Source,
    calls: Mutex<Calls>,
}

#[derive(Default)]
struct Calls {
    order: Vec<String>,
    /// Each call's answer, hashed alone, to compare a repeat against.
    seen: HashMap<String, u128>,
    hasher: Xxh3,
    /// The first call whose repeat answered differently.
    changed: Option<String>,
}

impl<'a> Recorder<'a> {
    pub fn new(source: &'a dyn Source) -> Self {
        Self {
            source,
            calls: Mutex::default(),
        }
    }

    /// The calls in order, and the hash of what they returned, or the
    /// first call that answered differently when made again.
    pub fn finish(self) -> Result<(Vec<String>, [u8; 16]), String> {
        let calls = self.calls.into_inner().unwrap();
        match calls.changed {
            Some(call) => Err(call),
            None => Ok((calls.order, calls.hasher.digest128().to_le_bytes())),
        }
    }

    fn record(&self, call: String, answer: Result<&[u8], io::ErrorKind>) {
        let mut alone = Xxh3::new();
        feed(&mut alone, &call, answer);
        let alone = alone.digest128();
        let mut calls = self.calls.lock().unwrap();
        match calls.seen.get(&call) {
            Some(&first) => {
                if first != alone && calls.changed.is_none() {
                    calls.changed = Some(call);
                }
            }
            None => {
                feed(&mut calls.hasher, &call, answer);
                calls.seen.insert(call.clone(), alone);
                calls.order.push(call);
            }
        }
    }

    fn record_names(&self, call: String, names: &io::Result<Vec<String>>) {
        let answer = names.as_ref().map(|names| joined(names));
        self.record(call, answer.as_deref().map_err(|e| e.kind()));
    }
}

/// Checks the calls an image recorded against `source` now: the hash of
/// what they return, or `None` if a call can't be made at all.
pub(crate) fn replay<'c>(
    source: &dyn Source,
    calls: impl Iterator<Item = &'c str>,
) -> Option<[u8; 16]> {
    let mut hasher = Xxh3::new();
    for call in calls {
        let answer = match call.split_once(':')? {
            ("read", path) => source.read(path),
            ("list", dir) => source.list(dir).map(|names| joined(&names)),
            ("namespaces", "") => source.namespaces().map(|names| joined(&names)),
            _ => return None,
        };
        feed(
            &mut hasher,
            call,
            answer.as_deref().map_err(io::Error::kind),
        );
    }
    Some(hasher.digest128().to_le_bytes())
}

/// One call and its answer. Only a missing file is an answer a baker can
/// act on; any other failure fails the bake, so it never reaches an image.
fn feed(hasher: &mut Xxh3, call: &str, answer: Result<&[u8], io::ErrorKind>) {
    hasher.update(&(call.len() as u64).to_le_bytes());
    hasher.update(call.as_bytes());
    match answer {
        Ok(bytes) => {
            hasher.update(&[1]);
            hasher.update(&(bytes.len() as u64).to_le_bytes());
            hasher.update(bytes);
        }
        Err(io::ErrorKind::NotFound) => hasher.update(&[0]),
        Err(_) => hasher.update(&[2]),
    }
}

fn joined(names: &[String]) -> Vec<u8> {
    names.join("\0").into_bytes()
}

impl Source for Recorder<'_> {
    fn id(&self) -> [u8; 20] {
        self.source.id()
    }

    fn describe(&self) -> String {
        self.source.describe()
    }

    fn read(&self, path: &str) -> io::Result<Vec<u8>> {
        let bytes = self.source.read(path);
        let answer = bytes.as_deref().map_err(io::Error::kind);
        self.record(format!("read:{path}"), answer);
        bytes
    }

    fn list(&self, dir: &str) -> io::Result<Vec<String>> {
        let names = self.source.list(dir);
        self.record_names(format!("list:{dir}"), &names);
        names
    }

    fn namespaces(&self) -> io::Result<Vec<String>> {
        let names = self.source.namespaces();
        self.record_names("namespaces:".into(), &names);
        names
    }
}

/// Reads the upper tree first and lists the union of both trees.
pub struct LayeredSource<B, O> {
    pub base: B,
    pub overlay: O,
}

impl<B, O> LayeredSource<B, O> {
    pub fn identity(base: [u8; 20], overlay: [u8; 20]) -> [u8; 20] {
        let mut hash = Xxh3::new();
        hash.update(&base);
        hash.update(&overlay);
        let mut id = [0; 20];
        id[..16].copy_from_slice(&hash.digest128().to_le_bytes());
        id[16..].copy_from_slice(b"mods");
        id
    }
}

impl<B: Source, O: Source> Source for LayeredSource<B, O> {
    fn id(&self) -> [u8; 20] {
        Self::identity(self.base.id(), self.overlay.id())
    }

    fn describe(&self) -> String {
        format!("{} over {}", self.overlay.describe(), self.base.describe())
    }

    fn read(&self, path: &str) -> io::Result<Vec<u8>> {
        let upper = match self.overlay.read(path) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return self.base.read(path),
            result => result?,
        };
        if !path
            .strip_prefix("data/")
            .and_then(|relative| relative.split_once('/'))
            .is_some_and(|(_, relative)| relative.starts_with("tags/"))
        {
            return Ok(upper);
        }
        let base = match self.base.read(path) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(upper),
            result => result?,
        };
        serde_json::to_vec(&merge_tags(
            serde_json::from_slice(&base)?,
            serde_json::from_slice(&upper)?,
        )?)
        .map_err(io::Error::from)
    }

    fn list(&self, dir: &str) -> io::Result<Vec<String>> {
        match (self.base.list(dir), self.overlay.list(dir)) {
            (Ok(base), Ok(overlay)) => Ok(union(base, overlay)),
            (base, Err(error)) if error.kind() == io::ErrorKind::NotFound => base,
            (Err(error), overlay) if error.kind() == io::ErrorKind::NotFound => overlay,
            (Err(error), _) | (_, Err(error)) => Err(error),
        }
    }

    fn namespaces(&self) -> io::Result<Vec<String>> {
        Ok(union(self.base.namespaces()?, self.overlay.namespaces()?))
    }
}

/// Apply an upper tag definition, retaining a previous replacement when
/// several overlays are combined before being applied to the base.
pub fn merge_tags(mut base: Value, upper: Value) -> io::Result<Value> {
    let missing_values = || io::Error::new(io::ErrorKind::InvalidData, "tag needs a values array");
    let values = upper["values"].as_array().ok_or_else(missing_values)?;
    if upper["replace"].as_bool() == Some(true) {
        return Ok(upper);
    }
    let old = base["values"].as_array_mut().ok_or_else(missing_values)?;
    old.extend_from_slice(values);
    Ok(base)
}

fn union(mut base: Vec<String>, overlay: Vec<String>) -> Vec<String> {
    base.extend(overlay);
    base.sort_unstable();
    base.dedup();
    base
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tree(name: &str, files: &[&str]) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("glowberry-bake-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        for file in files {
            let path = dir.join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, "{}").unwrap();
        }
        fs::write(dir.join("version.json"), "{}").unwrap();
        dir
    }

    fn ids(source: &DirSource, kind: &str) -> Vec<String> {
        let resources = source.resources(kind).unwrap();
        resources.into_iter().map(|r| r.id).collect()
    }

    #[test]
    fn memory_source_ignores_archive_directories() {
        let file = ("data/minecraft/recipe/cake.json".to_owned(), b"{}".to_vec());
        let dir = "data/minecraft/recipe/";
        let source = MemorySource::new([
            (dir.into(), vec![]),
            ("data/minecraft/recipe/nested/".into(), vec![]),
            file.clone(),
        ]);
        assert_eq!(source.list("data/minecraft").unwrap(), ["recipe/cake.json"]);
        assert_eq!(source.list("data/minecraft/recipe").unwrap(), ["cake.json"]);
        assert_eq!(
            source.read(dir).unwrap_err().kind(),
            io::ErrorKind::NotFound
        );
        assert_eq!(source.id(), MemorySource::new([file]).id());
    }

    #[test]
    fn captured_files_survive_packing() {
        let files = [("data/a/b.json", "{}"), ("data/c/empty.json", "")]
            .map(|(path, text)| (path.to_owned(), text.as_bytes().to_vec()));
        let source = MemorySource::new(files.clone());
        let capture = Capture::new(&source);
        for (path, bytes) in &files {
            assert_eq!(&capture.read(path).unwrap(), bytes);
        }
        assert!(capture.read("data/a/missing.json").is_err());
        let packed = capture.finish().pack();
        let unpacked = MemorySource::unpack(&packed).unwrap();
        assert_eq!(unpacked.into_files(), BTreeMap::from(files));
        assert!(MemorySource::unpack(&packed[..packed.len() / 2]).is_err());
    }

    #[test]
    fn resources_keep_every_namespace() {
        let dir = tree(
            "ns",
            &[
                "data/minecraft/worldgen/noise/cave.json",
                "data/minecraft/worldgen/noise/nested/deep.json",
                "data/mymod/worldgen/noise/glow.json",
                "data/minecraft/recipe/cake.json",
                "data/mymod/recipe/tools/hammer.json",
                // Linked in below as a namespace of its own.
                "elsewhere/data/linked/worldgen/noise/lent.json",
            ],
        );
        #[cfg(unix)]
        std::os::unix::fs::symlink(dir.join("elsewhere/data/linked"), dir.join("data/linked"))
            .unwrap();
        let source = DirSource::new(&dir).unwrap();

        let noise = ids(&source, "worldgen/noise");
        let mut expected = vec!["minecraft:cave", "minecraft:nested/deep", "mymod:glow"];
        if cfg!(unix) {
            expected.insert(0, "linked:lent");
        }
        assert_eq!(noise, expected);
        for id in noise {
            source.json(&resource_path("worldgen/noise", &id)).unwrap();
        }
        assert_eq!(
            ids(&source, "recipe"),
            ["minecraft:cake", "mymod:tools/hammer"]
        );
        assert_eq!(
            resource_path("recipe", "cake"),
            "data/minecraft/recipe/cake.json"
        );
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn layered_resources_shadow_and_add_namespaces() {
        let base = tree("layer-base", &["data/minecraft/recipe/cake.json"]);
        let overlay = tree(
            "layer-overlay",
            &[
                "data/minecraft/recipe/cake.json",
                "data/timber/recipe/leather.json",
            ],
        );
        fs::write(overlay.join("data/minecraft/recipe/cake.json"), "true").unwrap();
        let source = LayeredSource {
            base: DirSource::new(&base).unwrap(),
            overlay: DirSource::new(&overlay).unwrap(),
        };
        let recipes = source.resources("recipe").unwrap();
        assert_eq!(recipes.len(), 2);
        assert_eq!(recipes[0].id, "minecraft:cake");
        assert_eq!(source.json(&recipes[0].path).unwrap(), Value::Bool(true));
        assert_eq!(recipes[1].id, "timber:leather");
        assert_ne!(source.id(), source.base.id());
        fs::remove_dir_all(base).unwrap();
        fs::remove_dir_all(overlay).unwrap();
    }

    #[test]
    fn layered_tags_keep_replacements_and_append_values_in_order() {
        let path = "data/minecraft/tags/item/maps.json";
        let base = tree("tags-base", &[path]);
        let overlay = tree("tags-overlay", &[path]);
        fs::write(base.join(path), r#"{"values":["minecraft:map"]}"#).unwrap();
        let source = LayeredSource {
            base: DirSource::new(&base).unwrap(),
            overlay: DirSource::new(&overlay).unwrap(),
        };
        let lower = serde_json::json!({"values": ["timber:a"]});
        let replace = serde_json::json!({"replace": true, "values": ["timber:b"]});
        let append = serde_json::json!({"values": ["timber:c"]});
        for (tag, expected) in [
            (
                lower.clone(),
                serde_json::json!({"values": ["minecraft:map", "timber:a"]}),
            ),
            (merge_tags(lower, replace.clone()).unwrap(), replace.clone()),
            (
                merge_tags(replace, append).unwrap(),
                serde_json::json!({"replace": true, "values": ["timber:b", "timber:c"]}),
            ),
        ] {
            fs::write(overlay.join(path), tag.to_string()).unwrap();
            assert_eq!(source.json(path).unwrap(), expected);
        }
        fs::remove_dir_all(base).unwrap();
        fs::remove_dir_all(overlay).unwrap();
    }

    /// A partial tree fails when a baker lists it, not later as an entry
    /// that isn't there, even if another namespace has the kind.
    #[test]
    fn a_kind_vanilla_lacks_is_an_error() {
        let dir = tree("partial", &["data/mymod/worldgen/density_function/a.json"]);
        let source = DirSource::new(&dir).unwrap();
        let error = source.resources("worldgen/density_function").unwrap_err();
        assert!(
            error
                .to_string()
                .contains("data/minecraft/worldgen/density_function"),
            "{error}"
        );
        fs::remove_dir_all(&dir).unwrap();
    }

    /// A file read twice must say the same both times, or an image would
    /// hold displays from two versions of it under one record.
    #[test]
    fn a_reread_that_differs_fails_the_bake() {
        let dir = tree("reread", &["data/minecraft/tags/item/maps.json"]);
        let source = DirSource::new(&dir).unwrap();
        let path = "data/minecraft/tags/item/maps.json";

        let same = Recorder::new(&source);
        same.read(path).unwrap();
        same.read(path).unwrap();
        assert!(same.finish().is_ok());

        let changed = Recorder::new(&source);
        changed.read(path).unwrap();
        fs::write(dir.join(path), r#"{"values":[]}"#).unwrap();
        changed.read(path).unwrap();
        assert_eq!(changed.finish().unwrap_err(), format!("read:{path}"));
        fs::remove_dir_all(&dir).unwrap();
    }
}
