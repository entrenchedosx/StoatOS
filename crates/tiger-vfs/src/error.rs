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
