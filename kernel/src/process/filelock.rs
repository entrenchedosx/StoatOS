//! Advisory file locks (`FILE_LOCK`, ABI 1.14).
//!
//! Two lock families share one table, as in POSIX:
//!  - record locks (`fcntl(F_SETLK/F_GETLK)`): byte ranges, owned by the
//!    process;
//!  - `flock` locks: the whole file, owned by the open-file description, so a
//!    forked child that inherited the description shares the lock.
//!
//! Locks of one family never conflict with the other's, as on Linux.
//!
//! The kernel only ever tries: a conflict returns `EAGAIN` and the C library
//! implements the blocking forms by retrying with a short sleep. Nothing is
//! held on behalf of a dead owner: every call first discards locks whose
//! process has ended or whose acquiring description has been fully closed
//! (so closing the last descriptor of a description releases its locks, and a
//! crashed process cannot leave a stale lock behind).
//!
//! Files are identified by absolute path (the VFS has no inode identity yet,
//! docs/FIREFOX_REQUIREMENTS.md FS-004), so two hard-link names of one file
//! would not conflict; the VFS has no hard links.

use alloc::string::String;
use alloc::vec::Vec;
use stoat_fd::{DescId, Object};
use stoat_protocol::abi::errno::{EAGAIN, EBADF, EFAULT, EINVAL, ENOLCK};

use super::posix::lookup;
use super::{Scheduler, State};

const F_RDLCK: i32 = 0;
const F_WRLCK: i32 = 1;
const F_UNLCK: i32 = 2;
const KIND_RECORD: i32 = 0;
const KIND_FLOCK: i32 = 1;
const CMD_SET: u64 = 0;
const CMD_GET: u64 = 1;
const MAX_LOCKS: usize = 256;
/// `struct stoat_file_lock`: type i32, kind i32, start i64, len i64, pid i64, reserved i64.
const REQUEST_BYTES: usize = 40;

#[derive(Clone)]
struct Lock {
    path: String,
    kind: i32,
    pid: u64,
    desc: DescId,
    start: u64,
    /// Exclusive end; `u64::MAX` means "to the end of the file, however it grows".
    end: u64,
    write: bool,
}

#[derive(Default)]
pub struct Table {
    locks: Vec<Lock>,
}

impl Table {
    pub const fn new() -> Self {
        Self { locks: Vec::new() }
    }
}

fn overlaps(a: &Lock, start: u64, end: u64) -> bool {
    a.start < end && start < a.end
}

/// Same lock owner: a record lock belongs to a process, an flock to a description.
fn same_owner(l: &Lock, kind: i32, pid: u64, desc: DescId) -> bool {
    l.kind == kind && if kind == KIND_FLOCK { l.desc == desc } else { l.pid == pid }
}

pub fn call(s: &mut Scheduler, leader: usize, a: [u64; 4]) -> Result<i64, i64> {
    let (fd, command, pointer) = (a[0], a[1], a[2]);
    if command != CMD_SET && command != CMD_GET {
        return Err(EINVAL);
    }
    let space = s.tasks[leader].space.as_ref().ok_or(EFAULT)?;
    let mut raw = [0u8; REQUEST_BYTES];
    space.copy_in(pointer, &mut raw).map_err(|_| EFAULT)?;
    let kind = i32::from_le_bytes(raw[4..8].try_into().unwrap());
    let l_type = i32::from_le_bytes(raw[0..4].try_into().unwrap());
    let start = i64::from_le_bytes(raw[8..16].try_into().unwrap());
    let len = i64::from_le_bytes(raw[16..24].try_into().unwrap());
    if !(l_type == F_RDLCK || l_type == F_WRLCK || l_type == F_UNLCK) || !(kind == KIND_RECORD || kind == KIND_FLOCK) {
        return Err(EINVAL);
    }
    if start < 0 || len < 0 || (kind == KIND_FLOCK && (start != 0 || len != 0)) {
        return Err(EINVAL);
    }
    // `len == 0` locks from `start` to the end of the file.
    let (start, end) =
        if len == 0 { (start as u64, u64::MAX) } else { (start as u64, (start as u64).checked_add(len as u64).ok_or(EINVAL)?) };

    let pid = s.tasks[leader].pid;
    let (desc, description) = lookup(s, leader, fd)?;
    let path = match description.object {
        Object::File { path } => path,
        _ => return Err(EBADF),
    };
    // Drop locks nobody can still hold.
    let Scheduler { locks, files, tasks, .. } = s;
    locks.locks.retain(|l| {
        files.get(l.desc).is_some() && tasks.iter().any(|t| t.user && t.pid == l.pid && !matches!(t.state, State::Terminated(_)))
    });

    let want_write = l_type == F_WRLCK;
    let conflict = locks.locks.iter().find(|l| {
        l.path == path && l.kind == kind && !same_owner(l, kind, pid, desc) && overlaps(l, start, end) && (l.write || want_write)
    });

    if command == CMD_GET {
        let mut out = raw;
        match conflict.filter(|_| l_type != F_UNLCK) {
            Some(l) => {
                out[0..4].copy_from_slice(&(if l.write { F_WRLCK } else { F_RDLCK }).to_le_bytes());
                out[8..16].copy_from_slice(&(l.start as i64).to_le_bytes());
                let length = if l.end == u64::MAX { 0 } else { (l.end - l.start) as i64 };
                out[16..24].copy_from_slice(&length.to_le_bytes());
                out[24..32].copy_from_slice(&(l.pid as i64).to_le_bytes());
            }
            None => out[0..4].copy_from_slice(&F_UNLCK.to_le_bytes()),
        }
        s.tasks[leader].space.as_ref().ok_or(EFAULT)?.copy_out(pointer, &out).map_err(|_| EFAULT)?;
        return Ok(0);
    }

    if l_type != F_UNLCK && conflict.is_some() {
        return Err(EAGAIN);
    }
    // Remove this owner's coverage of [start, end), splitting locks that stick out.
    let mut kept: Vec<Lock> = Vec::with_capacity(locks.locks.len() + 2);
    for l in locks.locks.drain(..) {
        if l.path == path && same_owner(&l, kind, pid, desc) && overlaps(&l, start, end) {
            if l.start < start {
                kept.push(Lock { end: start, ..l.clone() });
            }
            if l.end > end {
                kept.push(Lock { start: end, ..l.clone() });
            }
        } else {
            kept.push(l);
        }
    }
    if l_type != F_UNLCK {
        kept.push(Lock { path, kind, pid, desc, start, end, write: want_write });
    }
    if kept.len() > MAX_LOCKS {
        return Err(ENOLCK);
    }
    locks.locks = kept;
    Ok(0)
}

/// Number of live locks, for the boot self-test report and tests.
#[allow(dead_code)]
pub fn count(s: &Scheduler) -> usize {
    s.locks.locks.len()
}
