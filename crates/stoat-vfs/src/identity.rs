//! Recoverable path migration for the default account on a persistent home volume.

use crate::{FileSystem, NodeKind, Result, VfsError};

const OLD_HOME: &str = "/tiger";
const NEW_HOME: &str = "/stoat";

/// Renames only known paths. A colliding destination is preserved in place,
/// and an interrupted run can resume from either committed directory name.
/// The input filesystem is rooted at the `/home` mount.
pub fn migrate_default_home(fs: &mut dyn FileSystem) -> Result<()> {
    if present(fs, OLD_HOME)? {
        if fs.metadata(OLD_HOME)?.kind != NodeKind::Directory {
            return Err(VfsError::NotADirectory);
        }
        rename_if_available(fs, OLD_HOME, NEW_HOME)?;
    }
    for (old, new) in [
        ("/.tiger-browser", "/.stoat-browser"),
        ("/stoat/.tiger-browser", "/stoat/.stoat-browser"),
        ("/stoat/.tigerwin", "/stoat/.stoatwin"),
        ("/stoat/.cache/tigerpkg", "/stoat/.cache/stoatpkg"),
        ("/stoat/tiger-desktop.conf", "/stoat/stoat-desktop.conf"),
        ("/stoat/tiger-desktop-layout.conf", "/stoat/stoat-desktop-layout.conf"),
    ] {
        rename_if_available(fs, old, new)?;
    }
    Ok(())
}

fn present(fs: &dyn FileSystem, path: &str) -> Result<bool> {
    match fs.metadata(path) {
        Ok(_) => Ok(true),
        Err(VfsError::NotFound) => Ok(false),
        Err(error) => Err(error),
    }
}

fn rename_if_available(fs: &mut dyn FileSystem, old: &str, new: &str) -> Result<()> {
    if !present(fs, old)? {
        return Ok(());
    }
    if present(fs, new)? {
        return Err(VfsError::AlreadyExists);
    }
    fs.rename(old, new)
}
