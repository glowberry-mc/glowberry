//! Checks before replacing a server or world file by rename.

use std::{
    fs,
    io::{self, ErrorKind},
    path::Path,
};
use tracing::warn;

/// A rename checks the directory's permissions. Respect the file's too.
pub fn check_writable(path: &Path) -> io::Result<()> {
    match fs::metadata(path) {
        Ok(meta) if meta.is_file() && meta.permissions().readonly() => {
            Err(ErrorKind::PermissionDenied.into())
        }
        Ok(meta) if meta.is_file() => fs::OpenOptions::new().write(true).open(path).map(drop),
        Ok(_) => Ok(()),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

/// Keeps a file that is about to be replaced as `<name>.unreadable-1`, or the
/// next free number, and logs it. A link needs no permission to read the file
/// and leaves it in place until something is renamed over it. A symlink's
/// target stays open to edits, so that is copied. False if the file would be
/// lost.
pub fn keep_copy(path: &Path) -> bool {
    let copy = (1..)
        .map(|n| path.with_added_extension(format!("unreadable-{n}")))
        .find(|copy| fs::symlink_metadata(copy).is_err())
        .expect("a free name");
    let kept = if path.is_symlink() {
        fs::copy(path, &copy).map(drop).inspect_err(|_| {
            // Half a copy is no use.
            let _ = fs::remove_file(&copy);
        })
    } else {
        fs::hard_link(path, &copy).or_else(|_| fs::rename(path, &copy))
    };
    let (from, to) = (path.display(), copy.display());
    match kept {
        Ok(()) => warn!("kept the unreadable {from} as {to}"),
        Err(error)
            if error.kind() == ErrorKind::NotFound
                && fs::symlink_metadata(path).is_err_and(|e| e.kind() == ErrorKind::NotFound) => {}
        Err(error) => {
            warn!(%error, "could not keep a copy of {from}");
            return false;
        }
    }
    true
}
