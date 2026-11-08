//! Data shared by the Terminal and the process service for running external
//! programs: what to run, what came back, and how an exit status reads.

use alloc::string::String;
use alloc::vec::Vec;

/// Longest output kept from a run. Anything beyond is read and dropped so the
/// program is never stalled by a full pipe.
pub const MAX_OUTPUT: usize = 64 * 1024;
/// How long the Terminal waits for a program before it ends it.
pub const DEFAULT_TIMEOUT_MS: u64 = 10_000;

/// One program of a pipeline.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stage {
    /// Absolute path of the executable.
    pub path: String,
    /// `argv`, including `argv[0]`.
    pub args: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ExecResult {
    /// Exit status of every stage, in order.
    pub statuses: Vec<i64>,
    /// Standard output of the last stage.
    pub output: Vec<u8>,
    /// Output beyond [`MAX_OUTPUT`] was discarded.
    pub truncated: bool,
    /// The deadline passed and the stages were ended.
    pub timed_out: bool,
}

impl ExecResult {
    /// The status of the last stage, like a shell's `$?`.
    pub fn status(&self) -> i64 {
        self.statuses.last().copied().unwrap_or(-1)
    }
}

/// Explains an exit status. The kernel reports a faulting process as 128 plus
/// the CPU exception vector and a killed one as 137.
pub fn describe_status(status: i64) -> String {
    let fault = match status {
        128 => Some("divide error"),
        131 => Some("breakpoint"),
        134 => Some("invalid instruction or abort"),
        141 => Some("protection fault"),
        142 => Some("page fault"),
        _ => None,
    };
    match (status, fault) {
        (137, _) => String::from("exit status 137 (ended by the system)"),
        (_, Some(why)) => alloc::format!("exit status {status} (crashed: {why})"),
        _ => alloc::format!("exit status {status}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn statuses_are_explained() {
        assert_eq!(describe_status(0), "exit status 0");
        assert_eq!(describe_status(42), "exit status 42");
        assert_eq!(describe_status(142), "exit status 142 (crashed: page fault)");
        assert_eq!(describe_status(137), "exit status 137 (ended by the system)");
        assert!(describe_status(141).contains("protection"));
    }

    #[test]
    fn the_result_status_is_the_last_stage() {
        let mut r = ExecResult::default();
        assert_eq!(r.status(), -1);
        r.statuses = alloc::vec![3, 0];
        assert_eq!(r.status(), 0);
    }
}
