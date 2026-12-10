//! The image format and views over a mapped image.
//!
//! An image is a 72 byte header, then the payload. Offsets are `u32` from
//! the start of the file, in native byte order: an image never leaves the
//! machine that baked it. Each run of records is aligned for its type, and
//! the mapping is page aligned, so records are read in place.
//!
//! | Bytes | Field |
//! | --- | --- |
//! | 0..8 | Magic `GLOWBAKE` |
//! | 8..12 | Container version |
//! | 12..16 | Byte order mark, `0x0A0B0C0D` written natively |
//! | 16..32 | Key, repeating the file name's |
//! | 32..52 | The source's identity (the jar's SHA-1), for messages |
//! | 52..60 | Payload length |
//! | 60..68 | xxh3-64 of the payload |
//! | 68..72 | Offset of the root record |

use std::{
    fmt,
    fs::File,
    io::{self, Read},
    marker::PhantomData,
    ops::{Deref, Range},
    path::Path,
};

use bytemuck::{Pod, Zeroable};
use xxhash_rust::xxh3::Xxh3;

pub(crate) const HEADER_LEN: usize = 72;
const MAGIC: &[u8; 8] = b"GLOWBAKE";
const CONTAINER_VERSION: u32 = 1;
const BYTE_ORDER: u32 = 0x0A0B_0C0D;

/// The header's fields, at the offsets in the module's table.
pub(crate) struct Header {
    pub key: [u8; 16],
    pub source: [u8; 20],
    pub payload_len: u64,
    pub payload_hash: u64,
    pub root: u32,
}

impl Header {
    pub fn write(&self, out: &mut [u8]) {
        out[0..8].copy_from_slice(MAGIC);
        out[8..12].copy_from_slice(&CONTAINER_VERSION.to_ne_bytes());
        out[12..16].copy_from_slice(&BYTE_ORDER.to_ne_bytes());
        out[16..32].copy_from_slice(&self.key);
        out[32..52].copy_from_slice(&self.source);
        out[52..60].copy_from_slice(&self.payload_len.to_ne_bytes());
        out[60..68].copy_from_slice(&self.payload_hash.to_ne_bytes());
        out[68..72].copy_from_slice(&self.root.to_ne_bytes());
    }

    fn read(bytes: &[u8; HEADER_LEN]) -> Result<Self, String> {
        let u32_at = |at: usize| u32::from_ne_bytes(bytes[at..at + 4].try_into().unwrap());
        let u64_at = |at: usize| u64::from_ne_bytes(bytes[at..at + 8].try_into().unwrap());
        if &bytes[0..8] != MAGIC {
            return Err("not a content image".into());
        }
        if u32_at(8) != CONTAINER_VERSION {
            return Err(format!("container version {}", u32_at(8)));
        }
        if u32_at(12) != BYTE_ORDER {
            return Err("baked with another byte order".into());
        }
        Ok(Self {
            key: bytes[16..32].try_into().unwrap(),
            source: bytes[32..52].try_into().unwrap(),
            payload_len: u64_at(52),
            payload_hash: u64_at(60),
            root: u32_at(68),
        })
    }
}

/// Where a run of records sits: an offset from the start of the image and a
/// count of elements.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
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

    /// Part of this span, by element index.
    pub fn part(self, range: Range<usize>) -> Self {
        assert!(
            range.start <= range.end && range.end <= self.len(),
            "{range:?} is outside a span of {}",
            self.len()
        );
        let start = u32::try_from(range.start * size_of::<T>()).expect("a span fits in u32");
        Self::new(self.0.offset + start, (range.end - range.start) as u32)
    }
}

/// UTF-8 text in an image. Resolve it through [`Image::str`].
#[repr(transparent)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Pod, Zeroable)]
pub struct Str(pub(crate) Span<u8>);

/// A mapped image. Mapped once and never unmapped, so everything read from
/// it is `'static`.
pub struct Image {
    bytes: &'static [u8],
    /// Kept from the header read while checking, so opening an image
    /// doesn't touch the mapping: its pages become resident only as
    /// content is read.
    root: u32,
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
    Missing,
    /// The file is there but isn't the image it should be: damaged, cut
    /// short or for another key.
    Damaged(String),
    Io(io::Error),
}

impl Image {
    /// Checks the image at `path` against `key` and its payload hash, then
    /// maps it. The check reads the file through a small buffer, which fills
    /// the page cache without making the mapping resident.
    pub(crate) fn open(path: &Path, key: &[u8; 16]) -> Result<&'static Self, OpenError> {
        let mut file = match File::open(path) {
            Ok(file) => file,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Err(OpenError::Missing),
            Err(e) => return Err(OpenError::Io(e)),
        };
        let mut header = [0; HEADER_LEN];
        match file.read_exact(&mut header) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => {
                return Err(OpenError::Damaged("shorter than its header".into()));
            }
            Err(e) => return Err(OpenError::Io(e)),
        }
        let header = Header::read(&header).map_err(OpenError::Damaged)?;
        if &header.key != key {
            return Err(OpenError::Damaged("its header has another key".into()));
        }
        let mut hasher = Xxh3::new();
        let mut buffer = vec![0; 64 * 1024];
        let mut read = 0u64;
        loop {
            let n = match file.read(&mut buffer) {
                Ok(0) => break,
                Ok(n) => n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(OpenError::Io(e)),
            };
            hasher.update(&buffer[..n]);
            read += n as u64;
        }
        if read != header.payload_len {
            return Err(OpenError::Damaged(format!(
                "{read} bytes of payload where its header says {}",
                header.payload_len
            )));
        }
        if hasher.digest() != header.payload_hash {
            return Err(OpenError::Damaged("its payload fails its checksum".into()));
        }
        // The same open file as was checked, so a rename in between can't
        // swap what is mapped.
        let map = map(&file).map_err(OpenError::Io)?;
        if map.len() as u64 != HEADER_LEN as u64 + header.payload_len {
            return Err(OpenError::Damaged("changed while it was opened".into()));
        }
        let map: &'static memmap2::Mmap = Box::leak(Box::new(map));
        Ok(Box::leak(Box::new(Self {
            bytes: &map[..],
            root: header.root,
        })))
    }

    /// An image held in memory, leaked. For tests.
    pub fn from_bytes(bytes: &[u8]) -> &'static Self {
        // Words, so records keep the alignment a mapping would give them.
        let mut words = vec![0u64; bytes.len().div_ceil(8)];
        bytemuck::cast_slice_mut::<u64, u8>(&mut words)[..bytes.len()].copy_from_slice(bytes);
        let words: &'static [u64] = Box::leak(words.into_boxed_slice());
        let header: &[u8; HEADER_LEN] = bytes[..HEADER_LEN].try_into().unwrap();
        Box::leak(Box::new(Self {
            bytes: &bytemuck::cast_slice(words)[..bytes.len()],
            root: Header::read(header).expect("an image's header").root,
        }))
    }

    /// The image's root record.
    pub fn root<T: Pod>(&'static self) -> View<T> {
        let offset = self.root as usize;
        let bytes = self
            .bytes
            .get(offset..offset + size_of::<T>())
            .expect("the content image's root is out of bounds");
        let raw = bytemuck::try_from_bytes(bytes).expect("the content image's root is misaligned");
        View { image: self, raw }
    }

    /// The records a span names. Panics if the span is out of bounds or
    /// misaligned, which only a damaged image can cause.
    pub fn slice<T: Pod>(&'static self, span: Span<T>) -> &'static [T] {
        let RawSpan { offset, len } = span.0;
        let start = offset as usize;
        let end = (len as usize)
            .checked_mul(size_of::<T>())
            .and_then(|size| start.checked_add(size))
            .expect("a content image span overflows");
        let bytes = self
            .bytes
            .get(start..end)
            .expect("a content image span is out of bounds");
        bytemuck::try_cast_slice(bytes).expect("a content image span is misaligned")
    }

    pub fn str(&'static self, text: Str) -> &'static str {
        std::str::from_utf8(self.slice(text.0)).expect("content image text isn't UTF-8")
    }
}

#[allow(unsafe_code)]
fn map(file: &File) -> io::Result<memmap2::Mmap> {
    // SAFETY: images are created read only and replaced by rename, never
    // written in place, so the mapped bytes don't change under us. Truncating
    // one by hand would raise SIGBUS, as it would for the binary itself.
    unsafe { memmap2::Mmap::map(file) }
}

/// A record in an image, with the image it came from so its spans can be
/// resolved. Plain fields read through `Deref`.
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
    use super::*;
    use crate::Writer;

    #[test]
    fn opens_a_good_image_and_refuses_a_damaged_one() {
        let dir = std::env::temp_dir().join(format!("glowberry-bake-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("image.bin");
        let mut writer = Writer::new();
        let words = writer.slice(&[1u64, 2, 3]);
        writer.root(&words);
        std::fs::write(&path, writer.finish([7; 16], [0; 20]).unwrap()).unwrap();

        let image = Image::open(&path, &[7; 16]).ok().unwrap();
        let root = image.root::<Span<u64>>();
        assert_eq!(root.slice(*root), [1, 2, 3]);
        let damaged =
            |path: &Path, key| matches!(Image::open(path, key), Err(OpenError::Damaged(_)));
        assert!(damaged(&path, &[8; 16]), "another key");

        let mut bytes = std::fs::read(&path).unwrap();
        *bytes.last_mut().unwrap() ^= 1;
        std::fs::write(&path, &bytes).unwrap();
        assert!(damaged(&path, &[7; 16]), "a flipped bit");
        bytes.pop();
        std::fs::write(&path, &bytes).unwrap();
        assert!(damaged(&path, &[7; 16]), "cut short");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
