//! Server launch definitions for `cargo xtask bench`.
//!
//! Adding another server later only requires adding a variant to [`Server`].

use std::{
    env, fs,
    os::unix::fs::symlink,
    path::{Path, PathBuf},
    process::Command,
};

use super::schema::{ServerInfo, file_sha1_opt};
use crate::{
    MC_VERSION, Result,
    process::{FLAT_GENERATOR_SETTINGS, ProcessLimits, write_ops_json},
};

/// Environment variables that can alter JVM heap, GC, flags or classpath.
const JVM_ENV_VARS: &[&str] = &[
    "JAVA_TOOL_OPTIONS",
    "JDK_JAVA_OPTIONS",
    "_JAVA_OPTIONS",
    "JAVA_OPTS",
    "IBM_JAVA_OPTIONS",
    "OPENJ9_JAVA_OPTIONS",
    "CLASSPATH",
    "_JAVA_AWT_WM_NONREPARENTING",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LevelType {
    Flat,
    Normal,
}

#[derive(Clone, Debug)]
pub(crate) struct WorldConfig {
    pub level_type: LevelType,
    pub seed: i64,
    pub generate_structures: bool,
    pub view_distance: u8,
    pub simulation_distance: u8,
    pub max_players: u32,
    pub pause_when_empty_secs: u64,
}

impl WorldConfig {
    pub(crate) fn properties_text(&self, port: u16) -> String {
        let level_block = match self.level_type {
            LevelType::Flat => {
                format!("level-type=minecraft:flat\ngenerator-settings={FLAT_GENERATOR_SETTINGS}\n")
            }
            LevelType::Normal => "level-type=minecraft:normal\n".to_owned(),
        };
        format!(
            "server-ip=127.0.0.1\nserver-port={port}\nonline-mode=false\nwhite-list=false\n\
             enforce-whitelist=false\ngamemode=creative\ndifficulty=peaceful\nallow-flight=true\n\
             view-distance={}\nsimulation-distance={}\nmax-players={}\n\
             pause-when-empty-seconds={}\nlevel-seed={}\ngenerate-structures={}\n{level_block}",
            self.view_distance,
            self.simulation_distance,
            self.max_players,
            self.pause_when_empty_secs,
            self.seed,
            self.generate_structures,
        )
    }
}

pub(crate) enum Server {
    Glowberry {
        binary: PathBuf,
        prebuilt: bool,
        content_dir: PathBuf,
        data_dir: Option<PathBuf>,
        sha1: Option<String>,
    },
    Vanilla {
        jar: PathBuf,
        java: PathBuf,
        heap_mib: Option<u32>,
        java_version: String,
        sha1: Option<String>,
        unpacked_dir: PathBuf,
    },
}

impl Server {
    pub(crate) fn glowberry(
        binary: PathBuf,
        prebuilt: bool,
        content_dir: PathBuf,
        data_dir: Option<PathBuf>,
    ) -> Self {
        let sha1 = file_sha1_opt(&binary);
        Self::Glowberry {
            binary,
            prebuilt,
            content_dir,
            data_dir,
            sha1,
        }
    }

    pub(crate) fn vanilla(
        jar: PathBuf,
        java: PathBuf,
        heap_mib: Option<u32>,
        cache_root: &Path,
    ) -> Result<Self> {
        let java_version = probe_java_version(&java)?;
        let sha1 = file_sha1_opt(&jar);
        let key = sha1.as_deref().unwrap_or("default");
        let unpacked_dir = cache_root.join(format!("vanilla-unpacked-{key}"));
        pre_extract_vanilla(&java, &jar, &unpacked_dir)?;
        Ok(Self::Vanilla {
            jar,
            java,
            heap_mib,
            java_version,
            sha1,
            unpacked_dir,
        })
    }

    pub(crate) fn id(&self) -> &'static str {
        match self {
            Self::Glowberry { .. } => "glowberry",
            Self::Vanilla { .. } => "vanilla",
        }
    }

    pub(crate) fn info(&self) -> ServerInfo {
        match self {
            Self::Glowberry { prebuilt, sha1, .. } => ServerInfo {
                id: "glowberry".into(),
                label: "Glowberry".into(),
                version: format!("glowberry {} (mc {MC_VERSION})", env!("CARGO_PKG_VERSION")),
                binary_source: if *prebuilt { "prebuilt" } else { "workspace" }.into(),
                binary_sha1: sha1.clone(),
            },
            Self::Vanilla {
                heap_mib,
                java_version,
                sha1,
                ..
            } => ServerInfo {
                id: "vanilla".into(),
                label: match heap_mib {
                    Some(h) => format!("Vanilla {MC_VERSION} (-Xmx{h}m)"),
                    None => format!("Vanilla {MC_VERSION}"),
                },
                version: format!("vanilla {MC_VERSION} ({java_version})"),
                binary_source: "jar".into(),
                binary_sha1: sha1.clone(),
            },
        }
    }

    pub(crate) fn prepare_dir(
        &self,
        dir: &Path,
        world: &WorldConfig,
        port: u16,
        ops: &[String],
    ) -> Result<()> {
        fs::write(dir.join("eula.txt"), "eula=true\n")?;
        fs::write(dir.join("server.properties"), world.properties_text(port))?;
        write_ops_json(dir, ops, 4)?;
        if let Self::Vanilla { unpacked_dir, .. } = self {
            for name in ["versions", "libraries"] {
                let dst = dir.join(name);
                if !dst.exists() {
                    symlink(unpacked_dir.join(name), dst)?;
                }
            }
        }
        Ok(())
    }

    pub(crate) fn build_command(
        &self,
        port: u16,
        world: &WorldConfig,
        limits: &ProcessLimits,
        exec_signal: bool,
    ) -> Command {
        match self {
            Self::Glowberry {
                binary,
                content_dir,
                data_dir,
                ..
            } => {
                let mut cmd = limits.command(binary, exec_signal);
                scrub_glowberry_env(&mut cmd);
                cmd.env("GLOWBERRY_CACHE", content_dir)
                    .env("GLOWBERRY_EULA", "true")
                    .env("GLOWBERRY_BIND", format!("127.0.0.1:{port}"))
                    .env("GLOWBERRY_ONLINE_MODE", "false")
                    .env("GLOWBERRY_WHITELIST", "false")
                    .env("GLOWBERRY_CONNECTION_BURST", "0")
                    .env("GLOWBERRY_WORLD", "world")
                    .env(
                        "GLOWBERRY_LEVEL_TYPE",
                        match world.level_type {
                            LevelType::Flat => "flat",
                            LevelType::Normal => "normal",
                        },
                    )
                    .env("GLOWBERRY_SEED", world.seed.to_string())
                    .env(
                        "GLOWBERRY_GENERATE_STRUCTURES",
                        world.generate_structures.to_string(),
                    )
                    .env("RUST_LOG", "info")
                    .env("NO_COLOR", "1");
                if let Some(dir) = data_dir {
                    cmd.env("GLOWBERRY_DATA_DIR", dir);
                }
                cmd
            }
            Self::Vanilla {
                jar,
                java,
                heap_mib,
                ..
            } => {
                let mut cmd = limits.command(java, exec_signal);
                scrub_jvm_env(&mut cmd);
                if let Some(heap) = heap_mib {
                    cmd.arg(format!("-Xmx{heap}m"));
                }
                cmd.arg("-jar").arg(jar).arg("nogui");
                cmd
            }
        }
    }

    pub(crate) fn ready_marker(&self, port: u16) -> String {
        match self {
            Self::Glowberry { .. } => format!("listening on 127.0.0.1:{port}"),
            Self::Vanilla { .. } => "For help, type".into(),
        }
    }
}

/// Removes every inherited `GLOWBERRY_*` variable and `RUST_LOG` so ambient
/// shell settings cannot silently alter the benchmark workload.
pub(crate) fn scrub_glowberry_env(cmd: &mut Command) {
    for (key, _) in env::vars_os() {
        if key
            .to_str()
            .is_some_and(|k| k.starts_with("GLOWBERRY_") || k == "RUST_LOG")
        {
            cmd.env_remove(key);
        }
    }
}

/// Removes inherited JVM-altering variables and `GLOWBERRY_*` variables.
pub(crate) fn scrub_jvm_env(cmd: &mut Command) {
    scrub_glowberry_env(cmd);
    for key in JVM_ENV_VARS {
        cmd.env_remove(key);
    }
}

/// Pre-extracts vanilla's bundled `versions/` and `libraries/` once outside
/// timed trials so cold-world startup measures world creation rather than jar
/// unpacking.
fn pre_extract_vanilla(java: &Path, jar: &Path, dest: &Path) -> Result<()> {
    if dest.join("versions").is_dir() && dest.join("libraries").is_dir() {
        return Ok(());
    }
    fs::create_dir_all(dest)?;
    let mut cmd = Command::new(java);
    scrub_jvm_env(&mut cmd);
    let output = cmd
        .current_dir(dest)
        .arg("-jar")
        .arg(jar)
        .arg("--initSettings")
        .output()?;
    if !output.status.success()
        || !dest.join("versions").is_dir()
        || !dest.join("libraries").is_dir()
    {
        return Err(format!(
            "pre-extracting vanilla jar failed ({}): {}",
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        )
        .into());
    }
    Ok(())
}

fn probe_java_version(java: &Path) -> Result<String> {
    let output = Command::new(java).arg("-version").output().map_err(|e| {
        format!(
            "failed to run Java ({}): {e}. Set JAVA_HOME to JDK 25 or pass --java.",
            java.display()
        )
    })?;
    if !output.status.success() {
        return Err(format!("java -version exited with {}", output.status).into());
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    let stdout = String::from_utf8_lossy(&output.stdout);
    Ok(stderr
        .lines()
        .chain(stdout.lines())
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("unknown java")
        .to_owned())
}
