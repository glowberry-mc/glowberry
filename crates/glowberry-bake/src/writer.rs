//! Lays records out into an image.

use std::{any::TypeId, collections::HashMap};

use bytemuck::Pod;

use crate::{
    Error, RawSpan, Section,
    image::{HEADER_LEN, Header, RECORD_ALIGN, Span, Str, checksum},
};

type SharedSlices = HashMap<TypeId, HashMap<Vec<u8>, RawSpan>>;

/// Builds one image in memory. A baker pushes its tables, then the root
/// record that lists them.
pub struct Writer {
    bytes: Vec<u8>,
    root: Option<RawSpan>,
    resident: Option<u32>,
    shared_slices: SharedSlices,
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
            resident: None,
            shared_slices: HashMap::new(),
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

    /// Reuses the span of an identical slice previously shared by this writer.
    pub fn slice_shared<T: Pod>(&mut self, items: &[T]) -> Span<T> {
        // Byte equality can't distinguish different lengths of zero-sized records.
        if size_of::<T>() == 0 {
            return self.slice(items);
        }
        let bytes = bytemuck::cast_slice(items);
        let record_type = TypeId::of::<T>();
        if let Some(raw) = self
            .shared_slices
            .get(&record_type)
            .and_then(|spans| spans.get(bytes))
        {
            return Span::new(raw.offset, raw.len);
        }
        let span = self.slice(items);
        self.shared_slices
            .entry(record_type)
            .or_default()
            .insert(bytes.to_vec(), span.raw());
        span
    }

    pub fn str(&mut self, text: &str) -> Str {
        Str(self.slice(text.as_bytes()))
    }

    pub fn str_shared(&mut self, text: &str) -> Str {
        Str(self.slice_shared(text.as_bytes()))
    }

    /// Appends an independent section before the image's resident records.
    /// Its spans start at zero within the section.
    pub fn section<T: Pod>(&mut self, write: impl FnOnce(&mut Self) -> T) -> Section<T> {
        self.try_section(|out| Ok(write(out))).unwrap()
    }

    /// Appends a section only if its baker succeeds.
    pub fn try_section<T: Pod>(
        &mut self,
        write: impl FnOnce(&mut Self) -> Result<T, Error>,
    ) -> Result<Section<T>, Error> {
        let mut section = Self::section_writer();
        let root = write(&mut section)?;
        Ok(self.append_section(section, root))
    }

    /// Bakes two independent sections together so records in one can name
    /// spans in the other. Each span is relative to the writer that made it.
    pub fn try_section_pair<A: Pod, B: Pod>(
        &mut self,
        write: impl FnOnce(&mut Self, &mut Self) -> Result<(A, B), Error>,
    ) -> Result<(Section<A>, Section<B>), Error> {
        let mut first = Self::section_writer();
        let mut second = Self::section_writer();
        let (a, b) = write(&mut first, &mut second)?;
        Ok((
            self.append_section(first, a),
            self.append_section(second, b),
        ))
    }

    fn section_writer() -> Self {
        let mut section = Self::new();
        section.bytes.clear();
        section
    }

    fn append_section<T: Pod>(&mut self, mut section: Self, root: T) -> Section<T> {
        assert!(self.resident.is_none() && self.root.is_none());
        assert!(section.resident.is_none() && section.root.is_none());
        let root = section.slice(std::slice::from_ref(&root));
        let checksum = xxhash_rust::xxh3::xxh3_64(&section.bytes);
        self.bytes
            .resize(self.bytes.len().next_multiple_of(RECORD_ALIGN), 0);
        Section::new(checksum, self.slice(&section.bytes), root)
    }

    /// Finishes the deferred region. Only records written after this
    /// point can be read directly from the outer image.
    pub fn begin_index(&mut self) {
        assert!(self.resident.is_none() && self.root.is_none());
        self.bytes
            .resize(self.bytes.len().next_multiple_of(RECORD_ALIGN), 0);
        self.resident = Some(self.offset());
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
        if let Some(resident) = self.resident {
            header.resident = resident;
        }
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
