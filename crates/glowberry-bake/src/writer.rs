//! Lays records out into an image.

use bytemuck::Pod;

use crate::{
    Error, RawSpan,
    image::{HEADER_LEN, Header, RECORD_ALIGN, Span, Str, checksum},
};

/// Builds one image in memory. A baker pushes its tables, then the root
/// record that lists them.
pub struct Writer {
    bytes: Vec<u8>,
    root: Option<RawSpan>,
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

    /// Writes `items` aligned for `T` and returns where they went. A type
    /// aligned beyond what an image is read into can't be written.
    pub fn slice<T: Pod>(&mut self, items: &[T]) -> Span<T> {
        const {
            assert!(
                align_of::<T>() <= RECORD_ALIGN,
                "a content image record is aligned to at most 8 bytes"
            )
        };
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

    /// Writes the record the image opens at. Every image has exactly one,
    /// and it isn't zero sized, which the opener refuses as damage.
    pub fn root<T: Pod>(&mut self, root: &T) {
        const { assert!(size_of::<T>() > 0, "a content image root has a size") };
        assert!(self.root.is_none(), "an image has one root");
        // Aligned to the most any record needs, which the opener checks.
        self.bytes
            .resize(self.bytes.len().next_multiple_of(RECORD_ALIGN), 0);
        let offset = self.slice(std::slice::from_ref(root)).raw().offset;
        self.root = Some(RawSpan {
            offset,
            len: u32::try_from(size_of::<T>()).expect("a root fits in u32"),
        });
    }

    fn offset(&self) -> u32 {
        u32::try_from(self.bytes.len()).expect("a content image tops out at 4 GiB")
    }

    /// The finished file: header, then payload. `inputs` are the calls the
    /// baker made to its source and `inputs_hash` what they returned (see
    /// `store`), so the image can be checked against its source later.
    pub(crate) fn finish(
        mut self,
        key: [u8; 16],
        source: [u8; 20],
        inputs: &[String],
        inputs_hash: [u8; 16],
    ) -> Result<Vec<u8>, Error> {
        let root = self
            .root
            .ok_or_else(|| Error::new("the baker wrote no root record"))?;
        // NUL can't be in a path, so it separates them.
        let mut list = String::new();
        for input in inputs {
            debug_assert!(!input.contains('\0'));
            list.push_str(input);
            list.push('\0');
        }
        let inputs = self.str(&list);
        let mut header = Header::new(key, source, root, inputs, inputs_hash);
        header.payload_len = (self.bytes.len() - HEADER_LEN) as u64;
        self.bytes[..HEADER_LEN].copy_from_slice(bytemuck::bytes_of(&header));
        header.checksum = checksum(&self.bytes);
        self.bytes[..HEADER_LEN].copy_from_slice(bytemuck::bytes_of(&header));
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
        let image = Image::from_bytes(&writer.finish([1; 16], [2; 20], &[], [0; 16]).unwrap());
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
        let image = Image::from_bytes(&writer.finish([1; 16], [2; 20], &[], [0; 16]).unwrap());
        let root = image.root::<Root>();
        root.slice(root.words);
    }
}
