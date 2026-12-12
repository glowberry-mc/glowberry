//! Automatic discovery and tier selection for Java mod jars dropped in `mods/`.
//!
//! Stays completely dormant when `mods/` has no Java mod jars and
//! `GLOWBERRY_GUEST_LIB` is unset, adding zero memory and zero startup delay to
//! plain Glowberry.

use std::{
    env,
    fs::{self, File},
    io::Read,
    path::{Path, PathBuf},
    process::Command,
};

use glowberry_data::VERSION_NAME;
use sha2::{Digest, Sha256};
use tracing::{info, warn};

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
            lib_path,
            config_dir,
            world_dir: world_dir.to_path_buf(),
        });
    }

    let mods_dir = Path::new(crate::packs::MODS_DIR);
    let mod_jars = find_fabric_jars(mods_dir)?;
    if mod_jars.is_empty() {
        return Ok(LaunchPlan::PureRust);
    }

    let key = pack_cache_key(&mod_jars)?;
    let cache_dir = PathBuf::from("cache").join("fabric").join(&key);
    let tier_file = cache_dir.join("tier.txt");
    let lib_file = cache_dir.join("libglowberry_mods.so");

    if tier_file.is_file() {
        let tier = fs::read_to_string(&tier_file)
            .unwrap_or_default()
            .trim()
            .to_owned();
        if tier == "TIER_0" {
            info!(
                mods = mod_jars.len(),
                cache = %key,
                "Fabric mods: Tier 0 (pure Rust, data-only or subsumed jars, 0 MiB Java)"
            );
            return Ok(LaunchPlan::PureRust);
        }
        if tier == "TIER_1" && lib_file.is_file() {
            info!(
                mods = mod_jars.len(),
                cache = %key,
                lib = %lib_file.display(),
                "Fabric mode: Tier 1 (Glowberry Rust base + cached native guest isolate)"
            );
            return Ok(LaunchPlan::Tier1 {
                lib_path: lib_file,
                config_dir,
                world_dir: world_dir.to_path_buf(),
            });
        }
    }

    // Cache miss: locate the external tier1 builder (glowberry-fabric).
    let fabric_home = find_fabric_home().ok_or_else(|| {
        format!(
            "Found {} Fabric jar(s) in mods/, but glowberry-fabric is not configured. \
             Set GLOWBERRY_FABRIC_HOME to a built glowberry-fabric checkout (or GLOWBERRY_GUEST_LIB to a pre-built library).",
            mod_jars.len()
        )
    })?;

    let java_bin = find_java_bin().ok_or_else(|| {
        "Cannot verify or build Fabric mods: Java 25 (`java`) not found in PATH or GRAALVM_HOME."
            .to_owned()
    })?;

    let host_jar = fabric_home.join("tier1-host/build/libs/tier1-host-0.1.0.jar");
    let verifier_jar = fabric_home.join("tier1-verifier/build/libs/tier1-verifier-0.1.0.jar");
    let weaver_jar = fabric_home.join("tier1-weaver/build/libs/tier1-weaver-0.1.0.jar");
    for jar in [&host_jar, &verifier_jar, &weaver_jar] {
        if !jar.is_file() {
            return Err(format!(
                "glowberry-fabric build artefact missing: {}. Build glowberry-fabric first.",
                jar.display()
            ));
        }
    }

    let graal_home = env::var("GRAALVM_HOME").ok().map(PathBuf::from);
    if let Some(ref g) = graal_home {
        if !g.join("bin/native-image").is_file() {
            return Err(format!(
                "GRAALVM_HOME={} does not contain bin/native-image; cannot build Tier 1 native library.",
                g.display()
            ));
        }
    } else {
        warn!(
            "GRAALVM_HOME is unset; running static tier verifier only (set GRAALVM_HOME to build Tier 1 native libraries)"
        );
    }

    info!(
        mods = mod_jars.len(),
        cache = %cache_dir.display(),
        "Found Fabric jar(s) in mods/; verifying tier and building one-time Tier 1 cache (~1 to 2 min, ~1.1 GiB builder RAM)"
    );
    fs::create_dir_all(&cache_dir)
        .map_err(|e| format!("failed to create {}: {e}", cache_dir.display()))?;

    let mut cp_parts = vec![
        host_jar.display().to_string(),
        verifier_jar.display().to_string(),
        weaver_jar.display().to_string(),
    ];
    let mut extra_libs = Vec::new();
    if let Ok(libs) = env::var("GLOWBERRY_FABRIC_LIBS") {
        for part in libs.split(':').filter(|p| !p.is_empty()) {
            cp_parts.push(part.to_owned());
            extra_libs.push(part.to_owned());
        }
    }

    let mut cmd = Command::new(java_bin);
    cmd.arg("-cp")
        .arg(cp_parts.join(":"))
        .arg("dev.glowberry.tier1.host.Tier1Builder")
        .arg("--sdk")
        .arg(&host_jar)
        .arg("--mods")
        .arg(mods_dir)
        .arg("--out")
        .arg(&cache_dir);
    for lib in &extra_libs {
        cmd.arg("--lib").arg(lib);
    }
    if let Some(ref g) = graal_home {
        cmd.arg("--graal").arg(g);
    } else {
        cmd.arg("--skip-native");
    }
    if let Ok(gcc) = env::var("GLOWBERRY_NATIVE_GCC")
        && !gcc.is_empty()
    {
        cmd.arg("--gcc").arg(gcc);
    }
    if let Ok(zlib) = env::var("GLOWBERRY_NATIVE_ZLIB")
        && !zlib.is_empty()
    {
        cmd.arg("--zlib-lib").arg(zlib);
    }

    let output = cmd
        .output()
        .map_err(|e| format!("failed to run Tier 1 builder: {e}"))?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    for line in stdout.lines() {
        info!(target: "glowberry::fabric", "{line}");
    }
    for line in stderr.lines() {
        warn!(target: "glowberry::fabric", "{line}");
    }

    match output.status.code() {
        Some(0) => {
            let tier = fs::read_to_string(&tier_file)
                .unwrap_or_default()
                .trim()
                .to_owned();
            if tier == "TIER_0" {
                info!(
                    mods = mod_jars.len(),
                    "Fabric mods: Tier 0 (pure Rust, 0 MiB Java)"
                );
                Ok(LaunchPlan::PureRust)
            } else if lib_file.is_file() {
                info!(
                    mods = mod_jars.len(),
                    lib = %lib_file.display(),
                    "Fabric mode: Tier 1 (Glowberry Rust base + native guest isolate)"
                );
                Ok(LaunchPlan::Tier1 {
                    lib_path: lib_file,
                    config_dir,
                    world_dir: world_dir.to_path_buf(),
                })
            } else {
                Err("Tier 1 verification succeeded, but GRAALVM_HOME was not set to build libglowberry_mods.so.".to_owned())
            }
        }
        Some(20) => Err(format!(
            "Tier 1 unavailable for this mod pack (automatically promoted to Tier 2).\n{stdout}\
             Build a Tier 2 frozen guest image with glowberry-fabric to run these mods."
        )),
        code => Err(format!(
            "Tier 1 builder failed (exit {code:?}):\n{stdout}\n{stderr}"
        )),
    }
}

fn find_fabric_jars(mods_dir: &Path) -> Result<Vec<PathBuf>, String> {
    if !mods_dir.is_dir() {
        return Ok(Vec::new());
    }
    let mut jars = Vec::new();
    let entries = fs::read_dir(mods_dir)
        .map_err(|e| format!("failed to read {}: {e}", mods_dir.display()))?;
    for entry in entries {
        let entry = entry.map_err(|e| format!("failed to read mods/ entry: {e}"))?;
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("jar") || !path.is_file() {
            continue;
        }
        let Ok(file) = File::open(&path) else {
            continue;
        };
        let Ok(mut archive) = zip::ZipArchive::new(file) else {
            continue;
        };
        if archive.by_name("fabric.mod.json").is_ok() {
            jars.push(path);
        }
    }
    jars.sort();
    Ok(jars)
}

fn pack_cache_key(jars: &[PathBuf]) -> Result<String, String> {
    let mut hasher = Sha256::new();
    hasher.update(b"glowberry-tier1-v2\0");
    hasher.update(VERSION_NAME.as_bytes());
    hasher.update(b"\0");
    let mut buf = [0u8; 16384];
    for jar in jars {
        let name = jar
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("mod.jar");
        hasher.update(name.as_bytes());
        hasher.update(b"\0");
        let mut f =
            File::open(jar).map_err(|e| format!("failed to open {}: {e}", jar.display()))?;
        loop {
            let n = f
                .read(&mut buf)
                .map_err(|e| format!("failed to read {}: {e}", jar.display()))?;
            if n == 0 {
                break;
            }
            hasher.update(&buf[..n]);
        }
    }
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(16);
    for b in &digest[..8] {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{b:02x}");
    }
    Ok(hex)
}

fn find_fabric_home() -> Option<PathBuf> {
    if let Ok(v) = env::var("GLOWBERRY_FABRIC_HOME")
        && !v.is_empty()
    {
        let p = PathBuf::from(v);
        if p.is_dir() {
            return Some(p);
        }
    }
    [
        PathBuf::from("glowberry-fabric"),
        PathBuf::from("../glowberry-fabric"),
    ]
    .into_iter()
    .find(|candidate| candidate.join("tier1-host").is_dir())
}

fn find_java_bin() -> Option<PathBuf> {
    if let Ok(g) = env::var("GRAALVM_HOME")
        && !g.is_empty()
    {
        let p = PathBuf::from(g).join("bin/java");
        if p.is_file() {
            return Some(p);
        }
    }
    if let Ok(j) = env::var("JAVA_HOME")
        && !j.is_empty()
    {
        let p = PathBuf::from(j).join("bin/java");
        if p.is_file() {
            return Some(p);
        }
    }
    Some(PathBuf::from("java"))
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
        let k1 = pack_cache_key(std::slice::from_ref(&jar)).unwrap();
        let k2 = pack_cache_key(std::slice::from_ref(&jar)).unwrap();
        assert_eq!(k1, k2);
        assert_eq!(k1.len(), 16);

        write_zip(
            &jar,
            &[("fabric.mod.json", br#"{"id":"demo","version":"1.1"}"#)],
        );
        let k3 = pack_cache_key(&[jar]).unwrap();
        assert_ne!(k1, k3);
    }
}
