//! File moves that either finish or leave things as they were.

use std::fs::Metadata;
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Visits every regular file under `dir`. Links are not followed.
pub fn walk(dir: &Path, visit: &mut dyn FnMut(&Path, &Metadata)) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for e in entries.flatten() {
        let Ok(meta) = e.path().symlink_metadata() else { continue };
        if meta.is_dir() {
            walk(&e.path(), visit);
        } else if meta.is_file() {
            visit(&e.path(), &meta);
        }
    }
}

/// Copies a folder. Links and `.git` are left behind.
pub fn copy_dir(from: &Path, to: &Path) -> io::Result<()> {
    std::fs::create_dir_all(to)?;
    for e in std::fs::read_dir(from)? {
        let e = e?;
        let meta = e.path().symlink_metadata()?;
        let dest = to.join(e.file_name());
        if meta.is_dir() {
            if e.file_name() != ".git" {
                copy_dir(&e.path(), &dest)?;
            }
        } else if meta.is_file() {
            std::fs::copy(e.path(), dest)?;
        }
    }
    Ok(())
}

/// Moves a folder. Normally an instant rename; if the two places are on
/// different drives it copies first and deletes the original only after that.
pub fn move_dir(from: &Path, to: &Path) -> io::Result<()> {
    if to.symlink_metadata().is_ok() {
        return Err(io::Error::new(ErrorKind::AlreadyExists, format!("{} already exists", to.display())));
    }
    let mut tries = 0;
    loop {
        match std::fs::rename(from, to) {
            Ok(()) => return Ok(()),
            Err(e) if e.kind() == ErrorKind::CrossesDevices => break,
            // Antivirus and the search indexer hold new files for a moment.
            Err(e) if is_locked(&e) && tries < 6 => {
                tries += 1;
                std::thread::sleep(Duration::from_millis(120));
            }
            Err(e) => return Err(e),
        }
    }
    if from.symlink_metadata()?.is_symlink() {
        return Err(io::Error::new(ErrorKind::Unsupported, "this HUD folder is a link to another drive"));
    }
    if let Err(e) = copy_dir_exact(from, to) {
        let _ = std::fs::remove_dir_all(to);
        return Err(e);
    }
    std::fs::remove_dir_all(from)
}

/// Like `copy_dir` but refuses to lose anything, since the source gets deleted.
fn copy_dir_exact(from: &Path, to: &Path) -> io::Result<()> {
    std::fs::create_dir_all(to)?;
    for e in std::fs::read_dir(from)? {
        let e = e?;
        let meta = e.path().symlink_metadata()?;
        let dest = to.join(e.file_name());
        if meta.is_dir() {
            copy_dir_exact(&e.path(), &dest)?;
        } else if meta.is_file() {
            std::fs::copy(e.path(), dest)?;
        } else {
            return Err(io::Error::new(ErrorKind::Unsupported, format!("{} is a link", e.path().display())));
        }
    }
    Ok(())
}

pub fn is_locked(e: &io::Error) -> bool {
    // 32 is Windows' "being used by another process".
    e.kind() == ErrorKind::PermissionDenied || (cfg!(windows) && e.raw_os_error() == Some(32))
}

/// True if `dir` holds an entry with this name, ignoring case.
pub fn has_entry(dir: &Path, name: &str) -> Option<PathBuf> {
    let wanted = name.to_lowercase();
    std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .find(|e| e.file_name().to_string_lossy().to_lowercase() == wanted)
        .map(|e| e.path())
}

/// `name`, or `name-2`, `name-3`... if any of `dirs` already uses it.
pub fn free_name(name: &str, dirs: &[&Path]) -> String {
    let taken = |n: &str| dirs.iter().any(|d| has_entry(d, n).is_some());
    if !taken(name) {
        return name.into();
    }
    (2..).map(|i| format!("{name}-{i}")).find(|n| !taken(n)).unwrap()
}

/// Deletes any links an archive created, so they can't point somewhere else.
pub fn remove_links(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for e in entries.flatten() {
        let path = e.path();
        let Ok(meta) = path.symlink_metadata() else { continue };
        if meta.is_symlink() {
            // On Windows, links to folders need the other call.
            let _ = std::fs::remove_file(&path).or_else(|_| std::fs::remove_dir(&path));
        } else if meta.is_dir() {
            remove_links(&path);
        }
    }
}
