//! The persisted part of a player's progress. Only earned criteria have
//! dates. The rank of a bit gives the index of its date in the dense vector.

use glowberry_data::{WORLD_VERSION, advancements as tree};
use serde_json::{Value, json};
use std::io;
use time::{OffsetDateTime, UtcOffset, macros::format_description};
use tracing::warn;

const DATE: &[time::format_description::BorrowedFormatItem<'static>] = format_description!(
    "[year]-[month]-[day] [hour]:[minute]:[second] [offset_hour sign:mandatory][offset_minute]"
);

#[derive(Clone)]
pub struct Bits(Box<[u64]>);

impl Bits {
    pub fn new(len: usize) -> Self {
        Self(vec![0; len.div_ceil(64)].into_boxed_slice())
    }
    pub fn has(&self, i: u16) -> bool {
        self.0[(i / 64) as usize] & (1 << (i % 64)) != 0
    }
    pub fn set(&mut self, i: u16, value: bool) {
        let word = &mut self.0[(i / 64) as usize];
        let mask = 1 << (i % 64);
        if value {
            *word |= mask;
        } else {
            *word &= !mask;
        }
    }
    pub fn ones(&self) -> impl Iterator<Item = u16> + '_ {
        self.0.iter().enumerate().flat_map(|(i, &value)| {
            let mut word = value;
            std::iter::from_fn(move || {
                if word == 0 {
                    return None;
                }
                let bit = word.trailing_zeros() as usize;
                word &= word - 1;
                Some((64 * i + bit) as u16)
            })
        })
    }
    fn rank(&self, i: u16) -> usize {
        let (before, tail) = self.0.split_at((i / 64) as usize);
        (before.iter().map(|v| v.count_ones()).sum::<u32>()
            + (tail[0] & ((1 << (i % 64)) - 1)).count_ones()) as usize
    }
}

/// Milliseconds since the epoch with the original UTC offset in minutes
/// in the low eleven bits. Vanilla files have second precision.
#[derive(Clone, Copy)]
pub struct Date(i64);
impl Date {
    pub fn now() -> Self {
        let ms = crate::host::system_time()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis();
        Self((ms as i64) << 11)
    }
    pub fn millis(self) -> i64 {
        self.0 >> 11
    }
    fn parse(s: &str) -> io::Result<Self> {
        let date = OffsetDateTime::parse(s, DATE).map_err(io::Error::other)?;
        let offset = i64::from(date.offset().whole_minutes());
        if !(-1024..1024).contains(&offset) {
            return Err(io::Error::other("invalid advancement offset"));
        }
        Ok(Self(
            ((date.unix_timestamp() * 1000) << 11) | (offset & 2047),
        ))
    }
    fn format(self) -> String {
        let minutes = ((self.0 << 53) >> 53) as i32;
        OffsetDateTime::from_unix_timestamp(self.millis().div_euclid(1000))
            .unwrap()
            .to_offset(UtcOffset::from_whole_seconds(minutes * 60).unwrap())
            .format(DATE)
            .unwrap()
    }
}

#[derive(Clone)]
pub struct Saved {
    earned: Bits,
    dates: Vec<Date>,
    extra: Option<Box<Value>>,
    unreadable: bool,
}

impl Default for Saved {
    fn default() -> Self {
        Self {
            earned: Bits::new(tree::criterion_count()),
            dates: Vec::new(),
            extra: None,
            unreadable: false,
        }
    }
}

impl Saved {
    pub fn date(&self, i: u16) -> Option<Date> {
        self.has(i).then(|| self.dates[self.earned.rank(i)])
    }
    pub fn is_empty(&self) -> bool {
        self.dates.is_empty()
    }
    pub fn has(&self, i: u16) -> bool {
        self.earned.has(i)
    }
    pub fn done(&self, i: u16) -> bool {
        tree::get(i)
            .requirements()
            .all(|group| group.iter().any(|&c| self.has(c)))
    }
    pub fn set(&mut self, i: u16, date: Option<Date>) -> bool {
        if self.has(i) == date.is_some() {
            return false;
        }
        let at = self.earned.rank(i);
        self.earned.set(i, date.is_some());
        if let Some(date) = date {
            self.dates.insert(at, date);
        } else {
            self.dates.remove(at);
            if self.dates.capacity() > 64 && self.dates.len() < self.dates.capacity() / 4 {
                self.dates.shrink_to_fit();
            }
        }
        true
    }

    pub fn path(uuid: u128) -> String {
        format!("players/advancements/{}.json", uuid::Uuid::from_u128(uuid))
    }
    pub fn decode(bytes: io::Result<Option<&[u8]>>) -> Self {
        match bytes.and_then(|b| b.map(Self::parse).transpose()) {
            Ok(saved) => saved.unwrap_or_default(),
            Err(e) => {
                warn!("leaving unreadable advancement file untouched: {e}");
                Self {
                    unreadable: true,
                    ..Self::default()
                }
            }
        }
    }
    fn parse(bytes: &[u8]) -> io::Result<Self> {
        let mut doc: Value = serde_json::from_slice(bytes)?;
        let invalid = || io::Error::other("invalid advancement progress");
        let entries = doc.as_object_mut().ok_or_else(invalid)?;
        if entries
            .remove("DataVersion")
            .and_then(|n| n.as_i64())
            .is_some_and(|v| v > i64::from(WORLD_VERSION))
        {
            return Err(io::Error::other("newer advancement data version"));
        }
        let mut saved = Self::default();
        for (id, value) in entries.iter_mut() {
            let Some(i) = tree::find(id) else { continue };
            let criteria = value
                .get_mut("criteria")
                .and_then(Value::as_object_mut)
                .ok_or_else(invalid)?;
            for c in tree::get(i).criteria() {
                if let Some(date) = criteria.remove(tree::criterion_name(c)) {
                    saved.set(c, Some(Date::parse(date.as_str().ok_or_else(invalid)?)?));
                }
            }
            if criteria.is_empty() {
                *value = Value::Null;
            }
        }
        entries.retain(|_, v| !v.is_null());
        if !entries.is_empty() {
            saved.extra = Some(Box::new(doc));
        }
        Ok(saved)
    }

    pub fn encode(&self) -> Option<Vec<u8>> {
        if self.unreadable {
            return None;
        }
        let mut doc = self.extra.as_deref().cloned().unwrap_or_else(|| json!({}));
        doc["DataVersion"] = WORLD_VERSION.into();
        let mut dates = self.dates.iter();
        for i in 0..tree::count() as u16 {
            let entry = tree::get(i);
            let mut any = false;
            for c in entry.criteria().filter(|&c| self.has(c)) {
                doc[entry.id()]["criteria"][tree::criterion_name(c)] =
                    dates.next().unwrap().format().into();
                any = true;
            }
            if any || doc.get(entry.id()).is_some() {
                doc[entry.id()]["done"] = self.done(i).into();
            }
        }
        Some(serde_json::to_vec_pretty(&doc).unwrap())
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn read(world: &std::path::Path, uuid: u128) -> Self {
        match std::fs::read(world.join(Self::path(uuid))) {
            Ok(bytes) => Self::decode(Ok(Some(&bytes))),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Self::default(),
            Err(e) => Self::decode(Err(e)),
        }
    }
    #[cfg(not(target_arch = "wasm32"))]
    pub fn write(&self, world: &std::path::Path, uuid: u128) -> io::Result<()> {
        use std::{fs, io::Write};
        let Some(bytes) = self.encode() else {
            return Ok(());
        };
        let path = world.join(Self::path(uuid));
        fs::create_dir_all(path.parent().unwrap())?;
        let temp = path.with_extension("json.tmp");
        let mut file = fs::File::create(&temp)?;
        file.write_all(&bytes)?;
        file.sync_all()?;
        fs::rename(temp, path)
    }

    #[cfg(test)]
    pub fn heap(&self) -> usize {
        self.earned.0.len() * 8 + self.dates.capacity() * size_of::<Date>()
    }
}
