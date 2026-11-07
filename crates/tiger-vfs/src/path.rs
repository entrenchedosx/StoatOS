//! Absolute path handling. TigerOS paths use `/` separators; `.` and `..` are
//! resolved lexically (there are no symbolic links).

use alloc::string::String;
use alloc::vec::Vec;

use crate::error::{Result, VfsError};

/// Longest accepted path in bytes.
pub const MAX_PATH: usize = 1024;
/// Longest accepted single component in bytes.
pub const MAX_NAME: usize = 255;

/// Resolves `path` against the working directory `cwd` (which must itself be
/// absolute) and returns a normalised absolute path: no `.`/`..`, no empty
/// components, no trailing slash (except for the root, which is `"/"`).
pub fn normalize(cwd: &str, path: &str) -> Result<String> {
    if path.is_empty() {
        return Err(VfsError::InvalidPath);
    }
    let mut parts: Vec<&str> = Vec::new();
    if !path.starts_with('/') {
        if !cwd.starts_with('/') {
            return Err(VfsError::InvalidPath);
        }
        push_components(&mut parts, cwd)?;
    }
    push_components(&mut parts, path)?;

    let mut out = String::with_capacity(path.len() + cwd.len());
    for part in &parts {
        out.push('/');
        out.push_str(part);
    }
    if out.is_empty() {
        out.push('/');
    }
    if out.len() > MAX_PATH {
        return Err(VfsError::InvalidPath);
    }
    Ok(out)
}

fn push_components<'a>(parts: &mut Vec<&'a str>, path: &'a str) -> Result<()> {
    for component in path.split('/') {
        match component {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            name => {
                validate_name(name)?;
                parts.push(name);
            }
        }
    }
    Ok(())
}

/// Checks a single path component.
pub fn validate_name(name: &str) -> Result<()> {
    if name.is_empty() || name.len() > MAX_NAME || name.contains('\0') || name.contains('/') {
        return Err(VfsError::InvalidPath);
    }
    Ok(())
}

/// Splits a normalised absolute path into its parent directory and final name.
/// Returns `None` for the root.
pub fn split_parent(path: &str) -> Option<(&str, &str)> {
    if path == "/" {
        return None;
    }
    let idx = path.rfind('/')?;
    let parent = if idx == 0 { "/" } else { &path[..idx] };
    Some((parent, &path[idx + 1..]))
}

/// Iterates the components of a normalised absolute path.
pub fn components(path: &str) -> impl Iterator<Item = &str> {
    path.split('/').filter(|c| !c.is_empty())
}

/// Joins a normalised directory path and a single name.
pub fn join(dir: &str, name: &str) -> String {
    let mut out = String::with_capacity(dir.len() + name.len() + 1);
    out.push_str(dir);
    if !dir.ends_with('/') {
        out.push('/');
    }
    out.push_str(name);
    out
}

/// File extension (without the dot) of the final component, if any.
pub fn extension(name: &str) -> Option<&str> {
    let dot = name.rfind('.')?;
    (dot > 0 && dot + 1 < name.len()).then(|| &name[dot + 1..])
}

/// Directories whose contents an unprivileged process may change. Everything
/// else (programs in `/bin`, configuration in `/etc`, generated `/sys`) is
/// read-only to userspace even where the underlying filesystem is writable.
pub const USER_WRITABLE_ROOTS: [&str; 2] = ["/home", "/tmp"];

/// Whether an unprivileged process may create, modify, rename or delete the
/// already-normalised absolute `path`. The roots themselves stay protected, and
/// a sibling such as `/homework` does not inherit `/home`'s permission.
pub fn user_may_modify(path: &str) -> bool {
    USER_WRITABLE_ROOTS.iter().any(|root| path.strip_prefix(root).is_some_and(|rest| rest.len() > 1 && rest.starts_with('/')))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn userspace_may_only_modify_home_and_tmp() {
        for allowed in ["/home/tiger/a.txt", "/home/x", "/tmp/y", "/tmp/a/b/c"] {
            assert!(user_may_modify(allowed), "{allowed}");
        }
        for denied in
            ["/", "/home", "/tmp", "/bin/tiger-notes.elf", "/etc/motd", "/sys/kmsg", "/homework/a", "/tmpfile", "/home/", "/boot/x"]
        {
            assert!(!user_may_modify(denied), "{denied}");
        }
        // Traversal is resolved by normalisation before the policy applies.
        for escape in ["/home/../bin/x", "/tmp/../etc/motd", "/home/tiger/../../sys/kmsg"] {
            assert!(!user_may_modify(&normalize("/home/tiger", escape).unwrap()), "{escape}");
        }
        assert!(user_may_modify(&normalize("/home/tiger", "notes/../today.txt").unwrap()));
    }

    #[test]
    fn normalises_absolute_paths() {
        assert_eq!(normalize("/", "/a//b/./c/").unwrap(), "/a/b/c");
        assert_eq!(normalize("/", "/").unwrap(), "/");
        assert_eq!(normalize("/", "/a/b/../../..").unwrap(), "/");
        assert_eq!(normalize("/x", "/etc/../bin").unwrap(), "/bin");
    }

    #[test]
    fn resolves_relative_paths_against_cwd() {
        assert_eq!(normalize("/home/tiger", "docs/a.txt").unwrap(), "/home/tiger/docs/a.txt");
        assert_eq!(normalize("/home/tiger", "../x").unwrap(), "/home/x");
        assert_eq!(normalize("/home/tiger", ".").unwrap(), "/home/tiger");
    }

    #[test]
    fn rejects_bad_input() {
        assert_eq!(normalize("/", ""), Err(VfsError::InvalidPath));
        assert_eq!(normalize("relative", "x"), Err(VfsError::InvalidPath));
        assert_eq!(normalize("/", "/a/\0b"), Err(VfsError::InvalidPath));
        let long = "x".repeat(MAX_NAME + 1);
        assert_eq!(normalize("/", &long), Err(VfsError::InvalidPath));
    }

    #[test]
    fn splits_and_joins() {
        assert_eq!(split_parent("/a/b"), Some(("/a", "b")));
        assert_eq!(split_parent("/a"), Some(("/", "a")));
        assert_eq!(split_parent("/"), None);
        assert_eq!(join("/", "a"), "/a");
        assert_eq!(join("/a", "b"), "/a/b");
        assert_eq!(components("/a/b/c").collect::<Vec<_>>(), ["a", "b", "c"]);
    }

    #[test]
    fn extensions() {
        assert_eq!(extension("notes.txt"), Some("txt"));
        assert_eq!(extension(".hidden"), None);
        assert_eq!(extension("archive.tar.gz"), Some("gz"));
        assert_eq!(extension("trailing."), None);
    }
}
