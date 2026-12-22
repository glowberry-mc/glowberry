//! Files the server can't read but will have to write.

use std::{fs, io::ErrorKind, path::Path};

use tracing::warn;

/// Keeps a file that is about to be replaced as `<name>.unreadable-1`, or the
/// next free number, and logs it. A link needs no permission to read the file
/// and leaves it in place until something is renamed over it. False if the
/// file would be lost.
pub(crate) fn keep_copy(path: &Path) -> bool {
    let copy = (1..)
        .map(|n| {
            let mut name = path.as_os_str().to_owned();
            name.push(format!(".unreadable-{n}"));
            name
        })
        .find(|copy| fs::symlink_metadata(copy).is_err())
        .expect("a free name");
    let (from, to) = (path.display(), Path::new(&copy).display());
    match fs::hard_link(path, &copy).or_else(|_| fs::rename(path, &copy)) {
        Ok(()) => warn!("kept the unreadable {from} as {to}"),
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(error) => {
            warn!(%error, "could not keep a copy of {from}");
            return false;
        }
    }
    true
}
