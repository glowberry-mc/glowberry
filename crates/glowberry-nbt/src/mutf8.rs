//! Java modified UTF-8 (MUTF-8) encoding and decoding as used by
//! `DataInputStream.readUTF` and `DataOutputStream.writeUTF`.
//!
//! Differences from standard UTF-8:
//! - U+0000 (NUL) is encoded as two bytes (`C0 80`) instead of `00`. On read,
//!   both `C0 80` and a raw `00` byte decode to U+0000, matching Java's
//!   `DataInputStream.readUTF`.
//! - Supplementary characters (U+10000..=U+10FFFF) are encoded as their UTF-16
//!   surrogate pair, each surrogate written as a 3 byte sequence (`ED A0..AF ..`
//!   followed by `ED B0..BF ..`), for 6 bytes total. Standard 4 byte UTF-8
//!   sequences (`F0..=F4`) are rejected, matching Java.
//! - Strings are prefixed by an unsigned 16 bit byte length, so strings whose
//!   encoded form exceeds 65,535 bytes return [`Error::StringTooLong`] rather
//!   than truncating.
//!
//! ## Lone surrogates
//!
//! Java strings are arbitrary UTF-16 and `DataInputStream.readUTF` accepts
//! unpaired surrogates, which a Rust `String` cannot represent. Decoding
//! replaces any lone surrogate with U+FFFD while still counting its UTF-16 code
//! unit for byte accounting. This is the one case where a decode/encode round
//! trip is not byte-exact against Java. Overlong encodings, malformed
//! continuation bytes and 4 byte UTF-8 follow `DataInputStream.readUTF`
//! directly.

use crate::Error;

/// Returns the exact length of `text` in modified UTF-8 bytes.
pub fn encoded_len(text: &str) -> usize {
    if is_utf8_identical(text) {
        return text.len();
    }
    let mut len = 0usize;
    for unit in text.encode_utf16() {
        len += match unit {
            0x0001..=0x007F => 1,
            0x0000 | 0x0080..=0x07FF => 2,
            0x0800..=0xFFFF => 3,
        };
    }
    len
}

/// True when `text.as_bytes()` is already valid modified UTF-8.
///
/// Standard UTF-8 and modified UTF-8 agree on every BMP character except NUL.
/// A UTF-8 string contains no NUL and no supplementary character iff no byte is
/// `0x00` and no lead byte is `>= 0xF0`.
#[inline]
pub(crate) fn is_utf8_identical(text: &str) -> bool {
    text.as_bytes().iter().all(|&b| b != 0 && b < 0xF0)
}

/// Encodes `text` as modified UTF-8 into `out` (without the 2 byte length
/// prefix), returning an error if the encoded byte length exceeds 65,535.
pub fn encode_into(text: &str, out: &mut Vec<u8>) -> Result<u16, Error> {
    if is_utf8_identical(text) {
        let len = u16::try_from(text.len()).map_err(|_| Error::StringTooLong(text.len()))?;
        out.extend_from_slice(text.as_bytes());
        return Ok(len);
    }

    let len = encoded_len(text);
    let len_u16 = u16::try_from(len).map_err(|_| Error::StringTooLong(len))?;
    out.reserve(len);
    for unit in text.encode_utf16() {
        match unit {
            0x0001..=0x007F => out.push(unit as u8),
            0x0000 | 0x0080..=0x07FF => {
                out.push(0xC0 | (unit >> 6) as u8);
                out.push(0x80 | (unit & 0x3F) as u8);
            }
            _ => {
                out.push(0xE0 | (unit >> 12) as u8);
                out.push(0x80 | ((unit >> 6) & 0x3F) as u8);
                out.push(0x80 | (unit & 0x3F) as u8);
            }
        }
    }
    Ok(len_u16)
}

/// Decodes modified UTF-8 bytes into a `String` and returns `(string, utf16_len)`.
///
/// `utf16_len` is the number of Java `char` (UTF-16) code units, which matches
/// `String.length()` for vanilla's NBT byte accounting.
pub fn decode(bytes: &[u8]) -> Result<(String, usize), Error> {
    // Fast path: pure ASCII is identical in UTF-8, MUTF-8 and UTF-16 length.
    if bytes.is_ascii() {
        let s = std::str::from_utf8(bytes).map_err(|_| Error::InvalidMutf8)?;
        return Ok((s.to_owned(), bytes.len()));
    }

    let mut out = String::with_capacity(bytes.len());
    let mut utf16_len = 0usize;
    let mut i = 0usize;

    while i < bytes.len() {
        let unit = next_code_unit(bytes, &mut i)?;
        utf16_len += 1;

        if (0xD800..=0xDBFF).contains(&unit) {
            if i < bytes.len() {
                let next_pos = i;
                let next = next_code_unit(bytes, &mut i)?;
                if (0xDC00..=0xDFFF).contains(&next) {
                    utf16_len += 1;
                    let scalar =
                        0x10000 + ((u32::from(unit) - 0xD800) << 10) + (u32::from(next) - 0xDC00);
                    out.push(char::from_u32(scalar).expect("valid surrogate pair"));
                    continue;
                }
                // Not a low surrogate: rewind so `next` is decoded on the next
                // iteration (it might itself start a valid surrogate pair).
                i = next_pos;
            }
            out.push(char::REPLACEMENT_CHARACTER);
        } else if (0xDC00..=0xDFFF).contains(&unit) {
            out.push(char::REPLACEMENT_CHARACTER);
        } else {
            out.push(char::from_u32(u32::from(unit)).expect("non-surrogate BMP scalar"));
        }
    }

    Ok((out, utf16_len))
}

#[inline]
fn next_code_unit(bytes: &[u8], i: &mut usize) -> Result<u16, Error> {
    let b0 = bytes[*i];
    match b0 >> 4 {
        0..=7 => {
            *i += 1;
            Ok(u16::from(b0))
        }
        12 | 13 => {
            if *i + 1 >= bytes.len() {
                return Err(Error::InvalidMutf8);
            }
            let b1 = bytes[*i + 1];
            if (b1 & 0xC0) != 0x80 {
                return Err(Error::InvalidMutf8);
            }
            *i += 2;
            Ok((u16::from(b0 & 0x1F) << 6) | u16::from(b1 & 0x3F))
        }
        14 => {
            if *i + 2 >= bytes.len() {
                return Err(Error::InvalidMutf8);
            }
            let b1 = bytes[*i + 1];
            let b2 = bytes[*i + 2];
            if (b1 & 0xC0) != 0x80 || (b2 & 0xC0) != 0x80 {
                return Err(Error::InvalidMutf8);
            }
            *i += 3;
            Ok((u16::from(b0 & 0x0F) << 12) | (u16::from(b1 & 0x3F) << 6) | u16::from(b2 & 0x3F))
        }
        _ => Err(Error::InvalidMutf8),
    }
}
