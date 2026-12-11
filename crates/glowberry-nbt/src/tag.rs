use std::collections::HashMap;

use bytes::BufMut;

use crate::io::write_network_buf_infallible;
use crate::{Error, write_network_buf};

/// Above this many mismatched entries in `Compound::eq`, switch from a linear
/// scan to a temporary hash map so large comparisons stay O(n).
const COMPOUND_EQ_LINEAR_LIMIT: usize = 32;

/// The 12 non-End NBT tag kinds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum TagKind {
    Byte = 1,
    Short = 2,
    Int = 3,
    Long = 4,
    Float = 5,
    Double = 6,
    ByteArray = 7,
    String = 8,
    List = 9,
    Compound = 10,
    IntArray = 11,
    LongArray = 12,
}

impl TagKind {
    pub const fn from_id(id: u8) -> Option<Self> {
        match id {
            1 => Some(Self::Byte),
            2 => Some(Self::Short),
            3 => Some(Self::Int),
            4 => Some(Self::Long),
            5 => Some(Self::Float),
            6 => Some(Self::Double),
            7 => Some(Self::ByteArray),
            8 => Some(Self::String),
            9 => Some(Self::List),
            10 => Some(Self::Compound),
            11 => Some(Self::IntArray),
            12 => Some(Self::LongArray),
            _ => None,
        }
    }

    pub const fn id(self) -> u8 {
        self as u8
    }
}

/// An owned NBT value.
///
/// Strings, lists and arrays use exact-sized boxed slices (`Box<str>`,
/// `Box<[T]>`) and nested compounds are boxed so `size_of::<Tag>()` stays at
/// 24 bytes on 64 bit targets (with `Option<Tag>` also 24 bytes) and empty
/// strings, lists or arrays do not allocate.
///
/// Equality matches vanilla's tag records: any two `NaN` floats or doubles
/// compare equal, while `-0.0` and `+0.0` compare distinct.
#[derive(Clone, Debug)]
pub enum Tag {
    Byte(i8),
    Short(i16),
    Int(i32),
    Long(i64),
    Float(f32),
    Double(f64),
    ByteArray(Box<[i8]>),
    String(Box<str>),
    /// Heterogeneous lists are supported on read and write using vanilla 26.3's
    /// single-entry `""` compound wrapper convention.
    List(Box<[Tag]>),
    Compound(Box<Compound>),
    IntArray(Box<[i32]>),
    LongArray(Box<[i64]>),
}

impl Tag {
    pub const fn kind(&self) -> TagKind {
        match self {
            Self::Byte(_) => TagKind::Byte,
            Self::Short(_) => TagKind::Short,
            Self::Int(_) => TagKind::Int,
            Self::Long(_) => TagKind::Long,
            Self::Float(_) => TagKind::Float,
            Self::Double(_) => TagKind::Double,
            Self::ByteArray(_) => TagKind::ByteArray,
            Self::String(_) => TagKind::String,
            Self::List(_) => TagKind::List,
            Self::Compound(_) => TagKind::Compound,
            Self::IntArray(_) => TagKind::IntArray,
            Self::LongArray(_) => TagKind::LongArray,
        }
    }

    pub const fn type_id(&self) -> u8 {
        self.kind().id()
    }

    pub fn string(value: impl Into<Box<str>>) -> Self {
        Self::String(value.into())
    }

    pub fn list(items: impl Into<Box<[Tag]>>) -> Self {
        Self::List(items.into())
    }

    pub fn compound(compound: Compound) -> Self {
        Self::Compound(Box::new(compound))
    }

    pub fn byte_array(values: impl Into<Box<[i8]>>) -> Self {
        Self::ByteArray(values.into())
    }

    pub fn int_array(values: impl Into<Box<[i32]>>) -> Self {
        Self::IntArray(values.into())
    }

    pub fn long_array(values: impl Into<Box<[i64]>>) -> Self {
        Self::LongArray(values.into())
    }

    /// Writes this tag as a nameless network root into `out`.
    ///
    /// Never panics: strings exceeding 65,535 modified UTF-8 bytes fall back to
    /// an empty string, and
    /// collections exceeding `i32::MAX` elements are clamped. Use
    /// [`Self::try_write_network`] or [`crate::write_network`] for strict
    /// fallible encoding.
    pub fn write_network(&self, out: &mut impl BufMut) {
        write_network_buf_infallible(out, self);
    }

    /// Writes this tag as a nameless network root into `out`, returning an
    /// error if a string exceeds 65,535 modified UTF-8 bytes or a collection
    /// exceeds `i32::MAX` elements.
    pub fn try_write_network(&self, out: &mut impl BufMut) -> Result<(), Error> {
        write_network_buf(out, self)
    }

    /// Floors floating-point tags before keeping the low eight bits.
    pub fn as_byte(&self) -> Option<i8> {
        match self {
            Self::Byte(v) => Some(*v),
            Self::Short(v) => Some(*v as i8),
            Self::Int(v) => Some(*v as i8),
            Self::Long(v) => Some(*v as i8),
            Self::Float(v) => Some((v.floor() as i32) as i8),
            Self::Double(v) => Some((v.floor() as i32) as i8),
            _ => None,
        }
    }

    /// Coerces any numeric tag to a boolean by testing whether its byte value is non-zero.
    pub fn as_bool(&self) -> Option<bool> {
        self.as_byte().map(|v| v != 0)
    }

    /// Floors floating-point tags before keeping the low sixteen bits.
    pub fn as_short(&self) -> Option<i16> {
        match self {
            Self::Byte(v) => Some(i16::from(*v)),
            Self::Short(v) => Some(*v),
            Self::Int(v) => Some(*v as i16),
            Self::Long(v) => Some(*v as i16),
            Self::Float(v) => Some((v.floor() as i32) as i16),
            Self::Double(v) => Some((v.floor() as i32) as i16),
            _ => None,
        }
    }

    /// Coerces any numeric tag to `i32`, rounding floating-point values down.
    pub fn as_int(&self) -> Option<i32> {
        match self {
            Self::Byte(v) => Some(i32::from(*v)),
            Self::Short(v) => Some(i32::from(*v)),
            Self::Int(v) => Some(*v),
            Self::Long(v) => Some(*v as i32),
            Self::Float(v) => Some(v.floor() as i32),
            Self::Double(v) => Some(v.floor() as i32),
            _ => None,
        }
    }

    /// Coerces any numeric tag to `i64`. Floats truncate and doubles round down.
    pub fn as_long(&self) -> Option<i64> {
        match self {
            Self::Byte(v) => Some(i64::from(*v)),
            Self::Short(v) => Some(i64::from(*v)),
            Self::Int(v) => Some(i64::from(*v)),
            Self::Long(v) => Some(*v),
            Self::Float(v) => Some(*v as i64),
            Self::Double(v) => Some(v.floor() as i64),
            _ => None,
        }
    }

    /// Coerces any numeric tag to `f32`.
    pub fn as_float(&self) -> Option<f32> {
        match self {
            Self::Byte(v) => Some(f32::from(*v)),
            Self::Short(v) => Some(f32::from(*v)),
            Self::Int(v) => Some(*v as f32),
            Self::Long(v) => Some(*v as f32),
            Self::Float(v) => Some(*v),
            Self::Double(v) => Some(*v as f32),
            _ => None,
        }
    }

    /// Coerces any numeric tag to `f64`.
    pub fn as_double(&self) -> Option<f64> {
        match self {
            Self::Byte(v) => Some(f64::from(*v)),
            Self::Short(v) => Some(f64::from(*v)),
            Self::Int(v) => Some(f64::from(*v)),
            Self::Long(v) => Some(*v as f64),
            Self::Float(v) => Some(f64::from(*v)),
            Self::Double(v) => Some(*v),
            _ => None,
        }
    }

    pub fn as_byte_array(&self) -> Option<&[i8]> {
        match self {
            Self::ByteArray(v) => Some(v),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::String(v) => Some(v),
            _ => None,
        }
    }

    pub fn as_list(&self) -> Option<&[Tag]> {
        match self {
            Self::List(v) => Some(v),
            _ => None,
        }
    }

    pub fn as_compound(&self) -> Option<&Compound> {
        match self {
            Self::Compound(v) => Some(v),
            _ => None,
        }
    }

    pub fn as_compound_mut(&mut self) -> Option<&mut Compound> {
        match self {
            Self::Compound(v) => Some(v),
            _ => None,
        }
    }

    pub fn as_int_array(&self) -> Option<&[i32]> {
        match self {
            Self::IntArray(v) => Some(v),
            _ => None,
        }
    }

    pub fn as_long_array(&self) -> Option<&[i64]> {
        match self {
            Self::LongArray(v) => Some(v),
            _ => None,
        }
    }

    pub fn into_compound(self) -> Option<Compound> {
        match self {
            Self::Compound(v) => Some(*v),
            _ => None,
        }
    }

    pub fn into_list(self) -> Option<Box<[Tag]>> {
        match self {
            Self::List(v) => Some(v),
            _ => None,
        }
    }

    pub fn into_str(self) -> Option<Box<str>> {
        match self {
            Self::String(v) => Some(v),
            _ => None,
        }
    }
}

impl PartialEq for Tag {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Byte(a), Self::Byte(b)) => a == b,
            (Self::Short(a), Self::Short(b)) => a == b,
            (Self::Int(a), Self::Int(b)) => a == b,
            (Self::Long(a), Self::Long(b)) => a == b,
            // Match Java record equality (Float.compare / Double.compare == 0):
            // all NaN bit patterns compare equal, and -0.0 != +0.0.
            (Self::Float(a), Self::Float(b)) => {
                (a.is_nan() && b.is_nan()) || a.to_bits() == b.to_bits()
            }
            (Self::Double(a), Self::Double(b)) => {
                (a.is_nan() && b.is_nan()) || a.to_bits() == b.to_bits()
            }
            (Self::ByteArray(a), Self::ByteArray(b)) => a == b,
            (Self::String(a), Self::String(b)) => a == b,
            (Self::List(a), Self::List(b)) => a == b,
            (Self::Compound(a), Self::Compound(b)) => a == b,
            (Self::IntArray(a), Self::IntArray(b)) => a == b,
            (Self::LongArray(a), Self::LongArray(b)) => a == b,
            _ => false,
        }
    }
}

impl Eq for Tag {}

impl From<bool> for Tag {
    fn from(v: bool) -> Self {
        Self::Byte(i8::from(v))
    }
}

impl From<i8> for Tag {
    fn from(v: i8) -> Self {
        Self::Byte(v)
    }
}

impl From<i16> for Tag {
    fn from(v: i16) -> Self {
        Self::Short(v)
    }
}

impl From<i32> for Tag {
    fn from(v: i32) -> Self {
        Self::Int(v)
    }
}

impl From<i64> for Tag {
    fn from(v: i64) -> Self {
        Self::Long(v)
    }
}

impl From<f32> for Tag {
    fn from(v: f32) -> Self {
        Self::Float(v)
    }
}

impl From<f64> for Tag {
    fn from(v: f64) -> Self {
        Self::Double(v)
    }
}

impl From<Box<[i8]>> for Tag {
    fn from(v: Box<[i8]>) -> Self {
        Self::ByteArray(v)
    }
}

impl From<Vec<i8>> for Tag {
    fn from(v: Vec<i8>) -> Self {
        Self::ByteArray(v.into_boxed_slice())
    }
}

impl From<Box<str>> for Tag {
    fn from(v: Box<str>) -> Self {
        Self::String(v)
    }
}

impl From<String> for Tag {
    fn from(v: String) -> Self {
        Self::String(v.into_boxed_str())
    }
}

impl From<&str> for Tag {
    fn from(v: &str) -> Self {
        Self::String(v.into())
    }
}

impl From<Box<[Tag]>> for Tag {
    fn from(v: Box<[Tag]>) -> Self {
        Self::List(v)
    }
}

impl From<Vec<Tag>> for Tag {
    fn from(v: Vec<Tag>) -> Self {
        Self::List(v.into_boxed_slice())
    }
}

impl From<Compound> for Tag {
    fn from(v: Compound) -> Self {
        Self::Compound(Box::new(v))
    }
}

impl From<Box<[i32]>> for Tag {
    fn from(v: Box<[i32]>) -> Self {
        Self::IntArray(v)
    }
}

impl From<Vec<i32>> for Tag {
    fn from(v: Vec<i32>) -> Self {
        Self::IntArray(v.into_boxed_slice())
    }
}

impl From<Box<[i64]>> for Tag {
    fn from(v: Box<[i64]>) -> Self {
        Self::LongArray(v)
    }
}

impl From<Vec<i64>> for Tag {
    fn from(v: Vec<i64>) -> Self {
        Self::LongArray(v.into_boxed_slice())
    }
}

/// An NBT compound tag: unique string keys mapped to [`Tag`] values.
///
/// Backed by an insertion-ordered `Vec<(Box<str>, Tag)>` rather than a hash
/// map because most Minecraft compounds are small (chunk sections, block state
/// palettes, item stacks, text components). Keys are kept unique on insertion
/// and equality compares entries without regard to key order.
#[derive(Clone, Debug, Default)]
pub struct Compound {
    entries: Vec<(Box<str>, Tag)>,
}

impl Compound {
    pub const fn new() -> Self {
        Self {
            entries: Vec::new(),
        }
    }

    pub fn with_capacity(capacity: usize) -> Self {
        Self {
            entries: Vec::with_capacity(capacity),
        }
    }

    pub(crate) fn from_unique_entries(entries: Vec<(Box<str>, Tag)>) -> Self {
        Self { entries }
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn entries(&self) -> &[(Box<str>, Tag)] {
        &self.entries
    }

    pub fn contains(&self, key: &str) -> bool {
        self.entries.iter().any(|(k, _)| k.as_ref() == key)
    }

    pub fn get(&self, key: &str) -> Option<&Tag> {
        self.entries
            .iter()
            .find(|(k, _)| k.as_ref() == key)
            .map(|(_, v)| v)
    }

    pub fn get_mut(&mut self, key: &str) -> Option<&mut Tag> {
        self.entries
            .iter_mut()
            .find(|(k, _)| k.as_ref() == key)
            .map(|(_, v)| v)
    }

    /// Inserts or replaces `key`, keeping insertion order. Returns the previous
    /// value if `key` was already present.
    pub fn insert(&mut self, key: impl Into<Box<str>>, value: impl Into<Tag>) -> Option<Tag> {
        let key = key.into();
        let value = value.into();
        if let Some((_, existing)) = self.entries.iter_mut().find(|(k, _)| *k == key) {
            return Some(std::mem::replace(existing, value));
        }
        self.entries.push((key, value));
        None
    }

    /// Builder-style variant of [`Self::insert`].
    pub fn with(mut self, key: impl Into<Box<str>>, value: impl Into<Tag>) -> Self {
        self.insert(key, value);
        self
    }

    /// Removes `key`, preserving the order of the remaining entries.
    pub fn remove(&mut self, key: &str) -> Option<Tag> {
        let index = self.entries.iter().position(|(k, _)| k.as_ref() == key)?;
        Some(self.entries.remove(index).1)
    }

    pub fn iter(&self) -> impl ExactSizeIterator<Item = (&str, &Tag)> {
        self.entries.iter().map(|(k, v)| (k.as_ref(), v))
    }

    pub fn iter_mut(&mut self) -> impl ExactSizeIterator<Item = (&str, &mut Tag)> {
        self.entries.iter_mut().map(|(k, v)| (&**k, v))
    }

    pub fn byte(&self, key: &str) -> Option<i8> {
        self.get(key).and_then(Tag::as_byte)
    }

    pub fn bool(&self, key: &str) -> Option<bool> {
        self.get(key).and_then(Tag::as_bool)
    }

    pub fn short(&self, key: &str) -> Option<i16> {
        self.get(key).and_then(Tag::as_short)
    }

    pub fn int(&self, key: &str) -> Option<i32> {
        self.get(key).and_then(Tag::as_int)
    }

    pub fn long(&self, key: &str) -> Option<i64> {
        self.get(key).and_then(Tag::as_long)
    }

    pub fn float(&self, key: &str) -> Option<f32> {
        self.get(key).and_then(Tag::as_float)
    }

    pub fn double(&self, key: &str) -> Option<f64> {
        self.get(key).and_then(Tag::as_double)
    }

    pub fn byte_array(&self, key: &str) -> Option<&[i8]> {
        self.get(key).and_then(Tag::as_byte_array)
    }

    pub fn str(&self, key: &str) -> Option<&str> {
        self.get(key).and_then(Tag::as_str)
    }

    pub fn list(&self, key: &str) -> Option<&[Tag]> {
        self.get(key).and_then(Tag::as_list)
    }

    pub fn compound(&self, key: &str) -> Option<&Compound> {
        self.get(key).and_then(Tag::as_compound)
    }

    pub fn compound_mut(&mut self, key: &str) -> Option<&mut Compound> {
        self.get_mut(key).and_then(Tag::as_compound_mut)
    }

    pub fn int_array(&self, key: &str) -> Option<&[i32]> {
        self.get(key).and_then(Tag::as_int_array)
    }

    pub fn long_array(&self, key: &str) -> Option<&[i64]> {
        self.get(key).and_then(Tag::as_long_array)
    }

    /// Returns an iterator over a list child when every element is a compound.
    /// Returns `None` if the key is absent, not a list, or contains any
    /// non-compound element.
    pub fn compound_list(
        &self,
        key: &str,
    ) -> Option<impl ExactSizeIterator<Item = &Compound> + DoubleEndedIterator> {
        let items = self.list(key)?;
        if !items.iter().all(|t| matches!(t, Tag::Compound(_))) {
            return None;
        }
        Some(items.iter().map(|t| match t {
            Tag::Compound(c) => c.as_ref(),
            _ => unreachable!(),
        }))
    }

    /// Returns an iterator over a list child when every element is a string.
    pub fn string_list(
        &self,
        key: &str,
    ) -> Option<impl ExactSizeIterator<Item = &str> + DoubleEndedIterator> {
        let items = self.list(key)?;
        if !items.iter().all(|t| matches!(t, Tag::String(_))) {
            return None;
        }
        Some(items.iter().map(|t| match t {
            Tag::String(s) => s.as_ref(),
            _ => unreachable!(),
        }))
    }

    /// Returns an iterator over a list child when every element is an int.
    pub fn int_list(
        &self,
        key: &str,
    ) -> Option<impl ExactSizeIterator<Item = i32> + DoubleEndedIterator> {
        let items = self.list(key)?;
        if !items.iter().all(|t| matches!(t, Tag::Int(_))) {
            return None;
        }
        Some(items.iter().map(|t| match t {
            Tag::Int(v) => *v,
            _ => unreachable!(),
        }))
    }

    /// Returns an iterator over a list child when every element is a float.
    pub fn float_list(
        &self,
        key: &str,
    ) -> Option<impl ExactSizeIterator<Item = f32> + DoubleEndedIterator> {
        let items = self.list(key)?;
        if !items.iter().all(|t| matches!(t, Tag::Float(_))) {
            return None;
        }
        Some(items.iter().map(|t| match t {
            Tag::Float(v) => *v,
            _ => unreachable!(),
        }))
    }

    /// Returns an iterator over a list child when every element is a double.
    pub fn double_list(
        &self,
        key: &str,
    ) -> Option<impl ExactSizeIterator<Item = f64> + DoubleEndedIterator> {
        let items = self.list(key)?;
        if !items.iter().all(|t| matches!(t, Tag::Double(_))) {
            return None;
        }
        Some(items.iter().map(|t| match t {
            Tag::Double(v) => *v,
            _ => unreachable!(),
        }))
    }

    /// True if this compound matches vanilla's heterogeneous list wrapper shape
    /// (`{ "": <tag> }`).
    pub(crate) fn is_list_wrapper(&self) -> bool {
        self.entries.len() == 1 && self.entries[0].0.is_empty()
    }

    /// Unwraps `{ "": <tag> }` into `<tag>`, leaving any other compound alone.
    pub(crate) fn unwrap_list_element(mut self) -> Tag {
        if self.is_list_wrapper() {
            self.entries.pop().unwrap().1
        } else {
            Tag::Compound(Box::new(self))
        }
    }
}

impl Drop for Compound {
    fn drop(&mut self) {
        // Drain nested containers iteratively so dropping a 512-deep compound
        // tree uses O(1) call stack even in debug builds.
        if self.entries.is_empty() {
            return;
        }
        let mut stack: Vec<Tag> = std::mem::take(&mut self.entries)
            .into_iter()
            .map(|(_, v)| v)
            .collect();
        while let Some(tag) = stack.pop() {
            match tag {
                Tag::Compound(mut c) => {
                    stack.extend(std::mem::take(&mut c.entries).into_iter().map(|(_, v)| v));
                }
                Tag::List(items) => {
                    stack.extend(items.into_vec());
                }
                _ => {}
            }
        }
    }
}

impl PartialEq for Compound {
    fn eq(&self, other: &Self) -> bool {
        if self.entries.len() != other.entries.len() {
            return false;
        }
        // Fast path: match any shared key-ordered prefix without allocating.
        let mut mismatch = None;
        for (idx, ((sk, sv), (ok, ov))) in self.entries.iter().zip(&other.entries).enumerate() {
            if sk != ok {
                mismatch = Some(idx);
                break;
            }
            if sv != ov {
                return false;
            }
        }
        let Some(start) = mismatch else {
            return true;
        };

        // Keys are unique within each compound, so entries in `0..start` cannot
        // match anything in `start..`.
        let self_rem = &self.entries[start..];
        let other_rem = &other.entries[start..];
        if self_rem.len() <= COMPOUND_EQ_LINEAR_LIMIT {
            self_rem.iter().all(|(k, v)| {
                other_rem
                    .iter()
                    .find(|(ok, _)| ok == k)
                    .is_some_and(|(_, ov)| ov == v)
            })
        } else {
            let other_map: HashMap<&str, &Tag> =
                other_rem.iter().map(|(k, v)| (k.as_ref(), v)).collect();
            self_rem
                .iter()
                .all(|(k, v)| other_map.get(k.as_ref()).is_some_and(|ov| *ov == v))
        }
    }
}

impl Eq for Compound {}

impl<K: Into<Box<str>>, V: Into<Tag>> FromIterator<(K, V)> for Compound {
    fn from_iter<T: IntoIterator<Item = (K, V)>>(iter: T) -> Self {
        let iter = iter.into_iter();
        let (lower, _) = iter.size_hint();
        let mut compound = Self::with_capacity(lower);
        for (k, v) in iter {
            compound.insert(k, v);
        }
        compound
    }
}

impl IntoIterator for Compound {
    type Item = (Box<str>, Tag);
    type IntoIter = std::vec::IntoIter<(Box<str>, Tag)>;

    fn into_iter(mut self) -> Self::IntoIter {
        std::mem::take(&mut self.entries).into_iter()
    }
}

impl<'a> IntoIterator for &'a Compound {
    type Item = (&'a str, &'a Tag);
    type IntoIter = std::iter::Map<
        std::slice::Iter<'a, (Box<str>, Tag)>,
        fn(&'a (Box<str>, Tag)) -> (&'a str, &'a Tag),
    >;

    fn into_iter(self) -> Self::IntoIter {
        self.entries.iter().map(|(k, v)| (k.as_ref(), v))
    }
}
