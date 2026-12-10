//! Lays records out into an image.

use bytemuck::Pod;
use xxhash_rust::xxh3::xxh3_64;

use crate::{
    Error,
    image::{HEADER_LEN, Header, Span, Str},
};

/// Builds one image in memory. A baker pushes its tables, then the root
/// record that lists them.
pub struct Writer {
    bytes: Vec<u8>,
    root: Option<u32>,
}

impl Default for Writer {
    fn default() -> Self {
        Self::new()
    }
}

impl Writer {
    pub fn new() -> Self {
        Self {
            bytes: vec![0; HEADER_LEN],
            root: None,
        }
    }

    /// Writes `items` aligned for `T` and returns where they went.
    pub fn slice<T: Pod>(&mut self, items: &[T]) -> Span<T> {
        let padding = self.bytes.len().next_multiple_of(align_of::<T>()) - self.bytes.len();
        self.bytes.extend(std::iter::repeat_n(0, padding));
        let offset = self.offset();
        self.bytes.extend_from_slice(bytemuck::cast_slice(items));
        // The end must be addressable too.
        self.offset();
        Span::new(
            offset,
            u32::try_from(items.len()).expect("a span fits in u32"),
        )
    }

    pub fn str(&mut self, text: &str) -> Str {
        Str(self.slice(text.as_bytes()))
    }

    /// Writes the record the image opens at. Every image has exactly one.
    pub fn root<T: Pod>(&mut self, root: &T) {
        assert!(self.root.is_none(), "an image has one root");
        self.root = Some(self.slice(std::slice::from_ref(root)).raw().offset);
    }

    fn offset(&self) -> u32 {
        u32::try_from(self.bytes.len()).expect("a content image tops out at 4 GiB")
    }

    /// The finished file: header, then payload.
    pub(crate) fn finish(mut self, key: [u8; 16], source: [u8; 20]) -> Result<Vec<u8>, Error> {
        let root = self
            .root
            .ok_or_else(|| Error::new("the baker wrote no root record"))?;
        let payload = &self.bytes[HEADER_LEN..];
        let header = Header {
            key,
            source,
            payload_len: payload.len() as u64,
            payload_hash: xxh3_64(payload),
            root,
        };
        header.write(&mut self.bytes[..HEADER_LEN]);
        Ok(self.bytes)
    }
}

#[cfg(test)]
mod tests {
    use bytemuck::{Pod, Zeroable};

    use super::*;
    use crate::Image;

    #[repr(C)]
    #[derive(Clone, Copy, Pod, Zeroable)]
    struct Root {
        words: Span<u64>,
        name: Str,
    }

    #[test]
    fn records_read_back_through_their_spans() {
        let mut writer = Writer::new();
        // A byte first, so the words have to be padded to their alignment.
        writer.slice(&[7u8]);
        let words = writer.slice(&[1u64, 2, 3]);
        let name = writer.str("glowberry");
        writer.root(&Root { words, name });
        let image = Image::from_bytes(&writer.finish([1; 16], [2; 20]).unwrap());
        let root = image.root::<Root>();
        assert_eq!(root.slice(root.words), [1, 2, 3]);
        assert_eq!(root.str(root.name), "glowberry");
    }

    #[test]
    #[should_panic(expected = "out of bounds")]
    fn a_span_past_the_end_panics() {
        let mut writer = Writer::new();
        writer.root(&Root {
            words: Span::new(0, 1 << 20),
            name: Str(Span::new(0, 0)),
        });
        let image = Image::from_bytes(&writer.finish([1; 16], [2; 20]).unwrap());
        let root = image.root::<Root>();
        root.slice(root.words);
    }
}
