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
use alloc::sync::Arc;
use core::sync::atomic::{AtomicU32, Ordering};

use tiger_protocol::abi;

/// Longest accepted root path. The ABI already caps a path at 255 bytes; a
/// directory below `/home` must fit with room for its name.
pub const MAX_ROOT_BYTES: usize = 200;

/// Read-only files a restricted process may still consult. The `/sys` entries
/// describe the machine, not any other process or user data. The random devices
/// are a kernel CSPRNG, not a shared stream: reading them yields unpredictable
/// bytes and no authority over another process. SpiderMonkey's runtime opens
/// `/dev/urandom` during startup and retries when it is absent, so denying this
/// read turns the content process into a startup spin instead of a sandbox win.
/// Writes remain denied by `permits_write`; this list is read-only.
const READ_ONLY_ALLOWLIST: [&str; 7] =
    ["/sys/meminfo", "/sys/random", "/sys/version", "/sys/uptime", "/sys/cpuinfo", "/dev/urandom", "/dev/random"];

/// Maximum live processes in one restricted process tree. A content process
/// may fork (and the child inherits the confinement), but a fork storm cannot
/// turn one small frame quota into an unbounded number of independent quotas.
/// The process limit is deliberately small: browser renderers need workers, not
/// an arbitrary process farm.
pub const DEFAULT_TREE_PROCESS_LIMIT: u32 = 4;

/// A process-tree reservation. The count belongs to the tree, not to a single
/// address space, so it survives a fork and is released exactly once when the
/// process that owns the reservation exits.
#[derive(Debug)]
pub struct TreeBudget {
    live: AtomicU32,
    limit: u32,
}

impl TreeBudget {
    pub fn new(limit: u32) -> Self {
        Self { live: AtomicU32::new(0), limit: limit.max(1) }
    }

    /// Reserves one live-process slot, or returns `None` when the tree is at
    /// its limit. The returned guard releases the slot on drop, which makes
    /// every early fork failure path safe without a second bookkeeping path.
    pub fn try_join(self: &Arc<Self>) -> Option<TreeSlot> {
        let mut current = self.live.load(Ordering::Relaxed);
        loop {
            if current >= self.limit {
                return None;
            }
            match self.live.compare_exchange_weak(current, current + 1, Ordering::AcqRel, Ordering::Relaxed) {
                Ok(_) => return Some(TreeSlot(Some(self.clone()))),
                Err(observed) => current = observed,
            }
        }
    }

    pub fn live(&self) -> u32 {
        self.live.load(Ordering::Relaxed)
    }

    pub fn limit(&self) -> u32 {
        self.limit
    }

    /// Releases a slot owned by a committed task. Kept public so the
    /// scheduler can release the leader's slot when its group ends.
    pub fn leave(&self) {
        let previous = self.live.fetch_sub(1, Ordering::AcqRel);
        debug_assert!(previous > 0, "sandbox tree process count underflow");
    }

    fn release(&self) {
        self.leave();
    }
}

/// A held slot in a [`TreeBudget`]. `commit` transfers ownership to the task
/// record; dropping without commit releases the slot.
pub struct TreeSlot(Option<Arc<TreeBudget>>);

impl TreeSlot {
    pub fn commit(mut self) -> Arc<TreeBudget> {
        self.0.take().expect("tree slot committed twice")
    }
}

impl Drop for TreeSlot {
    fn drop(&mut self) {
        if let Some(budget) = self.0.take() {
            budget.release();
        }
    }
}

impl core::fmt::Debug for TreeSlot {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        formatter.debug_struct("TreeSlot").field("held", &self.0.is_some()).finish()
    }
}

/// The policy attached to a restricted process leader.
#[derive(Clone, Debug)]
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
    /// Whether the process may create raw network sockets. Content processes
    /// default to false: a broker hands over an authorised socket descriptor
    /// instead, so a compromised renderer has no ambient network authority.
    pub may_use_network: bool,
    /// Whether the process may read or replace the system clipboard. This is
    /// process-external user data; a content process starts without it and a
    /// broker must mediate any deliberate user-authorized copy or paste.
    pub may_use_clipboard: bool,
    /// Live-process budget shared by every process in this tree.
    pub tree: Arc<TreeBudget>,
    /// Denials observed so far. The first few are logged with the path (a
    /// bounded audit trail), then logging stops so hostile file probing cannot
    /// flood the serial log forever.
    denials: Arc<AtomicU32>,
}

/// Number of path denials logged per process tree before the audit trail goes
/// quiet. The policy still refuses every later access.
const LOGGED_DENIALS: u32 = 8;

impl Policy {
    pub fn restricted(root: &str, frame_limit: u64) -> Self {
        Self {
            root: root.to_string(),
            frame_limit,
            thread_limit: 8,
            may_spawn: false,
            may_read_system_info: true,
            // A content process parses and runs untrusted input; it has no
            // reason to create a top-level surface. Windows are UI authority
            // (focus, input routing and a compositor slot), so the default is
            // no window and a broker must paint on its behalf.
            may_use_window: false,
            may_use_network: false,
            may_use_clipboard: false,
            tree: Arc::new(TreeBudget::new(DEFAULT_TREE_PROCESS_LIMIT)),
            denials: Arc::new(AtomicU32::new(0)),
        }
    }

    /// Records a refusal and returns true when it should be logged. Bounded so
    /// a page that probes thousands of paths cannot turn a refusal into a log
    /// flood; the access is denied either way.
    pub fn note_denial(&self) -> bool {
        self.denials.fetch_add(1, Ordering::Relaxed) < LOGGED_DENIALS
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
        self.contains(path) || self.may_read_system_info && READ_ONLY_ALLOWLIST.contains(&path)
    }

    pub fn permits_write(&self, path: &str) -> bool {
        self.contains(path)
    }

    /// Whether this policy grants ambient network authority. Every kernel path
    /// that can put bytes on the network without a broker-provided descriptor
    /// (raw socket creation and name resolution) must consult this, so the
    /// default-deny policy cannot be bypassed by a different entry point.
    pub fn permits_network(&self) -> bool {
        self.may_use_network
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
    fn random_device_is_read_only_but_not_an_escape() {
        let policy = Policy::restricted("/home/tiger/content", 1024);
        assert!(policy.permits_read("/dev/urandom"));
        assert!(!policy.permits_write("/dev/urandom"));
        assert!(!policy.permits_read("/dev/sda"));
        assert!(!policy.permits_read("/home/tiger/other"));
    }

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
        assert!(!policy.may_use_network);
        assert!(!policy.permits_network());
        assert!(!policy.may_use_clipboard);
        assert!(!policy.may_use_window);
        assert_eq!(policy.flags() & abi::sandbox_flag::MAY_USE_WINDOW, 0);
    }

    #[test]
    fn default_quota_is_bounded() {
        assert_eq!(default_frame_limit(0), 1024);
        assert_eq!(default_frame_limit(1_000_000), 16_384);
        assert_eq!(default_frame_limit(32_768), 4_096);
    }

    #[test]
    fn tree_budget_caps_live_processes_and_refunds_exited_slots() {
        let budget = Arc::new(TreeBudget::new(2));
        let first = budget.try_join().expect("first process");
        assert_eq!(budget.live(), 1);
        let second = budget.try_join().expect("second process");
        assert_eq!(budget.live(), 2);
        assert!(budget.try_join().is_none(), "a third process escaped the tree budget");
        drop(first);
        assert_eq!(budget.live(), 1);
        let replacement = budget.try_join().expect("a released slot must be reusable");
        assert_eq!(budget.live(), 2);
        drop(second);
        drop(replacement);
        assert_eq!(budget.live(), 0);
    }
}
