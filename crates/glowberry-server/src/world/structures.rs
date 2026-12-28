//! Structures in the world's `generated` folder or in packs. Only the overworld's
//! IO thread reads and writes them. The game thread keeps the last few it
//! used, so a structure block on a clock doesn't wait for the disk.
//!
//! Where a name leads and which are refused were read off
//! `tools/admin-probe/structure_blocks.py`.

use std::collections::BTreeMap;
use std::sync::{
    Arc, OnceLock,
    mpsc::{Receiver, Sender, channel},
};

use glowberry_structures::saved::Saved;
use tracing::warn;

use super::io::Request;

const FOLDER: &str = "generated";
/// Heap the structures kept in memory may hold between them. The newest
/// stays whatever its size if it is nowhere else.
const KEPT: usize = 2 << 20;
/// Files and folders one listing looks at.
#[cfg(not(target_arch = "wasm32"))]
const LISTED: usize = 100_000;
/// Bytes in a path from the world's folder and in each part of it, and how
/// many parts it can have. Ordinary filesystems take no longer a part, and
/// without the rest one save could make thousands of folders.
const LONGEST: usize = 2048;
const LONGEST_PART: usize = 255;
const DEEPEST: usize = 64;
/// Where a structure is written before it takes its own name. An id can't hold
/// a `~`, so no structure or folder is called this. Only one is written at a
/// time.
#[cfg(not(target_arch = "wasm32"))]
const TEMPORARY: &str = ".glowberry~tmp";

/// One immutable snapshot of the enabled packs, shared by outstanding
/// requests. No allocation for a world without pack templates.
type Templates = Option<Arc<BTreeMap<String, Vec<u8>>>>;

/// What the IO thread is asked to do with the folder.
pub enum Errand {
    Read(Box<str>, Templates, Sender<Answer>),
    /// Says there whether it reached the disk.
    Write(Box<str>, Arc<Saved>, Written),
    /// Names that `fits` takes, up to a number of them.
    List(Fits, usize, Templates, Sender<Vec<String>>),
}

/// What a file holds, or nothing if there isn't one or it is damaged. A file
/// past the limits comes with the reason.
pub type Answer = Result<Option<Saved>, String>;

/// Whether a structure is on disk. Empty while it is on its way there.
pub type Written = Arc<OnceLock<bool>>;

pub type Fits = Box<dyn Fn(&str) -> bool + Send>;

/// Where the world keeps the structure `id`, from its folder, or nothing if
/// that can't be a file of its own there. No name leads out of the folder.
fn path(id: &str) -> Option<String> {
    let (namespace, name) = id.split_once(':')?;
    let file = format!("{name}.nbt");
    if !glowberry_protocol::codec::valid_identifier(id)
        || namespace.is_empty()
        || !file.split('/').all(is_portable)
    {
        return None;
    }
    // One that is a dot is the folder itself.
    let folder = match namespace {
        "." => String::new(),
        namespace => format!("{namespace}/"),
    };
    let path = format!("{FOLDER}/{folder}structure/{file}");
    let fits = path.len() <= LONGEST
        && path.split('/').count() <= DEEPEST
        && path.split('/').all(|part| part.len() <= LONGEST_PART);
    fits.then_some(path)
}

/// Whether every system can have a file or folder of this name.
fn is_portable(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or_default();
    let numbered = |device| {
        stem.strip_prefix(device)
            .is_some_and(|n| matches!(n.as_bytes(), [b'1'..=b'9']))
    };
    !name.ends_with('.')
        && !name.is_empty()
        && !matches!(stem, "con" | "prn" | "aux" | "nul")
        && !numbered("com")
        && !numbered("lpt")
}

/// The id of the file `path` in the folder, if it can be one.
fn id(path: &str) -> Option<String> {
    let (namespace, rest) = path.split_once('/')?;
    let id = format!(
        "{namespace}:{}",
        rest.strip_prefix("structure/")?.strip_suffix(".nbt")?
    );
    glowberry_protocol::codec::valid_identifier(&id).then_some(id)
}

/// Where the folder is: on disk or in an embedded world's memory.
pub(super) trait Folder {
    fn read(&self, path: &str) -> std::io::Result<Option<Saved>>;
    fn write(&self, path: &str, saved: &Saved) -> std::io::Result<()>;
    /// Every file in `generated`, by its path from there, until told to stop.
    fn each(&self, visit: &mut dyn FnMut(&str) -> bool);
}

impl Errand {
    pub(super) fn run(self, folder: &(impl Folder + ?Sized)) {
        match self {
            Self::Read(id, templates, reply) => {
                let unreadable = |error: std::io::Error| {
                    warn!(%id, %error, "cannot read a structure");
                    match error.kind() {
                        std::io::ErrorKind::FileTooLarge => Err(error.to_string()),
                        _ => Ok(None),
                    }
                };
                let found = path(&id)
                    .map_or(Ok(None), |path| folder.read(&path))
                    .or_else(unreadable);
                // World files win. Apply the same size limits to pack
                // templates before the caller tries the jar.
                let found = match (found, templates.as_ref().and_then(|all| all.get(&*id))) {
                    (Ok(None), Some(bytes)) => {
                        Saved::read(bytes.as_slice()).map(Some).or_else(unreadable)
                    }
                    (found, _) => found,
                };
                let _ = reply.send(found);
            }
            Self::Write(id, saved, answer) => {
                let written = path(&id).is_some_and(|path| {
                    folder
                        .write(&path, &saved)
                        .inspect_err(|error| warn!(%id, %error, "cannot save a structure"))
                        .is_ok()
                });
                let _ = answer.set(written);
            }
            Self::List(fits, limit, templates, reply) => {
                let mut names = Vec::new();
                folder.each(&mut |path| {
                    names.extend(id(path).filter(|id| fits(id)));
                    names.len() < limit
                });
                if let Some(templates) = templates {
                    let seen: std::collections::HashSet<_> = names.iter().cloned().collect();
                    let more = templates
                        .keys()
                        .filter(|id| fits(id) && !seen.contains(*id));
                    names.extend(more.take(limit.saturating_sub(names.len())).cloned());
                }
                let _ = reply.send(names);
            }
        }
    }
}

/// Where `path` is on disk. A world can come from anywhere, so a link below
/// the folder is refused, wherever it leads. The folder itself can be one.
#[cfg(not(target_arch = "wasm32"))]
fn unlinked(world: &std::path::Path, path: &str) -> std::io::Result<std::path::PathBuf> {
    let mut whole = world.join(FOLDER);
    for part in path.split('/').skip(1) {
        whole.push(part);
        if std::fs::symlink_metadata(&whole).is_ok_and(|about| about.is_symlink()) {
            return Err(std::io::Error::other("a link is in the way"));
        }
    }
    Ok(whole)
}

#[cfg(not(target_arch = "wasm32"))]
impl Folder for std::path::Path {
    fn read(&self, path: &str) -> std::io::Result<Option<Saved>> {
        let path = unlinked(self, path)?;
        match std::fs::symlink_metadata(&path) {
            Ok(about) if about.is_file() => {}
            _ => return Ok(None),
        }
        Saved::read(std::io::BufReader::new(std::fs::File::open(path)?)).map(Some)
    }

    fn write(&self, path: &str, saved: &Saved) -> std::io::Result<()> {
        use std::{fs, io::ErrorKind};
        let path = unlinked(self, path)?;
        let folder = path.parent().expect("a file in a folder");
        fs::create_dir_all(folder)?;
        let temporary = folder.join(TEMPORARY);
        // One left by a crash, or a link to have something else written over.
        match fs::remove_file(&temporary) {
            Err(error) if error.kind() != ErrorKind::NotFound => return Err(error),
            _ => {}
        }
        let file = fs::File::create_new(&temporary)?;
        let written = saved.write(&file).and_then(|()| {
            file.sync_all()?;
            fs::rename(&temporary, &path)?;
            // Folders can't be opened as files everywhere.
            #[cfg(unix)]
            fs::File::open(folder)?.sync_all()?;
            Ok(())
        });
        if written.is_err() {
            let _ = fs::remove_file(&temporary);
        }
        written
    }

    fn each(&self, visit: &mut dyn FnMut(&str) -> bool) {
        let mut folders = vec![String::new()];
        let mut left = LISTED;
        while let Some(folder) = folders.pop() {
            let Ok(entries) = std::fs::read_dir(self.join(FOLDER).join(&folder)) else {
                continue;
            };
            for entry in entries.flatten() {
                if left == 0 {
                    return;
                }
                left -= 1;
                let (Ok(kind), Ok(name)) = (entry.file_type(), entry.file_name().into_string())
                else {
                    continue;
                };
                let path = format!("{folder}{name}");
                if kind.is_dir() {
                    folders.push(format!("{path}/"));
                } else if kind.is_file() && !visit(&path) {
                    return;
                }
            }
        }
    }
}

#[cfg(any(test, feature = "embedded"))]
impl Folder for super::embedded::Files {
    fn read(&self, path: &str) -> std::io::Result<Option<Saved>> {
        self.file(path)
            .map(|bytes| Saved::read(&bytes[..]))
            .transpose()
    }

    fn write(&self, path: &str, saved: &Saved) -> std::io::Result<()> {
        let mut bytes = Vec::new();
        saved.write(&mut bytes)?;
        self.set_file(path, bytes);
        Ok(())
    }

    fn each(&self, visit: &mut dyn FnMut(&str) -> bool) {
        for path in self.paths() {
            let inside = path
                .strip_prefix(FOLDER)
                .and_then(|path| path.strip_prefix('/'));
            if inside.is_some_and(|path| !visit(path)) {
                return;
            }
        }
    }
}

struct Kept {
    id: Box<str>,
    saved: Arc<Saved>,
    author: Arc<str>,
    written: Written,
}

/// The structures this level has saved or used, by the game thread.
pub struct Shelf {
    files: Sender<Request>,
    templates: Templates,
    /// Oldest first.
    kept: Vec<Kept>,
    /// Counts the saves and reloads, which leave a read under way out of date.
    changes: u64,
}

/// Where a structure of the world's own is.
pub enum Found {
    /// In memory, with whoever saved it.
    Here(Arc<Saved>, Arc<str>),
    Reading(Reading),
}

/// A file being read.
pub struct Reading {
    pub answer: Receiver<Answer>,
    /// How many changes there had been when it was asked for.
    since: u64,
}

/// Who saved a structure that comes from a file, which doesn't say.
pub const UNKNOWN: &str = "?";

impl Shelf {
    pub(super) fn new(files: Sender<Request>) -> Self {
        Self {
            files,
            templates: None,
            kept: Vec::new(),
            changes: 0,
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn with_templates(mut self, templates: BTreeMap<String, Vec<u8>>) -> Self {
        self.set_templates(templates);
        self
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn set_templates(&mut self, templates: BTreeMap<String, Vec<u8>>) {
        self.templates = (!templates.is_empty()).then(|| Arc::new(templates));
        self.reload();
    }

    fn ask<T>(&self, errand: impl FnOnce(Sender<T>) -> Errand) -> Receiver<T> {
        let (reply, answer) = channel();
        let _ = self.files.send(Request::Structures(errand(reply)));
        answer
    }

    pub fn find(&mut self, id: &str) -> Found {
        if let Some(index) = self.kept.iter().position(|kept| *kept.id == *id) {
            self.kept[index..].rotate_left(1);
            let kept = self.kept.last().expect("the one just found");
            return Found::Here(Arc::clone(&kept.saved), Arc::clone(&kept.author));
        }
        Found::Reading(Reading {
            answer: self.ask(|reply| Errand::Read(id.into(), self.templates.clone(), reply)),
            since: self.changes,
        })
    }

    /// Takes in what `reading` came to and says who saved it.
    pub fn read(&mut self, id: &str, saved: Saved, reading: &Reading) -> (Arc<Saved>, Arc<str>) {
        // One saved while the file was read is newer.
        if let Some(kept) = self.kept.iter().find(|kept| *kept.id == *id) {
            return (Arc::clone(&kept.saved), Arc::clone(&kept.author));
        }
        let saved = Arc::new(saved);
        // That one may have been let go of again already.
        if reading.since == self.changes {
            self.keep(id, &saved, UNKNOWN, Arc::new(true.into()));
        }
        (saved, UNKNOWN.into())
    }

    /// Has it to load again until the server stops, as when redstone saves.
    pub fn remember(&mut self, id: &str, saved: Saved, author: &str) {
        self.changes += 1;
        self.keep(id, &Arc::new(saved), author, Arc::new(false.into()));
    }

    /// Lets go of the copy in memory, as when redstone powers a corner. One
    /// that has yet to reach its file stays, so that nothing is lost.
    pub fn forget(&mut self, id: &str) {
        self.kept
            .retain(|kept| *kept.id != *id || kept.written.get().is_none());
    }

    /// Writes it to disk as well. [`Self::trim`] once that is done.
    pub fn save(&mut self, id: &str, saved: Saved, author: &str) -> Written {
        self.changes += 1;
        let saved = Arc::new(saved);
        let written = Written::default();
        self.keep(id, &saved, author, Arc::clone(&written));
        let errand = Errand::Write(id.into(), saved, Arc::clone(&written));
        if self.files.send(Request::Structures(errand)).is_err() {
            let _ = written.set(false);
        }
        written
    }

    fn keep(&mut self, id: &str, saved: &Arc<Saved>, author: &str, written: Written) {
        self.kept.retain(|kept| *kept.id != *id);
        self.kept.push(Kept {
            id: id.into(),
            saved: Arc::clone(saved),
            author: author.into(),
            written,
        });
        self.trim();
    }

    /// Lets the oldest go until the rest fit, those on disk first. One on its
    /// way there is held until then whatever happens here, so it doesn't
    /// count yet.
    pub fn trim(&mut self) {
        loop {
            let settled = self.kept.iter().filter(|kept| kept.written.get().is_some());
            if settled.map(|kept| kept.saved.weight()).sum::<usize>() <= KEPT {
                return;
            }
            let oldest = |written| {
                let mut kept = self.kept.iter();
                kept.position(|kept| kept.written.get() == Some(&written))
            };
            let only_here = || oldest(false).filter(|&index| index + 1 < self.kept.len());
            let Some(gone) = oldest(true).or_else(only_here) else {
                return;
            };
            let gone = self.kept.remove(gone);
            if gone.written.get() == Some(&false) {
                warn!(id = %gone.id, "forgot a structure that was only saved in memory");
            }
        }
    }

    /// Forgets them all, so that files are read afresh.
    pub fn reload(&mut self) {
        self.changes += 1;
        self.kept = Vec::new();
    }

    pub fn list(&self, fits: Fits, limit: usize) -> Receiver<Vec<String>> {
        self.ask(|reply| Errand::List(fits, limit, self.templates.clone(), reply))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_name_leads_out_of_the_folder() {
        for (id, expected) in [
            ("minecraft:shed", "generated/minecraft/structure/shed.nbt"),
            ("a.b-c_d:x/y", "generated/a.b-c_d/structure/x/y.nbt"),
            ("a:b/", "generated/a/structure/b/.nbt"),
            ("a:..", "generated/a/structure/...nbt"),
            (".:x", "generated/structure/x.nbt"),
            ("con:x", "generated/con/structure/x.nbt"),
        ] {
            assert_eq!(path(id).as_deref(), Some(expected), "{id}");
        }
        // What an ordinary filesystem takes, and no more.
        for (name, fits) in [
            ("a".repeat(251), true),
            ("a".repeat(252), false),
            ("a/".repeat(60) + "b", true),
            ("a/".repeat(61) + "b", false),
            (vec!["a".repeat(200); 9].join("/"), true),
            (vec!["a".repeat(200); 11].join("/"), false),
        ] {
            assert_eq!(path(&format!("a:{name}")).is_some(), fits, "{name}");
        }
        for id in [
            "minecraft:../escape",
            "minecraft:a/../../../../b",
            "minecraft:/etc/passwd",
            "minecraft:a//b",
            "minecraft:./b",
            "minecraft:a./b",
            "minecraft:nul",
            "minecraft:com1/x",
            "minecraft:a\\b",
            "minecraft:C:/b",
            "..:x",
            ":x",
            "x",
        ] {
            assert_eq!(path(id), None, "{id}");
        }
    }

    #[test]
    fn listed_files_go_by_the_id_that_loads_them() {
        assert_eq!(id("a/structure/b/c.nbt").as_deref(), Some("a:b/c"));
        assert_eq!(
            id("minecraft/structure/notes.txt.nbt").as_deref(),
            Some("minecraft:notes.txt")
        );
        for path in [
            "minecraft/structure/Upper.nbt",
            "minecraft/structure/readme.txt",
            "minecraft/structures/old.nbt",
        ] {
            assert_eq!(id(path), None, "{path}");
        }
    }

    fn cube(side: i16) -> Saved {
        let mut capture = glowberry_structures::saved::Capture::new([side.into(); 3]);
        for x in 0..side {
            for y in 0..side {
                for z in 0..side {
                    capture.block([x, y, z], glowberry_data::block::STONE, true, None);
                }
            }
        }
        capture.finish()
    }

    #[test]
    fn only_so_much_is_kept_in_memory() {
        let (files, _requests) = channel();
        let mut shelf = Shelf::new(files);
        for id in ["a:1", "a:2", "a:3", "a:4"] {
            shelf.remember(id, cube(48), "somebody");
        }
        assert!(matches!(shelf.find("a:1"), Found::Reading(_)));
        assert!(matches!(shelf.find("a:4"), Found::Here(_, who) if &*who == "somebody"));
        assert!(shelf.kept.iter().map(|k| k.saved.weight()).sum::<usize>() <= KEPT);
    }

    /// A save on its way to the disk stays whatever else is kept. Once there
    /// it goes before those that are only in memory.
    #[test]
    fn a_save_is_kept_until_it_is_on_disk() {
        let (files, _requests) = channel();
        let mut shelf = Shelf::new(files);
        let here = |shelf: &Shelf| {
            let kept = shelf.kept.iter().map(|kept| kept.id.to_string());
            kept.collect::<Vec<_>>()
        };
        let writing = shelf.save("a:saved", cube(48), "somebody");
        let failing = shelf.save("a:failed", cube(48), "somebody");
        for id in ["a:1", "a:2", "a:3", "a:4"] {
            shelf.remember(id, cube(48), "somebody");
        }
        assert_eq!(here(&shelf), ["a:saved", "a:failed", "a:3", "a:4"]);
        writing.set(true).unwrap();
        shelf.trim();
        assert_eq!(here(&shelf), ["a:failed", "a:3", "a:4"]);
        failing.set(false).unwrap();
        shelf.trim();
        assert_eq!(here(&shelf), ["a:3", "a:4"]);
    }

    #[test]
    fn a_slow_read_never_hides_a_newer_save() {
        let (files, _requests) = channel();
        let mut shelf = Shelf::new(files);
        let read = |shelf: &mut Shelf| match shelf.find("a:b") {
            Found::Reading(reading) => reading,
            Found::Here(..) => panic!("it isn't in memory"),
        };
        let slow = read(&mut shelf);
        shelf.save("a:b", cube(2), "somebody").set(true).unwrap();
        assert_eq!(*shelf.read("a:b", cube(1), &slow).0, cube(2));
        // Even if the save has been let go of by then.
        shelf.forget("a:b");
        shelf.read("a:b", cube(1), &slow);
        let fresh = read(&mut shelf);
        shelf.read("a:b", cube(2), &fresh);
        assert!(matches!(shelf.find("a:b"), Found::Here(saved, _) if *saved == cube(2)));
    }

    /// A world from somewhere else can have links in it that lead anywhere.
    #[cfg(unix)]
    #[test]
    fn links_below_the_folder_are_not_followed() {
        use std::{fs, os::unix::fs::symlink};
        let dir = tempfile::tempdir().unwrap();
        let (world, other) = (dir.path().join("world"), dir.path().join("other"));
        let own = other.join("generated/a/structure");
        fs::create_dir_all(&own).unwrap();
        fs::create_dir(&world).unwrap();
        let listed = |world: &std::path::Path| {
            let mut paths = Vec::new();
            world.each(&mut |path| {
                paths.push(path.to_owned());
                true
            });
            paths
        };
        let [real, linked] = ["real", "linked"].map(|name| path(&format!("a:{name}")).unwrap());
        other.write(&real, &cube(1)).unwrap();
        let secret = fs::read(own.join("real.nbt")).unwrap();

        // An owner may well keep the whole folder elsewhere.
        symlink(other.join("generated"), world.join("generated")).unwrap();
        assert_eq!(world.read(&real).unwrap(), Some(cube(1)));
        assert_eq!(listed(&world), ["a/structure/real.nbt"]);
        world.write(&linked, &cube(1)).unwrap();
        fs::remove_file(own.join("linked.nbt")).unwrap();
        fs::remove_file(world.join("generated")).unwrap();

        // The file.
        let mine = world.join("generated/a/structure");
        fs::create_dir_all(&mine).unwrap();
        symlink(own.join("real.nbt"), mine.join("linked.nbt")).unwrap();
        assert!(world.read(&linked).is_err());
        assert!(world.write(&linked, &cube(2)).is_err());
        // What it is first written as.
        symlink(own.join("real.nbt"), mine.join(TEMPORARY)).unwrap();
        world.write(&real, &cube(2)).unwrap();
        assert_eq!(world.read(&real).unwrap(), Some(cube(2)));
        assert_eq!(listed(&world), ["a/structure/real.nbt"]);
        // Any folder on the way.
        fs::remove_dir_all(world.join("generated/a")).unwrap();
        for (link, to) in [
            ("generated/a", "generated/a"),
            ("generated/a/structure", "generated/a/structure"),
        ] {
            fs::create_dir_all(world.join(link).parent().unwrap()).unwrap();
            symlink(other.join(to), world.join(link)).unwrap();
            assert!(world.read(&real).is_err(), "{link}");
            assert!(world.write(&linked, &cube(2)).is_err(), "{link}");
            assert_eq!(listed(&world), [""; 0], "{link}");
            fs::remove_file(world.join(link)).unwrap();
        }
        assert_eq!(fs::read(own.join("real.nbt")).unwrap(), secret);
        assert_eq!(fs::read_dir(&own).unwrap().count(), 1);
    }
}
