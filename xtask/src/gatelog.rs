//! Strict verification of guest acceptance logs.
//!
//! The gate must prove that every expected check ran exactly once, not merely
//! that the guest printed a plausible total. A truncated, duplicated or
//! reordered log, a missing memory record, a post-DONE line or a non-zero app
//! exit is a failure even when the remaining lines all say PASS.

use std::collections::BTreeMap;

/// What a gate's serial log must contain.
pub struct Expectation<'a> {
    /// Marker shared by the suite, for example `XPCOM-CORE`.
    pub prefix: &'a str,
    /// Executable name the kernel reports in `process: exit ...`.
    pub app: &'a str,
    /// Every check name, in any order, exactly once.
    pub names: &'a [&'a str],
    /// Require an `XPCOM-CORE-MEM live=... arena=... arenas=...` record.
    pub require_mem: bool,
}

/// Parsed facts about one serial log.
#[derive(Default)]
pub struct Report {
    pub passed: usize,
    pub failures: usize,
    pub missing: Vec<String>,
    pub unexpected: Vec<String>,
    pub duplicates: Vec<String>,
    pub unknown: Vec<String>,
    pub done_totals: Option<(usize, usize)>,
    pub done_count: usize,
    pub mem_count: usize,
    pub post_done: usize,
    pub app_exit_count: usize,
    pub app_exit_ok: bool,
    pub kernel_fault: bool,
    pub expected: usize,
    pub require_mem: bool,
}

impl Report {
    pub fn accepted(&self) -> bool {
        self.done_count == 1
            && (!self.require_mem || self.mem_count == 1)
            && self.done_totals == Some((self.passed, self.failures))
            && self.passed == self.expected
            && self.failures == 0
            && self.missing.is_empty()
            && self.unexpected.is_empty()
            && self.duplicates.is_empty()
            && self.unknown.is_empty()
            && self.post_done == 0
            && self.app_exit_count == 1
            && self.app_exit_ok
            && !self.kernel_fault
    }
}

fn key_value(token: &str, key: &str) -> Option<usize> {
    token.strip_prefix(key)?.parse().ok()
}

fn app_exit_status(line: &str, app: &str) -> Option<i32> {
    // The kernel emits this record at INFO level after a timestamp. Requiring
    // the level and category together keeps an application's printf output
    // from impersonating the kernel's exit record.
    let rest = line.split_once("INFO  process: exit ")?.1;
    let tokens: Vec<&str> = rest.split_whitespace().collect();
    let at = tokens.iter().position(|token| *token == app)?;
    tokens.get(at + 1)?.strip_prefix("status=")?.parse().ok()
}

/// The kernel-reported exit status for `app`, if it has exited.
pub fn app_status(log: &str, app: &str) -> Option<i32> {
    log.lines().find_map(|line| app_exit_status(line, app))
}

/// Parse the complete log. This performs no I/O and is unit-tested below.
pub fn parse(log: &str, expectation: &Expectation<'_>) -> Report {
    let expected: BTreeMap<&str, ()> = expectation.names.iter().map(|name| (*name, ())).collect();
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    let mut report = Report {
        expected: expectation.names.len(),
        require_mem: expectation.require_mem,
        ..Report::default()
    };
    let mut done_line = None;

    for (index, line) in log.lines().enumerate() {
        if line.contains("KERNEL EXCEPTION") || line.contains("KERNEL PANIC") {
            report.kernel_fault = true;
        }
        if let Some(status) = app_exit_status(line, expectation.app) {
            report.app_exit_count += 1;
            report.app_exit_ok = status == 0;
        }
        let Some(at) = line.find(expectation.prefix) else { continue };
        let rest = &line[at + expectation.prefix.len()..];

        if let Some(name) = rest.strip_prefix("-PASS ") {
            let name = name.trim();
            if name.is_empty() || name.split_whitespace().count() != 1 {
                report.unexpected.push(name.to_string());
                continue;
            }
            *counts.entry(name.to_string()).or_default() += 1;
            report.passed += 1;
            if done_line.is_some() {
                report.post_done += 1;
            }
        } else if let Some(name) = rest.strip_prefix("-FAIL ") {
            let name = name.trim();
            if name.is_empty() || name.split_whitespace().count() != 1 {
                report.unexpected.push(name.to_string());
                continue;
            }
            *counts.entry(name.to_string()).or_default() += 1;
            report.failures += 1;
            if done_line.is_some() {
                report.post_done += 1;
            }
        } else if let Some(values) = rest.strip_prefix("-DONE ") {
            if done_line.is_some() {
                report.done_count += 1;
                continue;
            }
            done_line = Some(index);
            report.done_count += 1;
            let fields: Vec<&str> = values.split_whitespace().collect();
            if fields.len() == 2
                && let (Some(pass), Some(fail)) =
                    (key_value(fields[0], "pass="), key_value(fields[1], "fail="))
            {
                report.done_totals = Some((pass, fail));
            } else {
                report.unknown.push(line.trim().to_string());
            }
        } else if rest.starts_with("-MEM ") {
            if done_line.is_some() {
                report.post_done += 1;
            }
            report.mem_count += 1;
            let fields: Vec<&str> = rest.split_whitespace().collect();
            let valid = fields.len() == 4
                && fields[0] == "-MEM"
                && fields[1].starts_with("live=")
                && fields[2].starts_with("arena=")
                && fields[3].starts_with("arenas=")
                && key_value(fields[1], "live=").is_some()
                && key_value(fields[2], "arena=").is_some_and(|arena| arena > 0)
                && key_value(fields[3], "arenas=").is_some_and(|arenas| arenas > 0);
            if !valid {
                report.unknown.push(line.trim().to_string());
            }
        } else {
            // A human-readable banner can contain the prefix as prose. Only
            // marker-shaped output participates in the verdict.
            continue;
        }
    }

    for (name, count) in &counts {
        if !expected.contains_key(name.as_str()) {
            report.unexpected.push(name.clone());
        } else if *count > 1 {
            report.duplicates.push(name.clone());
        }
    }
    for name in expectation.names {
        if !counts.contains_key(*name) {
            report.missing.push((*name).to_string());
        }
    }
    if expectation.require_mem && report.mem_count != 1 {
        report.missing.push(format!("{}-MEM", expectation.prefix));
    }
    if !expectation.require_mem {
        report.mem_count = 0;
    }
    report
}

#[cfg(test)]
mod tests {
    use super::*;

    const NAMES: &[&str] = &["alpha", "beta"];

    fn expectation() -> Expectation<'static> {
        Expectation { prefix: "XPCOM-TEST", app: "suite", names: NAMES, require_mem: true }
    }

    fn complete() -> String {
        [
            "INFO  process: bpf".to_string(),
            "XPCOM-TEST-PASS alpha".to_string(),
            "XPCOM-TEST-PASS beta".to_string(),
            "XPCOM-TEST-MEM live=16 arena=64 arenas=1".to_string(),
            "XPCOM-TEST-DONE pass=2 fail=0".to_string(),
            "[    1.0] INFO  process: exit pid=7 suite status=0 preemptions=1 threads=1".to_string(),
        ]
        .join("\n")
    }

    #[test]
    fn accepts_a_complete_exact_log() {
        let report = parse(&complete(), &expectation());
        assert!(report.accepted(), "{:?}", report.missing);
        assert_eq!(report.done_totals, Some((2, 0)));
    }

    #[test]
    fn rejects_missing_and_skipped_checks() {
        let log = complete().replace("XPCOM-TEST-PASS beta\n", "");
        let report = parse(&log, &expectation());
        assert!(!report.accepted());
        assert_eq!(report.missing, vec!["beta"]);
    }

    #[test]
    fn rejects_duplicates_and_unknown_lines() {
        let log = complete().replace("XPCOM-TEST-PASS beta", "XPCOM-TEST-PASS alpha\nXPCOM-TEST-PASS beta");
        let report = parse(&log, &expectation());
        assert!(!report.accepted());
        assert_eq!(report.duplicates, vec!["alpha"]);
    }

    #[test]
    fn rejects_missing_memory_and_nonzero_exit() {
        let log = complete().replace("XPCOM-TEST-MEM live=16 arena=64 arenas=1\n", "");
        assert!(!parse(&log, &expectation()).accepted());
        let log = complete().replace("status=0", "status=1");
        let report = parse(&log, &expectation());
        assert!(!report.accepted());
        assert!(!report.app_exit_ok);
    }

    #[test]
    fn rejects_duplicate_done_and_malformed_markers() {
        let duplicate = format!("{}\nXPCOM-TEST-DONE pass=2 fail=0", complete());
        let report = parse(&duplicate, &expectation());
        assert!(!report.accepted());
        assert_eq!(report.done_count, 2);

        let malformed_done = complete().replace("XPCOM-TEST-DONE pass=2 fail=0", "XPCOM-TEST-DONE pass=2");
        let report = parse(&malformed_done, &expectation());
        assert!(!report.accepted());
        assert_eq!(report.done_totals, None);

        let malformed_mem = complete().replace("XPCOM-TEST-MEM live=16 arena=64 arenas=1", "XPCOM-TEST-MEM live=16 arena=0 arenas=1");
        let report = parse(&malformed_mem, &expectation());
        assert!(!report.accepted());
        assert!(!report.unknown.is_empty());
    }

    #[test]
    fn rejects_multiple_app_exit_records() {
        let log = format!("{}\n[ 2.0] INFO  process: exit pid=8 suite status=0", complete());
        let report = parse(&log, &expectation());
        assert!(!report.accepted());
        assert_eq!(report.app_exit_count, 2);
    }

    #[test]
    fn ignores_prose_that_contains_the_prefix() {
        let log = complete().replace(
            "XPCOM-TEST-PASS alpha",
            "suite: Mozilla XPCOM-TEST string layer\nXPCOM-TEST-PASS alpha",
        );
        assert!(parse(&log, &expectation()).accepted());
    }

    #[test]
    fn rejects_post_done_output_and_faults() {
        let log = format!("{}\nXPCOM-TEST-PASS gamma\nKERNEL PANIC", complete());
        let report = parse(&log, &expectation());
        assert!(!report.accepted());
        assert_eq!(report.post_done, 1);
        assert!(report.kernel_fault);
    }

    #[test]
    fn only_a_kernel_process_exit_counts_as_the_app_exit() {
        assert_eq!(app_status("suite xpcom-test status=0\n", "xpcom-test"), None);
        assert_eq!(app_status("INFO process: exit pid=7 xpcom-test status=0\n", "xpcom-test"), None);
        assert_eq!(
            app_status("[ 1.0] INFO  process: exit pid=7 xpcom-test status=0\n", "xpcom-test"),
            Some(0)
        );
        assert_eq!(
            app_status("[ 1.0] INFO  process: exit pid=7 xpcom-test status=7\n", "xpcom-test"),
            Some(7)
        );
        assert_eq!(
            app_status("[ 1.0] INFO  process: exit pid=7 xpcom-test status=oops\n", "xpcom-test"),
            None
        );
    }
}
