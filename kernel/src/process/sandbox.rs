//! Kernel-enforced process classes: trusted applications and restricted
//! content processes.
//!
//! Firefox's content processes must be able to render untrusted web content
//! without holding the authority of the browser that started them. The
//! distinction here is a kernel object on the process, not a userspace flag:
//! every path lookup, process-creation call and signal is checked against it,
//! and a restricted process has no call that lifts it.
//!
//! A restricted process:
//!
//! * may read and write only inside its own directory tree (`root`), plus a
//!   small read-only `/sys` allowlist;
//! * may not start, exec or otherwise create another process, so it cannot
//!   escape by handing its authority to a child (or by replacing its image);
//! * holds no launcher capabilities, and the kernel additionally refuses it any
//!   signal to a process other than itself;
//! * has a committed-frame budget and a thread limit, so a runaway content
//!   process exhausts its own quota and dies instead of the machine.
//!
//! Descriptors passed to it with `SCM_RIGHTS` remain explicit, authorised
//! handles: they are the supported way for a broker to give a content process
//! access to a service, and they do not let it name a path outside its root.

use alloc::string::{String, ToString};

use tiger_protocol::abi;

/// Longest accepted root path. The ABI already caps a path at 255 bytes; a
/// directory below `/home` must fit with room for its name.
pub const MAX_ROOT_BYTES: usize = 200;

/// Read-only system information a restricted process may still consult. These
/// files describe the machine, not any other process or any user data.
const SYSTEM_INFO_ALLOWLIST: [&str; 5] = ["/sys/meminfo", "/sys/random", "/sys/version", "/sys/uptime", "/sys/cpuinfo"];

/// The policy attached to a restricted process leader.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Policy {
    /// Absolute, normalised directory this process is confined to.
    pub root: String,
    /// Committed private data frames allowed, page tables excluded.
    pub frame_limit: u64,
    /// Threads (including the main one) allowed in this process.
    pub thread_limit: u32,
    /// Whether the process may create another process. Always false today; it
    /// exists so a future broker can be granted it explicitly.
    pub may_spawn: bool,
    /// Whether the `/sys` allowlist above is readable.
    pub may_read_system_info: bool,
    /// Whether the process may create and attach a graphical window.
    pub may_use_window: bool,
}

impl Policy {
    pub fn restricted(root: &str, frame_limit: u64) -> Self {
        Self { root: root.to_string(), frame_limit, thread_limit: 8, may_spawn: false, may_read_system_info: true, may_use_window: true }
    }

    /// Bits of `SandboxInfo::flags` this policy grants.
    pub fn flags(&self) -> u64 {
        let mut flags = 0;
        if self.may_spawn {
            flags |= abi::sandbox_flag::MAY_SPAWN;
        }
        if self.may_read_system_info {
            flags |= abi::sandbox_flag::MAY_READ_SYSTEM_INFO;
        }
        if self.may_use_window {
            flags |= abi::sandbox_flag::MAY_USE_WINDOW;
        }
        flags
    }

    /// True when `path` is the root itself or lies below it. Both paths are
    /// normalised (`..` resolved) before this is called, so the prefix test
    /// cannot be escaped with a traversal component.
    pub fn contains(&self, path: &str) -> bool {
        is_within(&self.root, path)
    }

    pub fn permits_read(&self, path: &str) -> bool {
        self.contains(path) || self.may_read_system_info && SYSTEM_INFO_ALLOWLIST.contains(&path)
    }

    pub fn permits_write(&self, path: &str) -> bool {
        self.contains(path)
    }
}

/// True when `path` is `root` or a descendant of it. `/home/tiger` is not
/// inside `/home/tiger2`; that is why the remainder must start with a slash.
pub fn is_within(root: &str, path: &str) -> bool {
    path == root || path.strip_prefix(root).is_some_and(|rest| rest.starts_with('/'))
}

/// Validates the root a caller asks a restricted process to use. A root must be
/// an absolute, normalised directory below `/home` or `/tmp`: those are the
/// writable trees, so the confinement never claims authority userspace does not
/// have, and it never names `/`, the system tree or another mount point.
pub fn validate_root(root: &str) -> Result<(), i64> {
    // `/` is syntactically fine but is not a tree userspace may hand to a
    // content process, so it is the same authority refusal as `/etc`.
    if root == "/" {
        return Err(abi::errno::EACCES);
    }
    if root.is_empty() || root.len() > MAX_ROOT_BYTES || !root.starts_with('/') || root.ends_with('/') {
        return Err(abi::errno::EINVAL);
    }
    // The leading '/' produces an empty first component; skip it, then reject
    // any other empty, `.` or `..` component.
    let components = root.trim_start_matches('/');
    if components.is_empty() || components.split('/').any(|part| part.is_empty() || part == "." || part == "..") {
        return Err(abi::errno::EINVAL);
    }
    let writable = is_within("/home", root) && root != "/home" || is_within("/tmp", root) && root != "/tmp";
    if !writable {
        return Err(abi::errno::EACCES);
    }
    Ok(())
}

/// The frame budget of a restricted process when the caller does not choose
/// one: an eighth of usable memory, capped at 64 MiB and floored at 4 MiB. The
/// point is that a content process cannot take the machine down; a larger
/// allowance is a deployment decision, not a default.
pub fn default_frame_limit(usable_frames: u64) -> u64 {
    (usable_frames / 8).clamp(1024, 16_384)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn confinement_prefix_is_exact() {
        assert!(is_within("/home/tiger/content", "/home/tiger/content"));
        assert!(is_within("/home/tiger/content", "/home/tiger/content/a/b"));
        assert!(!is_within("/home/tiger/content", "/home/tiger/content2"));
        assert!(!is_within("/home/tiger/content", "/home/tiger"));
        assert!(!is_within("/home/tiger/content", "/"));
    }

    #[test]
    fn roots_must_be_writable_normalised_directories() {
        for good in ["/home/tiger/content", "/home/a", "/tmp/x/y"] {
            assert_eq!(validate_root(good), Ok(()), "{good}");
        }
        for bad in ["", "/home", "/tmp", "/etc/x", "/home/../etc", "/home/x/", "/home//x", "/home/x/."] {
            assert!(validate_root(bad).is_err(), "{bad}");
        }
        assert_eq!(validate_root("/"), Err(abi::errno::EACCES));
        assert_eq!(validate_root("/etc/x"), Err(abi::errno::EACCES));
        assert_eq!(validate_root("tmp/x"), Err(abi::errno::EINVAL));
    }

    #[test]
    fn read_policy_allows_the_root_and_the_info_allowlist_only() {
        let policy = Policy::restricted("/home/tiger/content", 4096);
        assert!(policy.permits_read("/home/tiger/content/page.html"));
        assert!(policy.permits_read("/sys/meminfo"));
        assert!(!policy.permits_read("/sys/kmsg"));
        assert!(!policy.permits_read("/home/tiger/secret"));
        assert!(!policy.permits_read("/etc/motd"));
        assert!(policy.permits_write("/home/tiger/content/x"));
        assert!(!policy.permits_write("/sys/meminfo"));
        assert!(!policy.permits_write("/tmp/x"));
        assert!(!policy.may_spawn);
    }

    #[test]
    fn default_quota_is_bounded() {
        assert_eq!(default_frame_limit(0), 1024);
        assert_eq!(default_frame_limit(1_000_000), 16_384);
        assert_eq!(default_frame_limit(32_768), 4_096);
    }
}
