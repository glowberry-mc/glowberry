//! Only the sibling compiler's output can enter the private native code cache.

use std::{
    fmt::Write as _,
    fs::{File, Permissions},
    io::{Read, Write},
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

use rustix::{
    fs::{Mode, OFlags, mkdirat, open, openat, renameat, unlinkat},
    io::Errno,
    process::geteuid,
};
use sha2::{Digest, Sha256};
use wasmtime::{Engine, Module, Result, bail};

#[path = "../../../../../tools/glowberry-plugc/src/engine.rs"]
mod engine;

const DIRECTORY: OFlags = OFlags::DIRECTORY
    .union(OFlags::RDONLY)
    .union(OFlags::NOFOLLOW)
    .union(OFlags::CLOEXEC);
const INPUT: OFlags = OFlags::RDONLY
    .union(OFlags::NOFOLLOW)
    .union(OFlags::NONBLOCK)
    .union(OFlags::CLOEXEC);

pub(super) fn prepare(dir: &Path, name: &str, engine: Option<&Engine>) -> Result<Option<Module>> {
    let folder = match open(dir, DIRECTORY, Mode::empty()) {
        Ok(fd) => File::from(fd),
        Err(Errno::NOENT) => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    let source = match openat(&folder, format!("{name}.wasm"), INPUT, Mode::empty()) {
        Ok(fd) => File::from(fd),
        Err(Errno::NOENT) => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    let metadata = source.metadata()?;
    if !metadata.is_file() || metadata.len() > engine::MAX_WASM_BYTES as u64 {
        bail!("plugin must be a regular file of at most 1 MiB");
    }
    let mut wasm = Vec::with_capacity(metadata.len() as usize);
    source
        .take(engine::MAX_WASM_BYTES as u64 + 1)
        .read_to_end(&mut wasm)?;
    if wasm.len() > engine::MAX_WASM_BYTES {
        bail!("plugin exceeds 1 MiB");
    }

    let cache = cache_dir(&folder)?;
    let key = cache_key(&wasm);
    let engine = match engine {
        Some(engine) => engine.clone(),
        None => runtime_engine()?,
    };
    if let Some(file) = cached_file(&cache, &key)?
        && let Ok(module) = load(&engine, file)
    {
        return Ok(Some(module));
    }
    compile(&cache, &key, &wasm)?;
    let Some(file) = cached_file(&cache, &key)? else {
        bail!("compiled plugin disappeared from the cache");
    };
    Ok(Some(load(&engine, file)?))
}

#[cfg(test)]
thread_local! {
    pub(super) static ENGINE_CREATIONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn runtime_engine() -> Result<Engine> {
    let config = engine::config()?;
    #[cfg(test)]
    let config = {
        ENGINE_CREATIONS.set(ENGINE_CREATIONS.get() + 1);
        let mut config = config;
        config.enable_compiler(false);
        config
    };
    Engine::new(&config)
}

fn cache_dir(folder: &File) -> Result<File> {
    match mkdirat(folder, ".cache", Mode::RUSR | Mode::WUSR | Mode::XUSR) {
        Ok(()) | Err(Errno::EXIST) => {}
        Err(error) => return Err(error.into()),
    }
    let cache = File::from(openat(folder, ".cache", DIRECTORY, Mode::empty())?);
    let metadata = cache.metadata()?;
    if metadata.uid() != geteuid().as_raw() || metadata.mode() & 0o077 != 0 {
        bail!("plugins/.cache must be owned by the server user and private (mode 0700)");
    }
    Ok(cache)
}

fn cache_key(wasm: &[u8]) -> String {
    let mut hash = Sha256::new();
    hash.update(b"glowberry-plugc\0");
    // The manifest pins the exact Wasmtime version, so an update recompiles.
    hash.update(include_str!("../../../Cargo.toml"));
    hash.update([0]);
    hash.update(target_lexicon::HOST.to_string());
    hash.update([0]);
    hash.update(include_str!(
        "../../../../../tools/glowberry-plugc/src/engine.rs"
    ));
    hash.update([0]);
    hash.update(wasm);
    let mut key = String::with_capacity(70);
    for byte in hash.finalize() {
        write!(key, "{byte:02x}").unwrap();
    }
    key.push_str(".cwasm");
    key
}

fn cached_file(cache: &File, key: &str) -> Result<Option<File>> {
    let file = match openat(cache, key, INPUT, Mode::empty()) {
        Ok(fd) => File::from(fd),
        Err(Errno::NOENT) => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    let metadata = file.metadata()?;
    if !metadata.is_file()
        || metadata.uid() != geteuid().as_raw()
        || metadata.mode() & 0o277 != 0
        || metadata.len() > engine::MAX_COMPILED_BYTES
    {
        bail!("invalid native plugin cache entry {key}");
    }
    Ok(Some(file))
}

#[allow(unsafe_code)]
fn load(engine: &Engine, file: File) -> Result<Module> {
    // The cache and opened inode are private to the trusted server user.
    // The helper writes a fresh file and publishes it atomically. Published
    // files are read-only and are never edited in place, even on reload.
    unsafe { Module::deserialize_open_file(engine, file) }
}

fn compile(cache: &File, key: &str, wasm: &[u8]) -> Result<()> {
    let executable = match crate::PLUGIN_COMPILER_STOCK.get() {
        Some(stock) => PathBuf::from(stock),
        None => std::env::current_exe()?,
    };
    let helper = executable.with_file_name("glowberry-plugc");
    let temporary = format!(".{}.tmp", uuid::Uuid::new_v4());
    let artifact = File::from(openat(
        cache,
        temporary.as_str(),
        OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::CLOEXEC,
        Mode::RUSR | Mode::WUSR,
    )?);

    let result = (|| {
        let mut child = Command::new(&helper)
            .stdin(Stdio::piped())
            .stdout(artifact.try_clone()?)
            .spawn()
            .map_err(|error| wasmtime::format_err!("starting {}: {error}", helper.display()))?;
        let write = child.stdin.take().expect("piped stdin").write_all(wasm);
        if !child.wait()?.success() {
            bail!("glowberry-plugc failed");
        }
        write?;
        artifact.set_permissions(Permissions::from_mode(0o400))?;
        renameat(cache, temporary.as_str(), cache, key)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = unlinkat(cache, temporary.as_str(), rustix::fs::AtFlags::empty());
    }
    result
}

#[cfg(test)]
pub(super) fn install_test_module(dir: &Path, name: &str, wat: &str) {
    std::fs::create_dir_all(dir).unwrap();
    let source = wat::parse_str(wat).unwrap();
    std::fs::write(dir.join(format!("{name}.wasm")), &source).unwrap();

    let compiler = Engine::new(&engine::config().unwrap()).unwrap();
    let compiled = compiler.precompile_module(&source).unwrap();
    let dir = File::open(dir).unwrap();
    let cache = cache_dir(&dir).unwrap();
    let temporary = format!(".{}.tmp", uuid::Uuid::new_v4());
    let mut file = File::from(
        openat(
            &cache,
            temporary.as_str(),
            OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::CLOEXEC,
            Mode::RUSR | Mode::WUSR,
        )
        .unwrap(),
    );
    file.write_all(&compiled).unwrap();
    file.set_permissions(Permissions::from_mode(0o400)).unwrap();
    renameat(&cache, temporary.as_str(), &cache, cache_key(&source)).unwrap();
}
