//! The persisted part of a player's progress. Only earned criteria have
//! dates. The rank of a bit selects an index into the player's date palette.

use glowberry_data::{WORLD_VERSION, advancements::Tree};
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

/// Vanilla saves whole seconds. Keep the original offset in minutes in
/// the low twelve bits so simultaneous awards in different zones stay distinct.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Date(i64);
impl Date {
    pub fn now() -> Self {
        let seconds = crate::host::system_time()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        Self((seconds as i64) << 12)
    }
    pub fn millis(self) -> i64 {
        (self.0 >> 12) * 1000
    }
    fn parse(s: &str) -> io::Result<Self> {
        let date = OffsetDateTime::parse(s, DATE).map_err(io::Error::other)?;
        let offset = i64::from(date.offset().whole_minutes());
        Ok(Self((date.unix_timestamp() << 12) | (offset & 4095)))
    }
    fn format(self) -> String {
        let minutes = ((self.0 << 52) >> 52) as i32;
        OffsetDateTime::from_unix_timestamp(self.0 >> 12)
            .unwrap()
            .to_offset(UtcOffset::from_whole_seconds(minutes * 60).unwrap())
            .format(DATE)
            .unwrap()
    }
}

/// Recipe unlocks tend to arrive in batches. A byte per earned criterion
/// suffices until the 257th distinct date. Criterion ids bound the wide case.
#[derive(Clone)]
enum Keys {
    Narrow(Vec<u8>),
    Wide(Vec<u16>),
}

#[derive(Clone)]
struct Dates {
    palette: Vec<Date>,
    keys: Keys,
}

impl Dates {
    fn get(&self, at: usize) -> Date {
        let key = match &self.keys {
            Keys::Narrow(v) => usize::from(v[at]),
            Keys::Wide(v) => usize::from(v[at]),
        };
        self.palette[key]
    }

    fn insert(&mut self, at: usize, date: Date) {
        let key = self
            .palette
            .iter()
            .rposition(|&d| d == date)
            .unwrap_or_else(|| {
                self.palette.reserve_exact(1);
                self.palette.push(date);
                self.palette.len() - 1
            });
        if let Keys::Narrow(v) = &mut self.keys {
            if let Ok(key) = u8::try_from(key) {
                v.reserve_exact(1);
                v.insert(at, key);
                return;
            }
            self.keys = Keys::Wide(v.iter().copied().map(u16::from).collect());
        }
        if let Keys::Wide(v) = &mut self.keys {
            v.reserve_exact(1);
            v.insert(at, key as u16);
        }
    }

    fn remove(&mut self, at: usize) {
        // Reuse the freed palette slot for the last date. No older
        // timestamp can be retained by repeated grants and revocations.
        fn remove_key<T: Copy + Eq + Into<usize>>(
            keys: &mut Vec<T>,
            at: usize,
            last: T,
        ) -> Option<usize> {
            let key = keys.remove(at);
            keys.shrink_to_fit();
            if keys.contains(&key) {
                return None;
            }
            for v in keys {
                if *v == last {
                    *v = key;
                }
            }
            Some(key.into())
        }
        let last = self.palette.len() - 1;
        let removed = match &mut self.keys {
            Keys::Narrow(v) => remove_key(v, at, last as u8),
            Keys::Wide(v) => remove_key(v, at, last as u16),
        };
        if let Some(index) = removed {
            self.palette.swap_remove(index);
            self.palette.shrink_to_fit();
            if last == 256
                && let Keys::Wide(v) = &self.keys
            {
                self.keys = Keys::Narrow(v.iter().map(|&key| key as u8).collect());
            }
        }
    }
}

#[derive(Clone)]
pub struct Saved {
    /// What the criteria are numbered by.
    tree: Tree,
    earned: Bits,
    dates: Dates,
    extra: Option<Box<Value>>,
    unreadable: bool,
}

impl Default for Saved {
    fn default() -> Self {
        let tree = Tree::current();
        Self {
            tree,
            earned: Bits::new(tree.criterion_count()),
            dates: Dates {
                palette: Vec::new(),
                keys: Keys::Narrow(Vec::new()),
            },
            extra: None,
            unreadable: false,
        }
    }
}

impl Saved {
    #[cfg(not(target_arch = "wasm32"))]
    pub fn tree(&self) -> Tree {
        self.tree
    }

    /// Moves over to the advancements in use, after a reload. Progress in
    /// those that are gone stays in the file, for when they come back.
    pub fn renumber(&mut self) {
        if self.tree == Tree::current() {
            return;
        }
        let unreadable = self.unreadable;
        *self = Self::decode(Ok(Some(&self.document())));
        self.unreadable |= unreadable;
    }

    pub fn date(&self, i: u16) -> Option<Date> {
        self.has(i).then(|| self.dates.get(self.earned.rank(i)))
    }
    pub fn is_empty(&self) -> bool {
        self.dates.palette.is_empty()
    }
    pub fn has(&self, i: u16) -> bool {
        self.earned.has(i)
    }
    pub fn done(&self, i: u16) -> bool {
        self.tree
            .get(i)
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
        let tree = saved.tree;
        for (id, value) in entries.iter_mut() {
            let Some(i) = tree.find(id) else { continue };
            if value
                .as_object()
                .is_some_and(|obj| !obj.contains_key("criteria"))
            {
                *value = Value::Null;
                continue;
            }
            let criteria = value
                .get_mut("criteria")
                .and_then(Value::as_object_mut)
                .ok_or_else(invalid)?;
            for c in tree.get(i).criteria() {
                if let Some(date) = criteria.remove(tree.criterion_name(c)) {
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
        (!self.unreadable).then(|| self.document())
    }

    fn document(&self) -> Vec<u8> {
        let tree = self.tree;
        let mut doc = self.extra.as_deref().cloned().unwrap_or_else(|| json!({}));
        // A known advancement may have only unknown criteria left after a revoke.
        for (id, value) in doc.as_object_mut().unwrap() {
            if let Some(i) = tree.find(id) {
                value["done"] = self.done(i).into();
            }
        }
        doc["DataVersion"] = WORLD_VERSION.into();
        let mut earned = self.earned.ones().enumerate().peekable();
        while let Some(&(_, first)) = earned.peek() {
            let i = tree.advancement_for_criterion(first);
            let entry = tree.get(i);
            let progress = &mut doc[entry.id()];
            let end = entry.criteria().end;
            while let Some((at, c)) = earned.next_if(|&(_, c)| c < end) {
                progress["criteria"][tree.criterion_name(c)] = self.dates.get(at).format().into();
            }
            progress["done"] = self.done(i).into();
        }
        serde_json::to_vec_pretty(&doc).unwrap()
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
        self.earned.0.len() * 8
            + self.dates.palette.capacity() * size_of::<Date>()
            + match &self.dates.keys {
                Keys::Narrow(v) => v.capacity(),
                Keys::Wide(v) => v.capacity() * size_of::<u16>(),
            }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn revoking_known_progress_keeps_unknown_criteria_and_advancements() {
        let id = "minecraft:story/root";
        let date = "2025-01-01 00:00:00 -0330";
        let mut doc = json!({
            "DataVersion": WORLD_VERSION,
            (id): {"criteria": {"crafting_table": date, "other": date}, "done": true},
            "example:missing": {"criteria": {"other": date}, "done": true},
        });
        let bytes = serde_json::to_vec_pretty(&doc).unwrap();
        let mut saved = Saved::decode(Ok(Some(&bytes)));
        assert_eq!(saved.encode().unwrap(), bytes);

        let root = saved.tree.get(saved.tree.find(id).unwrap());
        assert!(saved.set(root.criteria().start, None));
        doc[id]["criteria"] = json!({"other": date});
        doc[id]["done"] = false.into();
        assert_eq!(
            saved.encode().unwrap(),
            serde_json::to_vec_pretty(&doc).unwrap()
        );
    }

    #[test]
    fn date_indices_widen_and_shrink_across_revocations() {
        let mut saved = Saved::default();
        let start = Date::parse("2025-01-01 00:00:00 -0330").unwrap();
        let date = |i: u16| Date(start.0 + (i64::from(i) << 12));
        for c in (0..=256).rev() {
            saved.set(c, Some(date(c)));
        }
        saved.set(257, Some(date(42)));
        let mut loaded = Saved::decode(Ok(Some(&saved.encode().unwrap())));
        for c in 0..=256 {
            assert_eq!(loaded.date(c), Some(date(c)));
        }
        loaded.set(42, None);
        loaded.set(100, None);
        assert_eq!(loaded.date(257), Some(date(42)));
        for c in 0..=256 {
            assert_eq!(loaded.date(c), (![42, 100].contains(&c)).then(|| date(c)));
        }
    }
}
