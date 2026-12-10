//! Packet framing. Every packet is a VarInt length followed by the body
//! (packet id and payload). Once compression is on, the body is a VarInt
//! uncompressed length (0 if sent as is) followed by zlib data.
//!
//! In online mode the whole stream is then encrypted with AES-128-CFB8, so
//! encryption sits outside framing: the reader decrypts bytes as they arrive,
//! and the writer encrypts each frame after compressing it.

use std::io::{Read, Write};

use aes::Aes128;
use bytes::{Buf, BufMut, Bytes, BytesMut};
use cfb8::cipher::KeyIvInit;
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

/// The AES key and initialisation vector for one direction of the connection.
pub struct StreamKey {
    pub key: [u8; 16],
    pub iv: [u8; 16],
}

/// Splits a byte stream into packet bodies.
#[derive(Default)]
pub struct FrameDecoder {
    compression: Option<usize>,
    cipher: Option<cfb8::Decryptor<Aes128>>,
}

impl FrameDecoder {
    pub fn enable_compression(&mut self, threshold: usize) {
        self.compression = Some(threshold);
    }

    /// Every byte read after this must go through [`Self::decrypt`].
    pub fn enable_encryption(&mut self, stream: &StreamKey) {
        self.cipher = Some(cfb8::Decryptor::new(
            (&stream.key).into(),
            (&stream.iv).into(),
        ));
    }

    /// Decrypts bytes in place. Call it exactly once on each run of bytes
    /// read from the socket, in order, before [`Self::decode`] sees them.
    pub fn decrypt(&mut self, fresh: &mut [u8]) {
        if let Some(cipher) = &mut self.cipher {
            cipher.decrypt(fresh);
        }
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
        // Like vanilla, wait for the rest without reserving room for it: a
        // header alone mustn't cost the 2 MiB it can claim.
        if reader.remaining() < len {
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
    cipher: Option<cfb8::Encryptor<Aes128>>,
}

impl FrameEncoder {
    pub fn enable_compression(&mut self, threshold: usize) {
        self.compression = Some(threshold);
    }

    /// Frames encoded after this are encrypted.
    pub fn enable_encryption(&mut self, stream: &StreamKey) {
        self.cipher = Some(cfb8::Encryptor::new(
            (&stream.key).into(),
            (&stream.iv).into(),
        ));
    }

    /// Appends one framed (and, if enabled, compressed and encrypted) packet to `out`.
    pub fn encode(&mut self, body: &[u8], out: &mut BytesMut) {
        let start = out.len();
        self.frame(body, out);
        if let Some(cipher) = &mut self.cipher {
            cipher.encrypt(&mut out[start..]);
        }
    }

    fn frame(&self, body: &[u8], out: &mut BytesMut) {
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

    const STREAM: StreamKey = StreamKey {
        key: *b"0123456789abcdef",
        iv: *b"fedcba9876543210",
    };

    /// Encodes the bodies, then feeds the wire bytes to a decoder in reads of
    /// `read_len` bytes, the way the connection reader does.
    fn round_trip(
        threshold: Option<usize>,
        stream: Option<&StreamKey>,
        read_len: usize,
        bodies: &[&[u8]],
    ) {
        let mut encoder = FrameEncoder::default();
        let mut decoder = FrameDecoder::default();
        if let Some(threshold) = threshold {
            encoder.enable_compression(threshold);
            decoder.enable_compression(threshold);
        }
        if let Some(stream) = stream {
            encoder.enable_encryption(stream);
            decoder.enable_encryption(stream);
        }
        let mut wire = BytesMut::new();
        for body in bodies {
            encoder.encode(body, &mut wire);
        }
        if stream.is_some() {
            // Encryption is outermost: not even the first length prefix is readable.
            let mut plain = BytesMut::new();
            let mut plain_encoder = FrameEncoder::default();
            if let Some(threshold) = threshold {
                plain_encoder.enable_compression(threshold);
            }
            plain_encoder.encode(bodies[0], &mut plain);
            assert_ne!(wire[..plain.len()], plain[..]);
        }

        let mut buf = BytesMut::new();
        let mut decoded = Vec::new();
        for read in wire.chunks(read_len) {
            let start = buf.len();
            buf.extend_from_slice(read);
            decoder.decrypt(&mut buf[start..]);
            while let Some(frame) = decoder.decode(&mut buf).unwrap() {
                decoded.push(frame);
            }
        }
        assert_eq!(decoded, bodies);
        assert!(buf.is_empty());
    }

    #[test]
    fn frames_round_trip() {
        let big = vec![7u8; 5000];
        for read_len in [1, 7, 4096] {
            round_trip(None, None, read_len, &[b"hello", b"second"]);
            round_trip(Some(256), None, read_len, &[b"hello", &big, b"second"]);
        }
    }

    #[test]
    fn encrypted_frames_round_trip() {
        let big: Vec<u8> = (0..5000u32).map(|i| (i * 31 % 251) as u8).collect();
        // Reads of 7 and 300 bytes split packets mid-frame and mid-length.
        for read_len in [1, 7, 300, 65536] {
            round_trip(None, Some(&STREAM), read_len, &[b"hello", b"second"]);
            round_trip(
                Some(256),
                Some(&STREAM),
                read_len,
                &[b"hello", &big, b"second"],
            );
        }
    }

    #[test]
    fn partial_frames_reserve_nothing() {
        let mut buf = BytesMut::new();
        buf.put_varint(MAX_FRAME_LEN as i32);
        buf.put_slice(b"abc");
        assert!(FrameDecoder::default().decode(&mut buf).unwrap().is_none());
        assert!(buf.capacity() < 1024, "reserved {} bytes", buf.capacity());
    }

    /// NIST SP 800-38A, F.3.7 and F.3.8: CFB8-AES128.
    #[test]
    fn aes_cfb8_matches_nist_vectors() {
        let key = hex("2b7e151628aed2a6abf7158809cf4f3c");
        let iv = hex("000102030405060708090a0b0c0d0e0f");
        let plain = hex("6bc1bee22e409f96e93d7e117393172aae2d");
        let cipher = hex("3b79424c9c0dd436bace9e0ed4586a4f32b9");

        // In uneven pieces, since the reader and writer call these once per read or frame.
        let mut buf = plain.clone();
        let mut encryptor =
            cfb8::Encryptor::<Aes128>::new(key[..].try_into().unwrap(), iv[..].try_into().unwrap());
        let (head, tail) = buf.split_at_mut(5);
        encryptor.encrypt(head);
        encryptor.encrypt(tail);
        assert_eq!(buf, cipher);

        let mut decryptor =
            cfb8::Decryptor::<Aes128>::new(key[..].try_into().unwrap(), iv[..].try_into().unwrap());
        let (head, tail) = buf.split_at_mut(11);
        decryptor.decrypt(head);
        decryptor.decrypt(tail);
        assert_eq!(buf, plain);
    }

    fn hex(text: &str) -> Vec<u8> {
        (0..text.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&text[i..i + 2], 16).unwrap())
            .collect()
    }
}
