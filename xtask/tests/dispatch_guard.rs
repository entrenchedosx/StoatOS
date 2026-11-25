//! Structural guard for descriptorless network and system-information calls.
//!
//! The in-guest suite proves today's syscalls; this test protects the shape of
//! the dispatch table so a future arm cannot quietly reach the network or
//! compose restricted configuration without either a descriptor or the shared
//! authority predicate. It reads the real source, so it cannot drift from the
//! compiled code the way a hand-maintained list would.

const SOCKETS: &str = include_str!("../../kernel/src/process/sockets.rs");
const PROCESS: &str = include_str!("../../kernel/src/process.rs");
const POSIX: &str = include_str!("../../kernel/src/process/posix.rs");

/// Arms that legitimately act without `socket_id()` in their own body.
///
/// * `SOCKETPAIR` creates only an `AF_UNIX` pair and never touches the network.
/// * `SENDMSG`, `RECVMSG` and `POLL` resolve every descriptor inside their
///   helper (`sendmsg`/`recvmsg`/`poll` call `socket_id()`); the arm itself only
///   forwards arguments.
const WITHOUT_FD_OK: &[(&str, &str)] = &[
    ("SOCKETPAIR", "AF_UNIX pair only; no network device is reachable"),
    ("SENDMSG", "sendmsg() resolves the descriptor with socket_id()"),
    ("RECVMSG", "recvmsg() resolves the descriptor with socket_id()"),
    ("POLL", "poll() resolves every descriptor with socket_id()"),
];

/// Every `sys::NAME =>` arm of a `call()` dispatch, with its body text.
fn sys_arms(source: &'static str) -> Vec<(String, String)> {
    let mut arms = Vec::new();
    let mut current: Option<(String, String)> = None;
    let mut inside = false;
    for line in source.lines() {
        if !inside {
            if line.starts_with("pub(super) fn call(") {
                inside = true;
            }
            continue;
        }
        let trimmed = line.trim();
        if trimmed == "}" && !line.starts_with("        ") {
            break;
        }
        if let Some(rest) = trimmed.strip_prefix("sys::")
            && let Some((name, _)) = rest.split_once(" =>")
        {
            if let Some(done) = current.take() {
                arms.push(done);
            }
            current = Some((name.to_string(), String::new()));
            continue;
        }
        // Nested matches inside an arm (SETSOCKOPT) have their own `_ =>`; only
        // the top-level catch-all at the arm indentation ends the table.
        if trimmed.starts_with("_ =>") && line.len() - trimmed.len() == 8 {
            break;
        }
        if let Some((_, body)) = current.as_mut() {
            body.push_str(line);
            body.push('\n');
        }
    }
    if let Some(done) = current {
        arms.push(done);
    }
    arms
}

#[test]
fn every_socket_arm_requires_a_descriptor_or_network_authority() {
    let arms = sys_arms(SOCKETS);
    let names: Vec<&str> = arms.iter().map(|(name, _)| name.as_str()).collect();
    assert!(arms.len() >= 16, "parsed only {} socket arms ({names:?}); the extractor is stale", arms.len());
    for required in ["SOCKET", "RESOLVE", "NET_INFO", "SENDTO", "CONNECT"] {
        assert!(arms.iter().any(|(name, _)| name == required), "arm {required} was not found");
    }

    let mut unguarded = Vec::new();
    for (name, body) in &arms {
        if body.contains("socket_id(") || body.contains("network_permitted(") {
            continue;
        }
        if WITHOUT_FD_OK.iter().any(|(allowed, _)| allowed == name) {
            continue;
        }
        unguarded.push(name.clone());
    }
    assert!(
        unguarded.is_empty(),
        "socket dispatch arms reach the network or compose network configuration without a descriptor or \
         network_permitted(): {unguarded:?}. Add the descriptor lookup, the shared predicate, or a justified entry in \
         WITHOUT_FD_OK."
    );
}

/// One numeric `N => { ... }` arm of the main syscall match, with its body.
fn numeric_arm(source: &str, number: &str) -> Option<String> {
    let mut body = String::new();
    let mut inside = false;
    for line in source.lines() {
        let indent = line.len() - line.trim_start().len();
        let trimmed = line.trim_start();
        if !inside {
            if indent == 12 && trimmed.starts_with(&format!("{number} =>")) {
                inside = true;
                body.push_str(line);
                body.push('\n');
            }
            continue;
        }
        let is_next_arm = indent == 12
            && trimmed.split_once(" =>").is_some_and(|(head, _)| !head.is_empty() && head.bytes().all(|byte| byte.is_ascii_digit()));
        if is_next_arm || (indent <= 8 && trimmed.starts_with('}')) {
            break;
        }
        body.push_str(line);
        body.push('\n');
    }
    (!body.is_empty()).then_some(body)
}

#[test]
fn sysinfo_arm_scopes_the_display_report_to_trusted_callers() {
    let body = numeric_arm(PROCESS, "33").expect("syscall 33 (system information) was not found");
    assert!(body.contains("display_text"), "the SYSINFO arm no longer reports display information");
    assert!(
        body.contains("current_sandbox"),
        "the SYSINFO arm composes the framebuffer report without consulting the sandbox policy; restricted \
         processes may read only the /sys allowlist"
    );
}

/// Body of a top-level `fn name(` item, for handlers the dispatch calls.
fn function_body(source: &str, marker: &str) -> Option<String> {
    let mut body = String::new();
    let mut inside = false;
    for line in source.lines() {
        if !inside {
            if line.starts_with(marker) {
                inside = true;
                body.push_str(line);
                body.push('\n');
            }
            continue;
        }
        body.push_str(line);
        body.push('\n');
        if line == "}" {
            break;
        }
    }
    (!body.is_empty()).then_some(body)
}

#[test]
fn filesystem_report_arms_honor_the_path_and_sandbox_policy() {
    // Directory listing and STAT take a path, so the read policy must apply;
    // STAT may report capacity only when the caller is not restricted.
    let listing = numeric_arm(PROCESS, "24").expect("syscall 24 (read directory) was not found");
    assert!(listing.contains("user_path"), "READ_DIR composes a listing without the path policy");
    let stat = numeric_arm(PROCESS, "25").expect("syscall 25 (stat) was not found");
    assert!(stat.contains("user_path"), "STAT composes file metadata without the path policy");
    assert!(
        stat.contains("current_sandbox") && stat.contains("file_info"),
        "STAT composes filesystem capacity without the sandbox scoping used by file_info()"
    );
    let mkdir = numeric_arm(PROCESS, "26").expect("syscall 26 (create directory) was not found");
    assert!(mkdir.contains("user_mutable_path"), "CREATE_DIR does not apply the write policy");

    // OPEN and CHDIR are path-taking operations; FSTAT must scope capacity.
    let open = function_body(POSIX, "fn open(").expect("open() was not found");
    assert!(open.contains("user_path"), "open() does not apply the path policy");
    let arms = sys_arms(POSIX);
    let chdir = arms.iter().find(|(name, _)| name == "CHDIR").map(|(_, body)| body).expect("CHDIR arm was not found");
    assert!(chdir.contains("user_path"), "CHDIR does not apply the read policy to its target");
    let fstat = function_body(POSIX, "fn fstat(").expect("fstat() was not found");
    assert!(
        fstat.contains("sandbox.is_none()") && fstat.contains("file_info(meta, space, report_capacity)"),
        "FSTAT composes filesystem capacity without sandbox scoping"
    );
}

#[test]
fn path_arms_apply_the_policy_before_touching_filesystem_state() {
    // Every dispatch arm that turns a caller-supplied name into a VFS call must
    // go through the shared resolver, which applies the sandbox predicate on the
    // normalised path before any metadata or directory read.
    for arm in ["6", "7", "8", "24", "25", "26", "36", "37"] {
        let body = numeric_arm(PROCESS, arm).unwrap_or_else(|| panic!("syscall {arm} was not found"));
        assert!(
            body.contains("user_path") || body.contains("user_mutable_path"),
            "arm {arm} resolves a caller-supplied path without the shared policy resolver"
        );
    }

    let user_path = function_body(PROCESS, "fn user_path(").expect("user_path() was not found");
    assert!(
        user_path.contains("current_sandbox") && user_path.contains("permits_read"),
        "user_path() no longer applies the sandbox read policy before returning a path"
    );
    let mutable = function_body(PROCESS, "fn user_mutable_path(").expect("user_mutable_path() was not found");
    assert!(mutable.contains("permits_write"), "user_mutable_path() no longer applies the write policy");

    // Ordering matters: a denied path must be rejected before its attributes are
    // read, so an existing denied path and a nonexistent one look identical.
    let stat = numeric_arm(PROCESS, "25").expect("syscall 25 (stat) was not found");
    let policy_at = stat.find("user_path").expect("STAT has no path resolver");
    let metadata_at = stat.find("metadata").expect("STAT no longer reads metadata");
    assert!(policy_at < metadata_at, "STAT reads filesystem metadata before applying the path policy");
    let listing = numeric_arm(PROCESS, "24").expect("syscall 24 (read directory) was not found");
    let policy_at = listing.find("user_path").expect("READ_DIR has no path resolver");
    let read_dir_at = listing.find("read_dir").expect("READ_DIR no longer lists a directory");
    assert!(policy_at < read_dir_at, "READ_DIR lists a directory before applying the path policy");
}

#[test]
fn descriptor_and_open_arms_gate_before_filesystem_state() {
    // The path-addressed batch call (34/35) must resolve and police the name
    // before it queues any filesystem work.
    let batch = PROCESS.split("34 | 35 =>").nth(1).expect("the read_at/write_at arm was not found");
    let policy = batch.find("user_path").expect("read_at/write_at has no path resolver");
    let work = batch.find("defer_fs").expect("read_at/write_at no longer queues work");
    assert!(policy < work, "read_at/write_at queues filesystem work before applying the path policy");

    // OPEN must police the path before it can produce a descriptor, and CHDIR
    // before it can return a directory.
    let open = function_body(POSIX, "fn open(").expect("open() was not found");
    let policy = open.find("user_path").expect("open() has no path resolver");
    let queue = open.find("defer_fs").expect("open() no longer opens anything");
    assert!(policy < queue, "open() opens a path before applying the policy");
    if let Some(metadata) = open.find("metadata") {
        assert!(policy < metadata, "open() reads filesystem metadata before applying the path policy");
    }
    let chdir = POSIX.split("sys::CHDIR =>").nth(1).expect("the CHDIR arm was not found");
    let policy = chdir.find("user_path").expect("CHDIR has no path resolver");
    let meta = chdir.find("metadata").expect("CHDIR no longer reads metadata");
    assert!(policy < meta, "CHDIR reads metadata before applying the path policy");

    // Every descriptor-consuming arm must resolve the number through lookup(),
    // which is the single place a stale or out-of-table descriptor is refused.
    for name in ["fn fstat(", "fn readdir(", "fn read(", "fn write(", "fn lseek("] {
        let body = function_body(POSIX, name).unwrap_or_else(|| panic!("{name} was not found"));
        assert!(body.contains("lookup("), "{name} consumes a descriptor without lookup()");
    }
    let fstat = function_body(POSIX, "fn fstat(").expect("fstat() was not found");
    assert!(fstat.find("lookup(").unwrap() < fstat.find("metadata").unwrap(), "fstat() reads metadata before resolving the descriptor");
}

#[test]
fn received_descriptors_are_checked_against_the_receivers_policy() {
    // A received SCM_RIGHTS descriptor enters the receiver's table in
    // `recvmsg`; it must be checked against the receiver's current sandbox
    // policy before `bind` can install it.
    let recvmsg = function_body(SOCKETS, "fn recvmsg(").expect("recvmsg() was not found");
    let install = recvmsg.find("tiger_fd::bind(").expect("recvmsg() no longer installs descriptors");
    let policy =
        recvmsg.find("current_sandbox").expect("recvmsg() installs received descriptors without consulting the receiver's sandbox policy");
    assert!(policy < install, "recvmsg() installs a received descriptor before applying the receiver's policy");
    assert!(recvmsg.contains("permits_read"), "recvmsg() does not apply the path policy to a received file descriptor");
    // A denied descriptor must take the same path as an over-capacity one, so
    // the receiver cannot tell "denied" from "too many".
    assert!(recvmsg.contains("lost = true"), "a denied received descriptor is not reported through the shared truncation path");
}

#[test]
fn process_info_arm_scopes_the_table_to_the_caller() {
    let body = numeric_arm(PROCESS, "27").expect("syscall 27 (process information) was not found");
    assert!(
        body.contains("sandbox.is_some()") || body.contains("policy"),
        "the PROCESS_INFO arm no longer filters the process table for restricted callers"
    );
}
