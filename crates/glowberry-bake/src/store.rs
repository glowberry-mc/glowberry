//! The image cache: where images live, how they're named, and baking one
//! when the wanted image isn't there.

use std::{
    fs,
    io::{self, Write as _},
    marker::PhantomData,
    panic::{AssertUnwindSafe, catch_unwind},
    path::{Path, PathBuf},
    sync::{
        Mutex, MutexGuard, OnceLock, PoisonError,
        atomic::{AtomicU64, Ordering},
    },
    time::{Instant, SystemTime, UNIX_EPOCH},
};

use bytemuck::Pod;
use tracing::{info, warn};
use xxhash_rust::xxh3::{Xxh3, xxh3_64, xxh3_128};

use crate::{
    Error, Section, SectionData, Source, View, Writer,
    image::{AlignedBytes, Checked, Image, OpenError, RootCheck},
    source::{Recorder, replay},
};

/// What a baker writes into an image.
pub type Bake = fn(&dyn Source, &mut Writer) -> Result<(), Error>;

/// What a content crate's image is. Each crate exports one as a const, so
/// the server can check every image at startup without running any of the
/// crate's code: a page touched there would bring its neighbours with it.
#[derive(Clone, Copy)]
pub struct Spec {
    pub name: &'static str,
    /// The crate's fingerprint, folded with those of the content crates its
    /// baker reads.
    pub fingerprint: u64,
    pub bake: Bake,
}

/// A content crate's image root, found on first use and kept for the life
/// of the process. After that, reading it is one atomic load.
pub struct Content<T: Pod> {
    spec: Spec,
    root: OnceLock<View<T>>,
}

impl<T: Pod> Content<T> {
    pub const fn new(spec: Spec) -> Self {
        Self {
            spec,
            root: OnceLock::new(),
        }
    }

    /// The image's root record. Panics if the image can't be read, which
    /// the server rules out at startup.
    pub fn get(&self) -> View<T> {
        *self
            .root
            .get_or_init(|| load(&self.spec).unwrap_or_else(|e| panic!("{e}")).root())
    }

    /// Reads one deferred section even if nothing has needed the resident
    /// records yet. The caller caches its view after the first read.
    pub fn section<U: Pod>(&self, select: impl FnOnce(&T) -> Section<U>) -> View<U> {
        self.section_data(select).keep()
    }

    /// Reads a section that the caller can drop after decoding its records.
    pub fn section_data<U: Pod>(&self, select: impl FnOnce(&T) -> Section<U>) -> SectionData<U> {
        let mut images = images();
        let opened = opened(&mut images, &self.spec).unwrap_or_else(|e| panic!("{e}"));
        match opened {
            Opened::Kept(image) => image.section_data(select(&image.root())),
            Opened::Checked(cached) => cached
                .root
                .read_section(&cached.file, select)
                .unwrap_or_else(|err| panic!("{}", changed(&self.spec, err))),
        }
    }
}

/// Reads back what [`crate::build::Fingerprint::emit`] wrote, at compile
/// time: `fingerprint(env!("GLOWBERRY_BAKE_FINGERPRINT"))`.
pub const fn fingerprint(hex: &str) -> u64 {
    let bytes = hex.as_bytes();
    assert!(bytes.len() == 16, "a fingerprint from Fingerprint::emit");
    let mut value = 0u64;
    let mut i = 0;
    while i < bytes.len() {
        let digit = match bytes[i] {
            b'0'..=b'9' => bytes[i] - b'0',
            b'a'..=b'f' => bytes[i] - b'a' + 10,
            _ => panic!("a fingerprint is lower case hex"),
        };
        value = value << 4 | digit as u64;
        i += 1;
    }
    value
}

/// Folds a content crate's fingerprint with that of a crate its baker
/// reads, at compile time.
pub const fn fold(own: u64, other: u64) -> u64 {
    // SplitMix64's finaliser over the pair.
    let mut z = own ^ other.rotate_left(32) ^ 0x9e37_79b9_7f4a_7c15;
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

/// Checks every image for a mutable source. Replays the recorded reads so
/// a changed file in a developer's data directory triggers a rebake.
pub fn check(dir: &Path, specs: &[Spec], source: &dyn Source) -> Result<(), Error> {
    check_all(dir, specs, source.id(), Some(source), || Ok(None))
}

/// Checks the images for a source identified by immutable inputs. Opens
/// the source only if an image needs baking, then drops it before play.
pub fn check_pinned(
    dir: &Path,
    specs: &[Spec],
    id: [u8; 20],
    open: impl FnOnce() -> Result<Box<dyn Source>, Error>,
) -> Result<(), Error> {
    check_all(dir, specs, id, None, || open().map(Some))
}

/// Bakes and opens every image without a filesystem cache. The source can
/// be dropped on return, including when it is a [`crate::MemorySource`].
///
/// Call once at startup with the specs the host needs. Content crates use
/// static [`Content`]s whose views live for the process, so each name can
/// be opened only once. A failed batch leaves none of its images open.
pub fn open_memory(specs: &[Spec], source: &dyn Source) -> Result<(), Error> {
    let id = source.id();
    open_all(
        specs,
        |spec| {
            let key = key(spec.name, id, spec.fingerprint);
            let bytes = bake_bytes(spec, source, key, Destination::Memory)?;
            Checked::from_bytes(bytes, &key)
                .map_err(|e| Error::new(format!("opening {} content: {e}", spec.name)))
        },
        |image| Opened::Kept(image.keep()),
    )
}

/// Records baked into memory, for no image file, and dropped again unless
/// something keeps them.
pub struct Loose<T> {
    image: Checked,
    root: PhantomData<T>,
}

impl<T: Pod> Loose<T> {
    /// What they take in memory.
    pub fn size(&self) -> usize {
        self.image.size()
    }

    /// Keeps them for the life of the process.
    pub fn keep(self) -> View<T> {
        self.image.keep().root()
    }
}

/// Bakes records that go in no image file.
pub fn bake_loose<T: Pod>(
    name: &str,
    bake: impl FnOnce(&mut Writer) -> Result<T, Error>,
) -> Result<Loose<T>, Error> {
    let mut writer = Writer::new();
    let root = catch_unwind(AssertUnwindSafe(|| bake(&mut writer)))
        .map_err(|_| Error::new(format!("baking {name} panicked")))??;
    writer.root(&root);
    let bytes = writer.finish([0; 16], [0; 20], &[], [0; 16])?;
    let image = Checked::from_bytes(bytes, &[0; 16])
        .map_err(|e| Error::new(format!("opening {name}: {e}")))?;
    Ok(Loose {
        image,
        root: PhantomData,
    })
}

fn check_all(
    dir: &Path,
    specs: &[Spec],
    id: [u8; 20],
    live: Option<&dyn Source>,
    open: impl FnOnce() -> Result<Option<Box<dyn Source>>, Error>,
) -> Result<(), Error> {
    let mut open = Some(open);
    let mut pinned = None;
    let prepare = |spec: &Spec| {
        let key = key(spec.name, id, spec.fingerprint);
        let path = dir.join(file_name(spec.name, &key));
        if let Some(file) = open_cached(&path, &key, live)? {
            return Ok(file);
        }
        if live.is_none()
            && let Some(open) = open.take()
        {
            pinned = open()?;
        }
        let source = live.or(pinned.as_deref()).expect("a source to bake from");
        if source.id() != id {
            return Err(Error::new(
                "the content source did not match its expected identity",
            ));
        }
        bake_file(spec, &path, key, source, live)
    };
    open_all(specs, prepare, Opened::Checked)
}

/// Only give images their permanent lifetime once the whole batch succeeds.
fn open_all<T>(
    specs: &[Spec],
    mut prepare: impl FnMut(&Spec) -> Result<T, Error>,
    keep: impl Fn(T) -> Opened,
) -> Result<(), Error> {
    let mut images = images();
    // Preparing even one image can download the jar and publish a cache file.
    for (index, spec) in specs.iter().enumerate() {
        if images.iter().any(|(name, _)| *name == spec.name)
            || specs[..index].iter().any(|other| other.name == spec.name)
        {
            return Err(Error::new(format!("{} content is already open", spec.name)));
        }
    }
    let mut checked = Vec::with_capacity(specs.len());
    for spec in specs {
        checked.push((spec.name, prepare(spec)?));
    }
    images.extend(checked.into_iter().map(|(name, image)| (name, keep(image))));
    Ok(())
}

/// One image directory per set of bakers, independent of the source. A
/// source still has its own image key inside the directory.
pub fn build_key(specs: &[Spec]) -> String {
    let mut hash = Xxh3::new();
    for spec in specs {
        hash.update(&key(spec.name, [0; 20], spec.fingerprint));
    }
    format!("{:032x}", hash.digest128())
}

/// The image, read and kept for the life of the process.
fn load(spec: &Spec) -> Result<&'static Image, Error> {
    let mut images = images();
    let opened = opened(&mut images, spec)?;
    let cached = match opened {
        Opened::Kept(image) => return Ok(image),
        Opened::Checked(cached) => cached,
    };
    // The file checked at startup, read again: its inputs were checked
    // then, and the checksum still has to hold for this copy.
    let image = Checked::read(&cached.file, &cached.key)
        .map_err(|err| changed(spec, err))?
        .keep();
    *opened = Opened::Kept(image);
    Ok(image)
}

fn opened<'a>(
    images: &'a mut Vec<(&'static str, Opened)>,
    spec: &Spec,
) -> Result<&'a mut Opened, Error> {
    let index = match images.iter().position(|(name, _)| *name == spec.name) {
        Some(index) => index,
        None => {
            images.push((spec.name, dev_image(spec)?));
            images.len() - 1
        }
    };
    Ok(&mut images[index].1)
}

fn changed(spec: &Spec, err: OpenError) -> Error {
    Error::new(format!(
        "the {} content image changed after startup ({})",
        spec.name,
        reason(err)
    ))
}

/// The images this process has checked or read, by name. One open at a
/// time in a process, so an image is read once and two threads never bake
/// it together.
fn images() -> MutexGuard<'static, Vec<(&'static str, Opened)>> {
    static IMAGES: Mutex<Vec<(&'static str, Opened)>> = Mutex::new(Vec::new());
    IMAGES.lock().unwrap_or_else(PoisonError::into_inner)
}

enum Opened {
    /// Checked, with the file kept open so the image read later is the one
    /// that was checked, whatever is renamed over its path meanwhile.
    Checked(Cached),
    Kept(&'static Image),
}

struct Cached {
    file: fs::File,
    key: [u8; 16],
    root: RootCheck,
}

#[cfg(feature = "dev-data")]
fn dev_image(spec: &Spec) -> Result<Opened, Error> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let data = std::env::var_os("GLOWBERRY_DATA_DIR")
        .map_or_else(|| root.join("data/generated"), PathBuf::from);
    let source = crate::DirSource::new(&data)?;
    let key = key(spec.name, source.id(), spec.fingerprint);
    let path = root
        .join("target/glowberry-content")
        .join(file_name(spec.name, &key));
    let file = match open_cached(&path, &key, Some(&source))? {
        Some(file) => file,
        None => bake_file(spec, &path, key, &source, Some(&source))?,
    };
    Ok(Opened::Checked(file))
}

#[cfg(not(feature = "dev-data"))]
fn dev_image(spec: &Spec) -> Result<Opened, Error> {
    Err(Error::new(format!(
        "{} content was read before it was opened",
        spec.name
    )))
}

fn open_cached(
    path: &Path,
    key: &[u8; 16],
    live: Option<&dyn Source>,
) -> Result<Option<Cached>, Error> {
    let file = match fs::File::open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(Error::new(format!("opening {}: {e}", path.display()))),
    };
    match verify(file, key, live) {
        Ok(file) => return Ok(Some(file)),
        Err(Unusable::Open(OpenError::Io(e))) => {
            return Err(Error::new(format!("reading {}: {e}", path.display())));
        }
        Err(Unusable::Open(OpenError::Damaged(reason))) => warn!(
            "The content image {} is unusable ({reason}). Baking it again.",
            path.display()
        ),
        Err(Unusable::Stale) => info!(
            "{} has changed since {} was baked. Baking it again.",
            live.expect("a mutable source").describe(),
            path.display()
        ),
    }
    Ok(None)
}

#[cold]
fn bake_file(
    spec: &Spec,
    path: &Path,
    key: [u8; 16],
    source: &dyn Source,
    live: Option<&dyn Source>,
) -> Result<Cached, Error> {
    // Check the file this process wrote. Another server may publish over
    // its path using a different copy of the source.
    let file = bake_into(spec, source, key, path)?;
    verify(file, &key, live).map_err(|problem| {
        Error::new(match problem {
            Unusable::Stale => format!(
                "{} changed while the {} content image was baked from it",
                source.describe(),
                spec.name,
            ),
            Unusable::Open(e) => format!(
                "the {} content image {} was unusable straight after baking ({}). \
                 Check the disk.",
                spec.name,
                path.display(),
                reason(e),
            ),
        })
    })
}

enum Unusable {
    Open(OpenError),
    /// Sound, but the source's files differ from what it was baked from.
    Stale,
}

fn reason(e: OpenError) -> String {
    match e {
        OpenError::Damaged(reason) => reason,
        OpenError::Io(e) => e.to_string(),
    }
}

/// Checks the image and any mutable inputs, then keeps the file open.
fn verify(file: fs::File, key: &[u8; 16], live: Option<&dyn Source>) -> Result<Cached, Unusable> {
    let root = if let Some(source) = live {
        let image = Checked::read(&file, key).map_err(Unusable::Open)?;
        let inputs = image.inputs().ok_or_else(|| {
            Unusable::Open(OpenError::Damaged("its input list is unreadable".into()))
        })?;
        if replay(source, inputs) != Some(image.header.inputs_hash) {
            return Err(Unusable::Stale);
        }
        image.root_check()
    } else {
        Checked::verify(&file, key).map_err(Unusable::Open)?
    };
    Ok(Cached {
        file,
        key: *key,
        root,
    })
}

/// The source, this platform, the format's code and the baker's, so an
/// image is never read by code that lays records out differently.
fn key(name: &str, source: [u8; 20], fingerprint: u64) -> [u8; 16] {
    let mut input = Vec::new();
    input.extend_from_slice(name.as_bytes());
    input.push(0);
    input.extend_from_slice(&source);
    input.extend_from_slice(env!("GLOWBERRY_BAKE_TARGET").as_bytes());
    input.push(0);
    input.extend_from_slice(env!("GLOWBERRY_BAKE_FORMAT").as_bytes());
    input.extend_from_slice(&fingerprint.to_le_bytes());
    input.extend_from_slice(&encoder().to_le_bytes());
    xxh3_128(&input).to_le_bytes()
}

/// How this build's JSON parser behaves. Cargo unifies serde_json's
/// features across the whole build, so no build script can see them, and
/// two binaries built from the same source can parse and print JSON
/// differently: `preserve_order` keeps an object's order, and
/// `arbitrary_precision` keeps numbers as written. Asking the parser covers
/// both. `float_roundtrip` is on in every build that links this crate.
fn encoder() -> u64 {
    static ENCODER: OnceLock<u64> = OnceLock::new();
    *ENCODER.get_or_init(|| {
        let probe: serde_json::Value =
            serde_json::from_str(r#"{"b":0.10,"a":12345678901234567890123}"#).unwrap();
        xxh3_64(probe.to_string().as_bytes())
    })
}

fn file_name(name: &str, key: &[u8; 16]) -> String {
    let hex: String = key.iter().map(|b| format!("{b:02x}")).collect();
    format!("{name}-{hex}.bin")
}

enum Destination {
    Memory,
    Cache,
}

fn bake_bytes(
    spec: &Spec,
    source: &dyn Source,
    key: [u8; 16],
    destination: Destination,
) -> Result<AlignedBytes, Error> {
    let Spec { name, bake, .. } = *spec;
    let mut writer = Writer::new();
    let recorder = Recorder::new(source);
    // A baker meeting data it doesn't expect panics, as the build scripts
    // did. Turn that into an error the server can report.
    catch_unwind(AssertUnwindSafe(|| bake(&recorder, &mut writer)))
        .map_err(|_| Error::new(format!("baking {name} content panicked")))??;
    let (inputs, inputs_hash) = recorder.finish().map_err(|call| {
        Error::new(format!(
            "{} changed while the {name} content image was baked from it ({call} answered differently)",
            source.describe()
        ))
    })?;
    // Both paths check for inconsistent reads. Only a cached image needs
    // the list of reads for a later replay.
    match destination {
        Destination::Memory => writer.finish(key, source.id(), &[], [0; 16]),
        Destination::Cache => writer.finish(key, source.id(), &inputs, inputs_hash),
    }
}

/// Bakes the image, publishes it at `path` and returns the file written,
/// open for reading whatever is renamed over `path` since.
fn bake_into(
    spec: &Spec,
    source: &dyn Source,
    key: [u8; 16],
    path: &Path,
) -> Result<fs::File, Error> {
    let started = Instant::now();
    let bytes = bake_bytes(spec, source, key, Destination::Cache)?;
    let file = publish(path.parent().expect("a cache directory"), path, &bytes)
        .map_err(|e| Error::new(format!("{}: {e}", path.display())))?;
    info!(
        "Baked {} content ({} KiB) in {:.2} s",
        spec.name,
        bytes.len() / 1024,
        started.elapsed().as_secs_f64()
    );
    Ok(file)
}

/// Writes an image beside `path` and renames it over, so a reader sees all
/// of an image or none, and a damaged file is replaced without ever being
/// missing. Several processes may publish under one name at once; the last
/// rename wins, and each keeps the file it wrote. Nothing else in the
/// directory is touched, since another build or another server may be
/// using it.
fn publish(dir: &Path, path: &Path, bytes: &[u8]) -> io::Result<fs::File> {
    fs::create_dir_all(dir)?;
    let (temporary, mut file) = create_temporary(path)?;
    let mut write = || -> io::Result<()> {
        file.write_all(bytes)?;
        file.sync_all()?;
        fs::rename(&temporary, path)?;
        // The rename itself is only durable once the directory is synced.
        #[cfg(unix)]
        fs::File::open(dir)?.sync_all()?;
        Ok(())
    };
    match write() {
        Ok(()) => Ok(file),
        Err(e) => {
            let _ = fs::remove_file(&temporary);
            Err(e)
        }
    }
}

/// A new file beside `path` that no other writer has: created exclusively,
/// under a name fresh for each attempt. Two servers in containers that
/// share a cache can both be PID 1, so the PID alone doesn't do. It is
/// created read only, which binds only later opens: an image is never
/// written in place. This open can read it back.
fn create_temporary(path: &Path) -> io::Result<(PathBuf, fs::File)> {
    static ATTEMPTS: AtomicU64 = AtomicU64::new(0);
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("image");
    loop {
        let attempt = ATTEMPTS.fetch_add(1, Ordering::Relaxed);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |time| time.subsec_nanos());
        #[cfg(target_os = "wasi")]
        let pid = 0u32;
        #[cfg(not(target_os = "wasi"))]
        let pid = std::process::id();
        let temporary = path.with_file_name(format!("{name}.{pid}-{nanos:08x}-{attempt}.tmp"));
        let mut options = fs::OpenOptions::new();
        options.read(true).write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o444);
        match options.open(&temporary) {
            Ok(file) => return Ok((temporary, file)),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{DirSource, MemorySource, Span, image::HEADER_LEN};

    const EXAMPLE: Spec = Spec {
        name: "example",
        fingerprint: 1,
        bake: |source, writer| {
            let mut values = Vec::new();
            for resource in source.resources("example")? {
                values.push(source.json(&resource.path)?.as_u64().unwrap());
            }
            let section = writer.section(|out| out.slice(&values));
            writer.begin_index();
            writer.root(&section);
            Ok(())
        },
    };

    fn files() -> [(String, Vec<u8>); 3] {
        [
            ("data/timber/example/b.json".into(), b"3".to_vec()),
            ("data/minecraft/example/nested/c.json".into(), b"2".to_vec()),
            ("data/minecraft/example/a.json".into(), b"1".to_vec()),
        ]
    }

    #[test]
    fn memory_and_directory_bake_the_same_records_and_inputs() {
        let dir = std::env::temp_dir().join(format!("glowberry-memory-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        for (name, bytes) in files() {
            let path = dir.join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, bytes).unwrap();
        }
        fs::write(dir.join("version.json"), "{}").unwrap();
        let directory = DirSource::new(&dir).unwrap();
        let memory = MemorySource::new(files());
        assert_eq!(
            memory.id(),
            MemorySource::new(files().into_iter().rev()).id()
        );
        let image_key = |source: &dyn Source| key(EXAMPLE.name, source.id(), EXAMPLE.fingerprint);
        let path = dir.join("example.bin");
        let file = bake_into(&EXAMPLE, &directory, image_key(&directory), &path).unwrap();
        let bake =
            |destination| bake_bytes(&EXAMPLE, &memory, image_key(&memory), destination).unwrap();
        let bytes = bake(Destination::Cache);
        // The header identifies the source by location or by contents.
        let saved = fs::read(path).unwrap();
        assert_eq!(bytes[HEADER_LEN..], saved[HEADER_LEN..]);
        let checked = Checked::from_bytes(bytes, &image_key(&memory)).unwrap();
        let disk = Checked::read(&file, &image_key(&directory)).ok().unwrap();
        assert_eq!(checked.header.root, disk.header.root);
        assert_eq!(checked.header.resident, disk.header.resident);
        assert_eq!(checked.header.payload_len, disk.header.payload_len);
        assert_eq!(
            replay(&directory, checked.inputs().unwrap()),
            Some(checked.header.inputs_hash)
        );
        // Hosts keep the same records and sections without the cache's input list.
        let end = disk.header.inputs.0.raw().offset as usize;
        assert_eq!(
            bake(Destination::Memory)[HEADER_LEN..],
            saved[HEADER_LEN..end]
        );
        fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(not(feature = "dev-data"))]
    #[test]
    #[should_panic(expected = "unopened content was read before it was opened")]
    fn read_before_open_names_the_missing_image() {
        Content::<Section<Span<u64>>>::new(Spec {
            name: "unopened",
            ..EXAMPLE
        })
        .get();
    }

    #[test]
    fn name_conflicts_are_rejected_before_baking_or_opening_the_jar() {
        let first = Spec {
            name: "first",
            bake: |_, _| Err(Error::new("unexpected bake")),
            ..EXAMPLE
        };
        let source = MemorySource::new(files());
        let error = open_memory(&[first, first], &source).unwrap_err();
        assert_eq!(error.to_string(), "first content is already open");

        let taken = Spec {
            name: "taken",
            ..EXAMPLE
        };
        open_memory(&[taken], &source).unwrap();
        let dir = std::env::temp_dir().join(format!("glowberry-conflict-{}", std::process::id()));
        let error = check_pinned(&dir, &[first, taken], source.id(), || {
            panic!("unexpected jar open")
        })
        .unwrap_err();
        assert_eq!(error.to_string(), "taken content is already open");
    }

    #[test]
    fn memory_open_is_atomic_and_sections_outlive_the_source() {
        let missing = Spec {
            name: "missing",
            bake: |source, _| source.json("missing.json").map(|_| ()),
            ..EXAMPLE
        };
        let source = MemorySource::new(files());
        assert!(open_memory(&[EXAMPLE, missing], &source).is_err());
        open_memory(&[EXAMPLE], &source).unwrap();
        assert!(open_memory(&[EXAMPLE], &source).is_err());
        drop(source);

        static CONTENT: Content<Section<Span<u64>>> = Content::new(EXAMPLE);
        let data = CONTENT.section_data(|section| *section);
        assert_eq!(data.slice(*data.root()), [1, 2, 3]);
        let root = CONTENT.get();
        let section = root.image().section(*root);
        assert_eq!(section.slice(*section), [1, 2, 3]);
    }

    /// Two servers baking into one cache: neither may lose the other's
    /// image, whether it has the same key or another.
    #[test]
    fn concurrent_publishes_leave_every_image_whole() {
        let dir =
            std::env::temp_dir().join(format!("glowberry-bake-publish-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let image = |key: u8| {
            let mut writer = Writer::new();
            let words = writer.slice(&[u64::from(key); 4096]);
            writer.root(&words);
            writer.finish([key; 16], [0; 20], &[], [0; 16]).unwrap()
        };
        let (one, two) = (image(1), image(2));
        let paths = [
            dir.join(file_name("data", &[1; 16])),
            dir.join(file_name("data", &[2; 16])),
        ];
        std::thread::scope(|scope| {
            for i in 0..16 {
                let (path, bytes) = if i % 2 == 0 {
                    (&paths[0], &one)
                } else {
                    (&paths[1], &two)
                };
                let dir = &dir;
                scope.spawn(move || publish(dir, path, bytes).unwrap());
            }
        });
        for (path, key) in paths.iter().zip([1, 2]) {
            let file = fs::File::open(path).unwrap();
            assert!(
                Checked::read(&file, &[key; 16]).is_ok(),
                "{}",
                path.display()
            );
        }
        let left: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(left.len(), 2, "temporary files left behind: {left:?}");
        fs::remove_dir_all(&dir).unwrap();
    }
}
