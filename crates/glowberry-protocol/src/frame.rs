//! Packet framing. Every packet is a VarInt length followed by the body
//! (packet id and payload). Once compression is on, the body is a VarInt
//! uncompressed length (0 if sent as is) followed by zlib data.
//!
//! In online mode the whole stream is then encrypted with AES-128-CFB8, so
//! encryption sits outside framing: the reader decrypts bytes as they arrive,
//! and the writer encrypts each frame after compressing it.

use std::{
    io::Write,
    sync::{Arc, Mutex},
};

use aes::Aes128;
use bytes::{Buf, BufMut, Bytes, BytesMut};
use cfb8::cipher::KeyIvInit;
use flate2::{Compression, Decompress, FlushDecompress, Status, write::ZlibEncoder};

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
    #[error("frame length uses more than three bytes")]
    LengthPrefix,
    #[error("empty packet frame")]
    Empty,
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
        self.take_frame(buf, MAX_FRAME_LEN)?
            .map(Frame::decode)
            .transpose()
    }

    /// Reads the frame and its declared body size without inflating anything.
    /// A connection can charge its receive budget before paying for decompression.
    pub fn take_frame(
        &self,
        buf: &mut BytesMut,
        max_frame: usize,
    ) -> Result<Option<Frame>, FrameError> {
        let mut len = 0;
        for (index, &byte) in buf.iter().take(3).enumerate() {
            len |= usize::from(byte & 0x7f) << (index * 7);
            if byte & 0x80 != 0 {
                continue;
            }
            if len == 0 {
                return Err(FrameError::Empty);
            }
            if len > max_frame.min(MAX_FRAME_LEN) {
                return Err(FrameError::TooLarge(len));
            }
            let header = index + 1;
            // A length prefix alone reserves no space for the body.
            if buf.len() - header < len {
                return Ok(None);
            }
            buf.advance(header);
            let mut bytes = buf.split_to(len).freeze();
            let mut inflated_len = 0;
            if let Some(threshold) = self.compression {
                let mut reader = Reader::new(&bytes);
                inflated_len = reader.varint()? as usize;
                let header = bytes.len() - reader.remaining();
                bytes.advance(header);
                if inflated_len != 0 && !(threshold..=MAX_UNCOMPRESSED_LEN).contains(&inflated_len)
                {
                    return Err(FrameError::BadCompression);
                }
            }
            if bytes.is_empty() {
                return Err(FrameError::Empty);
            }
            return Ok(Some(Frame {
                bytes,
                inflated_len,
            }));
        }
        if buf.len() >= 3 {
            return Err(FrameError::LengthPrefix);
        }
        Ok(None)
    }
}

/// A complete frame, whose advertised length has been checked.
pub struct Frame {
    bytes: Bytes,
    inflated_len: usize,
}

impl Frame {
    pub fn body_len(&self) -> usize {
        if self.inflated_len == 0 {
            self.bytes.len()
        } else {
            self.inflated_len
        }
    }

    pub fn decode(self) -> Result<Bytes, FrameError> {
        if self.inflated_len == 0 {
            return Ok(self.bytes);
        }

        // Grow only with bytes actually produced. Require the zlib trailer
        // and checksum, even when the expected number of bytes has arrived.
        let mut decoder = Decompress::new(true);
        let mut body = Vec::new();
        let mut chunk = [0; 8192];
        loop {
            let input_start = decoder.total_in() as usize;
            let room = (self.inflated_len - body.len() + 1).min(chunk.len());
            let status = decoder
                .decompress(
                    &self.bytes[input_start..],
                    &mut chunk[..room],
                    FlushDecompress::None,
                )
                .map_err(|_| FrameError::BadCompression)?;
            let written = decoder.total_out() as usize - body.len();
            if body.len() + written > self.inflated_len {
                return Err(FrameError::BadCompression);
            }
            body.extend_from_slice(&chunk[..written]);
            if status == Status::StreamEnd {
                if body.len() != self.inflated_len
                    || decoder.total_in() as usize != self.bytes.len()
                {
                    return Err(FrameError::BadCompression);
                }
                return Ok(body.into());
            }
            if written == 0 && decoder.total_in() as usize == input_start {
                return Err(FrameError::BadCompression);
            }
        }
    }
}

/// An immutable packet shared by several writers. Only the compressed frame
/// is common to all thresholds that compress this body. Encryption stays local.
pub struct SharedBody {
    body: Bytes,
    compressed: Mutex<Option<Box<[u8]>>>,
}

impl SharedBody {
    pub fn new(body: Bytes) -> Self {
        Self {
            body,
            compressed: Mutex::default(),
        }
    }

    pub fn body(&self) -> &Bytes {
        &self.body
    }

    pub fn encode(self: Arc<Self>, encoder: &mut FrameEncoder, out: &mut BytesMut) {
        // A racing writer can always frame its own copy without waiting.
        if encoder.compression.is_some_and(|n| self.body.len() >= n)
            && let Ok(mut compressed) = self.compressed.try_lock()
        {
            let start = out.len();
            if let Some(frame) = &*compressed {
                out.put_slice(frame);
            } else {
                encoder.frame(&self.body, out);
                let frame = &out[start..];
                // A slow queue can retain at most a quarter of its body
                // budget in extra frame bytes, including both length fields.
                if frame.len() <= self.body.len() / 4 && Arc::strong_count(&self) > 1 {
                    *compressed = Some(Box::from(frame));
                }
            }
            drop(compressed);
            encoder.encrypt(&mut out[start..]);
        } else {
            encoder.encode(&self.body, out);
        }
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
        self.encrypt(&mut out[start..]);
    }

    fn encrypt(&mut self, frame: &mut [u8]) {
        if let Some(cipher) = &mut self.cipher {
            cipher.encrypt(frame);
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
    fn shared_frames_match_independent_writers() {
        let body = Bytes::from(vec![7; 32 * 1024]);
        let shared = Arc::new(SharedBody::new(body.clone()));
        let compare = |threshold: Option<usize>, encrypted: bool, prefix: u8| {
            let mut expected = BytesMut::new();
            let mut actual = BytesMut::new();
            for (wire, reuse) in [(&mut expected, false), (&mut actual, true)] {
                let mut encoder = FrameEncoder::default();
                if let Some(n) = threshold {
                    encoder.enable_compression(n);
                }
                if encrypted {
                    encoder.enable_encryption(&STREAM);
                }
                encoder.encode(&[prefix], wire);
                if reuse {
                    shared.clone().encode(&mut encoder, wire);
                } else {
                    encoder.encode(&body, wire);
                }
                encoder.encode(b"tail", wire);
            }
            assert_eq!(actual, expected);
        };

        compare(Some(body.len()), true, 1);
        assert!(shared.compressed.lock().unwrap().is_some());
        compare(Some(0), false, 2);
        compare(Some(256), true, 3);
        compare(Some(body.len() + 1), true, 4);
        compare(None, false, 5);
        let _busy = shared.compressed.lock().unwrap();
        compare(Some(256), true, 6);
    }

    #[test]
    fn shared_frames_over_a_quarter_of_the_body_are_sent_without_retaining_a_copy() {
        let shared = Arc::new(SharedBody::new(Bytes::from(vec![7; 32])));
        let mut encoder = FrameEncoder::default();
        encoder.enable_compression(0);
        let mut wire = BytesMut::new();
        shared.clone().encode(&mut encoder, &mut wire);
        assert!(wire.len() < shared.body.len());
        assert!(wire.len() > shared.body.len() / 4);
        assert!(shared.compressed.lock().unwrap().is_none());

        let mut decoder = FrameDecoder::default();
        decoder.enable_compression(0);
        assert_eq!(decoder.decode(&mut wire).unwrap().unwrap(), shared.body);
    }

    #[test]
    fn partial_frames_reserve_nothing() {
        let mut buf = BytesMut::new();
        buf.put_varint(MAX_FRAME_LEN as i32);
        buf.put_slice(b"abc");
        assert!(FrameDecoder::default().decode(&mut buf).unwrap().is_none());
        assert!(buf.capacity() < 1024, "reserved {} bytes", buf.capacity());
    }

    #[test]
    fn a_four_byte_frame_prefix_is_rejected_before_the_body_arrives() {
        let mut buf = BytesMut::from(&b"\x81\x80\x80"[..]);
        assert!(matches!(
            FrameDecoder::default().decode(&mut buf),
            Err(FrameError::LengthPrefix)
        ));
    }

    #[test]
    fn compression_requires_the_declared_size_and_a_complete_stream() {
        let mut encoder = ZlibEncoder::new(Vec::new(), Compression::fast());
        encoder.write_all(&[7; 512]).unwrap();
        let zlib = encoder.finish().unwrap();

        let mut decoder = FrameDecoder::default();
        decoder.enable_compression(256);
        for (len, bytes, append_junk) in [
            (511, zlib.as_slice(), false),
            (513, zlib.as_slice(), false),
            (512, &zlib[..zlib.len() - 1], false),
            (512, zlib.as_slice(), true),
            (MAX_UNCOMPRESSED_LEN + 1, zlib.as_slice(), false),
        ] {
            let mut wire = BytesMut::new();
            wire.put_varint(
                (varint_len(len as i32) + bytes.len() + usize::from(append_junk)) as i32,
            );
            wire.put_varint(len as i32);
            wire.extend_from_slice(bytes);
            if append_junk {
                wire.put_u8(0);
            }
            assert!(matches!(
                decoder.decode(&mut wire),
                Err(FrameError::BadCompression)
            ));
        }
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
