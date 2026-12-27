use std::{env, path::Path, process::Command};

fn main() {
    println!("cargo:rerun-if-changed=CharacterNames.java");
    let status = Command::new("java")
        .args(["-Xmx128m", "CharacterNames.java"])
        .arg(env::var_os("OUT_DIR").unwrap())
        .status()
        .expect("building Unicode names requires JDK 25");
    assert!(status.success(), "could not build Unicode names");
    println!(
        "cargo:rustc-env=GLOWBERRY_BUILD_TARGET={}",
        env::var("TARGET").unwrap()
    );
    println!("cargo:rerun-if-env-changed=GLOWBERRY_BUILD_SOURCE_URL");
    println!("cargo:rerun-if-env-changed=GLOWBERRY_BUILD_SOURCE_REV");
    let url = env::var("GLOWBERRY_BUILD_SOURCE_URL").ok();
    let revision = env::var("GLOWBERRY_BUILD_SOURCE_REV").ok();
    // A prebuilt benchmark can be run from a different checkout.
    if let Some(commit) = revision.clone().or_else(checkout_revision) {
        println!("cargo:rustc-env=GLOWBERRY_REVISION={commit}");
    }
    assert_eq!(
        url.is_some(),
        revision.is_some(),
        "release builds need a source URL and revision"
    );
}

fn checkout_revision() -> Option<String> {
    let git = |args: &[&str]| {
        let output = Command::new("git").args(args).output().ok()?;
        output
            .status
            .success()
            .then(|| String::from_utf8_lossy(&output.stdout).trim().to_owned())
    };
    // HEAD changes on checkout. A commit moves the branch it points to.
    let head = git(&["rev-parse", "--git-path", "HEAD"])?;
    println!("cargo:rerun-if-changed={head}");
    if let Some(branch) = git(&["symbolic-ref", "-q", "HEAD"]) {
        // A commit on a packed branch creates a new loose ref. Its
        // previously missing path cannot be watched, but the reflog moves too.
        for name in [branch.as_str(), "packed-refs", "logs/HEAD"] {
            let path = git(&["rev-parse", "--git-path", name])?;
            if Path::new(&path).is_file() {
                println!("cargo:rerun-if-changed={path}");
            }
        }
    }
    git(&["rev-parse", "--verify", "HEAD"])
}
