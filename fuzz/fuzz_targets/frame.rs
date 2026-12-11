#![no_main]

use bytes::BytesMut;
use glowberry_protocol::frame::FrameDecoder;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let decoder = FrameDecoder::default();
    let mut buf = BytesMut::new();
    for chunk in data.chunks(19) {
        buf.extend_from_slice(chunk);
        loop {
            let before = buf.len();
            match decoder.decode(&mut buf) {
                Ok(Some(body)) => {
                    assert!(!body.is_empty());
                    assert!(buf.len() < before);
                }
                Ok(None) => break,
                Err(_) => return,
            }
        }
    }
});
