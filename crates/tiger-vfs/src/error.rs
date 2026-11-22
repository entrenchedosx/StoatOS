//! Filesystem error type.

use core::fmt;

/// Reasons a filesystem operation can fail.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VfsError {
    /// The path does not exist.
    NotFound,
    /// A path component that must be a directory is a file.
    NotADirectory,
    /// The operation needs a file but the path is a directory.
    IsADirectory,
    /// The destination already exists.
    AlreadyExists,
    /// The path is empty, relative where absolute is required, too long, or
    /// contains an invalid name.
    InvalidPath,
    /// A directory still has entries.
    DirectoryNotEmpty,
    /// The filesystem (or node) is read-only.
    ReadOnly,
    /// The filesystem is full.
    NoSpace,
    /// The operation is not supported by this filesystem.
    Unsupported,
    /// The root directory or a mount point cannot be removed.
    Busy,
    /// The backing device failed or the persistent data is corrupt.
    Io,
}

impl VfsError {
    /// Why the operation failed, in words for a person (the terminal and logs
    /// keep the POSIX-style [`Display`](fmt::Display) text).
    pub fn reason(&self) -> &'static str {
        match self {
            Self::NotFound => "it doesn't exist",
            Self::NotADirectory => "it isn't a folder",
            Self::IsADirectory => "it is a folder",
            Self::AlreadyExists => "that name is already used",
            Self::InvalidPath => "the name isn't valid",
            Self::DirectoryNotEmpty => "the folder isn't empty",
            Self::ReadOnly => "this location is read-only",
            Self::NoSpace => "the disk is full",
            Self::Unsupported => "this isn't supported here",
            Self::Busy => "it is in use",
            Self::Io => "the disk reported an error",
        }
    }
}

impl fmt::Display for VfsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::NotFound => "no such file or directory",
            Self::NotADirectory => "not a directory",
            Self::IsADirectory => "is a directory",
            Self::AlreadyExists => "already exists",
            Self::InvalidPath => "invalid path",
            Self::DirectoryNotEmpty => "directory not empty",
            Self::ReadOnly => "read-only filesystem",
            Self::NoSpace => "no space left on device",
            Self::Unsupported => "operation not supported",
            Self::Busy => "resource busy",
            Self::Io => "storage I/O or integrity error",
        })
    }
}

/// Result alias for filesystem operations.
pub type Result<T> = core::result::Result<T, VfsError>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_error_has_its_own_plain_reason() {
        let all = [
            VfsError::NotFound,
            VfsError::NotADirectory,
            VfsError::IsADirectory,
            VfsError::AlreadyExists,
            VfsError::InvalidPath,
            VfsError::DirectoryNotEmpty,
            VfsError::ReadOnly,
            VfsError::NoSpace,
            VfsError::Unsupported,
            VfsError::Busy,
            VfsError::Io,
        ];
        for (i, error) in all.iter().enumerate() {
            assert!(!error.reason().is_empty());
            for other in &all[i + 1..] {
                assert_ne!(error.reason(), other.reason());
            }
        }
        assert_eq!(VfsError::NoSpace.reason(), "the disk is full");
        assert_eq!(alloc::format!("{}", VfsError::NoSpace), "no space left on device", "the terminal keeps the technical text");
    }
}
