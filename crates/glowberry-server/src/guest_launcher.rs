//! Automatic discovery and tier selection for Java mod jars dropped in `mods/`.
//!
//! With no guest or jars installed there is no Java dependency.

use std::{
    env,
    fs::{self, File},
    io::Read,
    path::{Path, PathBuf},
    process::Command,
};

use glowberry_data::VERSION_NAME;
use sha2::{Digest, Sha256};
use tracing::info;

/// Result of inspecting `mods/` at server startup.
#[derive(Debug, Clone)]
pub(crate) enum LaunchPlan {
    /// No guest library needed (either no Java mod jars or all are Tier 0 data-only).
    PureRust,
    /// Load a Tier 1 native guest shared library on the game thread.
    Tier1 {
        lib_path: PathBuf,
        config_dir: PathBuf,
        world_dir: PathBuf,
    },
}

/// Inspects `GLOWBERRY_GUEST_LIB` and `mods/*.jar` to choose Tier 0, Tier 1 or Tier 2.
pub(crate) fn resolve(world_dir: &Path) -> Result<LaunchPlan, String> {
    let config_dir = env::var("GLOWBERRY_GUEST_CONFIG")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("config"));

    // Explicit manual library path (used for direct testing or pre-built deployments).
    if let Ok(path) = env::var("GLOWBERRY_GUEST_LIB")
        && !path.is_empty()
    {
        let lib_path = PathBuf::from(&path);
        if !lib_path.is_file() {
            return Err(format!(
                "GLOWBERRY_GUEST_LIB points to missing file: {}",
                lib_path.display()
            ));
        }
        info!(path = %lib_path.display(), "Fabric Tier 1, Rust gameplay with a prebuilt native guest");
        return Ok(LaunchPlan::Tier1 {
            lib_path: lib_path
                .canonicalize()
                .map_err(|e| format!("{}: {e}", lib_path.display()))?,
            config_dir,
            world_dir: world_dir.to_path_buf(),
        });
    }

    let mods_dir = Path::new(crate::packs::MODS_DIR);
    let mod_jars = find_fabric_jars(mods_dir)?;
    if mod_jars.is_empty() {
        return Ok(LaunchPlan::PureRust);
    }

    for jar in &mod_jars {
        info!(path = %jar.display(), "found Fabric mod");
    }
    let home = env::var_os("GLOWBERRY_FABRIC_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("glowberry-fabric"));
    let libs = home.join("tier1-host/build/guest");
    let classpath = jar_files(&libs)?;
    let sdk = host_jar(&classpath).ok_or_else(|| format!(
        "Expected one tier1-host-*.jar in {}. Set GLOWBERRY_FABRIC_HOME to a checkout built with ./gradlew :tier1-host:installGuest.",
        libs.display()
    ))?;
    // The verifier and weaver run only during the build. The SDK itself
    // is replaced by its woven copy on the native compiler's classpath.
    let mut runtime = Vec::new();
    for jar in &classpath {
        if !jar
            .file_name()
            .is_some_and(|name| name.as_encoded_bytes().starts_with(b"tier1-"))
        {
            runtime.push(jar.clone());
        }
    }
    let compiler = env::var_os("GLOWBERRY_NATIVE_GCC").unwrap_or_else(|| "gcc".into());
    let version = Command::new(&compiler)
        .arg("--version")
        .output()
        .ok()
        .filter(|v| v.status.success())
        .map(|v| v.stdout);
    let zlib = env::var_os("GLOWBERRY_NATIVE_ZLIB").unwrap_or_default();
    let key = pack_cache_key(
        &mod_jars,
        &classpath,
        &[
            compiler.as_encoded_bytes(),
            version.as_deref().unwrap_or_default(),
            zlib.as_encoded_bytes(),
        ],
    )?;
    let cache = crate::content::cache_dir().join("fabric");
    let cached = std::path::absolute(cache.join(&key)).map_err(|e| e.to_string())?;
    let lib_path = cached.join("libglowberry_mods.so");
    if !cached.is_dir() {
        fs::create_dir_all(&cache).map_err(|e| format!("{}: {e}", cache.display()))?;
        let work = tempfile::tempdir_in(&cache).map_err(|e| format!("{}: {e}", cache.display()))?;
        let graal = env::var_os("GRAALVM_HOME").map(PathBuf::from);
        let java = graal
            .clone()
            .or_else(|| env::var_os("JAVA_HOME").map(PathBuf::from))
            .map_or_else(|| PathBuf::from("java"), |dir| dir.join("bin/java"));
        let java_version = Command::new(&java).arg("-version").output().map_err(|e| {
            format!(
                "Fabric verification requires Java 25. Cannot run {} ({e})",
                java.display()
            )
        })?;
        if !java_version.status.success()
            || !is_java_25(&String::from_utf8_lossy(&java_version.stderr))
        {
            return Err(format!(
                "Fabric verification requires Java 25. Check {}",
                java.display()
            ));
        }
        info!(cache = %cached.display(), "checking Fabric pack before startup");
        let mut cmd = Command::new(&java);
        cmd.arg("-cp")
            .arg(env::join_paths(&classpath).map_err(|e| e.to_string())?)
            .arg("dev.glowberry.tier1.host.Tier1Builder")
            .arg("--sdk")
            .arg(sdk)
            .arg("--out")
            .arg(work.path());
        for jar in &mod_jars {
            cmd.arg("--jar").arg(jar);
        }
        for jar in &runtime {
            cmd.arg("--lib").arg(jar);
        }
        run_builder(
            Command::new(&java)
                .args(cmd.get_args())
                .arg("--verify-only"),
        )?;
        match read_tier(work.path())?.as_str() {
            "TIER_0" => {}
            "TIER_1" => {
                let graal = graal
                    .ok_or("Tier 1 needs GRAALVM_HOME pointing to GraalVM 25 with native-image")?;
                let native = graal.join("bin/native-image");
                if !native.is_file()
                    || !Command::new(&native)
                        .arg("--version")
                        .output()
                        .is_ok_and(|o| o.status.success())
                {
                    return Err(format!(
                        "Tier 1 needs a working GraalVM native-image at {}",
                        native.display()
                    ));
                }
                if version.is_none() {
                    return Err(format!(
                        "Tier 1 needs a C compiler. Check {} or set GLOWBERRY_NATIVE_GCC",
                        compiler.to_string_lossy()
                    ));
                }
                check_build_memory()?;
                info!(cache = %cached.display(), "Fabric Tier 1, Rust gameplay with a native guest. One-time build, about 90 seconds and 1.24 GiB peak RAM for the tested pack. Allow 4 GiB.");
                // Reuse the verified inputs. The builder validates again before weaving.
                cmd.arg("--graal").arg(graal);
                if let Some(path) = env::var_os("GLOWBERRY_NATIVE_GCC") {
                    cmd.arg("--gcc").arg(path);
                }
                if !zlib.is_empty() {
                    cmd.arg("--zlib-lib").arg(zlib);
                }
                run_builder(&mut cmd)?;
                if !work.path().join("libglowberry_mods.so").is_file() {
                    return Err("Tier 1 build did not produce a native guest".into());
                }
            }
            tier => return Err(format!("Unexpected tier from Fabric builder: {tier}")),
        }
        // A failed or concurrent build cannot expose a partially linked library.
        let publish = tempfile::tempdir_in(&cache).map_err(|e| e.to_string())?;
        for name in ["tier.txt", "verdict.json", "libglowberry_mods.so"] {
            let source = work.path().join(name);
            if source.is_file() {
                fs::rename(&source, publish.path().join(name)).map_err(|e| e.to_string())?;
            }
        }
        match fs::rename(publish.path(), &cached) {
            Ok(()) => {
                let _ = publish.keep();
            }
            Err(_) if cached.is_dir() => {} // Another builder published first.
            Err(e) => return Err(format!("publishing {}: {e}", cached.display())),
        }
    }
    match read_tier(&cached)?.as_str() {
        "TIER_0" => {
            info!(cache = %cached.display(), "Fabric Tier 0, no server entrypoints");
            Ok(LaunchPlan::PureRust)
        }
        "TIER_1" if lib_path.is_file() => {
            info!(cache = %cached.display(), mods = mod_jars.len(), "Fabric Tier 1, Rust gameplay with one native guest");
            Ok(LaunchPlan::Tier1 {
                lib_path,
                config_dir,
                world_dir: world_dir.to_owned(),
            })
        }
        _ => Err(format!("Incomplete Fabric cache at {}", cached.display())),
    }
}

fn host_jar(jars: &[PathBuf]) -> Option<&PathBuf> {
    let mut hosts = jars.iter().filter(|p| {
        p.file_name()
            .is_some_and(|n| n.as_encoded_bytes().starts_with(b"tier1-host-"))
    });
    let host = hosts.next()?;
    hosts.next().is_none().then_some(host)
}

fn is_java_25(output: &str) -> bool {
    output
        .lines()
        .filter_map(|line| line.split_once("version \""))
        .any(|(_, v)| v.split(['.', '"', '-', '+']).next() == Some("25"))
}

fn run_builder(cmd: &mut Command) -> Result<(), String> {
    let status = cmd
        .status()
        .map_err(|e| format!("Cannot start Fabric builder ({e})"))?;
    match status.code() {
        Some(0) => Ok(()),
        Some(20) => Err("This pack requires Tier 2. Glowberry cannot run that tier yet.".into()),
        _ => Err(format!("Fabric guest build failed ({status})")),
    }
}

fn check_build_memory() -> Result<(), String> {
    let available = fs::read_to_string("/proc/meminfo").ok().and_then(|info| {
        let line = info
            .lines()
            .find(|line| line.starts_with("MemAvailable:"))?;
        line.split_whitespace()
            .nth(1)?
            .parse::<u64>()
            .ok()?
            .checked_mul(1024)
    });
    let read_limit = |name| {
        fs::read_to_string(Path::new("/sys/fs/cgroup").join(name))
            .ok()?
            .trim()
            .parse::<u64>()
            .ok()
    };
    let allowance = read_limit("memory.max")
        .zip(read_limit("memory.current"))
        .map(|(limit, used)| limit.saturating_sub(used));
    let bytes = available.into_iter().chain(allowance).min().ok_or(
        "Cannot determine available RAM for Tier 1. Build on Linux or set GLOWBERRY_GUEST_LIB",
    )?;
    if bytes < 4 * 1024 * 1024 * 1024 {
        return Err(format!(
            "Tier 1 build needs 4 GiB available RAM ({} MiB available). Build elsewhere and set GLOWBERRY_GUEST_LIB",
            bytes / 1024 / 1024
        ));
    }
    Ok(())
}

fn read_tier(dir: &Path) -> Result<String, String> {
    let path = dir.join("tier.txt");
    fs::read_to_string(&path)
        .map(|s| s.trim().to_owned())
        .map_err(|e| format!("{}: {e}", path.display()))
}

fn jar_files(dir: &Path) -> Result<Vec<PathBuf>, String> {
    let mut jars = Vec::new();
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(jars),
        Err(e) => return Err(format!("{}: {e}", dir.display())),
    };
    for entry in entries {
        let path = entry.map_err(|e| e.to_string())?.path();
        if path.extension().is_some_and(|e| e == "jar") && path.is_file() {
            jars.push(path);
        }
    }
    jars.sort();
    Ok(jars)
}

fn find_fabric_jars(dir: &Path) -> Result<Vec<PathBuf>, String> {
    let jars = jar_files(dir)?;
    for jar in &jars {
        let file = File::open(jar).map_err(|e| format!("{}: {e}", jar.display()))?;
        let archive = zip::ZipArchive::new(file).map_err(|e| format!("{}: {e}", jar.display()))?;
        // Only inspect the central directory. A compressed manifest does not
        // require linking a second ZIP decompressor into the server.
        if !archive.file_names().any(|name| name == "fabric.mod.json") {
            return Err(format!(
                "{} has no fabric.mod.json. Only Fabric jars are supported.",
                jar.display()
            ));
        }
    }
    Ok(jars)
}

fn pack_cache_key(
    mods: &[PathBuf],
    tools: &[PathBuf],
    toolchain: &[&[u8]],
) -> Result<String, String> {
    let mut hash = Sha256::new();
    hash.update(b"glowberry-tier1-v3\0");
    for value in [
        VERSION_NAME.as_bytes(),
        env::consts::OS.as_bytes(),
        env::consts::ARCH.as_bytes(),
    ]
    .into_iter()
    .chain(toolchain.iter().copied())
    {
        hash.update((value.len() as u64).to_le_bytes());
        hash.update(value);
    }
    let mut buf = [0; 16 * 1024];
    for group in [mods, tools] {
        hash.update((group.len() as u64).to_le_bytes());
        for jar in group {
            let mut f = File::open(jar).map_err(|e| format!("{}: {e}", jar.display()))?;
            let name = jar.file_name().unwrap_or_default().as_encoded_bytes();
            hash.update((name.len() as u64).to_le_bytes());
            hash.update(name);
            hash.update(f.metadata().map_err(|e| e.to_string())?.len().to_le_bytes());
            loop {
                let n = f
                    .read(&mut buf)
                    .map_err(|e| format!("{}: {e}", jar.display()))?;
                if n == 0 {
                    break;
                }
                hash.update(&buf[..n]);
            }
        }
    }
    use std::fmt::Write;
    let mut key = String::with_capacity(64);
    for byte in hash.finalize() {
        write!(key, "{byte:02x}").unwrap();
    }
    Ok(key)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn write_zip(path: &Path, entries: &[(&str, &[u8])]) {
        let f = File::create(path).unwrap();
        let mut zw = zip::ZipWriter::new(f);
        let opts = zip::write::SimpleFileOptions::default();
        for (name, body) in entries {
            zw.start_file(*name, opts).unwrap();
            zw.write_all(body).unwrap();
        }
        zw.finish().unwrap();
    }

    #[test]
    fn discovers_only_fabric_jars_in_sorted_order() {
        let dir = tempfile::tempdir().unwrap();
        let plain_jar = dir.path().join("plain-lib.jar");
        let mod_b = dir.path().join("b-mod.jar");
        let mod_a = dir.path().join("a-mod.jar");
        write_zip(
            &plain_jar,
            &[("META-INF/MANIFEST.MF", b"Manifest-Version: 1.0\n")],
        );
        write_zip(
            &mod_b,
            &[("fabric.mod.json", br#"{"schemaVersion":1,"id":"b"}"#)],
        );
        write_zip(
            &mod_a,
            &[("fabric.mod.json", br#"{"schemaVersion":1,"id":"a"}"#)],
        );
        fs::write(dir.path().join("notes.txt"), b"ignored").unwrap();

        assert!(
            find_fabric_jars(dir.path())
                .unwrap_err()
                .contains("plain-lib.jar")
        );
        fs::remove_file(plain_jar).unwrap();
        let found = find_fabric_jars(dir.path()).unwrap();
        assert_eq!(found, vec![mod_a, mod_b]);
    }

    #[test]
    fn preflight_recognises_release_and_rejects_ambiguous_sdks() {
        assert!(is_java_25("openjdk version \"25.0.5\" 2026"));
        assert!(is_java_25("java version \"25\""));
        assert!(!is_java_25("openjdk version \"21.0.25\""));
        let jars = [
            "tier1-verifier-0.jar",
            "tier1-host-0.2.jar",
            "tier1-host-1.jar",
        ]
        .map(PathBuf::from);
        assert_eq!(host_jar(&jars[..2]), Some(&jars[1]));
        assert!(host_jar(&jars).is_none());
        assert_ne!(
            pack_cache_key(&[], &[], &[b"gcc1"]).unwrap(),
            pack_cache_key(&[], &[], &[b"gcc2"]).unwrap()
        );
    }

    #[test]
    fn cache_key_is_deterministic_and_sensitive_to_contents() {
        let dir = tempfile::tempdir().unwrap();
        let jar = dir.path().join("demo.jar");
        write_zip(
            &jar,
            &[("fabric.mod.json", br#"{"id":"demo","version":"1.0"}"#)],
        );
        let k1 = pack_cache_key(std::slice::from_ref(&jar), &[], &[]).unwrap();
        let k2 = pack_cache_key(std::slice::from_ref(&jar), &[], &[]).unwrap();
        assert_eq!(k1, k2);
        let host = dir.path().join("host.jar");
        fs::write(&host, "sdk-1").unwrap();
        let with_host = || {
            pack_cache_key(std::slice::from_ref(&jar), std::slice::from_ref(&host), &[]).unwrap()
        };
        let first = with_host();
        fs::write(&host, "sdk-2").unwrap();
        assert_ne!(first, with_host());

        write_zip(
            &jar,
            &[("fabric.mod.json", br#"{"id":"demo","version":"1.1"}"#)],
        );
        let k3 = pack_cache_key(&[jar], &[], &[]).unwrap();
        assert_ne!(k1, k3);
    }
}
