//! Reading vanilla's reference dumps for parity tests.

use std::path::PathBuf;

/// The directory `tools/worldgen-harness` wrote, if `PATINAMC_WORLDGEN_REF` names one.
pub fn reference_dir() -> Option<PathBuf> {
    std::env::var_os("PATINAMC_WORLDGEN_REF").map(PathBuf::from)
}

/// One of the reference files, or `None` (and a note) when there are no dumps.
pub fn reference(name: &str) -> Option<String> {
    let Some(dir) = reference_dir() else {
        eprintln!("PATINAMC_WORLDGEN_REF unset: {name} not checked");
        return None;
    };
    Some(std::fs::read_to_string(dir.join(name)).unwrap())
}
