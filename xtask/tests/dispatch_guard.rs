//! Structural guard for descriptorless network and system-information calls.
//!
//! The in-guest suite proves today's syscalls; this test protects the shape of
//! the dispatch table so a future arm cannot quietly reach the network or
//! compose restricted configuration without either a descriptor or the shared
//! authority predicate. It reads the real source, so it cannot drift from the
//! compiled code the way a hand-maintained list would.

const SOCKETS: &str = include_str!("../../kernel/src/process/sockets.rs");
const PROCESS: &str = include_str!("../../kernel/src/process.rs");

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

/// Every `sys::NAME =>` arm of `sockets::call`, with its body text.
fn socket_arms() -> Vec<(String, String)> {
    let mut arms = Vec::new();
    let mut current: Option<(String, String)> = None;
    let mut inside = false;
    for line in SOCKETS.lines() {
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
    let arms = socket_arms();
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

#[test]
fn process_info_arm_scopes_the_table_to_the_caller() {
    let body = numeric_arm(PROCESS, "27").expect("syscall 27 (process information) was not found");
    assert!(
        body.contains("sandbox.is_some()") || body.contains("policy"),
        "the PROCESS_INFO arm no longer filters the process table for restricted callers"
    );
}
