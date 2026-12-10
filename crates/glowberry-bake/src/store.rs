//! The image cache: where images live, how they're named, and baking one
//! when the wanted image isn't there.

use std::{
    fs,
    io::Write as _,
    panic::{AssertUnwindSafe, catch_unwind},
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock, PoisonError},
    time::Instant,
};

use bytemuck::Pod;
use tracing::{info, warn};
use xxhash_rust::xxh3::xxh3_128;

use crate::{
    Error, Source, View, Writer,
    image::{Image, OpenError},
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
/// the server can open every image at startup without running any of the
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

    /// The image's root record. Panics if the image can't be opened, which
    /// the server rules out at startup.
    pub fn get(&self) -> View<T> {
        *self
            .root
            .get_or_init(|| open(&self.spec).unwrap_or_else(|e| panic!("{e}")).root())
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

/// Opens an image for the configured source, baking it first if it isn't
/// in the cache or fails its check, and keeps it open: asking again returns
/// the same image. A damaged image is baked once more; a second failure
/// blames the disk.
pub fn open(spec: &Spec) -> Result<&'static Image, Error> {
    // One open at a time in a process, so an image is mapped once and two
    // threads never bake into the same temporary file. Other processes use
    // their own.
    static OPEN: Mutex<Vec<(&'static str, &'static Image)>> = Mutex::new(Vec::new());
    let mut open = OPEN.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some((_, image)) = open.iter().find(|(name, _)| *name == spec.name) {
        return Ok(image);
    }
    let image = open_or_bake(spec)?;
    open.push((spec.name, image));
    Ok(image)
}

fn open_or_bake(
    &Spec {
        name,
        fingerprint,
        bake,
    }: &Spec,
) -> Result<&'static Image, Error> {
    let store = store()?;
    let key = key(name, store.source.id(), fingerprint);
    let path = store.dir.join(file_name(name, &key));
    let mut baked = false;
    let mut damaged = false;
    loop {
        match Image::open(&path, &key) {
            Ok(image) => return Ok(image),
            Err(OpenError::Missing) if !baked => {}
            Err(OpenError::Damaged(reason)) if !damaged => {
                warn!(
                    "The {name} content image {} is unusable ({reason}). Baking it again.",
                    path.display()
                );
                remove(&path)?;
                damaged = true;
            }
            Err(OpenError::Missing) => {
                return Err(Error::new(format!(
                    "the {name} content image vanished from {} as soon as it was baked",
                    path.display()
                )));
            }
            Err(OpenError::Damaged(reason)) => {
                return Err(Error::new(format!(
                    "the {name} content image {} was unusable again straight after baking ({reason}). \
                     Check the disk.",
                    path.display()
                )));
            }
            Err(OpenError::Io(e)) => {
                return Err(Error::new(format!("opening {}: {e}", path.display())));
            }
        }
        bake_into(store, name, key, &path, bake)?;
        baked = true;
    }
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
    xxh3_128(&input).to_le_bytes()
}

fn file_name(name: &str, key: &[u8; 16]) -> String {
    let hex: String = key.iter().map(|b| format!("{b:02x}")).collect();
    format!("{name}-{hex}.bin")
}

fn bake_into(
    store: &Store,
    name: &str,
    key: [u8; 16],
    path: &Path,
    bake: Bake,
) -> Result<(), Error> {
    let started = Instant::now();
    let mut writer = Writer::new();
    // A baker meeting data it doesn't expect panics, as the build scripts
    // did. Turn that into an error the server can report.
    catch_unwind(AssertUnwindSafe(|| bake(&*store.source, &mut writer)))
        .map_err(|_| Error::new(format!("baking {name} content panicked")))??;
    let bytes = writer.finish(key, store.source.id())?;
    let io = |what: &str, e: std::io::Error| Error::new(format!("{what}: {e}"));
    fs::create_dir_all(&store.dir).map_err(|e| io(&store.dir.display().to_string(), e))?;
    // Written beside the image and renamed over it, so a reader sees all of
    // an image or none. Two processes baking at once rename identical bytes.
    let temporary = path.with_extension(format!("tmp.{}", std::process::id()));
    let write = || -> std::io::Result<()> {
        let mut file = fs::File::create(&temporary)?;
        file.write_all(&bytes)?;
        file.sync_all()?;
        let mut permissions = file.metadata()?.permissions();
        permissions.set_readonly(true);
        fs::set_permissions(&temporary, permissions)?;
        fs::rename(&temporary, path)?;
        // The rename itself is only durable once the directory is synced.
        #[cfg(unix)]
        fs::File::open(&store.dir)?.sync_all()?;
        Ok(())
    };
    if let Err(e) = write() {
        let _ = fs::remove_file(&temporary);
        return Err(io(&path.display().to_string(), e));
    }
    info!(
        "Baked {name} content ({} KiB) in {:.2} s",
        bytes.len() / 1024,
        started.elapsed().as_secs_f64()
    );
    remove_stale(&store.dir, name, path);
    Ok(())
}

/// Other keys' images of `name`: older bakers or sources. A process that
/// still maps one keeps its pages.
fn remove_stale(dir: &Path, name: &str, keep: &Path) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(file) = path.file_name().and_then(|f| f.to_str()) else {
            continue;
        };
        let stale = file
            .strip_prefix(name)
            .and_then(|rest| rest.strip_prefix('-'))
            .and_then(|rest| rest.strip_suffix(".bin"))
            .is_some_and(|hex| hex.len() == 32 && hex.bytes().all(|b| b.is_ascii_hexdigit()));
        if stale && path != keep {
            let _ = fs::remove_file(&path);
        }
    }
}

fn remove(path: &Path) -> Result<(), Error> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(Error::new(format!("removing {}: {e}", path.display()))),
    }
}
