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
