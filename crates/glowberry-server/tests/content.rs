use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};

use glowberry_data::VERSION_NAME;

fn server(dir: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_glowberry"));
    cmd.current_dir(dir)
        .env_remove("GLOWBERRY_DATA_DIR")
        .env_remove("GLOWBERRY_SERVER_JAR")
        .env_remove("GLOWBERRY_CACHE")
        .env_remove("GLOWBERRY_EULA")
        .env("RUST_LOG", "info");
    cmd
}

fn bake(dir: &Path) -> Command {
    let mut cmd = server(dir);
    cmd.arg("bake");
    cmd
}

fn output(result: &Output) -> String {
    format!(
        "{}\n{}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr),
    )
}

#[test]
fn refuses_to_start_without_eula_acceptance() {
    let dir = tempfile::tempdir().unwrap();
    // An absent explicit jar keeps the test offline even if the gate regresses.
    let result = server(dir.path())
        .env("GLOWBERRY_SERVER_JAR", "absent.jar")
        .env("RUST_LOG", "off")
        .output()
        .unwrap();
    assert!(!result.status.success());
    let message = output(&result);
    assert!(
        message.contains("https://aka.ms/MinecraftEULA"),
        "{message}"
    );
    assert!(message.contains("Set eula=true in eula.txt"), "{message}");
    let eula = fs::read_to_string(dir.path().join("eula.txt")).unwrap();
    assert!(eula.lines().any(|line| line == "eula=false"));
    assert!(!dir.path().join("cache").exists());
    assert!(!dir.path().join("server.properties").exists());
}

fn images(dir: &Path) -> Vec<(String, PathBuf)> {
    let version = dir.join("cache").join(VERSION_NAME);
    let builds: Vec<_> = fs::read_dir(version)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.is_dir())
        .collect();
    assert_eq!(builds.len(), 1);
    let mut images: Vec<_> = fs::read_dir(&builds[0])
        .unwrap()
        .map(|entry| {
            let entry = entry.unwrap();
            let file = entry.file_name().into_string().unwrap();
            assert!(file.ends_with(".bin"), "{file}");
            let (name, _) = file.rsplit_once('-').unwrap();
            (name.to_owned(), entry.path())
        })
        .collect();
    images.sort();
    images
}

#[test]
fn jar_bake_matches_generated_data_and_the_cache_can_open_without_the_jar() {
    let data = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data");
    let jar = data.join(format!("server-{VERSION_NAME}.jar"));
    if !jar.is_file() {
        eprintln!(
            "Skipping bake comparison because {} is absent",
            jar.display()
        );
        return;
    }

    let from_jar = tempfile::tempdir().unwrap();
    fs::write(
        from_jar.path().join("eula.txt"),
        "# Minecraft EULA\r\neula=true\r\n",
    )
    .unwrap();
    let result = bake(from_jar.path())
        .arg("--jar")
        .arg(&jar)
        .output()
        .unwrap();
    assert!(result.status.success(), "{}", output(&result));

    let generated = tempfile::tempdir().unwrap();
    let data_dir = std::env::var_os("GLOWBERRY_DATA_DIR")
        .map_or_else(|| data.join("generated"), PathBuf::from);
    let result = bake(generated.path())
        .env("GLOWBERRY_DATA_DIR", data_dir.canonicalize().unwrap())
        .env("GLOWBERRY_EULA", "true")
        .output()
        .unwrap();
    assert!(result.status.success(), "{}", output(&result));
    assert!(!generated.path().join("eula.txt").exists());
    assert!(!generated.path().join("server.properties").exists());

    let jar_images = images(from_jar.path());
    let dir_images = images(generated.path());
    assert!(!jar_images.is_empty());
    assert_eq!(jar_images.len(), dir_images.len());
    // The container header carries the source identity and the hash of its
    // inputs. The complete payload, including records and offsets, must match.
    const HEADER_LEN: usize = 104;
    for ((name, jar), (dir_name, dir)) in jar_images.iter().zip(dir_images) {
        assert_eq!(*name, dir_name);
        let jar_bytes = fs::read(jar).unwrap();
        let dir_bytes = fs::read(dir).unwrap();
        assert_ne!(&jar_bytes[..HEADER_LEN], &dir_bytes[..HEADER_LEN]);
        assert!(
            jar_bytes[HEADER_LEN..] == dir_bytes[HEADER_LEN..],
            "{name} payload differs"
        );
    }

    let result = bake(from_jar.path())
        .env("GLOWBERRY_SERVER_JAR", "absent.jar")
        .output()
        .unwrap();
    assert!(result.status.success(), "{}", output(&result));

    let (_, image) = &jar_images[0];
    let original = fs::read(image).unwrap();
    let mut damaged = original.clone();
    damaged[HEADER_LEN] ^= 1;
    fs::remove_file(image).unwrap();
    fs::write(image, damaged).unwrap();
    let result = bake(from_jar.path())
        .arg("--jar")
        .arg(jar)
        .output()
        .unwrap();
    assert!(result.status.success(), "{}", output(&result));
    assert!(
        fs::read(image).unwrap() == original,
        "the damaged image was not repaired"
    );

    fs::write(from_jar.path().join("eula.txt"), "eula=false\n").unwrap();
    let result = bake(from_jar.path())
        .env("GLOWBERRY_SERVER_JAR", "absent.jar")
        .output()
        .unwrap();
    assert!(!result.status.success());
    assert!(output(&result).contains("You must agree to the Minecraft EULA"));
}

#[test]
fn dedicated_console_matches_admin_probe() {
    use std::{io::Write, process::Stdio};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path();
    fs::write(
        path.join("server.properties"),
        "op-permission-level=2\nlevel-seed=42\n",
    )
    .unwrap();
    fs::write(
        path.join("banned-players.json"),
        include_bytes!("../../../tools/admin-probe/expiry.json"),
    )
    .unwrap();
    let generated = std::env::var_os("GLOWBERRY_DATA_DIR").map_or_else(
        || Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data/generated"),
        PathBuf::from,
    );
    let mut child = server(path)
        .env("GLOWBERRY_DATA_DIR", generated.canonicalize().unwrap())
        .env("GLOWBERRY_EULA", "true")
        .env("GLOWBERRY_BIND", "127.0.0.1:0")
        .env("GLOWBERRY_LEVEL_TYPE", "flat")
        .env("GLOWBERRY_ONLINE_MODE", "false")
        .env("GLOWBERRY_WHITELIST", "true")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(include_bytes!("../../../tools/admin-probe/commands.txt"))
        .unwrap();
    let result = child.wait_with_output().unwrap();
    let log = output(&result);
    assert!(result.status.success(), "{log}");
    let reference = std::env::var_os("GLOWBERRY_ADMIN_PROBE").map(PathBuf::from);
    let messages = |log: &str| {
        let mut lines = log
            .lines()
            .filter_map(|line| {
                let start = line
                    .find("System chat: ")
                    .or_else(|| line.find("[Not Secure] "))?;
                Some(line[start..].to_owned())
            })
            .collect::<Vec<_>>();
        // Vanilla completes UUID lookups asynchronously, sometimes after stop.
        lines
            .sort_by_key(|line| line.starts_with("System chat: Failed to resolve profile for ID "));
        lines
    };
    let actual = messages(&log);
    for expected in [
        "System chat: The difficulty is Easy",
        "System chat: Failed to resolve profile for ID 00000000-0000-0000-0000-000000000001",
        "[Not Secure] [Server] hello",
        "System chat: Stopping the server",
    ] {
        assert!(actual.iter().any(|m| m == expected), "{log}");
    }
    if let Some(dir) = &reference {
        let recorded = fs::read_to_string(dir.join("console.log")).unwrap();
        assert_eq!(actual, messages(&recorded));
    }
    for file in [
        "ops.json",
        "whitelist.json",
        "banned-players.json",
        "banned-ips.json",
    ] {
        let read = |dir: &Path| {
            let mut rows: Vec<serde_json::Value> =
                serde_json::from_slice(&fs::read(dir.join(file)).unwrap()).unwrap();
            assert_eq!(
                rows.len(),
                if file == "banned-players.json" { 3 } else { 1 }
            );
            for row in &mut rows {
                if row["name"] != "timed" && row["name"] != "snow" {
                    row.as_object_mut().unwrap().remove("created");
                }
            }
            rows
        };
        let actual = read(path);
        if file == "ops.json" {
            assert_eq!(actual[0]["level"], 2);
            assert_eq!(actual[0]["bypassesPlayerLimit"], false);
        }
        if let Some(dir) = &reference {
            assert_eq!(actual, read(dir), "{file}");
        }
    }
}

#[test]
fn generation_edits_get_distinct_images_and_leave_stock_keys_alone() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let data = std::env::var_os("GLOWBERRY_DATA_DIR").map_or_else(
        || Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data/generated"),
        PathBuf::from,
    );
    let run = |world: &str| {
        let result = server(root)
            .env("GLOWBERRY_WORLD", world)
            .env("GLOWBERRY_DATA_DIR", data.canonicalize().unwrap())
            .env("GLOWBERRY_EULA", "true")
            .env("GLOWBERRY_LEVEL_TYPE", "flat")
            .args(["pregen", "0", "0", "0", "0"])
            .output()
            .unwrap();
        assert!(result.status.success(), "{}", output(&result));
        images(root)
    };
    let stock = run("stock");
    let pack = root.join("mods/marker");
    let features = pack.join("data/test/worldgen/feature");
    fs::create_dir_all(&features).unwrap();
    let major = glowberry_data::DATA_PACK_VERSION.0;
    fs::write(
        pack.join("pack.mcmeta"),
        format!(
            r#"{{"pack":{{"description":"marker","min_format":{major},"max_format":{major}}}}}"#
        ),
    )
    .unwrap();
    for (i, block) in ["gold_block", "stone"].into_iter().enumerate() {
        fs::write(
            features.join("marker.json"),
            format!(
                r#"{{"type":"minecraft:simple_block","to_place":{{"id":"minecraft:{block}"}}}}"#
            ),
        )
        .unwrap();
        let cached = run(block);
        assert_eq!(
            cached.iter().filter(|(kind, _)| kind == "features").count(),
            i + 2
        );
        assert!(stock.iter().all(|key| cached.contains(key)));
        assert_eq!(
            cached
                .iter()
                .filter(|(kind, _)| kind == "structures")
                .count(),
            1
        );
    }
    fs::rename(pack, root.join("disabled")).unwrap();
    // Remove the overlays so reusing one by mistake needs a fresh bake.
    for image in images(root) {
        if !stock.contains(&image) {
            fs::remove_file(image.1).unwrap();
        }
    }
    assert_eq!(run("restored"), stock);
}
