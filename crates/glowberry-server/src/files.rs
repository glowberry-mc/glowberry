//! Checks before replacing a server or world file by rename.

use std::{
    fs,
    io::{self, ErrorKind, Write},
    path::Path,
};
use tracing::warn;

/// Replace a settings or admin file beside its target. Keep any backup
/// beside the original name so an operator can find it through a link.
pub fn replace(path: &Path, bytes: &[u8], preserve: bool) -> io::Result<()> {
    // The final target may not exist yet. Each relative link starts
    // in the directory of the link, even across a chain.
    let mut target = path.to_owned();
    for depth in 0..=40 {
        match fs::symlink_metadata(&target) {
            Ok(meta) if !meta.is_symlink() => break,
            Ok(_) if depth == 40 => {
                return Err(io::Error::other("too many symbolic links"));
            }
            Ok(_) => {
                let link = fs::read_link(&target)?;
                target.pop();
                target.push(link);
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => break,
            Err(e) => return Err(e),
        }
    }
    check_writable(&target)?;
    #[cfg_attr(not(unix), allow(unused_mut))]
    let mut builder = tempfile::Builder::new();
    // A new file gets the usual mode for its user, not a private one.
    #[cfg(unix)]
    let shared = std::os::unix::fs::PermissionsExt::from_mode(0o666);
    #[cfg(unix)]
    if !target.exists() {
        builder.permissions(shared);
    }
    let mut temp = builder.tempfile_in(target.parent().unwrap_or(Path::new(".")))?;
    temp.write_all(bytes)?;
    // A replacement for an unreadable list must itself be readable on restart.
    // Leave the original permissions on its backup and use the private temp mode.
    if !preserve && let Ok(metadata) = target.metadata() {
        temp.as_file().set_permissions(metadata.permissions())?;
    }
    temp.as_file().sync_all()?;
    if preserve && !keep_copy(path) {
        return Err(io::Error::other("could not preserve original file"));
    }
    temp.persist(target)?;
    Ok(())
}

/// A rename checks the directory's permissions. Respect the file's too.
fn check_writable(path: &Path) -> io::Result<()> {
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
