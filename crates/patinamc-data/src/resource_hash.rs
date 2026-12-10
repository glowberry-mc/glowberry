//! The hash that keys the table of vanilla's data pack resources. The build
//! script includes this file, so the table and its lookups can't disagree.

/// 64 bit FNV-1a of a resource's path under `data/<namespace>/`.
pub fn resource_hash(path: &str) -> u64 {
    path.bytes().fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3)
    })
}
