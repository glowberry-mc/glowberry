//! Primitive encodings: VarInts, strings, UUIDs and compact vectors.

use bytes::BufMut;
use uuid::Uuid;

#[derive(Debug, thiserror::Error)]
pub enum DecodeError {
    #[error("packet ended early")]
    UnexpectedEnd,
    #[error("VarInt is longer than 5 bytes")]
    VarIntTooLong,
    #[error("VarInt has bits outside its 32-bit range")]
    VarIntOverflow,
    #[error("string of {0} bytes is over the limit")]
    StringTooLong(usize),
    #[error("string is not valid UTF-8")]
    InvalidUtf8,
    #[error("{0}")]
    Invalid(&'static str),
}

/// Encoders for protocol primitives, on top of [`BufMut`]'s big-endian numbers.
pub trait WriteExt: BufMut {
    fn put_varint(&mut self, value: i32) {
        let mut value = value as u32;
        while value >= 0x80 {
            self.put_u8(value as u8 | 0x80);
            value >>= 7;
        }
        self.put_u8(value as u8);
    }

    fn put_varlong(&mut self, value: i64) {
        let mut value = value as u64;
        while value >= 0x80 {
            self.put_u8(value as u8 | 0x80);
            value >>= 7;
        }
        self.put_u8(value as u8);
    }

    /// Writes a velocity vector in the compact format introduced in 26.3.
    /// Near-zero vectors take one byte. Other vectors have a
    /// six-byte prefix with three 15-bit axes and an optional VarInt scale tail.
    fn put_packed_velocity(&mut self, value: [f64; 3]) {
        const SCALE_LIMIT: u64 = (1 << 34) - 1;
        const QUANTISED_ZERO: f64 = 16_383.0;

        let bounded = value.map(|axis| {
            if axis.is_nan() {
                0.0
            } else {
                axis.clamp(-(SCALE_LIMIT as f64), SCALE_LIMIT as f64)
            }
        });
        let magnitude = bounded.into_iter().map(f64::abs).fold(0.0, f64::max);
        if magnitude < 0.5 / QUANTISED_ZERO {
            self.put_u8(0);
            return;
        }

        let scale = magnitude.ceil();
        let [x, y, z] = bounded.map(|axis| ((axis / scale + 1.0) * QUANTISED_ZERO).round() as u32);
        let scale = scale as u64;
        let extended_scale = (scale >> 2) as u32;
        let flags = u16::from(extended_scale != 0) << 2 | (scale as u16 & 3);

        // The little-endian word has the flags and low 13 bits of X.
        // The big-endian word holds the rest of X, then all of Y and Z.
        self.put_u16_le((x as u16) << 3 | flags);
        self.put_u32(z << 17 | y << 2 | x >> 13);
        if extended_scale != 0 {
            self.put_varint(extended_scale as i32);
        }
    }

    fn put_bool(&mut self, value: bool) {
        self.put_u8(value.into());
    }

    fn put_string(&mut self, value: &str) {
        self.put_varint(value.len() as i32);
        self.put_slice(value.as_bytes());
    }

    fn put_uuid(&mut self, value: Uuid) {
        self.put_u128(value.as_u128());
    }

    /// Writes a little-endian bit set with a VarInt byte length and drops
    /// trailing zero bytes. Versions before 26.3 used an array of longs.
    fn put_bitset(&mut self, words: &[u64]) {
        let bytes: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
        let len = bytes.iter().rposition(|&b| b != 0).map_or(0, |i| i + 1);
        self.put_varint(len as i32);
        self.put_slice(&bytes[..len]);
    }
}

impl<B: BufMut + ?Sized> WriteExt for B {}

/// Number of bytes `value` takes as a VarInt.
pub const fn varint_len(value: i32) -> usize {
    match value as u32 {
        0..0x80 => 1,
        0x80..0x4000 => 2,
        0x4000..0x20_0000 => 3,
        0x20_0000..0x1000_0000 => 4,
        _ => 5,
    }
}

/// A bounds-checked cursor over a received packet.
pub struct Reader<'a> {
    buf: &'a [u8],
}

impl<'a> Reader<'a> {
    pub fn new(buf: &'a [u8]) -> Self {
        Self { buf }
    }

    pub(crate) fn slice_mut(&mut self) -> &mut &'a [u8] {
        &mut self.buf
    }

    pub fn remaining(&self) -> usize {
        self.buf.len()
    }

    pub fn bytes(&mut self, len: usize) -> Result<&'a [u8], DecodeError> {
        if self.buf.len() < len {
            return Err(DecodeError::UnexpectedEnd);
        }
        let (head, tail) = self.buf.split_at(len);
        self.buf = tail;
        Ok(head)
    }

    pub(crate) fn array<const N: usize>(&mut self) -> Result<[u8; N], DecodeError> {
        self.bytes(N)?
            .try_into()
            .map_err(|_| DecodeError::UnexpectedEnd)
    }

    pub fn u8(&mut self) -> Result<u8, DecodeError> {
        Ok(self.array::<1>()?[0])
    }

    pub fn bool(&mut self) -> Result<bool, DecodeError> {
        Ok(self.u8()? != 0)
    }

    pub fn u16(&mut self) -> Result<u16, DecodeError> {
        Ok(u16::from_be_bytes(self.array()?))
    }

    pub fn i64(&mut self) -> Result<i64, DecodeError> {
        Ok(i64::from_be_bytes(self.array()?))
    }

    pub fn f32(&mut self) -> Result<f32, DecodeError> {
        Ok(f32::from_be_bytes(self.array()?))
    }

    pub fn f64(&mut self) -> Result<f64, DecodeError> {
        Ok(f64::from_be_bytes(self.array()?))
    }

    pub fn uuid(&mut self) -> Result<Uuid, DecodeError> {
        Ok(Uuid::from_u128(u128::from_be_bytes(self.array()?)))
    }

    /// Reads what [`WriteExt::put_packed_velocity`] writes.
    pub fn packed_vector(&mut self) -> Result<[f64; 3], DecodeError> {
        const QUANTISED_ZERO: f64 = 16_383.0;

        let first = self.u8()?;
        if first == 0 {
            return Ok([0.0; 3]);
        }
        let low = u32::from(first) | u32::from(self.u8()?) << 8;
        let high = u32::from_be_bytes(self.array()?);
        let mut scale = u64::from(low & 3);
        if low & 4 != 0 {
            scale |= u64::from(self.varint()? as u32) << 2;
        }
        let axes = [low >> 3 | (high & 3) << 13, high >> 2, high >> 17];
        Ok(axes.map(|axis| {
            let axis = f64::from(axis & 0x7FFF).min(2.0 * QUANTISED_ZERO);
            (axis / QUANTISED_ZERO - 1.0) * scale as f64
        }))
    }

    pub fn varint(&mut self) -> Result<i32, DecodeError> {
        let mut value = 0u32;
        for i in 0..5 {
            let byte = self.u8()?;
            if i == 4 && byte & 0x70 != 0 {
                return Err(DecodeError::VarIntOverflow);
            }
            value |= u32::from(byte & 0x7F) << (7 * i);
            if byte & 0x80 == 0 {
                return Ok(value as i32);
            }
        }
        Err(DecodeError::VarIntTooLong)
    }

    pub fn varlong(&mut self) -> Result<i64, DecodeError> {
        let mut value = 0u64;
        for i in 0..10 {
            let byte = self.u8()?;
            value |= u64::from(byte & 0x7F) << (7 * i);
            if byte & 0x80 == 0 {
                return Ok(value as i64);
            }
        }
        Err(DecodeError::VarIntTooLong)
    }

    pub(crate) fn finish(&self) -> Result<(), DecodeError> {
        if self.buf.is_empty() {
            Ok(())
        } else {
            Err(DecodeError::Invalid("trailing packet data"))
        }
    }

    pub(crate) fn identifier(&mut self) -> Result<&'a str, DecodeError> {
        let id = self.string(32_767)?;
        if valid_identifier(id) {
            Ok(id)
        } else {
            Err(DecodeError::Invalid("invalid resource identifier"))
        }
    }

    /// A string of at most `max_chars` UTF-16 code units, as vanilla counts them.
    pub fn string(&mut self, max_chars: usize) -> Result<&'a str, DecodeError> {
        let len = self.varint()?;
        let len = usize::try_from(len).map_err(|_| DecodeError::Invalid("negative length"))?;
        // A UTF-16 code unit is at most 3 bytes of UTF-8.
        if len > max_chars.saturating_mul(3) {
            return Err(DecodeError::StringTooLong(len));
        }
        let text = std::str::from_utf8(self.bytes(len)?).map_err(|_| DecodeError::InvalidUtf8)?;
        if text.encode_utf16().count() > max_chars {
            return Err(DecodeError::StringTooLong(len));
        }
        Ok(text)
    }
}

pub fn valid_identifier(id: &str) -> bool {
    let (namespace, path) = id.split_once(':').unwrap_or(("", id));
    let common = |c: u8| c.is_ascii_lowercase() || c.is_ascii_digit() || b"_.-".contains(&c);
    namespace != ".."
        && namespace.bytes().all(common)
        && path.bytes().all(|c| common(c) || c == b'/')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compact_velocity_matches_vanilla() {
        // Captured with tools/velocity-probe against 26.3.
        let minimum = 1.0_f64 / 32_766.0;
        let cases: [([f64; 3], &[u8]); 10] = [
            ([0.0; 3], b"\x00"),
            ([minimum.next_down(), 0.0, 0.0], b"\x00"),
            ([0.0, -minimum, 0.0], b"\xf9\xff\x7f\xfe\xff\xfd"),
            ([0.125, -0.25, 0.5], b"\xf9\x3f\xbf\xfe\xbf\xfe"),
            ([3.0, -1.5, 0.25], b"\xf3\xff\x8a\xa8\x80\x03"),
            (
                [3.0_f64.next_up(), -1.5, 0.25],
                b"\xf4\x7f\x87\xfe\x9f\xff\x01",
            ),
            ([1025.0, -512.5, 0.0], b"\xf5\xff\x7f\xfe\x80\x03\x80\x02"),
            (
                [f64::MAX, -f64::MAX, 1.0],
                b"\xf7\xff\x7f\xfe\x00\x03\xff\xff\xff\xff\x0f",
            ),
            ([f64::NAN, 0.5, -0.25], b"\xf9\xff\x5f\xff\x7f\xfd"),
            (
                [f64::INFINITY, f64::NEG_INFINITY, f64::NAN],
                b"\xf7\xff\x7f\xfe\x00\x03\xff\xff\xff\xff\x0f",
            ),
        ];
        for (value, expected) in cases {
            let mut bytes = Vec::new();
            bytes.put_packed_velocity(value);
            assert_eq!(bytes, expected, "{value:?}");
            let read = Reader::new(&bytes).packed_vector().unwrap();
            let limit = ((1_u64 << 34) - 1) as f64;
            let scale = read.into_iter().map(f64::abs).fold(1.0, f64::max).ceil();
            for (read, value) in read.into_iter().zip(value) {
                let value = if value.is_nan() {
                    0.0
                } else {
                    value.clamp(-limit, limit)
                };
                assert!((read - value).abs() <= scale * 1.0e-4, "{read} {value}");
            }
        }
    }

    #[test]
    fn varlongs_round_trip() {
        for value in [0, 1, 127, 128, i64::MAX, -1, i64::MIN] {
            let mut buf = Vec::new();
            buf.put_varlong(value);
            assert_eq!(Reader::new(&buf).varlong().unwrap(), value);
        }
        assert!(Reader::new(&[0x80; 11]).varlong().is_err());
    }

    #[test]
    fn varints_round_trip() {
        for value in [
            0,
            1,
            127,
            128,
            255,
            25565,
            2_097_151,
            i32::MAX,
            -1,
            i32::MIN,
        ] {
            let mut buf = Vec::new();
            buf.put_varint(value);
            assert_eq!(buf.len(), varint_len(value), "{value}");
            assert_eq!(Reader::new(&buf).varint().unwrap(), value);
        }
        // Known encodings from the protocol docs.
        let mut buf = Vec::new();
        buf.put_varint(-1);
        assert_eq!(buf, [0xff, 0xff, 0xff, 0xff, 0x0f]);
    }

    #[test]
    fn bitsets_match_java_to_byte_array() {
        let mut buf = Vec::new();
        buf.put_bitset(&[0x3FF_FFFE]);
        assert_eq!(buf, [4, 0xFE, 0xFF, 0xFF, 0x03]);
        buf.clear();
        buf.put_bitset(&[0]);
        assert_eq!(buf, [0]);
    }

    #[test]
    fn strings_respect_vanilla_limits() {
        let mut buf = Vec::new();
        buf.put_string("Notch");
        assert_eq!(Reader::new(&buf).string(16).unwrap(), "Notch");
        assert!(Reader::new(&buf).string(4).is_err());
    }
}
