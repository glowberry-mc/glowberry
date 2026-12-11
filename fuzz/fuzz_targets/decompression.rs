#![no_main]

use bytes::BytesMut;
use glowberry_protocol::{
    WriteExt,
    frame::{DEFAULT_COMPRESSION_THRESHOLD, FrameDecoder, MAX_FRAME_LEN},
};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if data.len() > MAX_FRAME_LEN {
        return;
    }
    // Supply a valid outer frame so mutations reach the compression header and zlib.
    let mut buf = BytesMut::new();
    buf.put_varint(data.len() as i32);
    buf.extend_from_slice(data);
    let mut decoder = FrameDecoder::default();
    decoder.enable_compression(DEFAULT_COMPRESSION_THRESHOLD);
    if let Ok(Some(frame)) = decoder.take_frame(&mut buf, MAX_FRAME_LEN) {
        let len = frame.body_len();
        if let Ok(body) = frame.decode() {
            assert_eq!(body.len(), len);
        }
    }
});
