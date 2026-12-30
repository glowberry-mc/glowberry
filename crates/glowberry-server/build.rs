use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Command,
};

fn main() {
    character_names();
    symbol_ordering();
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

/// Passes `crates/glowberry-server/symbol-order.txt` to LLD on Linux GNU
/// release builds so executed functions pack into the front of `.text` and
/// never-executed code stays unfaulted at the tail. A missing or stale order
/// file still builds cleanly and only costs resident code pages.
fn symbol_ordering() {
    let target = env::var("TARGET").unwrap_or_default();
    let profile = env::var("PROFILE").unwrap_or_default();
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("symbol-order.txt");
    println!("cargo:rerun-if-changed={}", path.display());
    if target == "x86_64-unknown-linux-gnu" && profile == "release" && path.is_file() {
        println!(
            "cargo:rustc-link-arg-bin=glowberry=-Wl,--symbol-ordering-file={}",
            path.display()
        );
        println!("cargo:rustc-link-arg-bin=glowberry=-Wl,--no-warn-symbol-ordering");
    }
}

fn character_names() {
    println!("cargo:rerun-if-env-changed=GLOWBERRY_DATA_DIR");
    let data = env::var_os("GLOWBERRY_DATA_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data/generated"))
        .join("glowberry");
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let index = data.join("character_names.tsv");
    let pages = data.join("character_names.z");
    for file in [&index, &pages] {
        println!("cargo:rerun-if-changed={}", file.display());
        assert!(
            file.is_file(),
            "missing {}. Run `cargo xtask datagen` first.",
            file.display()
        );
    }
    let bytes = fs::copy(pages, out.join("names.z")).unwrap();
    let mut ranges = Vec::new();
    let mut offsets = Vec::new();
    let input = fs::read_to_string(index).unwrap();
    for line in input.lines() {
        let mut fields = line.splitn(4, '\t');
        let kind = fields.next().unwrap();
        let start = fields.next().unwrap().parse::<u32>().unwrap();
        let end = fields.next().unwrap().parse::<u32>().unwrap();
        let key = fields.next().unwrap();
        match kind {
            "R" if start <= end => ranges.push((start, end, key)),
            "P" if start < end && u64::from(end) <= bytes => offsets.push((key, start, end)),
            _ => panic!("invalid character name index. Run `cargo xtask datagen` again."),
        }
    }
    fs::write(out.join("names.rs"), format!(
        "const RANGES: &[(u32,u32,&str)] = &{ranges:?};\nconst PAGES: &[(&str,usize,usize)] = &{offsets:?};\n"
    )).unwrap();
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
