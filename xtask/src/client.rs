//! `cargo xtask client <address> [username]`: the real vanilla client as a
//! test rig.
//!
//! Downloads the client jar, its Linux libraries and the assets named in
//! Mojang's version manifest into `data/client`, then launches it in offline
//! mode with quick play, so it joins `address` straight away. Each username
//! gets its own game directory, so two clients can run side by side and their
//! logs end up in `data/client/run/<username>/logs/latest.log`.

use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Command,
    sync::atomic::{AtomicUsize, Ordering},
    thread,
};

use md5::{Digest, Md5};
use serde_json::Value;

use crate::{MC_VERSION, Result, version_metadata, workspace_root};

const DEFAULT_USERNAME: &str = "GlowberryRig";

/// Launcher features the client's arguments are gated on. Everything else
/// (demo mode, the other quick play kinds) stays off.
const FEATURES: &[&str] = &["has_custom_resolution", "is_quick_play_multiplayer"];

/// Settings applied on every launch: skip the first-run screens, stay
/// quiet, keep running when the sandbox window loses focus, and cost as
/// little CPU as possible on a machine other work shares.
const RIG_OPTIONS: &[(&str, &str)] = &[
    ("onboardAccessibility", "false"),
    ("skipMultiplayerWarning", "true"),
    ("joinedFirstServer", "true"),
    ("tutorialStep", "none"),
    ("pauseOnLostFocus", "false"),
    ("narrator", "0"),
    ("soundCategory_master", "0.0"),
    ("maxFps", "10"),
    ("enableVsync", "false"),
    ("renderDistance", "2"),
    ("simulationDistance", "5"),
    // The fast preset's settings, but as a custom preset: the client
    // reapplies a named preset on load, which would undo the lower distances.
    ("graphicsPreset", "\"custom\""),
    ("renderClouds", "\"false\""),
    ("particles", "2"),
    ("ao", "false"),
    ("entityShadows", "false"),
    ("biomeBlendRadius", "0"),
    ("mipmapLevels", "0"),
    ("menuBackgroundBlurriness", "0"),
    ("prioritizeChunkUpdates", "0"),
    ("cutoutLeaves", "false"),
    ("improvedTransparency", "false"),
    ("weatherRadius", "5"),
    ("maxAnisotropyBit", "1"),
    ("textureFiltering", "0"),
];

pub fn run(args: Vec<String>) -> Result<()> {
    let [address, rest @ ..] = args.as_slice() else {
        return Err("usage: cargo xtask client <address> [username]".into());
    };
    let username = rest.first().map_or(DEFAULT_USERNAME, String::as_str);

    let root = workspace_root().join("data/client");
    let version = version_metadata()?;
    let downloads = Downloads::new(&root);

    let client_jar = root.join(format!("versions/{MC_VERSION}.jar"));
    downloads.fetch(&version["downloads"]["client"], &client_jar)?;
    let mut classpath = Vec::new();
    let libraries = version["libraries"].as_array().ok_or("no libraries")?;
    for library in libraries.iter().filter(|l| allowed(&l["rules"])) {
        let artifact = &library["downloads"]["artifact"];
        let path = artifact["path"].as_str().ok_or("library without a path")?;
        let path = root.join("libraries").join(path);
        downloads.fetch(artifact, &path)?;
        classpath.push(path);
    }
    classpath.push(client_jar);

    let asset_index = &version["assetIndex"];
    let index_name = asset_index["id"].as_str().ok_or("no asset index id")?;
    let index_path = root.join(format!("assets/indexes/{index_name}.json"));
    downloads.fetch(asset_index, &index_path)?;
    downloads.fetch_assets(&index_path)?;

    let game_dir = root.join("run").join(username);
    let natives = game_dir.join("natives");
    fs::create_dir_all(&natives)?;
    write_options(&game_dir.join("options.txt"))?;

    let uuid = offline_uuid(username).simple().to_string();
    let classpath = env::join_paths(&classpath)?
        .into_string()
        .map_err(|_| "non UTF-8 path")?;
    let substitute = |arg: &str| -> Result<String> {
        let mut out = arg.to_owned();
        for (key, value) in [
            ("auth_player_name", username),
            ("version_name", MC_VERSION),
            ("game_directory", path_str(&game_dir)?),
            ("assets_root", path_str(&root.join("assets"))?),
            ("assets_index_name", index_name),
            ("auth_uuid", &uuid),
            ("auth_access_token", "0"),
            ("clientid", "0"),
            ("auth_xuid", "0"),
            ("version_type", "release"),
            ("resolution_width", "1280"),
            ("resolution_height", "720"),
            ("quickPlayMultiplayer", address),
            ("natives_directory", path_str(&natives)?),
            ("launcher_name", "glowberry-xtask"),
            ("launcher_version", "1"),
            ("classpath", &classpath),
        ] {
            out = out.replace(&format!("${{{key}}}"), value);
        }
        Ok(out)
    };

    // Niced, so the client never starves the server or anyone else.
    let mut command = Command::new("nice");
    command.args(["-n", "15", "java"]);
    command.current_dir(&game_dir);
    if Path::new("/etc/NIXOS").exists() {
        command.env("LD_LIBRARY_PATH", nixos_library_path()?);
    }
    for arg in arguments(&version["arguments"]["jvm"]) {
        command.arg(substitute(arg)?);
    }
    command.arg(version["mainClass"].as_str().ok_or("no main class")?);
    for arg in arguments(&version["arguments"]["game"]) {
        command.arg(substitute(arg)?);
    }

    println!("launching {MC_VERSION} as {username}, joining {address}");
    println!("log: {}", game_dir.join("logs/latest.log").display());
    let status = command.status()?;
    if !status.success() {
        return Err(format!("the client exited with {status}").into());
    }
    Ok(())
}

/// Applies `RIG_OPTIONS` over whatever the client last saved, so every launch
/// starts cheap even after settings were changed in game.
fn write_options(path: &Path) -> Result<()> {
    let existing = fs::read_to_string(path).unwrap_or_default();
    let mut lines: Vec<String> = existing
        .lines()
        .filter(|line| {
            let key = line.split(':').next().unwrap_or_default();
            !RIG_OPTIONS.iter().any(|(rig_key, _)| *rig_key == key)
        })
        .map(str::to_owned)
        .collect();
    lines.extend(
        RIG_OPTIONS
            .iter()
            .map(|(key, value)| format!("{key}:{value}")),
    );
    fs::write(path, lines.join("\n") + "\n")?;
    Ok(())
}

/// Libraries LWJGL and SDL load at run time: GL, Wayland, X11 for
/// XWayland, sound and input. NixOS keeps none of them on the default search
/// path, so they come from nixpkgs, plus the system's Mesa drivers.
const NIXOS_LIBRARIES: &[&str] = &[
    "libglvnd",
    "wayland",
    "libxkbcommon",
    "libdecor",
    "xorg.libX11",
    "xorg.libXcursor",
    "xorg.libXrandr",
    "xorg.libXi",
    "xorg.libXext",
    "xorg.libXfixes",
    "xorg.libXrender",
    "libpulseaudio",
    "alsa-lib",
    "udev",
];

fn nixos_library_path() -> Result<String> {
    let output = Command::new("nix")
        .args(["build", "--no-link", "--print-out-paths"])
        .args(NIXOS_LIBRARIES.iter().map(|name| format!("nixpkgs#{name}")))
        .output()?;
    if !output.status.success() {
        return Err(format!(
            "nix build of the client's libraries failed: {}",
            String::from_utf8_lossy(&output.stderr)
        )
        .into());
    }
    let mut path = vec!["/run/opengl-driver/lib".to_owned()];
    path.extend(
        String::from_utf8(output.stdout)?
            .lines()
            .map(|out| format!("{out}/lib"))
            .filter(|lib| Path::new(lib).is_dir()),
    );
    Ok(path.join(":"))
}

/// Evaluates a manifest `rules` list for this machine: the last rule that
/// matches decides, and no rules at all means allowed.
fn allowed(rules: &Value) -> bool {
    let Some(rules) = rules.as_array() else {
        return true;
    };
    let mut allowed = false;
    for rule in rules {
        let os_matches = rule["os"].as_object().is_none_or(|os| {
            os.iter().all(|(key, value)| match key.as_str() {
                "name" => value == "linux",
                "arch" => value == env::consts::ARCH,
                _ => false,
            })
        });
        let features_match = rule["features"].as_object().is_none_or(|features| {
            features
                .iter()
                .all(|(name, wanted)| wanted.as_bool() == Some(FEATURES.contains(&name.as_str())))
        });
        if os_matches && features_match {
            allowed = rule["action"] == "allow";
        }
    }
    allowed
}

/// Flattens a manifest argument list, dropping arguments whose rules don't apply.
fn arguments(list: &Value) -> impl Iterator<Item = &str> {
    list.as_array().into_iter().flatten().flat_map(|arg| {
        let values: Vec<&str> = match arg {
            Value::String(s) => vec![s],
            _ if !allowed(&arg["rules"]) => vec![],
            _ => match &arg["value"] {
                Value::String(s) => vec![s],
                Value::Array(values) => values.iter().filter_map(Value::as_str).collect(),
                _ => vec![],
            },
        };
        values
    })
}

/// Vanilla's offline UUID: a version 3 UUID of `OfflinePlayer:<name>`. The
/// client picks its default skin from it, so the username decides the skin.
fn offline_uuid(name: &str) -> uuid::Uuid {
    let hash = Md5::digest(format!("OfflinePlayer:{name}"));
    uuid::Builder::from_md5_bytes(hash.into()).into_uuid()
}

fn path_str(path: &Path) -> Result<&str> {
    Ok(path.to_str().ok_or("non UTF-8 path")?)
}

struct Downloads {
    agent: ureq::Agent,
    root: PathBuf,
}

impl Downloads {
    fn new(root: &Path) -> Self {
        Self {
            agent: ureq::Agent::new_with_defaults(),
            root: root.to_owned(),
        }
    }

    /// Downloads a manifest entry (`url`, `sha1`, `size`) to `path` unless a
    /// file of the right size is already there.
    fn fetch(&self, entry: &Value, path: &Path) -> Result<()> {
        let url = entry["url"].as_str().ok_or("download without a url")?;
        let sha1 = entry["sha1"].as_str().ok_or("download without a sha1")?;
        let size = entry["size"].as_u64().ok_or("download without a size")?;
        self.fetch_raw(url, sha1, size, path)
    }

    fn fetch_raw(&self, url: &str, sha1: &str, size: u64, path: &Path) -> Result<()> {
        if fs::metadata(path).is_ok_and(|m| m.len() == size) {
            return Ok(());
        }
        let bytes = self
            .agent
            .get(url)
            .call()?
            .body_mut()
            .with_config()
            .limit(size + 1)
            .read_to_vec()?;
        if sha1_smol::Sha1::from(&bytes).digest().to_string() != sha1 {
            return Err(format!("checksum mismatch for {url}").into());
        }
        fs::create_dir_all(path.parent().ok_or("download path without a parent")?)?;
        // Write then rename, so an interrupted run never leaves a short file behind.
        let partial = path.with_extension("part");
        fs::write(&partial, bytes)?;
        fs::rename(partial, path)?;
        Ok(())
    }

    /// Downloads every object in an asset index, a few at a time: there are
    /// thousands of small files.
    fn fetch_assets(&self, index: &Path) -> Result<()> {
        let index: Value = serde_json::from_slice(&fs::read(index)?)?;
        let objects: Vec<(&str, u64)> = index["objects"]
            .as_object()
            .ok_or("asset index without objects")?
            .values()
            .filter_map(|o| Some((o["hash"].as_str()?, o["size"].as_u64()?)))
            .collect();
        let next = AtomicUsize::new(0);
        let done = AtomicUsize::new(0);
        thread::scope(|scope| {
            let workers: Vec<_> = (0..8)
                .map(|_| {
                    scope.spawn(|| -> std::result::Result<(), String> {
                        while let Some(&(hash, size)) =
                            objects.get(next.fetch_add(1, Ordering::Relaxed))
                        {
                            let path = self
                                .root
                                .join(format!("assets/objects/{}/{hash}", &hash[..2]));
                            let url = format!(
                                "https://resources.download.minecraft.net/{}/{hash}",
                                &hash[..2]
                            );
                            self.fetch_raw(&url, hash, size, &path)
                                .map_err(|e| e.to_string())?;
                            let done = done.fetch_add(1, Ordering::Relaxed) + 1;
                            if done.is_multiple_of(500) {
                                println!("assets: {done}/{}", objects.len());
                            }
                        }
                        Ok(())
                    })
                })
                .collect();
            workers
                .into_iter()
                .try_for_each(|w| w.join().map_err(|_| "asset worker panicked".to_owned())?)
        })?;
        Ok(())
    }
}
