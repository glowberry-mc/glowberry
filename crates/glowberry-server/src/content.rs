//! Checks the content images before the world opens. The pinned server jar
//! is only opened when an image needs baking. Each image is read into
//! memory when its content is first used.

mod jar;

use std::{
    env,
    ffi::OsString,
    fs,
    io::{self, Cursor, Write as _},
    path::{Path, PathBuf},
};

use glowberry_bake::{DirSource, JarSource, LayeredSource, MemorySource, Source, Spec};
use glowberry_data::{SERVER_JAR_SHA1, VERSION_NAME};

/// Ordinary registry packs only affect data. Biomes also supply terrain and features.
const DATA: usize = 1;
const IMAGES: &[Spec] = &[
    glowberry_data::IMAGE,
    glowberry_terrain::IMAGE,
    glowberry_features::IMAGE,
    glowberry_structures::IMAGE,
];

#[derive(Clone, Copy)]
pub(super) struct AcceptedEula(());

pub fn bake(
    eula: AcceptedEula,
    mut args: impl Iterator<Item = OsString>,
    linked: Option<&crate::LinkedBuild>,
) -> Result<(), String> {
    let jar = match args.next().as_deref() {
        None => None,
        Some(arg) if arg == "--jar" => {
            Some(args.next().ok_or("Usage: glowberry bake [--jar <path>]")?)
        }
        Some(_) => return Err("Usage: glowberry bake [--jar <path>]".into()),
    };
    if args.next().is_some() {
        return Err("Usage: glowberry bake [--jar <path>]".into());
    }
    open(eula, jar, linked, None)
}

type ModZip = JarSource<Cursor<&'static [u8]>>;

pub(crate) fn cache_dir() -> PathBuf {
    env::var_os("GLOWBERRY_CACHE")
        .map_or_else(|| PathBuf::from("cache"), PathBuf::from)
        .join(VERSION_NAME)
}

pub(super) fn build_jar(eula: AcceptedEula) -> Result<fs::File, String> {
    let cache = cache_dir();
    let requested = env::var_os("GLOWBERRY_SERVER_JAR");
    jar::get(eula, &cache, requested.as_deref().map(Path::new)).map(|(file, _)| file)
}

/// Read the trusted definitions before checking any pack image.
pub(crate) fn generation_source() -> Result<Box<dyn Source>, String> {
    if let Some(data) = env::var_os("GLOWBERRY_DATA_DIR") {
        return Ok(Box::new(
            DirSource::new(Path::new(&data)).map_err(|e| e.to_string())?,
        ));
    }
    let jar = env::var_os("GLOWBERRY_SERVER_JAR");
    open_jar(
        require_eula()?,
        &cache_dir(),
        jar.as_deref().map(Path::new),
        None,
        None,
    )
    .map_err(|e| e.to_string())
}

fn mod_zip(linked: &crate::LinkedBuild) -> io::Result<ModZip> {
    ModZip::new(
        Cursor::new(linked.content),
        "compiled mod data".into(),
        linked.content_digest,
    )
}

pub(crate) struct Overlay {
    pub files: MemorySource,
    pub images: &'static [Spec],
}

impl Overlay {
    pub fn new(files: MemorySource, paths: impl Iterator<Item = impl AsRef<str>>) -> Self {
        let mut count = DATA;
        for path in paths {
            match path
                .as_ref()
                .strip_prefix("data/")
                .and_then(|p| p.split_once('/'))
                .and_then(|(_, p)| p.strip_prefix("worldgen/"))
                .and_then(|p| p.split_once('/'))
            {
                Some(("noise_settings" | "density_function" | "noise", _)) => count = count.max(2),
                Some(("feature" | "placed_feature" | "biome" | "carver", _)) => {
                    count = count.max(3)
                }
                Some(_) => count = IMAGES.len(),
                None => {}
            }
        }
        Self {
            files,
            images: &IMAGES[..count],
        }
    }
}

pub fn open(
    eula: AcceptedEula,
    explicit_jar: Option<OsString>,
    linked: Option<&crate::LinkedBuild>,
    packs: Option<Overlay>,
) -> Result<(), String> {
    let cache = cache_dir();
    jar::remove_stale_downloads(&cache);
    let images = match linked {
        Some(linked) => cache.join(format!("mods-{}", linked.key)),
        None => cache.clone(),
    }
    .join(glowberry_bake::build_key(IMAGES));
    if explicit_jar.is_none()
        && let Some(data) = env::var_os("GLOWBERRY_DATA_DIR")
    {
        return open_generated(&images, Path::new(&data), linked, packs);
    }

    let requested = explicit_jar.or_else(|| env::var_os("GLOWBERRY_SERVER_JAR"));
    let base_id = JarSource::<fs::File>::identity(SERVER_JAR_SHA1);
    let id = linked.map_or(base_id, |linked| {
        LayeredSource::<JarSource<fs::File>, ModZip>::identity(
            base_id,
            ModZip::identity(linked.content_digest),
        )
    });
    let requested = requested.as_deref().map(Path::new);
    let check = |specs, id, packs| {
        glowberry_bake::check_pinned(&images, specs, id, || {
            open_jar(eula, &cache, requested, linked, packs)
        })
        .map_err(|e| e.to_string())
    };
    let Some(Overlay {
        files: packs,
        images: affected,
    }) = packs
    else {
        return check(IMAGES, id, None);
    };
    let with_packs = LayeredSource::<JarSource<fs::File>, MemorySource>::identity(id, packs.id());
    check(&IMAGES[affected.len()..], id, None)?;
    check(affected, with_packs, Some(packs))
}

/// Keep the jar reader's stack off the cached startup path.
#[cold]
#[inline(never)]
fn open_jar(
    eula: AcceptedEula,
    cache: &Path,
    requested: Option<&Path>,
    linked: Option<&crate::LinkedBuild>,
    packs: Option<MemorySource>,
) -> Result<Box<dyn Source>, glowberry_bake::Error> {
    let (file, path) = jar::get(eula, cache, requested).map_err(glowberry_bake::Error::new)?;
    let base = jar::source(cache, file, &path).map_err(glowberry_bake::Error::new)?;
    layered(base, linked, packs).map_err(|e| glowberry_bake::Error::new(e.to_string()))
}

fn layered<B: Source + 'static>(
    base: B,
    linked: Option<&crate::LinkedBuild>,
    packs: Option<MemorySource>,
) -> io::Result<Box<dyn Source>> {
    fn with_packs<S: Source + 'static>(base: S, packs: Option<MemorySource>) -> Box<dyn Source> {
        match packs {
            Some(overlay) => Box::new(LayeredSource { base, overlay }),
            None => Box::new(base),
        }
    }
    Ok(match linked {
        Some(linked) => with_packs(
            LayeredSource {
                base,
                overlay: mod_zip(linked)?,
            },
            packs,
        ),
        None => with_packs(base, packs),
    })
}

#[cold]
fn open_generated(
    images: &Path,
    data: &Path,
    linked: Option<&crate::LinkedBuild>,
    packs: Option<Overlay>,
) -> Result<(), String> {
    let source = DirSource::new(data).map_err(|e| e.to_string())?;
    let version = source.json("version.json").map_err(|e| e.to_string())?;
    let version = version["name"].as_str().unwrap_or("an unknown version");
    if version != VERSION_NAME {
        return Err(format!(
            "{} holds Minecraft {version}'s data, but this build of Glowberry is for {VERSION_NAME}",
            data.display(),
        ));
    }
    let check = |specs, base, packs| {
        let source = layered(base, linked, packs).map_err(|e| e.to_string())?;
        glowberry_bake::check(images, specs, source.as_ref()).map_err(|e| e.to_string())
    };
    let Some(Overlay {
        files: packs,
        images: affected,
    }) = packs
    else {
        return check(IMAGES, source, None);
    };
    check(&IMAGES[affected.len()..], source, None)?;
    let source = DirSource::new(data).map_err(|e| e.to_string())?;
    check(affected, source, Some(packs))
}

pub fn require_eula() -> Result<AcceptedEula, String> {
    if env::var("GLOWBERRY_EULA").is_ok_and(|value| value.eq_ignore_ascii_case("true")) {
        return Ok(AcceptedEula(()));
    }
    check_eula(Path::new("eula.txt"))
}

#[cold]
fn check_eula(path: &Path) -> Result<AcceptedEula, String> {
    let problem = match read_eula(path) {
        Ok(true) => return Ok(AcceptedEula(())),
        Ok(false) => None,
        Err(e) => Some(e),
    };
    let mut message = format!(
        "Glowberry needs Minecraft {VERSION_NAME}'s data from Mojang's server jar.\n\
         You must agree to the Minecraft EULA first (https://aka.ms/MinecraftEULA).\n\
         Set eula=true in eula.txt, or GLOWBERRY_EULA=true, and start again."
    );
    if let Some(problem) = problem {
        message.push('\n');
        message.push_str(&problem);
    }
    Err(message)
}

fn read_eula(path: &Path) -> Result<bool, String> {
    match fs::read(path) {
        Ok(contents) => Ok(String::from_utf8_lossy(&contents)
            .lines()
            .rev()
            .find_map(|line| {
                let line = line.trim_start();
                if line.starts_with(['#', '!']) {
                    return None;
                }
                let (key, rest) =
                    line.split_at(line.find(['=', ':', ' ', '\t']).unwrap_or(line.len()));
                let rest = rest.trim_start();
                (key == "eula").then(|| rest.strip_prefix(['=', ':']).unwrap_or(rest).trim_start())
            })
            .is_some_and(|value| value.eq_ignore_ascii_case("true"))),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            let mut options = fs::OpenOptions::new();
            match options.write(true).create_new(true).open(path) {
                Ok(mut file) => file
                    .write_all(
                        b"#By changing the setting below to TRUE you are indicating your agreement to our EULA (https://aka.ms/MinecraftEULA).\neula=false\n",
                    )
                    .map_err(|e| format!("writing {}: {e}", path.display()))?,
                // Another process sharing this working directory created it.
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(format!("creating {}: {e}", path.display())),
            }
            Ok(false)
        }
        Err(e) => Err(format!("reading {}: {e}", path.display())),
    }
}

/// Damage only the subprocess test's private cache. Keep the length so the
/// deferred brewing section fails its checksum when first read.
#[cfg(test)]
pub(crate) fn damage_test_image() {
    let build = cache_dir().join(glowberry_bake::build_key(IMAGES));
    let data = fs::read_dir(build)
        .unwrap()
        .map(|entry| entry.unwrap())
        .find(|entry| entry.file_name().to_string_lossy().starts_with("data-"))
        .unwrap();
    let len = data.metadata().unwrap().len();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(data.path(), fs::Permissions::from_mode(0o600)).unwrap();
    }
    fs::File::create(data.path()).unwrap().set_len(len).unwrap();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn eula_instructions_survive_a_failed_file_creation() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("missing/eula.txt");
        let Err(message) = check_eula(&path) else {
            panic!("accepted an absent EULA");
        };
        assert!(
            message.contains("https://aka.ms/MinecraftEULA"),
            "{message}"
        );
        assert!(message.contains("GLOWBERRY_EULA=true"), "{message}");
        assert!(
            message.contains(&format!("creating {}", path.display())),
            "{message}"
        );
    }
}
