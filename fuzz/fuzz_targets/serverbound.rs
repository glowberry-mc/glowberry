#![no_main]

use glowberry_protocol::packets::{config, handshake, login, play, status};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let _ = handshake::Intention::decode(data);
    let _ = status::Serverbound::decode(data);
    let _ = login::Serverbound::decode(data);
    let _ = config::Serverbound::decode(data);
    let _ = play::Serverbound::decode(data);
});
