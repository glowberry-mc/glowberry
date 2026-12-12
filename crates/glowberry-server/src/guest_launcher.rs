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

    let home = env::var_os("GLOWBERRY_FABRIC_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("glowberry-fabric"));
    let libs = home.join("tier1-host/build/guest");
    let sdk = libs.join("tier1-host-0.1.0.jar");
    if !sdk.is_file() {
        return Err(format!(
            "Found {} Fabric jar(s). Set GLOWBERRY_FABRIC_HOME to a glowberry-fabric checkout built with ./gradlew :tier1-host:installGuest (missing {}).",
            mod_jars.len(),
            sdk.display()
        ));
    }
    let classpath = jar_files(&libs)?;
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
    let key = pack_cache_key(&mod_jars, &classpath)?;
    let cache = crate::content::cache_dir().join("fabric");
    let cached = cache.join(&key);
    let lib_path = cached.join("libglowberry_mods.so");
    if !cached.is_dir() {
        fs::create_dir_all(&cache).map_err(|e| format!("{}: {e}", cache.display()))?;
        let work = tempfile::tempdir_in(&cache).map_err(|e| format!("{}: {e}", cache.display()))?;
        let graal = env::var_os("GRAALVM_HOME").map(PathBuf::from);
        let java = graal
            .clone()
            .or_else(|| env::var_os("JAVA_HOME").map(PathBuf::from))
            .map_or_else(|| PathBuf::from("java"), |dir| dir.join("bin/java"));
        let mut cmd = Command::new(&java);
        cmd.arg("-cp")
            .arg(env::join_paths(&classpath).map_err(|e| e.to_string())?)
            .arg("dev.glowberry.tier1.host.Tier1Builder")
            .arg("--sdk")
            .arg(&sdk)
            .arg("--out")
            .arg(work.path());
        for jar in &mod_jars {
            cmd.arg("--jar").arg(jar);
        }
        for jar in &runtime {
            cmd.arg("--lib").arg(jar);
        }
        if let Some(dir) = &graal {
            cmd.arg("--graal").arg(dir);
        }
        for (key, flag) in [
            ("GLOWBERRY_NATIVE_GCC", "--gcc"),
            ("GLOWBERRY_NATIVE_ZLIB", "--zlib-lib"),
        ] {
            if let Some(value) = env::var_os(key) {
                cmd.arg(flag).arg(value);
            }
        }
        info!(mods = mod_jars.len(), cache = %key, "checking Fabric mods");
        // Inherit the builder's output so a long build shows progress and
        // an unsupported pack reports its blocking members immediately.
        let status = cmd.status().map_err(|e| {
            format!(
                "Cannot start {} for Fabric verification: {e}",
                java.display()
            )
        })?;
        match status.code() {
            Some(0) => {}
            Some(20) => {
                return Err(
                    "This pack requires Tier 2. Glowberry cannot run that tier yet.".into(),
                );
            }
            _ => return Err(format!("Fabric guest build failed ({status})")),
        }
        let tier = read_tier(work.path())?;
        if tier == "TIER_1" && !work.path().join("libglowberry_mods.so").is_file() {
            return Err("Tier 1 needs a native guest. Set GRAALVM_HOME to GraalVM 25 with native-image installed.".into());
        }
        if tier != "TIER_0" && tier != "TIER_1" {
            return Err(format!("Unexpected tier from Fabric builder: {tier}"));
        }
        // A failed or concurrent build cannot expose a partially linked library.
        let publish = tempfile::tempdir_in(&cache).map_err(|e| e.to_string())?;
        for name in ["tier.txt", "verdict.json", "libglowberry_mods.so"] {
            let source = work.path().join(name);
            if source.is_file() {
                fs::rename(&source, publish.path().join(name)).map_err(|e| e.to_string())?;
            }
        }
        if let Err(e) = fs::rename(publish.path(), &cached)
            && !cached.is_dir()
        {
            return Err(format!("publishing {}: {e}", cached.display()));
        }
    }
    match read_tier(&cached)?.as_str() {
        "TIER_0" => {
            info!(cache = %key, "Fabric Tier 0, no server entrypoints");
            Ok(LaunchPlan::PureRust)
        }
        "TIER_1" if lib_path.is_file() => {
            info!(cache = %key, mods = mod_jars.len(), "Fabric Tier 1, Rust gameplay with one native guest");
            Ok(LaunchPlan::Tier1 {
                lib_path,
                config_dir,
                world_dir: world_dir.to_owned(),
            })
        }
        _ => Err(format!("Incomplete Fabric cache at {}", cached.display())),
    }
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

fn pack_cache_key(mods: &[PathBuf], tools: &[PathBuf]) -> Result<String, String> {
    let mut hash = Sha256::new();
    hash.update(b"glowberry-tier1-v2\0");
    hash.update(VERSION_NAME.as_bytes());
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
    fn cache_key_is_deterministic_and_sensitive_to_contents() {
        let dir = tempfile::tempdir().unwrap();
        let jar = dir.path().join("demo.jar");
        write_zip(
            &jar,
            &[("fabric.mod.json", br#"{"id":"demo","version":"1.0"}"#)],
        );
        let k1 = pack_cache_key(std::slice::from_ref(&jar), &[]).unwrap();
        let k2 = pack_cache_key(std::slice::from_ref(&jar), &[]).unwrap();
        assert_eq!(k1, k2);
        let host = dir.path().join("host.jar");
        fs::write(&host, "sdk-1").unwrap();
        let with_host =
            || pack_cache_key(std::slice::from_ref(&jar), std::slice::from_ref(&host)).unwrap();
        let first = with_host();
        fs::write(&host, "sdk-2").unwrap();
        assert_ne!(first, with_host());

        write_zip(
            &jar,
            &[("fabric.mod.json", br#"{"id":"demo","version":"1.1"}"#)],
        );
        let k3 = pack_cache_key(&[jar], &[]).unwrap();
        assert_ne!(k1, k3);
    }
}
