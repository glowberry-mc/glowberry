//! Network NBT, write side only for now. Since 1.20.2 the root tag on the
//! wire has a type byte but no name.

use bytes::BufMut;

#[derive(Clone, Debug, PartialEq)]
pub enum Tag {
    Byte(i8),
    Short(i16),
    Int(i32),
    Long(i64),
    Float(f32),
    Double(f64),
    String(String),
    /// Every element must be the same kind of tag.
    List(Vec<Tag>),
    Compound(Vec<(String, Tag)>),
    IntArray(Vec<i32>),
    LongArray(Vec<i64>),
}

impl Tag {
    fn type_id(&self) -> u8 {
        match self {
            Tag::Byte(_) => 1,
            Tag::Short(_) => 2,
            Tag::Int(_) => 3,
            Tag::Long(_) => 4,
            Tag::Float(_) => 5,
            Tag::Double(_) => 6,
            Tag::String(_) => 8,
            Tag::List(_) => 9,
            Tag::Compound(_) => 10,
            Tag::IntArray(_) => 11,
            Tag::LongArray(_) => 12,
        }
    }

    /// Writes this tag as a nameless network root.
    pub fn write_network(&self, out: &mut impl BufMut) {
        out.put_u8(self.type_id());
        self.write_payload(out);
    }

    fn write_payload(&self, out: &mut impl BufMut) {
        match self {
            Tag::Byte(v) => out.put_i8(*v),
            Tag::Short(v) => out.put_i16(*v),
            Tag::Int(v) => out.put_i32(*v),
            Tag::Long(v) => out.put_i64(*v),
            Tag::Float(v) => out.put_f32(*v),
            Tag::Double(v) => out.put_f64(*v),
            Tag::String(v) => put_mutf8(out, v),
            Tag::List(items) => {
                out.put_u8(items.first().map_or(0, Tag::type_id));
                out.put_i32(items.len() as i32);
                for item in items {
                    item.write_payload(out);
                }
            }
            Tag::Compound(entries) => {
                for (name, tag) in entries {
                    out.put_u8(tag.type_id());
                    put_mutf8(out, name);
                    tag.write_payload(out);
                }
                out.put_u8(0);
            }
            Tag::IntArray(values) => {
                out.put_i32(values.len() as i32);
                values.iter().for_each(|v| out.put_i32(*v));
            }
            Tag::LongArray(values) => {
                out.put_i32(values.len() as i32);
                values.iter().for_each(|v| out.put_i64(*v));
            }
        }
    }
}

/// Java's "modified UTF-8": NUL becomes two bytes and characters outside the
/// BMP are written as surrogate pairs, each encoded like a 3 byte character.
fn put_mutf8(out: &mut impl BufMut, text: &str) {
    let mut bytes = Vec::with_capacity(text.len());
    for unit in text.encode_utf16() {
        match unit {
            0x01..=0x7F => bytes.push(unit as u8),
            0x00 | 0x80..=0x7FF => {
                bytes.push(0xC0 | (unit >> 6) as u8);
                bytes.push(0x80 | (unit & 0x3F) as u8);
            }
            _ => {
                bytes.push(0xE0 | (unit >> 12) as u8);
                bytes.push(0x80 | ((unit >> 6) & 0x3F) as u8);
                bytes.push(0x80 | (unit & 0x3F) as u8);
            }
        }
    }
    out.put_u16(bytes.len() as u16);
    out.put_slice(&bytes);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_nameless_compound() {
        let tag = Tag::Compound(vec![("text".into(), Tag::String("hi".into()))]);
        let mut buf = Vec::new();
        tag.write_network(&mut buf);
        assert_eq!(
            buf,
            [10, 8, 0, 4, b't', b'e', b'x', b't', 0, 2, b'h', b'i', 0]
        );
    }

    #[test]
    fn modified_utf8_matches_java() {
        let mut buf = Vec::new();
        put_mutf8(&mut buf, "\0é😀");
        assert_eq!(
            buf,
            [
                0, 10, 0xC0, 0x80, 0xC3, 0xA9, 0xED, 0xA0, 0xBD, 0xED, 0xB8, 0x80
            ]
        );
    }
}
