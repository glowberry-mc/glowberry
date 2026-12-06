//! Packet framing. Every packet is a VarInt length followed by the body
//! (packet id and payload). Once compression is on, the body is a VarInt
//! uncompressed length (0 if sent as is) followed by zlib data.

use std::io::{Read, Write};

use bytes::{Buf, BufMut, Bytes, BytesMut};
use flate2::{Compression, read::ZlibDecoder, write::ZlibEncoder};

use crate::codec::{DecodeError, Reader, WriteExt, varint_len};

/// Vanilla refuses frames over 2 MiB, the most a 3 byte VarInt can describe.
pub const MAX_FRAME_LEN: usize = 2_097_151;
/// Vanilla refuses packets that inflate past 8 MiB.
pub const MAX_UNCOMPRESSED_LEN: usize = 8 * 1024 * 1024;
/// Compression threshold vanilla uses by default.
pub const DEFAULT_COMPRESSION_THRESHOLD: usize = 256;

#[derive(Debug, thiserror::Error)]
pub enum FrameError {
    #[error(transparent)]
    Decode(#[from] DecodeError),
    #[error("frame of {0} bytes is too large")]
    TooLarge(usize),
    #[error("compressed packet is malformed")]
    BadCompression,
}

/// Splits a byte stream into packet bodies.
#[derive(Default)]
pub struct FrameDecoder {
    compression: Option<usize>,
}

impl FrameDecoder {
    pub fn enable_compression(&mut self, threshold: usize) {
        self.compression = Some(threshold);
    }

    /// Takes the next complete packet body off the front of `buf`, if there is one.
    pub fn decode(&self, buf: &mut BytesMut) -> Result<Option<Bytes>, FrameError> {
        let mut reader = Reader::new(buf);
        let len = match reader.varint() {
            Ok(len) => len as usize,
            // Not enough bytes for the length yet.
            Err(DecodeError::UnexpectedEnd) => return Ok(None),
            Err(error) => return Err(error.into()),
        };
        if len > MAX_FRAME_LEN {
            return Err(FrameError::TooLarge(len));
        }
        let header = buf.len() - reader.remaining();
        if reader.remaining() < len {
            buf.reserve(header + len - buf.len());
            return Ok(None);
        }
        buf.advance(header);
        let frame = buf.split_to(len).freeze();

        let Some(threshold) = self.compression else {
            return Ok(Some(frame));
        };
        let mut reader = Reader::new(&frame);
        let data_len = reader.varint()? as usize;
        let compressed = &frame[frame.len() - reader.remaining()..];
        if data_len == 0 {
            return Ok(Some(frame.slice(frame.len() - compressed.len()..)));
        }
        if data_len < threshold || data_len > MAX_UNCOMPRESSED_LEN {
            return Err(FrameError::BadCompression);
        }
        let mut body = Vec::with_capacity(data_len);
        ZlibDecoder::new(compressed)
            .take(data_len as u64 + 1)
            .read_to_end(&mut body)
            .map_err(|_| FrameError::BadCompression)?;
        if body.len() != data_len {
            return Err(FrameError::BadCompression);
        }
        Ok(Some(body.into()))
    }
}

/// Frames packet bodies for sending.
#[derive(Default)]
pub struct FrameEncoder {
    compression: Option<usize>,
}

impl FrameEncoder {
    pub fn enable_compression(&mut self, threshold: usize) {
        self.compression = Some(threshold);
    }

    pub fn encode(&self, body: &[u8], out: &mut BytesMut) {
        let Some(threshold) = self.compression else {
            out.put_varint(body.len() as i32);
            out.put_slice(body);
            return;
        };
        if body.len() < threshold {
            out.put_varint(body.len() as i32 + 1);
            out.put_u8(0);
            out.put_slice(body);
            return;
        }
        let mut encoder = ZlibEncoder::new(Vec::new(), Compression::fast());
        encoder
            .write_all(body)
            .expect("writing to a Vec cannot fail");
        let compressed = encoder.finish().expect("writing to a Vec cannot fail");
        out.put_varint((varint_len(body.len() as i32) + compressed.len()) as i32);
        out.put_varint(body.len() as i32);
        out.put_slice(&compressed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn round_trip(threshold: Option<usize>, body: &[u8]) {
        let mut encoder = FrameEncoder::default();
        let mut decoder = FrameDecoder::default();
        if let Some(threshold) = threshold {
            encoder.enable_compression(threshold);
            decoder.enable_compression(threshold);
        }
        let mut wire = BytesMut::new();
        encoder.encode(body, &mut wire);
        encoder.encode(b"second", &mut wire);

        // Feed it one byte at a time to exercise partial frames.
        let mut buf = BytesMut::new();
        let mut decoded = Vec::new();
        for byte in wire {
            buf.put_u8(byte);
            while let Some(frame) = decoder.decode(&mut buf).unwrap() {
                decoded.push(frame);
            }
        }
        assert_eq!(
            decoded,
            [Bytes::copy_from_slice(body), Bytes::from_static(b"second")]
        );
    }

    #[test]
    fn frames_round_trip() {
        let big = vec![7u8; 5000];
        round_trip(None, b"hello");
        round_trip(Some(256), b"hello");
        round_trip(Some(256), &big);
    }
}
