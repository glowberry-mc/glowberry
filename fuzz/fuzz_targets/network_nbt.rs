#![no_main]

use glowberry_protocol::nbt::{Limits, read_network_optional, read_network_optional_slice};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let mut remaining = data;
    let _ = read_network_optional_slice(&mut remaining, Limits::network());
    let _ = read_network_optional(data, Limits::network());
});
