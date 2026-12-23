//! The image format and views over a loaded image.
//!
//! An image is a 104 byte header, then the payload. Offsets are `u32` from
//! the start of the file, in native byte order: an image never leaves the
//! machine that baked it. Each run of records is aligned for its type, and
//! an image is read into memory aligned to 8 bytes, so records are read in
//! place.
//!
//! | Bytes | Field |
//! | --- | --- |
//! | 0..8 | Magic `GLOWBAKE` |
//! | 8..12 | Container version |
//! | 12..16 | Byte order mark, `0x0A0B0C0D` written natively |
//! | 16..32 | Key, repeating the file name's |
//! | 32..40 | Payload length |
//! | 40..60 | The source's identity, for messages |
//! | 60..68 | The root record: its offset and its size in bytes |
//! | 68..76 | What the baker read from its source, as one string |
//! | 76..92 | xxh3-128 of what those reads returned |
//! | 92..96 | Start of the resident records, after any deferred sections |
//! | 96..104 | xxh3-64 of bytes 0..96 and the payload |
//!
//! The checksum covers every other header field, so a damaged root or
//! input list is caught with the payload. It finds damage, not forgery:
//! a writer could compute a matching checksum. The cache directory is
//! trusted as the binary is, and anyone who can write it could as well
//! replace the server.

use std::{
    fmt,
    fs::File,
    io::{self, Read, Seek, SeekFrom},
    marker::PhantomData,
    mem::offset_of,
    ops::{Deref, DerefMut, Range},
    sync::{Mutex, PoisonError},
};

use bytemuck::{Pod, Zeroable};
use xxhash_rust::xxh3::{Xxh3, xxh3_64};

pub(crate) const HEADER_LEN: usize = size_of::<Header>();
const MAGIC: [u8; 8] = *b"GLOWBAKE";
const CONTAINER_VERSION: u32 = 3;
const BYTE_ORDER: u32 = 0x0A0B_0C0D;
/// Records are aligned to at most this, and so is the root.
pub(crate) const RECORD_ALIGN: usize = 8;
const _: () = assert!(
    align_of::<u64>() >= RECORD_ALIGN,
    "images are read into `u64`s"
);

/// The header, laid out as the module's table.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(crate) struct Header {
    magic: [u8; 8],
    version: u32,
    byte_order: u32,
    pub key: [u8; 16],
    pub payload_len: u64,
    pub source: [u8; 20],
    pub root: RawSpan,
    pub inputs: Str,
    pub inputs_hash: [u8; 16],
    pub resident: u32,
    pub checksum: u64,
}

impl Header {
    pub fn new(
        key: [u8; 16],
        source: [u8; 20],
        root: RawSpan,
        inputs: Str,
        inputs_hash: [u8; 16],
    ) -> Self {
        Self {
            magic: MAGIC,
            version: CONTAINER_VERSION,
            byte_order: BYTE_ORDER,
            key,
            payload_len: 0,
            source,
            root,
            inputs,
            inputs_hash,
            resident: HEADER_LEN as u32,
            checksum: 0,
        }
    }
}

/// The checksum of a whole image file: everything but the checksum field.
pub(crate) fn checksum(file: &[u8]) -> u64 {
    let mut hasher = Xxh3::new();
    hasher.update(&file[..offset_of!(Header, checksum)]);
    hasher.update(&file[HEADER_LEN..]);
    hasher.digest()
}

/// Where a run of records sits: an offset from the start of the image and a
/// count of elements.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Pod, Zeroable)]
pub struct RawSpan {
    pub offset: u32,
    pub len: u32,
}

/// A run of `T` records in an image. Resolve it through [`Image::slice`].
#[repr(transparent)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Pod, Zeroable)]
pub struct Span<T>(RawSpan, PhantomData<T>);

impl<T: Pod> Span<T> {
    pub(crate) fn new(offset: u32, len: u32) -> Self {
        Self(RawSpan { offset, len }, PhantomData)
    }

    pub fn len(self) -> usize {
        self.0.len as usize
    }

    pub fn is_empty(self) -> bool {
        self.0.len == 0
    }

    pub fn raw(self) -> RawSpan {
        self.0
    }

    /// Part of this span, by element index. Panics if the part falls
    /// outside the span or past the 4 GiB an image can address.
    pub fn part(self, range: Range<usize>) -> Self {
        assert!(
            range.start <= range.end && range.end <= self.len(),
            "{range:?} is outside a span of {}",
            self.len()
        );
        // Checked all the way: wrapping would land inside the image and
        // read unrelated records without a word.
        let offset = range
            .start
            .checked_mul(size_of::<T>())
            .and_then(|bytes| u32::try_from(bytes).ok())
            .and_then(|bytes| self.0.offset.checked_add(bytes))
            .expect("a span's part overflows an image's offsets");
        Self::new(offset, (range.end - range.start) as u32)
    }
}

/// UTF-8 text in an image. Resolve it through [`Image::str`].
#[repr(transparent)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Pod, Zeroable)]
pub struct Str(pub(crate) Span<u8>);

impl Str {
    /// For reading text out of a [`SectionData`], which hands out bytes.
    pub fn bytes(self) -> Span<u8> {
        self.0
    }
}

/// A self-contained image section, read and checked only when needed.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(crate) struct SectionRaw {
    checksum: u64,
    bytes: Span<u8>,
    root: RawSpan,
}

#[repr(transparent)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct Section<T>(SectionRaw, PhantomData<T>);

impl<T: Pod> Section<T> {
    pub(crate) fn new(checksum: u64, bytes: Span<u8>, root: Span<T>) -> Self {
        assert_eq!(root.len(), 1);
        Self(
            SectionRaw {
                checksum,
                bytes,
                root: RawSpan {
                    offset: root.raw().offset,
                    len: size_of::<T>() as u32,
                },
            },
            PhantomData,
        )
    }

    pub fn is_empty(self) -> bool {
        self.0.bytes.is_empty()
    }
}

/// An image, checked and held in the process's own memory for the rest of
/// its life, so everything read from it is `'static`.
///
/// Not a mapping of the cache file: a reference into a mapping is only
/// sound while nobody writes the file, and another process with the file
/// open for writing could change a checked string under a `&str`. A copy
/// that was checked is the copy that is read.
pub struct Image {
    bytes: &'static [u8],
    base: usize,
    root: RawSpan,
    deferred: Option<Mutex<File>>,
}

impl fmt::Debug for Image {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Image")
            .field("len", &self.bytes.len())
            .finish()
    }
}

/// Why an image on disk can't be used.
pub(crate) enum OpenError {
    /// The file is there but isn't the image it should be: damaged, cut
    /// short or for another key.
    Damaged(String),
    Io(io::Error),
}

/// The writer and reader use the same aligned storage so an embedded
/// host can keep the writer's allocation. The last word may be partial.
pub(crate) struct AlignedBytes {
    words: Vec<u64>,
    len: usize,
}

impl AlignedBytes {
    pub fn zeroed(len: usize) -> Self {
        Self {
            words: vec![0; len.div_ceil(RECORD_ALIGN)],
            len,
        }
    }

    pub fn append(&mut self, bytes: &[u8], align: usize) -> u32 {
        let start = self.len.next_multiple_of(align);
        let end = start.checked_add(bytes.len()).expect("image size overflow");
        assert!(
            u32::try_from(end).is_ok(),
            "a content image tops out at 4 GiB"
        );
        let words = end.div_ceil(RECORD_ALIGN);
        // A large section can set an arbitrary capacity that Vec would
        // then double for every growth. On Wasm those pages stay allocated.
        if words > self.words.capacity() {
            self.words
                .reserve_exact(words.next_power_of_two() - self.words.len());
        }
        // Unwritten bytes in the last word are already zero padding.
        self.words.resize(words, 0);
        self.len = end;
        self[start..].copy_from_slice(bytes);
        start as u32
    }
}

impl Deref for AlignedBytes {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        &bytemuck::cast_slice(&self.words)[..self.len]
    }
}

impl DerefMut for AlignedBytes {
    fn deref_mut(&mut self) -> &mut [u8] {
        &mut bytemuck::cast_slice_mut(&mut self.words)[..self.len]
    }
}

/// An image checked but not yet kept.
pub(crate) struct Checked {
    bytes: AlignedBytes,
    base: usize,
    pub header: Header,
    deferred: Option<File>,
}

impl Checked {
    fn read_header(mut file: &File, key: &[u8; 16]) -> Result<(Header, usize), OpenError> {
        let len = file.metadata().map_err(OpenError::Io)?.len();
        let len = usize::try_from(len)
            .ok()
            .filter(|&len| len <= u32::MAX as usize)
            .ok_or_else(|| OpenError::Damaged("larger than an image can be".into()))?;
        // The header first, so a file grown past the image it holds is
        // refused before a buffer its size is allocated.
        if len < HEADER_LEN {
            return Err(OpenError::Damaged("shorter than its header".into()));
        }
        let mut header = Header::zeroed();
        file.seek(SeekFrom::Start(0)).map_err(OpenError::Io)?;
        Self::read_exact(file, bytemuck::bytes_of_mut(&mut header))?;
        Self::check_header(&header, key, len).map_err(OpenError::Damaged)?;
        Ok((header, len))
    }

    fn read_exact(mut file: &File, bytes: &mut [u8]) -> Result<(), OpenError> {
        match file.read_exact(bytes) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => {
                Err(OpenError::Damaged("changed while it was read".into()))
            }
            Err(e) => Err(OpenError::Io(e)),
        }
    }

    fn check_end(mut file: &File) -> Result<(), OpenError> {
        // A file that grew while it was read isn't what was checked.
        if file.read(&mut [0]).map_err(OpenError::Io)? != 0 {
            return Err(OpenError::Damaged("changed while it was read".into()));
        }
        Ok(())
    }

    /// Checks the whole image, recording the checksum of the root so early
    /// section reads can validate their descriptor without scanning the file.
    pub fn verify(file: &File, key: &[u8; 16]) -> Result<RootCheck, OpenError> {
        let (header, len) = Self::read_header(file, key)?;
        let offset = header.root.offset as usize;
        let size = header.root.len as usize;
        let mut hash = Self::hasher(&header);
        let mut root_hash = Xxh3::new();
        Self::hash_bytes(file, offset - HEADER_LEN, |bytes| hash.update(bytes))?;
        Self::hash_bytes(file, size, |bytes| {
            root_hash.update(bytes);
            hash.update(bytes);
        })?;
        Self::hash_bytes(file, len - offset - size, |bytes| hash.update(bytes))?;
        Self::check_hash(&header, hash)?;
        Self::check_end(file)?;
        Ok(RootCheck::new(&header, root_hash.digest()))
    }

    fn hasher(header: &Header) -> Xxh3 {
        let mut hash = Xxh3::new();
        hash.update(&bytemuck::bytes_of(header)[..offset_of!(Header, checksum)]);
        hash
    }

    fn hash_bytes(
        file: &File,
        mut remaining: usize,
        mut update: impl FnMut(&[u8]),
    ) -> Result<(), OpenError> {
        let mut buffer = [0; 4 * 1024];
        while remaining != 0 {
            let size = remaining.min(buffer.len());
            Self::read_exact(file, &mut buffer[..size])?;
            update(&buffer[..size]);
            remaining -= size;
        }
        Ok(())
    }

    fn check_hash(header: &Header, hash: Xxh3) -> Result<(), OpenError> {
        if hash.digest() != header.checksum {
            return Err(OpenError::Damaged("it fails its checksum".into()));
        }
        Ok(())
    }

    /// Reads all of `file` and checks it is a whole image for `key`.
    pub fn read(file: &File, key: &[u8; 16]) -> Result<Self, OpenError> {
        let (header, end) = Self::read_header(file, key)?;
        // WASI cannot duplicate file handles for deferred reads, so keep the
        // whole image in memory there.
        #[cfg(target_os = "wasi")]
        {
            let mut bytes = AlignedBytes::zeroed(end);
            bytes[..HEADER_LEN].copy_from_slice(bytemuck::bytes_of(&header));
            Self::read_exact(file, &mut bytes[HEADER_LEN..])?;
            let mut hash = Self::hasher(&header);
            hash.update(&bytes[HEADER_LEN..]);
            Self::check_hash(&header, hash)?;
            Self::check_end(file)?;
            Ok(Self {
                bytes,
                base: 0,
                header,
                deferred: None,
            })
        }
        #[cfg(not(target_os = "wasi"))]
        {
            let base = header.resident as usize;
            let mut bytes = AlignedBytes::zeroed(end - base);
            let mut hash = Self::hasher(&header);
            let deferred = if base > HEADER_LEN {
                Self::hash_bytes(file, base - HEADER_LEN, |bytes| hash.update(bytes))?;
                Some(file.try_clone().map_err(OpenError::Io)?)
            } else {
                None
            };
            Self::read_exact(file, &mut bytes)?;
            hash.update(&bytes);
            Self::check_hash(&header, hash)?;
            Self::check_end(file)?;
            Ok(Self {
                bytes,
                base,
                header,
                deferred,
            })
        }
    }

    pub fn root_check(&self) -> RootCheck {
        let offset = self.header.root.offset as usize - self.base;
        let bytes = &self.bytes[offset..][..self.header.root.len as usize];
        RootCheck::new(&self.header, xxh3_64(bytes))
    }

    /// Keep the deferred region too, since there is no file to read it from.
    pub fn from_bytes(mut bytes: AlignedBytes, key: &[u8; 16]) -> Result<Self, String> {
        let header: Header = bytes
            .get(..HEADER_LEN)
            .map(bytemuck::pod_read_unaligned)
            .ok_or("shorter than its header")?;
        Self::check_header(&header, key, bytes.len())?;
        if checksum(&bytes) != header.checksum {
            return Err("it fails its checksum".into());
        }
        // Release the writer's spare capacity before baking the next image.
        bytes.words.shrink_to_fit();
        Ok(Self {
            bytes,
            base: 0,
            header,
            deferred: None,
        })
    }

    /// What the header alone can say about a file of `len` bytes.
    fn check_header(header: &Header, key: &[u8; 16], len: usize) -> Result<(), String> {
        if header.magic != MAGIC {
            return Err("not a content image".into());
        }
        if header.version != CONTAINER_VERSION {
            return Err(format!("container version {}", header.version));
        }
        if header.byte_order != BYTE_ORDER {
            return Err("baked with another byte order".into());
        }
        if &header.key != key {
            return Err("its header has another key".into());
        }
        let payload = len - HEADER_LEN;
        if header.payload_len != payload as u64 {
            return Err(format!(
                "{payload} bytes of payload where its header says {}",
                header.payload_len
            ));
        }
        // The checksum only says the header is as written. Check the root
        // lies in the payload, so a view can't be built anywhere else.
        let RawSpan { offset, len: size } = header.root;
        let (start, size) = (offset as usize, size as usize);
        let resident = header.resident as usize;
        if resident < HEADER_LEN
            || !resident.is_multiple_of(RECORD_ALIGN)
            || start < resident
            || !start.is_multiple_of(RECORD_ALIGN)
            || size == 0
            || start.checked_add(size).is_none_or(|end| end > len)
        {
            return Err("its root record is out of bounds".into());
        }
        Ok(())
    }

    /// What the baker read from its source, in order, or `None` if the
    /// list can't be read, which only a bad baker could cause.
    pub fn inputs(&self) -> Option<impl Iterator<Item = &str>> {
        let span = self.header.inputs.0.raw();
        let start = (span.offset as usize).checked_sub(self.base)?;
        let bytes = self
            .bytes
            .get(start..start.checked_add(span.len as usize)?)?;
        let text = std::str::from_utf8(bytes).ok()?;
        Some(text.split_terminator('\0'))
    }

    /// What the image takes in memory.
    pub fn size(&self) -> usize {
        self.bytes.len
    }

    /// Keeps the image for the life of the process, without its input
    /// list: the writer puts that last, and it only matters at startup.
    pub fn keep(self) -> &'static Image {
        let Self {
            bytes: AlignedBytes { mut words, mut len },
            base,
            header,
            deferred,
        } = self;
        let inputs = header.inputs.0.raw();
        if let Some(start) = (inputs.offset as usize).checked_sub(base)
            && start.checked_add(inputs.len as usize) == Some(len)
        {
            len = start;
            words.truncate(len.div_ceil(RECORD_ALIGN));
        }
        let words: &'static [u64] = Box::leak(words.into_boxed_slice());
        Box::leak(Box::new(Image {
            bytes: &bytemuck::cast_slice(words)[..len],
            base,
            root: header.root,
            deferred: deferred.map(Mutex::new),
        }))
    }
}

/// The root and resident boundary authenticated when this file opened.
pub(crate) struct RootCheck {
    root: RawSpan,
    resident: usize,
    checksum: u64,
}

impl RootCheck {
    fn new(header: &Header, checksum: u64) -> Self {
        Self {
            root: header.root,
            resident: header.resident as usize,
            checksum,
        }
    }

    pub fn read_section<R: Pod, T: Pod>(
        &self,
        mut file: &File,
        select: impl FnOnce(&R) -> Section<T>,
    ) -> Result<SectionData<T>, OpenError> {
        if self.root.len as usize != size_of::<R>() {
            return Err(OpenError::Damaged("its root has another layout".into()));
        }
        let mut root = R::zeroed();
        let bytes = bytemuck::bytes_of_mut(&mut root);
        file.seek(SeekFrom::Start(u64::from(self.root.offset)))
            .map_err(OpenError::Io)?;
        Checked::read_exact(file, bytes)?;
        if xxh3_64(bytes) != self.checksum {
            return Err(OpenError::Damaged("its root fails its checksum".into()));
        }
        Image::read_section(select(&root), self.resident, file)
    }
}

impl Image {
    /// An image held in memory, checked against its own key and kept. For
    /// tests.
    pub fn from_bytes(bytes: &[u8]) -> &'static Self {
        let key = bytemuck::pod_read_unaligned::<Header>(&bytes[..HEADER_LEN]).key;
        let mut copy = AlignedBytes::zeroed(bytes.len());
        copy.copy_from_slice(bytes);
        Checked::from_bytes(copy, &key)
            .unwrap_or_else(|e| panic!("an image: {e}"))
            .keep()
    }

    /// Pairs a record with the image containing the spans it names.
    pub fn view<T>(&'static self, raw: &'static T) -> View<T> {
        View { image: self, raw }
    }

    /// The image's root record. Panics if `T` isn't the size the baker
    /// wrote, which a fingerprint that missed a layout change would cause.
    pub fn root<T: Pod>(&'static self) -> View<T> {
        self.view(root_record(self.bytes, self.base, self.root))
    }

    /// The records a span names. Panics if the span is out of bounds or
    /// misaligned, which only a damaged image can cause.
    pub fn slice<T: Pod>(&'static self, span: Span<T>) -> &'static [T] {
        records(self.bytes, self.base, span)
    }

    pub fn str(&'static self, text: Str) -> &'static str {
        std::str::from_utf8(self.slice(text.0)).expect("content image text isn't UTF-8")
    }

    /// Checks one deferred section. The caller keeps the returned view so
    /// each used section is read once.
    pub fn section<T: Pod>(&'static self, section: Section<T>) -> View<T> {
        self.section_data(section).keep()
    }

    /// As [`Self::section`], for a reader that needs the records only once.
    pub fn section_data<T: Pod>(&self, section: Section<T>) -> SectionData<T> {
        let data = if let Some(file) = &self.deferred {
            let file = file.lock().unwrap_or_else(PoisonError::into_inner);
            Self::read_section(section, self.base, &file)
        } else {
            let bytes = records(self.bytes, self.base, section.0.bytes);
            SectionData::checked(section, SectionBytes::Shared(bytes))
        };
        data.unwrap_or_else(|err| match err {
            OpenError::Damaged(reason) => panic!("a deferred content section {reason}"),
            OpenError::Io(err) => panic!("reading a deferred content section: {err}"),
        })
    }

    fn read_section<T: Pod>(
        section: Section<T>,
        resident: usize,
        mut file: &File,
    ) -> Result<SectionData<T>, OpenError> {
        let span = section.0.bytes.raw();
        if (span.offset as usize) < HEADER_LEN
            || (span.offset as usize)
                .checked_add(span.len as usize)
                .is_none_or(|end| end > resident)
        {
            return Err(OpenError::Damaged("is out of bounds".into()));
        }
        let len = section.0.bytes.len();
        let mut words = vec![0u64; len.div_ceil(RECORD_ALIGN)];
        file.seek(SeekFrom::Start(u64::from(span.offset)))
            .map_err(OpenError::Io)?;
        Checked::read_exact(file, &mut bytemuck::cast_slice_mut(&mut words)[..len])?;
        SectionData::checked(section, SectionBytes::Owned(words))
    }
}

fn root_record<T: Pod>(bytes: &[u8], base: usize, root: RawSpan) -> &T {
    let RawSpan { offset, len } = root;
    assert_eq!(
        len as usize,
        size_of::<T>(),
        "the content image's root has another layout"
    );
    &records(bytes, base, Span::new(offset, 1))[0]
}

fn records<T: Pod>(bytes: &[u8], base: usize, span: Span<T>) -> &[T] {
    let RawSpan { offset, len } = span.0;
    let start = (offset as usize)
        .checked_sub(base)
        .expect("a content image span is out of bounds");
    let end = (len as usize)
        .checked_mul(size_of::<T>())
        .and_then(|size| start.checked_add(size))
        .expect("a content image span overflows");
    let bytes = bytes
        .get(start..end)
        .expect("a content image span is out of bounds");
    bytemuck::try_cast_slice(bytes).expect("a content image span is misaligned")
}

/// A checked section. Decoders can drop the copy read from disk when
/// they finish. An in-memory image already owns the bytes for life.
pub struct SectionData<T> {
    bytes: SectionBytes,
    section: Section<T>,
}

enum SectionBytes {
    Owned(Vec<u64>),
    Shared(&'static [u8]),
}

impl<T: Pod> SectionData<T> {
    fn checked(section: Section<T>, bytes: SectionBytes) -> Result<Self, OpenError> {
        let data = Self { bytes, section };
        if xxh3_64(data.bytes()) != section.0.checksum {
            return Err(OpenError::Damaged("failed its checksum".into()));
        }
        Ok(data)
    }

    fn bytes(&self) -> &[u8] {
        match &self.bytes {
            SectionBytes::Owned(words) => {
                &bytemuck::cast_slice(words)[..self.section.0.bytes.len()]
            }
            SectionBytes::Shared(bytes) => bytes,
        }
    }

    pub fn root(&self) -> &T {
        root_record(self.bytes(), 0, self.section.0.root)
    }

    pub fn slice<U: Pod>(&self, span: Span<U>) -> &[U] {
        records(self.bytes(), 0, span)
    }

    pub(crate) fn keep(self) -> View<T> {
        let bytes = match self.bytes {
            SectionBytes::Owned(words) => {
                let words = Box::leak(words.into_boxed_slice());
                &bytemuck::cast_slice(words)[..self.section.0.bytes.len()]
            }
            SectionBytes::Shared(bytes) => bytes,
        };
        Box::leak(Box::new(Image {
            bytes,
            base: 0,
            root: self.section.0.root,
            deferred: None,
        }))
        .root()
    }
}

/// A record in an image, with the image it came from so its spans can be
/// resolved. Plain fields read through `Deref`.
#[derive(Debug)]
pub struct View<T: 'static> {
    image: &'static Image,
    raw: &'static T,
}

impl<T> Clone for View<T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T> Copy for View<T> {}

impl<T> Deref for View<T> {
    type Target = T;

    fn deref(&self) -> &T {
        self.raw
    }
}

impl<T> View<T> {
    pub fn image(self) -> &'static Image {
        self.image
    }

    pub fn slice<U: Pod>(self, span: Span<U>) -> &'static [U] {
        self.image.slice(span)
    }

    pub fn str(self, text: Str) -> &'static str {
        self.image.str(text)
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;
    use crate::Writer;

    fn image(path: &Path) -> Vec<u8> {
        let mut writer = Writer::new();
        let words = writer.slice(&[1u64, 2, 3]);
        writer.root(&words);
        let bytes = writer.finish([7; 16], [0; 20], &[], [0; 16]).unwrap();
        std::fs::write(path, &bytes[..]).unwrap();
        bytes.to_vec()
    }

    fn damaged(path: &Path, key: &[u8; 16]) -> bool {
        let file = File::open(path).unwrap();
        matches!(Checked::read(&file, key), Err(OpenError::Damaged(_)))
    }

    #[test]
    fn opens_a_good_image_and_refuses_a_damaged_one() {
        let dir = tempdir("open");
        let path = dir.join("image.bin");
        let mut bytes = image(&path);

        let file = File::open(&path).unwrap();
        let image = Checked::read(&file, &[7; 16]).ok().unwrap().keep();
        let root = image.root::<Span<u64>>();
        assert_eq!(root.slice(*root), [1, 2, 3]);
        assert!(damaged(&path, &[8; 16]), "another key");

        *bytes.last_mut().unwrap() ^= 1;
        std::fs::write(&path, &bytes).unwrap();
        assert!(damaged(&path, &[7; 16]), "a flipped bit");
        bytes.pop();
        std::fs::write(&path, &bytes).unwrap();
        assert!(damaged(&path, &[7; 16]), "cut short");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A file grown far past the image its header describes is refused
    /// from the header, before a buffer the file's size is allocated.
    #[test]
    fn an_oversized_file_is_refused_from_its_header() {
        let dir = tempdir("oversized");
        let path = dir.join("image.bin");
        image(&path);
        // Sparse, so the test costs no disk.
        let file = std::fs::OpenOptions::new().write(true).open(&path).unwrap();
        file.set_len(u64::from(u32::MAX)).unwrap();
        let file = File::open(&path).unwrap();
        match Checked::read(&file, &[7; 16]) {
            Err(OpenError::Damaged(reason)) => assert!(reason.contains("payload"), "{reason}"),
            _ => panic!("an oversized image opened"),
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A root moved to another aligned record would read real but wrong
    /// data, so the checksum covers it, and a root outside the payload is
    /// refused even with a checksum to match.
    #[test]
    fn a_tampered_root_is_refused() {
        let dir = tempdir("root");
        let path = dir.join("image.bin");
        let good = image(&path);
        let root = offset_of!(Header, root);
        let set = |bytes: &mut Vec<u8>, at: usize, value: u32| {
            bytes[at..at + 4].copy_from_slice(&value.to_ne_bytes());
        };
        let offset = u32::from_ne_bytes(good[root..root + 4].try_into().unwrap());

        let mut moved = good.clone();
        set(&mut moved, root, offset - 8);
        std::fs::write(&path, &moved).unwrap();
        assert!(
            damaged(&path, &[7; 16]),
            "a root the checksum doesn't match"
        );

        let mut outside = good;
        set(&mut outside, root, 0);
        let sum = checksum(&outside);
        let at = offset_of!(Header, checksum);
        outside[at..at + 8].copy_from_slice(&sum.to_ne_bytes());
        std::fs::write(&path, &outside).unwrap();
        assert!(damaged(&path, &[7; 16]), "a root in the header");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn deferred_sections_are_read_and_checked_independently() {
        let dir = tempdir("sections");
        let path = dir.join("image.bin");
        let mut writer = Writer::new();
        let first = writer.section(|out| out.slice(&[3u64; 4096]));
        let second = writer.section(|out| out.str("second"));
        writer.begin_index();
        writer.slice(&[5u64; 1024]);
        writer.root(&[first.0, second.0]);
        let bytes = writer.finish([7; 16], [0; 20], &[], [0; 16]).unwrap();
        std::fs::write(&path, &bytes[..]).unwrap();
        let file = File::open(&path).unwrap();
        let checked = Checked::verify(&file, &[7; 16]).ok().unwrap();
        let early = checked
            .read_section(&file, |root: &[SectionRaw; 2]| {
                Section::<Span<u64>>(root[0], PhantomData)
            })
            .ok()
            .unwrap();
        assert_eq!(early.slice(*early.root()), [3; 4096]);
        let image = Checked::read(&file, &[7; 16]).ok().unwrap().keep();
        assert_eq!(image.bytes.len(), 8192 + size_of::<[SectionRaw; 2]>());
        let mut writer = std::fs::OpenOptions::new().write(true).open(&path).unwrap();
        writer
            .seek(SeekFrom::Start(u64::from(second.0.bytes.raw().offset)))
            .unwrap();
        std::io::Write::write_all(&mut writer, b"X").unwrap();
        let early = checked.read_section(&file, |_: &[SectionRaw; 2]| first);
        assert!(early.is_ok());
        let damaged = checked.read_section(&file, |_: &[SectionRaw; 2]| second);
        assert!(matches!(damaged, Err(OpenError::Damaged(_))));
        assert!(std::panic::catch_unwind(|| image.section(second)).is_err());

        writer
            .seek(SeekFrom::Start(u64::from(checked.root.offset)))
            .unwrap();
        std::io::Write::write_all(&mut writer, b"X").unwrap();
        let damaged = checked.read_section(&file, |_: &[SectionRaw; 2]| first);
        assert!(matches!(damaged, Err(OpenError::Damaged(_))));

        writer
            .set_len(u64::from(second.0.bytes.raw().offset))
            .unwrap();
        assert!(std::panic::catch_unwind(|| image.section(second)).is_err());
        let first = image.section(first);
        assert_eq!(first.slice(*first), [3; 4096]);

        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    #[should_panic(expected = "overflows")]
    fn a_part_that_would_wrap_panics() {
        // A parent near the top of the offsets: its second element is past
        // 4 GiB, and wrapping would put it at the start of the image.
        let parent = Span::<u64>::new(u32::MAX - 7, 2);
        parent.part(1..2);
    }

    fn tempdir(name: &str) -> std::path::PathBuf {
        let dir =
            std::env::temp_dir().join(format!("glowberry-bake-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }
}
