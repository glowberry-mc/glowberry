//! The dedicated server's usercache.json. Lookups change recency, but only
//! an addition or an expired name causes the new order to reach disk.
use std::{collections::VecDeque, sync::Arc};
use time::{Date, Month, OffsetDateTime};
use uuid::Uuid;

#[derive(Clone)]
struct Entry {
    id: Uuid,
    name: Arc<str>,
    expires: OffsetDateTime,
}

#[derive(Default)]
pub(crate) struct Cache {
    entries: VecDeque<Entry>,
    #[cfg(not(target_arch = "wasm32"))]
    file: Option<disk::File>,
}

const LIMIT: usize = 1000;

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn valid_online_name(name: &str) -> bool {
    (1..=16).contains(&name.len()) && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn valid_online_profile(id: Uuid, name: &str) -> bool {
    valid_online_name(name) && !id.is_nil() && !id.is_max() && id.get_version_num() != 3
}

fn next_month(now: OffsetDateTime) -> OffsetDateTime {
    let month = now.month().next();
    let year = now.year() + i32::from(month == Month::January);
    let day = now.day().min(time::util::days_in_month(month, year));
    let date = Date::from_calendar_date(year, month, day).unwrap_or(Date::MAX);
    now.replace_date(date)
}

fn expiry() -> OffsetDateTime {
    let date = next_month(super::local_time(super::now()));
    // Keep the wall clock time across a change of daylight saving.
    date.replace_offset(super::local_time(date).offset())
}

impl Cache {
    pub fn add(&mut self, (id, name): (Uuid, String)) {
        // A verified join supersedes both a previous name and a previous
        // owner. Never let an older alias reappear after a restart.
        self.entries
            .retain(|e| e.id != id && !e.name.eq_ignore_ascii_case(&name));
        self.entries.truncate(LIMIT - 1);
        self.entries.push_front(Entry {
            id,
            name: name.into(),
            expires: expiry(),
        });
        self.changed();
    }

    fn changed(&mut self) {
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(file) = &mut self.file {
            file.dirty = true;
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn contains_identity(&self, id: Uuid, name: &str) -> bool {
        self.entries
            .iter()
            .any(|entry| entry.id == id || entry.name.eq_ignore_ascii_case(name))
    }

    fn touch(&mut self, index: usize) -> (Uuid, String) {
        let entry = self.entries.remove(index).unwrap();
        let profile = (entry.id, entry.name.to_string());
        self.entries.push_front(entry);
        profile
    }

    pub fn named(&mut self, name: &str) -> Option<(Uuid, String)> {
        let index = self
            .entries
            .iter()
            .position(|e| e.name.eq_ignore_ascii_case(name))?;
        if self.entries[index].expires <= super::now() {
            self.entries.remove(index);
            self.changed();
            return None;
        }
        Some(self.touch(index))
    }

    // Vanilla checks expiry on a name lookup only.
    pub fn by_id(&mut self, id: Uuid) -> Option<(Uuid, String)> {
        let index = self.entries.iter().position(|e| e.id == id)?;
        Some(self.touch(index))
    }
}

#[cfg(not(target_arch = "wasm32"))]
mod disk {
    use super::*;
    use crate::{admin, files, net};
    use serde::{Deserialize, Serialize};
    use serde_json::value::RawValue;
    use std::{
        fs,
        io::{self, Read, Write},
        path::{Path, PathBuf},
        thread,
    };
    use tracing::warn;

    #[derive(Serialize, Deserialize)]
    struct Row {
        uuid: String,
        name: String,
        #[serde(rename = "expiresOn")]
        expires: String,
    }

    impl Row {
        fn parse(raw: &RawValue, online: bool) -> Option<Entry> {
            let row: Self = serde_json::from_str(raw.get()).ok()?;
            let id = Uuid::parse_str(&row.uuid).ok()?;
            if row.uuid.len() != 36 {
                return None;
            }
            // A cache copied across modes must not turn offline identities
            // into authenticated accounts or vice versa.
            if online {
                if !valid_online_profile(id, &row.name) {
                    return None;
                }
            } else if !net::is_valid_name(&row.name) || net::offline_uuid(&row.name) != id {
                return None;
            }
            Some(Entry {
                id,
                name: row.name.into(),
                expires: admin::parse_ban_date(&row.expires)?,
            })
        }
    }

    pub(super) struct File {
        path: PathBuf,
        preserve: bool,
        pub(super) dirty: bool,
        // Failed snapshots wait for a change or shutdown, even while paused.
        failed: bool,
        writer: Option<thread::JoinHandle<bool>>,
    }

    fn read(path: &Path, online: bool, entries: &mut VecDeque<Entry>) -> io::Result<()> {
        // A full vanilla file is under 128 KiB. Bound even malformed input.
        let mut bytes = Vec::new();
        fs::File::open(path)?
            .take(512 * 1024 + 1)
            .read_to_end(&mut bytes)?;
        if bytes.len() > 512 * 1024 {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let rows: Vec<&RawValue> = serde_json::from_slice(&bytes)?;
        let mut damaged = rows.len() > LIMIT;
        for raw in rows.into_iter().take(LIMIT) {
            let Some(entry) = Row::parse(raw, online) else {
                damaged = true;
                continue;
            };
            if entries
                .iter()
                .any(|e| e.id == entry.id || e.name.eq_ignore_ascii_case(&entry.name))
            {
                damaged = true;
                continue;
            }
            entries.push_back(entry);
        }
        if damaged {
            Err(io::ErrorKind::InvalidData.into())
        } else {
            Ok(())
        }
    }

    fn write(path: &Path, entries: VecDeque<Entry>, preserve: bool) -> io::Result<()> {
        files::check_writable(path)?;
        let rows: Vec<_> = entries
            .into_iter()
            .map(|e| Row {
                uuid: e.id.to_string(),
                name: e.name.to_string(),
                expires: admin::format_ban_date(e.expires),
            })
            .collect();
        let mut temp = tempfile::NamedTempFile::new_in(path.parent().unwrap())?;
        temp.write_all(&serde_json::to_vec(&rows)?)?;
        if preserve && !files::keep_copy(path) {
            return Err(io::Error::other(
                "could not preserve original usercache.json",
            ));
        }
        temp.persist(path)?;
        Ok(())
    }

    impl Cache {
        /// Called before the game thread starts.
        pub fn load(dir: &Path, online: bool) -> Self {
            let path = dir.join("usercache.json");
            let mut entries = VecDeque::new();
            let preserve = match read(&path, online, &mut entries) {
                Ok(()) => false,
                Err(e) if e.kind() == io::ErrorKind::NotFound => false,
                Err(_) => {
                    warn!("could not use all of usercache.json, keeping a copy before replacement");
                    true
                }
            };
            let mut cache = Self {
                entries,
                file: Some(File {
                    path,
                    preserve,
                    // Vanilla rewrites existing files at startup too.
                    dirty: true,
                    failed: false,
                    writer: None,
                }),
            };
            cache.poll();
            cache
        }

        pub fn needs_write(&self) -> bool {
            self.file.as_ref().is_some_and(|file| file.dirty)
        }

        /// Coalesce changes behind one snapshot. No waiting during a tick.
        pub fn poll(&mut self) {
            let Some(file) = &mut self.file else { return };
            if file.writer.as_ref().is_some_and(|job| !job.is_finished()) {
                return;
            }
            file.finish();
            if !file.dirty {
                return;
            }
            file.dirty = false;
            let path = file.path.clone();
            let preserve = file.preserve;
            let entries = self.entries.clone();
            file.writer = thread::Builder::new()
                .name("usercache".into())
                .spawn(move || {
                    if let Err(error) = write(&path, entries, preserve) {
                        warn!(%error, "could not write usercache.json");
                        return false;
                    }
                    true
                })
                .inspect_err(|error| warn!(%error, "could not start usercache writer"))
                .ok();
            file.failed = file.writer.is_none();
        }
    }

    impl File {
        fn finish(&mut self) {
            if let Some(job) = self.writer.take() {
                self.failed = !job.join().unwrap_or(false);
                if !self.failed {
                    self.preserve = false;
                }
            }
        }
    }

    impl Drop for Cache {
        fn drop(&mut self) {
            if let Some(file) = &mut self.file {
                file.finish();
                file.dirty |= file.failed;
                self.poll();
                self.file.as_mut().unwrap().finish();
            }
        }
    }

    #[test]
    fn failed_writes_wait_for_a_change_or_shutdown() {
        let dir = tempfile::tempdir().unwrap();
        let parent = dir.path().join("missing");
        let mut cache = Cache::load(&parent, true);
        cache.file.as_mut().unwrap().finish();
        cache.poll();
        assert!(!cache.needs_write());
        assert!(cache.file.as_ref().unwrap().writer.is_none());
        cache.add((Uuid::from_u128(1), "Pear".into()));
        cache.poll();
        cache.file.as_mut().unwrap().finish();
        assert!(cache.file.as_ref().unwrap().failed);
        fs::create_dir(&parent).unwrap();
        drop(cache);
        assert_eq!(
            Cache::load(&parent, true).named("Pear").unwrap().0,
            Uuid::from_u128(1)
        );
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use std::fs;
    use time::macros::datetime;

    #[test]
    fn month_ends_and_recency_follow_the_resolver() {
        assert_eq!(
            next_month(datetime!(2028-01-31 03:04 UTC)),
            datetime!(2028-02-29 03:04 UTC)
        );
        assert_eq!(
            next_month(datetime!(2028-12-31 03:04 UTC)),
            datetime!(2029-01-31 03:04 UTC)
        );
        let last = datetime!(9999-12-31 23:59 UTC);
        assert_eq!(next_month(last), last);
        let mut cache = Cache::default();
        for i in 1..=LIMIT {
            cache.add((Uuid::from_u128(i as u128), format!("Test{i}")));
        }
        let first = cache.entries.back().unwrap().expires;
        assert_eq!(cache.named("TEST1").unwrap().1, "Test1");
        assert_eq!(cache.entries[0].expires, first);
        cache.add((Uuid::from_u128(1001), "Next".into()));
        assert!(cache.named("Test2").is_none());
        assert_eq!(cache.entries.len(), LIMIT);
        cache.entries[1].expires = OffsetDateTime::UNIX_EPOCH;
        assert!(cache.by_id(Uuid::from_u128(1)).is_some());
        assert!(cache.named("Test1").is_none());
        assert!(cache.by_id(Uuid::from_u128(1)).is_none());
    }

    #[test]
    fn damaged_rows_are_preserved_and_cannot_redirect_offline_commands() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("usercache.json");
        let id = crate::net::offline_uuid("Berry");
        let row = |name: &str| {
            serde_json::json!({
                "name": name, "uuid": id.to_string(), "expiresOn": "2099-01-28 20:13:02 +0000"
            })
        };
        let original = serde_json::json!([row("Fake"), {}, row("Berry")]).to_string();
        fs::write(&path, &original).unwrap();
        {
            let mut cache = Cache::load(dir.path(), false);
            assert!(cache.named("Fake").is_none());
            assert_eq!(cache.named("berry"), Some((id, "Berry".into())));
            cache.add((crate::net::offline_uuid("plum"), "plum".into()));
        }
        assert_eq!(
            fs::read_to_string(path.with_added_extension("unreadable-1")).unwrap(),
            original
        );
        let saved: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(saved[0]["name"], "plum");
        assert_eq!(saved[1], row("Berry"));
        let newer = Uuid::from_u128(2);
        let mut good = row("Plum");
        good["uuid"] = newer.to_string().into();
        let mut duplicate = good.clone();
        duplicate["uuid"] = Uuid::from_u128(3).to_string().into();
        fs::write(
            &path,
            serde_json::json!([row("Berry"), good, duplicate]).to_string(),
        )
        .unwrap();
        {
            let mut cache = Cache::load(dir.path(), true);
            assert!(cache.named("Berry").is_none());
            assert_eq!(cache.named("plum").unwrap().0, newer);
            assert!(cache.by_id(Uuid::from_u128(3)).is_none());
        }
        fs::write(&path, "{").unwrap();
        drop(Cache::load(dir.path(), true));
        assert_eq!(
            fs::read_to_string(path.with_added_extension("unreadable-3")).unwrap(),
            "{"
        );
        assert_eq!(fs::read_to_string(path).unwrap(), "[]");
    }
}
