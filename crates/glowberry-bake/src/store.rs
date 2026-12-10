//! The image cache: where images live, how they're named, and baking one
//! when the wanted image isn't there.

use std::{
    fs,
    io::{self, Write as _},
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
use xxhash_rust::xxh3::{xxh3_64, xxh3_128};

use crate::{
    Error, Source, View, Writer,
    image::{Checked, Image, OpenError},
    source::{Recorder, replay},
};

struct Store {
    source: Box<dyn Source>,
    dir: PathBuf,
}

static STORE: OnceLock<Store> = OnceLock::new();

/// Sets where images are read from and baked into, once, before any
/// content crate opens its image.
pub fn configure(source: Box<dyn Source>, dir: PathBuf) -> Result<(), Error> {
    STORE
        .set(Store { source, dir })
        .map_err(|_| Error::new("content is already configured"))
}

fn store() -> Result<&'static Store, Error> {
    if let Some(store) = STORE.get() {
        return Ok(store);
    }
    #[cfg(feature = "dev-data")]
    {
        let store = dev_store()?;
        Ok(STORE.get_or_init(|| store))
    }
    #[cfg(not(feature = "dev-data"))]
    Err(Error::new("content was read before its images were opened"))
}

/// Tests and checkout runs: the checkout's generated data, or
/// `GLOWBERRY_DATA_DIR`, with images under `target/glowberry-content`.
#[cfg(feature = "dev-data")]
fn dev_store() -> Result<Store, Error> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let data = std::env::var_os("GLOWBERRY_DATA_DIR")
        .map_or_else(|| root.join("data/generated"), PathBuf::from);
    Ok(Store {
        source: Box::new(crate::DirSource::new(&data)?),
        dir: root.join("target/glowberry-content"),
    })
}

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

/// Makes sure the image for the configured source is in the cache and
/// sound, baking it if it's missing, damaged or was baked from files that
/// have since changed, and keeps the checked file open. The server does this
/// for every image at startup, so a problem stops it before the world
/// opens. The image is read into memory only when its content is first
/// used, so a flat world never holds the worldgen images at all.
pub fn check(spec: &Spec) -> Result<(), Error> {
    let mut images = images();
    if !images.iter().any(|(name, _)| *name == spec.name) {
        let file = open_or_bake(spec)?;
        images.push((spec.name, Opened::Checked(file)));
    }
    Ok(())
}

/// The image, read and kept for the life of the process.
fn load(spec: &Spec) -> Result<&'static Image, Error> {
    let mut images = images();
    let index = match images.iter().position(|(name, _)| *name == spec.name) {
        Some(index) => index,
        None => {
            images.push((spec.name, Opened::Checked(open_or_bake(spec)?)));
            images.len() - 1
        }
    };
    let file = match &images[index].1 {
        Opened::Kept(image) => return Ok(image),
        Opened::Checked(file) => file,
    };
    // The file checked at startup, read again: its inputs were checked
    // then, and the checksum still has to hold for this copy.
    let key = key(spec.name, store()?.source.id(), spec.fingerprint);
    let image = Checked::read(file, &key)
        .map_err(|e| {
            Error::new(format!(
                "the {} content image changed after startup ({})",
                spec.name,
                reason(e)
            ))
        })?
        .keep();
    images[index].1 = Opened::Kept(image);
    Ok(image)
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
    Checked(fs::File),
    Kept(&'static Image),
}

fn open_or_bake(
    &Spec {
        name,
        fingerprint,
        bake,
    }: &Spec,
) -> Result<fs::File, Error> {
    let store = store()?;
    let source = &*store.source;
    let key = key(name, source.id(), fingerprint);
    let path = store.dir.join(file_name(name, &key));
    let problem = match fs::File::open(&path) {
        Ok(file) => match verify(file, &key, source) {
            Ok(file) => return Ok(file),
            Err(problem) => problem,
        },
        Err(e) if e.kind() == io::ErrorKind::NotFound => Unusable::Open(OpenError::Missing),
        Err(e) => return Err(Error::new(format!("opening {}: {e}", path.display()))),
    };
    match problem {
        Unusable::Open(OpenError::Io(e)) => {
            return Err(Error::new(format!("reading {}: {e}", path.display())));
        }
        Unusable::Open(OpenError::Damaged(reason)) => warn!(
            "The {name} content image {} is unusable ({reason}). Baking it again.",
            path.display()
        ),
        Unusable::Stale => info!(
            "{} has changed since the {name} content image was baked. Baking it again.",
            source.describe()
        ),
        Unusable::Open(OpenError::Missing) => {}
    }
    // Checked through the file this process wrote, not the path: another
    // server with another tree at the same path shares the key and may
    // publish over it at any moment, and its image says nothing about ours.
    let file = bake_into(store, name, key, &path, bake)?;
    verify(file, &key, source).map_err(|problem| {
        Error::new(match problem {
            Unusable::Stale => format!(
                "{} changed while the {name} content image was baked from it",
                source.describe()
            ),
            Unusable::Open(e) => format!(
                "the {name} content image {} was unusable straight after baking ({}). \
                 Check the disk.",
                path.display(),
                reason(e)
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
        OpenError::Missing => "it vanished".into(),
        OpenError::Damaged(reason) => reason,
        OpenError::Io(e) => e.to_string(),
    }
}

/// Checks the image in `file` and that its source still holds what it was
/// baked from, and returns the file still open.
fn verify(file: fs::File, key: &[u8; 16], source: &dyn Source) -> Result<fs::File, Unusable> {
    let image = Checked::read(&file, key).map_err(Unusable::Open)?;
    let inputs = image
        .inputs()
        .ok_or_else(|| Unusable::Open(OpenError::Damaged("its input list is unreadable".into())))?;
    if replay(source, inputs) != Some(image.header.inputs_hash) {
        return Err(Unusable::Stale);
    }
    Ok(file)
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

/// Bakes the image, publishes it at `path` and returns the file written,
/// open for reading whatever is renamed over `path` since.
fn bake_into(
    store: &Store,
    name: &str,
    key: [u8; 16],
    path: &Path,
    bake: Bake,
) -> Result<fs::File, Error> {
    let started = Instant::now();
    let mut writer = Writer::new();
    let recorder = Recorder::new(&*store.source);
    // A baker meeting data it doesn't expect panics, as the build scripts
    // did. Turn that into an error the server can report.
    catch_unwind(AssertUnwindSafe(|| bake(&recorder, &mut writer)))
        .map_err(|_| Error::new(format!("baking {name} content panicked")))??;
    let (inputs, inputs_hash) = recorder.finish().map_err(|call| {
        Error::new(format!(
            "{} changed while the {name} content image was baked from it ({call} answered differently)",
            store.source.describe()
        ))
    })?;
    let bytes = writer.finish(key, store.source.id(), &inputs, inputs_hash)?;
    let file = publish(&store.dir, path, &bytes)
        .map_err(|e| Error::new(format!("{}: {e}", path.display())))?;
    info!(
        "Baked {name} content ({} KiB) in {:.2} s",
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
        let temporary = path.with_file_name(format!(
            "{name}.{}-{nanos:08x}-{attempt}.tmp",
            std::process::id()
        ));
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
