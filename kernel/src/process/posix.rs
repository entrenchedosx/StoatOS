//! ABI 1.1: file descriptors, pipes, argument-carrying spawn, working
//! directories and clocks (system calls 57-71).
//!
//! These calls are layered on mechanisms that already existed: path
//! validation and the `/home` + `/tmp` write policy (`user_path`), the
//! filesystem worker thread (a file operation sleeps its caller exactly like
//! READ_AT does), the process table and WAIT. Nothing here introduces a second
//! filesystem interface: a descriptor is a path plus a position, and every
//! read, write and listing goes through the same VFS calls.
//!
//! Operations that cannot finish (an empty pipe, a description with a transfer
//! in flight) mark the task and *restart* the trap: the user's `int 0x80` runs
//! again from the top when the task is woken, with its arguments intact, so
//! every wake-up re-examines the current state instead of trusting a result
//! computed earlier.

use super::{FsOutcome, MAX_IO, Scheduler, SpawnOptions, State, encode_dir_record, fs_error, user_bytes, user_output, user_path};
use alloc::{boxed::Box, string::String, string::ToString, vec::Vec};
use stoat_fd::{DescId, Description, Object, PipeIo};
use stoat_protocol::abi::{
    self, AbiInfo, SPAWN_SPEC_BYTES, SpawnSpec,
    errno::{E2BIG, EACCES, EAGAIN, EBADF, EEXIST, EFAULT, EINVAL, EISDIR, EMFILE, ENOMEM, ENOSYS, ENOTDIR, EPIPE, EROFS, ESPIPE},
    open::{O_ACCMODE, O_APPEND, O_CLOEXEC, O_CREAT, O_DIRECTORY, O_EXCL, O_NONBLOCK, O_RDONLY, O_TRUNC},
    seek, syscall as sys,
};
use stoat_vfs::{NodeKind, Vfs, VfsError};

/// A write to the console this small is logged inside the trap. Larger ones
/// are handed to the worker thread, which runs with interrupts enabled, so a
/// slow serial port cannot hold interrupts off for the length of a big write.
pub(super) const INLINE_CONSOLE_BYTES: usize = 192;
/// Executables larger than this are refused before they are read into memory.
const DIR_RECORD: usize = 272;

#[derive(Default)]
pub(super) struct Flow {
    /// Run the trap again when the task next runs; its state is already set.
    pub restart: bool,
}

/// Maps the scheduler's spawn failure text to the number SPAWNV reports.
pub(super) fn spawn_error_code(message: &str) -> i64 {
    if message.contains("ELF") {
        -8 // ENOEXEC
    } else if message.contains("arguments") {
        E2BIG
    } else if message.contains("descriptor") || message.contains("open files") {
        EBADF
    } else {
        ENOMEM
    }
}

pub(super) fn call(s: &mut Scheduler, i: usize, leader: usize, number: u64, a: [u64; 4], flow: &mut Flow) -> Result<i64, i64> {
    match number {
        sys::ABI_INFO => {
            if a[1] != abi::ABI_INFO_BYTES as u64 {
                return Err(EINVAL);
            }
            user_output(s, a[0], a[1], &AbiInfo::current().to_bytes()).map(|_| 0)
        }
        sys::OPEN => open(s, i, leader, a),
        sys::CLOSE => {
            let (files, table) = parts(s, leader)?;
            let changed = stoat_fd::close(files, table, a[0])?;
            if changed {
                s.wake_io();
            }
            s.release_sockets();
            Ok(0)
        }
        sys::READ => read(s, i, leader, flow, a),
        sys::WRITE => write(s, i, leader, flow, a),
        sys::LSEEK => lseek(s, i, leader, flow, a),
        sys::FSTAT => fstat(s, i, leader, a),
        sys::DUP => {
            let (files, table) = parts(s, leader)?;
            stoat_fd::dup(files, table, a[0], 0).map(|fd| fd as i64)
        }
        sys::DUP2 => {
            let (files, table) = parts(s, leader)?;
            let (fd, changed) = stoat_fd::dup2(files, table, a[0], a[1])?;
            if changed {
                s.wake_io();
            }
            s.release_sockets();
            Ok(fd as i64)
        }
        sys::READDIR => readdir(s, i, leader, flow, a),
        sys::SPAWNV => spawnv(s, i, leader, a),
        sys::CHDIR => {
            let path = user_path(s, a[0], a[1])?;
            s.defer_fs(
                i,
                Box::new(move || match crate::fs::with(|vfs| vfs.metadata(&path)) {
                    Ok(meta) if meta.kind == NodeKind::Directory => FsOutcome::Chdir(path),
                    Ok(_) => FsOutcome::Done(Err(ENOTDIR)),
                    Err(error) => FsOutcome::Done(Err(fs_error(error))),
                }),
            )
        }
        sys::GETCWD => {
            let mut text = s.tasks[leader].cwd.clone().into_bytes();
            text.push(0);
            if (text.len() as u64) > a[1] {
                return Err(-34); // ERANGE
            }
            user_output(s, a[0], a[1], &text).map(|_| text.len() as i64)
        }
        sys::PIPE => pipe(s, leader, a),
        sys::CLOCK_GETTIME => clock_gettime(s, a),
        sys::FCNTL => fcntl(s, leader, a),
        sys::EXECVE => execve(s, i, leader, a),
        _ => Err(ENOSYS),
    }
}

/// `EXECVE(spec)`: replaces the caller's image. The request is the same
/// [`SpawnSpec`] block SPAWNV uses, so one libc helper builds both; the
/// descriptor map is refused rather than ignored, because exec keeps the
/// existing table and silently dropping a map would misrepresent it.
fn execve(s: &mut Scheduler, i: usize, leader: usize, a: [u64; 4]) -> Result<i64, i64> {
    // Replacing the image would also replace the code the sandbox policy is
    // protecting and, with the descriptor table, could outlive the policy's
    // assumptions. A content process keeps the image it was started with.
    if s.tasks[leader].sandbox.is_some() {
        return Err(-1);
    }
    // The same parser SPAWNV uses, so the wire block has exactly one
    // interpretation. A descriptor map is refused (exec keeps the table), and
    // an empty argv is accepted: POSIX and Linux both allow `argv == NULL`,
    // and the initial-stack builder already lays out argc = 0 correctly.
    let request = parse_spawn_request(s, leader, a[0], a[1], false, true)?;
    let SpawnRequest { path, name, argv, env, cwd, .. } = request;
    s.defer_fs(
        i,
        Box::new(move || match super::resolve_program(&path, &argv) {
            Ok(program) => FsOutcome::Exec {
                name,
                image: program.image,
                interp: program.interp,
                argv: program.argv.unwrap_or(argv),
                env,
                cwd: Some(cwd),
            },
            Err(code) => FsOutcome::Done(Err(code)),
        }),
    )
}

/// `MSYNC(addr, len, flags)`: write dirty page-cache pages covering a shared
/// regular-file mapping back through the VFS. Unknown mapping kinds, gaps and
/// unaligned ranges are refused rather than silently syncing unrelated data.
pub(super) fn msync_call(s: &mut Scheduler, i: usize, leader: usize, a: [u64; 4]) -> Result<i64, i64> {
    const MS_ASYNC: u64 = 1;
    const MS_INVALIDATE: u64 = 2;
    const MS_SYNC: u64 = 4;
    let (addr, length, flags) = (a[0], a[1], a[2]);
    if length == 0 || !addr.is_multiple_of(4096) || !length.is_multiple_of(4096) || flags & !(MS_ASYNC | MS_INVALIDATE | MS_SYNC) != 0 {
        return Err(EINVAL);
    }
    let pages = length / 4096;
    let ranges = s.tasks[leader].space.as_ref().ok_or(EINVAL)?.shared_file_ranges(addr, pages).map_err(|_| EINVAL)?;
    s.defer_fs(
        i,
        Box::new(move || {
            let result = (|| {
                for (cache, first, count) in ranges {
                    crate::fs::flush_cache(cache, first, count).map_err(fs_error)?;
                }
                crate::fs::with(|vfs| vfs.sync()).map_err(fs_error)
            })();
            FsOutcome::Done(result.map(|()| 0))
        }),
    )
}

/// `FSYNC(fd)`: write every dirty page of this regular file through the VFS,
/// then flush the filesystem. A descriptor that does not name a regular file
/// reports `EINVAL` rather than syncing unrelated data.
pub(super) fn fsync_call(s: &mut Scheduler, i: usize, leader: usize, a: [u64; 4]) -> Result<i64, i64> {
    let (_, description) = lookup(s, leader, a[0])?;
    let Object::File { path } = description.object else { return Err(EINVAL) };
    s.defer_fs(i, Box::new(move || FsOutcome::Done(crate::fs::fsync_path(&path).map(|()| 0).map_err(fs_error))))
}

fn parts(s: &mut Scheduler, leader: usize) -> Result<(&mut stoat_fd::OpenFiles, &mut stoat_fd::FdTable), i64> {
    let Scheduler { files, tasks, .. } = s;
    let table = tasks[leader].fds.as_deref_mut().ok_or(EBADF)?;
    Ok((files, table))
}

pub(super) fn lookup(s: &Scheduler, leader: usize, fd: u64) -> Result<(DescId, Description), i64> {
    let entry = s.tasks[leader].fds.as_deref().ok_or(EBADF)?.get(fd)?;
    let description = s.files.get(entry.desc).ok_or(EBADF)?.clone();
    Ok((entry.desc, description))
}

/// Sleeps the task until a pipe or input queue changes, then reruns the call.
fn block(s: &mut Scheduler, i: usize, flow: &mut Flow) -> Result<i64, i64> {
    s.tasks[i].state = State::IoWait;
    flow.restart = true;
    Ok(0)
}

/// Lets other tasks run (the worker is finishing a transfer), then reruns the call.
fn retry(flow: &mut Flow) -> Result<i64, i64> {
    flow.restart = true;
    Ok(0)
}

fn zeroed(len: usize) -> Option<Vec<u8>> {
    let mut bytes = Vec::new();
    bytes.try_reserve_exact(len).ok()?;
    bytes.resize(len, 0);
    Some(bytes)
}

fn writable_range(s: &Scheduler, leader: usize, addr: u64, len: usize) -> Result<(), i64> {
    if s.tasks[leader].space.as_ref().ok_or(EFAULT)?.validate(addr, len, true) { Ok(()) } else { Err(EFAULT) }
}

fn open_object(vfs: &mut Vfs, path: &str, flags: u32) -> Result<Object, i64> {
    let wants_write = flags & O_ACCMODE != O_RDONLY || flags & O_TRUNC != 0;
    // Character devices do not live in the RAM filesystem. They are the two
    // devices portable software probes during startup; both are honest kernel
    // objects rather than files with simulated contents.
    if path == "/dev/urandom" || path == "/dev/random" {
        return if wants_write { Err(EACCES) } else { Ok(Object::Random) };
    }
    if path == "/dev/null" {
        return Ok(Object::Null);
    }
    match vfs.metadata(path) {
        Ok(meta) => {
            if flags & O_CREAT != 0 && flags & O_EXCL != 0 {
                return Err(EEXIST);
            }
            if meta.kind == NodeKind::Directory {
                return if wants_write { Err(EISDIR) } else { Ok(Object::Dir { path: path.to_string() }) };
            }
            if flags & O_DIRECTORY != 0 {
                return Err(ENOTDIR);
            }
            if wants_write && meta.read_only {
                return Err(EROFS);
            }
            if flags & O_TRUNC != 0 {
                // This runs in the filesystem worker, so it cannot call
                // fs::truncate (which re-locks the VFS). Claim the cache first:
                // the earlier check in open() is only advisory and another
                // process can map the file while this job waits for the lock.
                let cache = crate::memory::page_cache::id_for_path(path);
                if let Some(cache) = cache {
                    if !crate::memory::page_cache::begin_exclusive(cache) {
                        return Err(-16); // EBUSY: a mapping appeared after the check
                    }
                    let result = vfs.truncate(path, 0);
                    if result.is_ok() {
                        let truncated = crate::memory::page_cache::truncate(cache, 0);
                        debug_assert!(truncated, "claimed file still mapped");
                    }
                    crate::memory::page_cache::end_exclusive(cache);
                    result.map_err(fs_error)?;
                } else {
                    vfs.truncate(path, 0).map_err(fs_error)?;
                }
            }
            Ok(Object::File { path: path.to_string() })
        }
        Err(VfsError::NotFound) if flags & O_CREAT != 0 && flags & O_DIRECTORY == 0 => {
            vfs.write_file(path, &[]).map_err(fs_error)?;
            Ok(Object::File { path: path.to_string() })
        }
        Err(error) => Err(fs_error(error)),
    }
}

fn open(s: &mut Scheduler, i: usize, leader: usize, a: [u64; 4]) -> Result<i64, i64> {
    let flags = stoat_fd::check_open_flags(a[2])?;
    let path = user_path(s, a[0], a[1])?;
    if flags & O_TRUNC != 0
        && let Some(cache) = crate::memory::page_cache::id_for_path(&path)
        && crate::memory::page_cache::mapped(cache)
    {
        return Err(-16); // EBUSY: the truncation would free live mapped pages
    }
    // Anything that could change a file is held to the write policy at open
    // time: afterwards the descriptor's access mode is the only check needed.
    // `user_path` applied the read policy; a write also needs the (narrower)
    // write policy, so a read-only allowlist entry cannot become writable
    // through an open flag.
    let wants_write = flags & O_ACCMODE != O_RDONLY || flags & (O_CREAT | O_TRUNC) != 0;
    if wants_write {
        if let Some(policy) = super::current_sandbox(s)
            && !policy.permits_write(&path)
        {
            return Err(EACCES);
        }
        if !stoat_vfs::path::user_may_modify(&path) {
            return Err(EACCES);
        }
    }
    if s.tasks[leader].fds.as_deref().ok_or(EBADF)?.lowest_free(0).is_none() {
        return Err(EMFILE);
    }
    let cloexec = flags & O_CLOEXEC != 0;
    let kept = flags & (O_ACCMODE | O_APPEND | O_NONBLOCK);
    s.defer_fs(
        i,
        Box::new(move || match crate::fs::with(|vfs| open_object(vfs, &path, flags)) {
            Ok(object) => FsOutcome::Open { object, flags: kept, cloexec },
            Err(code) => FsOutcome::Done(Err(code)),
        }),
    )
}

fn read(s: &mut Scheduler, i: usize, leader: usize, flow: &mut Flow, a: [u64; 4]) -> Result<i64, i64> {
    let (id, desc) = lookup(s, leader, a[0])?;
    if !desc.readable() {
        return Err(EBADF);
    }
    // A read may return fewer bytes than asked; clamping keeps one call bounded.
    let want = a[2].min(MAX_IO as u64) as usize;
    let buffer = a[1];
    writable_range(s, leader, buffer, want)?;
    if want == 0 {
        return Ok(0);
    }
    match desc.object {
        Object::ConsoleIn => {
            if s.tasks[leader].stdin_len == 0 {
                return if desc.flags & O_NONBLOCK != 0 { Err(EAGAIN) } else { block(s, i, flow) };
            }
            let task = &mut s.tasks[leader];
            let count = want.min(task.stdin_len);
            task.space.as_ref().ok_or(EFAULT)?.copy_out(buffer, &task.stdin[..count]).map_err(|_| EFAULT)?;
            task.stdin.copy_within(count..task.stdin_len, 0);
            task.stdin_len -= count;
            Ok(count as i64)
        }
        Object::File { path } => {
            if desc.busy {
                return retry(flow);
            }
            let offset = desc.offset;
            s.defer_fs_for(
                i,
                Some(id),
                Box::new(move || {
                    let Some(mut bytes) = zeroed(want) else {
                        return FsOutcome::Io { desc: id, output: None, value: ENOMEM, new_offset: None };
                    };
                    match crate::fs::read_at(&path, &mut bytes, offset) {
                        Ok(count) => {
                            bytes.truncate(count);
                            FsOutcome::Io {
                                desc: id,
                                output: Some((buffer, bytes)),
                                value: count as i64,
                                new_offset: Some(offset + count as u64),
                            }
                        }
                        Err(error) => FsOutcome::Io { desc: id, output: None, value: fs_error(error), new_offset: None },
                    }
                }),
            )
        }
        Object::Random => {
            let mut bytes = zeroed(want).ok_or(ENOMEM)?;
            for chunk in bytes.chunks_mut(crate::random::MAX_REQUEST) {
                crate::random::fill(chunk)?;
            }
            s.tasks[leader].space.as_ref().ok_or(EFAULT)?.copy_out(buffer, &bytes).map_err(|_| EFAULT)?;
            Ok(want as i64)
        }
        Object::Null => Ok(0),
        Object::Dir { .. } => Err(EISDIR),
        Object::PipeRead { pipe } => {
            let Some(mut bytes) = zeroed(want.min(stoat_fd::PIPE_CAPACITY)) else { return Err(ENOMEM) };
            match s.files.pipe_read(pipe, &mut bytes) {
                PipeIo::Done(count) => {
                    s.tasks[leader].space.as_ref().ok_or(EFAULT)?.copy_out(buffer, &bytes[..count]).map_err(|_| EFAULT)?;
                    s.wake_io();
                    Ok(count as i64)
                }
                PipeIo::Eof => Ok(0),
                PipeIo::WouldBlock if desc.flags & O_NONBLOCK != 0 => Err(EAGAIN),
                PipeIo::WouldBlock => block(s, i, flow),
                PipeIo::Broken => {
                    s.raise(leader, super::signal::SIGPIPE);
                    Err(EPIPE)
                }
            }
        }
        Object::Timer { id } => {
            // A timer descriptor is read as the number of expirations since the
            // previous read. Nothing yet means a blocking read waits until the
            // next deadline; a disarmed timer has no deadline and waits until
            // the process closes it.
            if want < 8 {
                return Err(EINVAL);
            }
            match super::event::read_timer(id)? {
                Some(count) => {
                    // The read is over: a deadline left behind would make the
                    // next readiness call think its own timeout had already
                    // passed and return immediately.
                    s.tasks[i].net_deadline = 0;
                    s.tasks[leader].space.as_ref().ok_or(EFAULT)?.copy_out(buffer, &count.to_le_bytes()).map_err(|_| EFAULT)?;
                    Ok(8)
                }
                None if desc.flags & O_NONBLOCK != 0 => {
                    s.tasks[i].net_deadline = 0;
                    Err(EAGAIN)
                }
                None => {
                    s.tasks[i].net_deadline = super::event::timer_deadline(id).unwrap_or(u64::MAX);
                    s.tasks[i].state = super::State::NetWait;
                    flow.restart = true;
                    Ok(0)
                }
            }
        }
        Object::Event { id } => {
            // An event counter is read as one little-endian `u64`.
            if want < 8 {
                return Err(EINVAL);
            }
            match super::event::take(id)? {
                Some(value) => {
                    s.tasks[leader].space.as_ref().ok_or(EFAULT)?.copy_out(buffer, &value.to_le_bytes()).map_err(|_| EFAULT)?;
                    // Draining the counter makes room: a writer blocked at the
                    // limit and an epoll_wait watching for POLLOUT must look
                    // again (TOS-1.2-E2).
                    s.wake_io();
                    Ok(8)
                }
                None if desc.flags & O_NONBLOCK != 0 => Err(EAGAIN),
                None => block(s, i, flow),
            }
        }
        // A socket is a descriptor like any other: read() and recv() are the
        // same operation, which is what portable code assumes.
        Object::Socket { id } => super::sockets::read_socket(s, i, leader, flow, id, buffer, want, desc.flags),
        Object::ConsoleOut { .. } | Object::PipeWrite { .. } | Object::Epoll { .. } => Err(EBADF),
        // Shared memory is accessed through its mapping, not read/write.
        Object::Shm { .. } => Err(EINVAL),
    }
}

pub(super) fn log_console(pid: u64, tid: u64, name: &str, error: bool, bytes: &[u8]) {
    let text = String::from_utf8_lossy(bytes);
    let target = if error { "user.err" } else { "user" };
    for line in text.trim_end_matches('\n').split('\n') {
        crate::log::info!(target, "pid={pid} tid={tid} {name}: {line}");
    }
}

fn write(s: &mut Scheduler, i: usize, leader: usize, flow: &mut Flow, a: [u64; 4]) -> Result<i64, i64> {
    let (id, desc) = lookup(s, leader, a[0])?;
    if !desc.writable() {
        return Err(EBADF);
    }
    let count = a[2].min(MAX_IO as u64);
    let bytes = user_bytes(s, a[1], count)?;
    if bytes.is_empty() {
        return Ok(0);
    }
    match desc.object {
        Object::ConsoleOut { error } => {
            let (pid, tid) = (s.tasks[leader].pid, s.tasks[i].tid);
            let length = bytes.len() as i64;
            if bytes.len() <= INLINE_CONSOLE_BYTES {
                log_console(pid, tid, &s.tasks[leader].name, error, &bytes);
                Ok(length)
            } else {
                let name = s.tasks[leader].name.clone();
                s.defer_fs(
                    i,
                    Box::new(move || {
                        log_console(pid, tid, &name, error, &bytes);
                        FsOutcome::Done(Ok(length))
                    }),
                )
            }
        }
        Object::File { path } => {
            if desc.busy {
                return retry(flow);
            }
            let (offset, append) = (desc.offset, desc.flags & O_APPEND != 0);
            s.defer_fs_for(
                i,
                Some(id),
                Box::new(move || {
                    let result = (|| {
                        let at = if append { crate::fs::metadata(&path)?.size } else { offset };
                        crate::fs::write_at(&path, &bytes, at).map(|written| (at, written))
                    })();
                    match result {
                        Ok((at, written)) => {
                            FsOutcome::Io { desc: id, output: None, value: written as i64, new_offset: Some(at + written as u64) }
                        }
                        Err(error) => FsOutcome::Io { desc: id, output: None, value: fs_error(error), new_offset: None },
                    }
                }),
            )
        }
        Object::PipeWrite { pipe } => match s.files.pipe_write(pipe, &bytes) {
            PipeIo::Done(written) => {
                s.wake_io();
                Ok(written as i64)
            }
            PipeIo::WouldBlock if desc.flags & O_NONBLOCK != 0 => Err(EAGAIN),
            PipeIo::WouldBlock => block(s, i, flow),
            // A pipe nobody reads generates SIGPIPE as well as EPIPE; whether
            // that ends the process is the disposition's business.
            PipeIo::Broken | PipeIo::Eof => {
                s.raise(leader, super::signal::SIGPIPE);
                Err(EPIPE)
            }
        },
        Object::Timer { .. } => Err(EINVAL),
        Object::Event { id } => {
            if bytes.len() < 8 {
                return Err(EINVAL);
            }
            let value = u64::from_le_bytes(bytes[..8].try_into().expect("eight bytes"));
            match super::event::add(id, value) {
                Ok(()) => {
                    s.wake_io();
                    Ok(8)
                }
                Err(EAGAIN) if desc.flags & O_NONBLOCK != 0 => Err(EAGAIN),
                // The counter is at its limit; a blocking writer waits for a
                // reader to drain it, exactly as it would for a full pipe.
                Err(EAGAIN) => block(s, i, flow),
                Err(code) => Err(code),
            }
        }
        Object::Socket { id } => super::sockets::send_bytes(s, i, leader, flow, id, &bytes, desc.flags),
        Object::Null => Ok(bytes.len() as i64),
        Object::Random => Err(EBADF),
        Object::ConsoleIn | Object::Dir { .. } | Object::PipeRead { .. } | Object::Epoll { .. } => Err(EBADF),
        Object::Shm { .. } => Err(EINVAL),
    }
}

fn lseek(s: &mut Scheduler, i: usize, leader: usize, flow: &mut Flow, a: [u64; 4]) -> Result<i64, i64> {
    let (id, desc) = lookup(s, leader, a[0])?;
    let (offset, whence) = (a[1] as i64, a[2]);
    match &desc.object {
        Object::File { path } => {
            if desc.busy {
                return retry(flow);
            }
            if whence == seek::END {
                let (path, current) = (path.clone(), desc.offset);
                return s.defer_fs_for(
                    i,
                    Some(id),
                    Box::new(move || {
                        let target = crate::fs::with(|vfs| vfs.metadata(&path))
                            .map_err(fs_error)
                            .and_then(|meta| stoat_fd::seek_target(current, meta.size, offset, whence));
                        match target {
                            Ok(position) => FsOutcome::Io { desc: id, output: None, value: position as i64, new_offset: Some(position) },
                            Err(code) => FsOutcome::Io { desc: id, output: None, value: code, new_offset: None },
                        }
                    }),
                );
            }
            let position = stoat_fd::seek_target(desc.offset, 0, offset, whence)?;
            s.files.get_mut(id).ok_or(EBADF)?.offset = position;
            Ok(position as i64)
        }
        // A directory position counts whole records; rewinding is the common use.
        Object::Dir { .. } => {
            if whence == seek::END {
                return Err(EINVAL);
            }
            let position = stoat_fd::seek_target(desc.offset, 0, offset, whence)?;
            if position % DIR_RECORD as u64 != 0 {
                return Err(EINVAL);
            }
            s.files.get_mut(id).ok_or(EBADF)?.offset = position;
            Ok(position as i64)
        }
        _ => Err(ESPIPE),
    }
}

/// The 40-byte STAT/FSTAT record. `report_capacity` is false for a restricted
/// process: the file's size, kind and read-only bit follow from the path or
/// descriptor it already holds, while the mount's total/used bytes and its
/// persistent-vs-memory backing class are whole-filesystem state that no
/// file-level grant covers. Those fields stay zero for such a caller.
pub(super) fn file_info(meta: stoat_vfs::Metadata, space: stoat_vfs::SpaceInfo, report_capacity: bool) -> [u8; 40] {
    let mut out = [0u8; 40];
    out[..8].copy_from_slice(&meta.size.to_le_bytes());
    let kind = if meta.kind == NodeKind::File { abi::kind::FILE } else { abi::kind::DIRECTORY };
    out[8..12].copy_from_slice(&kind.to_le_bytes());
    out[12..16].copy_from_slice(&u32::from(meta.read_only).to_le_bytes());
    if report_capacity {
        out[16..20].copy_from_slice(&u32::from(space.persistent).to_le_bytes());
        out[24..32].copy_from_slice(&space.total_bytes.to_le_bytes());
        out[32..40].copy_from_slice(&space.used_bytes.to_le_bytes());
    }
    out
}

fn fstat(s: &mut Scheduler, i: usize, leader: usize, a: [u64; 4]) -> Result<i64, i64> {
    let (_, desc) = lookup(s, leader, a[0])?;
    if a[2] != 40 {
        return Err(EINVAL);
    }
    writable_range(s, leader, a[1], 40)?;
    let report_capacity = s.tasks[leader].sandbox.is_none();
    match desc.object {
        Object::File { path } | Object::Dir { path } => {
            let destination = a[1];
            s.defer_fs(
                i,
                Box::new(move || {
                    let info = (|| {
                        let meta = crate::fs::metadata(&path)?;
                        let space = crate::fs::with(|vfs| vfs.space(&path))?;
                        Ok::<_, VfsError>((meta, space))
                    })()
                    .map_err(fs_error);
                    match info {
                        Ok((meta, space)) => {
                            FsOutcome::Output { addr: destination, bytes: file_info(meta, space, report_capacity).to_vec(), value: 0 }
                        }
                        Err(code) => FsOutcome::Done(Err(code)),
                    }
                }),
            )
        }
        Object::Shm { id } => {
            let id = crate::memory::shm::ShmId::from_raw(id).ok_or(EBADF)?;
            let size = crate::memory::shm::size(id).ok_or(EBADF)?;
            let mut out = [0u8; 40];
            out[..8].copy_from_slice(&size.to_le_bytes());
            out[8..12].copy_from_slice(&stoat_protocol::abi::kind::FILE.to_le_bytes());
            user_output(s, a[1], 40, &out).map(|_| 0)
        }
        other => {
            let mut out = [0u8; 40];
            out[8..12].copy_from_slice(&other.stat_kind().to_le_bytes());
            user_output(s, a[1], 40, &out).map(|_| 0)
        }
    }
}

fn readdir(s: &mut Scheduler, i: usize, leader: usize, flow: &mut Flow, a: [u64; 4]) -> Result<i64, i64> {
    let (id, desc) = lookup(s, leader, a[0])?;
    let Object::Dir { path } = desc.object else { return Err(ENOTDIR) };
    if a[2] < DIR_RECORD as u64 {
        return Err(EINVAL);
    }
    let capacity = (a[2].min(MAX_IO as u64) as usize / DIR_RECORD) * DIR_RECORD;
    let buffer = a[1];
    writable_range(s, leader, buffer, capacity)?;
    if desc.busy {
        return retry(flow);
    }
    let offset = desc.offset;
    s.defer_fs_for(
        i,
        Some(id),
        Box::new(move || {
            let listing = crate::fs::with(|vfs| vfs.read_dir(&path)).map_err(fs_error).and_then(|entries| {
                let skip = (offset / DIR_RECORD as u64) as usize;
                let take = capacity / DIR_RECORD;
                let mut out = zeroed(entries.len().saturating_sub(skip).min(take) * DIR_RECORD).ok_or(ENOMEM)?;
                for (entry, record) in entries.iter().skip(skip).take(take).zip(out.as_chunks_mut::<DIR_RECORD>().0.iter_mut()) {
                    encode_dir_record(record, entry)?;
                }
                Ok(out)
            });
            match listing {
                Ok(bytes) => {
                    let value = bytes.len() as i64;
                    FsOutcome::Io { desc: id, output: Some((buffer, bytes)), value, new_offset: Some(offset + value as u64) }
                }
                Err(code) => FsOutcome::Io { desc: id, output: None, value: code, new_offset: None },
            }
        }),
    )
}

/// The parsed form of a `SpawnSpec`, shared by `SPAWNV`, `EXECVE` and
/// `SANDBOX_SPAWN` so there is exactly one parser for the wire block.
struct SpawnRequest {
    path: String,
    name: String,
    argv: Vec<Vec<u8>>,
    env: Vec<Vec<u8>>,
    cwd: String,
    fds: Vec<(usize, Option<DescId>)>,
}

fn parse_spawn_request(
    s: &Scheduler,
    leader: usize,
    spec_ptr: u64,
    spec_len: u64,
    allow_map: bool,
    allow_empty_argv: bool,
) -> Result<SpawnRequest, i64> {
    if spec_len != SPAWN_SPEC_BYTES as u64 {
        return Err(EINVAL);
    }
    let mut raw = [0u8; SPAWN_SPEC_BYTES];
    s.tasks[leader].space.as_ref().ok_or(EFAULT)?.copy_in(spec_ptr, &mut raw).map_err(|_| EFAULT)?;
    let spec = SpawnSpec::from_bytes(&raw);
    if spec.flags != 0 || !allow_map && (spec.map_count != 0 || spec.map_ptr != 0) {
        return Err(EINVAL);
    }
    let path = user_path(s, spec.path_ptr, spec.path_len)?;
    let argc = usize::try_from(spec.argc).map_err(|_| E2BIG)?;
    let envc = usize::try_from(spec.envc).map_err(|_| E2BIG)?;
    if argc == 0 && !allow_empty_argv {
        return Err(EINVAL);
    }
    if argc > abi::MAX_ARGS || envc > abi::MAX_ENV || spec.argv_len.saturating_add(spec.env_len) > abi::MAX_ARG_BYTES as u64 {
        return Err(E2BIG);
    }
    let argv_block = user_bytes(s, spec.argv_ptr, spec.argv_len)?;
    let env_block = user_bytes(s, spec.env_ptr, spec.env_len)?;
    let argv: Vec<Vec<u8>> = stoat_fd::split_block(&argv_block, argc)?.into_iter().map(<[u8]>::to_vec).collect();
    let env: Vec<Vec<u8>> = stoat_fd::split_block(&env_block, envc)?.into_iter().map(<[u8]>::to_vec).collect();
    let cwd = if spec.cwd_len == 0 { s.tasks[leader].cwd.clone() } else { user_path(s, spec.cwd_ptr, spec.cwd_len)? };

    if spec.map_count > abi::MAX_FD_MAP as u64 {
        return Err(EINVAL);
    }
    let map_bytes = user_bytes(s, spec.map_ptr, spec.map_count * abi::FD_MAP_ENTRY_BYTES as u64)?;
    let table = s.tasks[leader].fds.as_deref().ok_or(EBADF)?;
    let mut fds: Vec<(usize, Option<DescId>)> = Vec::new();
    for pair in map_bytes.as_chunks::<{ abi::FD_MAP_ENTRY_BYTES }>().0 {
        let child = i32::from_le_bytes(pair[..4].try_into().expect("four bytes"));
        let parent = i32::from_le_bytes(pair[4..].try_into().expect("four bytes"));
        let child = usize::try_from(child).ok().filter(|&fd| fd < stoat_fd::MAX_FDS).ok_or(EBADF)?;
        if fds.iter().any(|(listed, _)| *listed == child) {
            return Err(EINVAL);
        }
        let desc = match parent {
            -1 => None,
            fd if fd >= 0 => Some(table.get(fd as u64)?.desc),
            _ => return Err(EBADF),
        };
        fds.push((child, desc));
    }
    // Descriptors 0-2 are inherited unless the map says otherwise.
    for fd in 0..3usize {
        if !fds.iter().any(|(listed, _)| *listed == fd) {
            fds.push((fd, table.get(fd as u64).ok().map(|entry| entry.desc)));
        }
    }
    let name = path.rsplit('/').next().unwrap_or(&path).trim_end_matches(".elf").to_string();
    Ok(SpawnRequest { path, name, argv, env, cwd, fds })
}

fn spawnv(s: &mut Scheduler, i: usize, leader: usize, a: [u64; 4]) -> Result<i64, i64> {
    // A restricted content process cannot create another process: that would
    // hand its authority to a new image (or a new sandbox root) it chose. This
    // is checked before the request is parsed, so the answer is EPERM for every
    // path rather than a path-policy EACCES that hides the real refusal.
    if s.tasks[leader].sandbox.is_some() {
        return Err(-1); // EPERM
    }
    let request = parse_spawn_request(s, leader, a[0], a[1], true, false)?;
    let SpawnRequest { path, name, argv, env, cwd, fds } = request;
    // A child inherits AP eligibility only from an already-unpinned trusted
    // acceptance process. A user process cannot acquire it by choosing a path
    // whose basename resembles a test binary.
    let unpinned = s.tasks[leader].pinned_cpu.is_none();
    let mut options = SpawnOptions { argv, env, cwd: cwd.clone(), interp: None, fds, console_defaults: false, unpinned, trace: false };
    s.defer_fs(
        i,
        Box::new(move || {
            let directory = crate::fs::with(|vfs| match vfs.metadata(&cwd) {
                Ok(meta) if meta.kind == NodeKind::Directory => Ok(()),
                Ok(_) => Err(ENOTDIR),
                Err(error) => Err(fs_error(error)),
            });
            if let Err(code) = directory {
                return FsOutcome::Done(Err(code));
            }
            match super::resolve_program(&path, &options.argv) {
                Ok(program) => {
                    if let Some(argv) = program.argv {
                        options.argv = argv;
                    }
                    options.interp = program.interp;
                    let interp = options.interp.clone();
                    FsOutcome::SpawnV { name, image: program.image, interp, options }
                }
                Err(code) => FsOutcome::Done(Err(code)),
            }
        }),
    )
}

/// `TRACE_SPAWN(spec, spec_len, 0, 0)`: starts a child exactly as SPAWNV does,
/// then leaves it in its initial stop for the caller. The child is the only
/// process the caller may trace, and no attach path exists. A restricted
/// content process cannot use this: it cannot create a peer at all.
pub(super) fn trace_spawn(s: &mut Scheduler, i: usize, leader: usize, a: [u64; 4]) -> Result<i64, i64> {
    if s.tasks[leader].sandbox.is_some() {
        return Err(-1);
    }
    if a[2] != 0 || a[3] != 0 {
        return Err(EINVAL);
    }
    let request = parse_spawn_request(s, leader, a[0], a[1], true, false)?;
    let SpawnRequest { path, name, argv, env, cwd, fds } = request;
    let unpinned = s.tasks[leader].pinned_cpu.is_none();
    let mut options = SpawnOptions { argv, env, cwd: cwd.clone(), interp: None, fds, console_defaults: false, unpinned, trace: true };
    s.defer_fs(
        i,
        Box::new(move || {
            let directory = crate::fs::with(|vfs| match vfs.metadata(&cwd) {
                Ok(meta) if meta.kind == NodeKind::Directory => Ok(()),
                Ok(_) => Err(ENOTDIR),
                Err(error) => Err(fs_error(error)),
            });
            if let Err(code) = directory {
                return FsOutcome::Done(Err(code));
            }
            match super::resolve_program(&path, &options.argv) {
                Ok(program) => {
                    if let Some(argv) = program.argv {
                        options.argv = argv;
                    }
                    options.interp = program.interp;
                    let interp = options.interp.clone();
                    FsOutcome::SpawnV { name, image: program.image, interp, options }
                }
                Err(code) => FsOutcome::Done(Err(code)),
            }
        }),
    )
}

/// `SANDBOX_SPAWN(spec, spec_len, root, root_len)`: starts a child with a
/// kernel-enforced restricted policy. The request block is the `SPAWNV` one; the
/// root must be an absolute directory below `/home` or `/tmp`.
///
/// Only a trusted process may call this. A restricted process cannot reach here
/// because the call checks its own policy first, so it can never manufacture a
/// peer with a writable root.
pub(super) fn sandbox_spawn(s: &mut Scheduler, i: usize, leader: usize, a: [u64; 4]) -> Result<i64, i64> {
    if s.tasks[leader].sandbox.is_some() {
        return Err(-1);
    }
    // The root must be written as an absolute path. Normalising it first would
    // silently turn "tmp/x" into the parent's working directory, which is not
    // what the caller asked to confine a child to.
    let raw_root = user_bytes(s, a[2], a[3])?;
    let raw_root = core::str::from_utf8(&raw_root).map_err(|_| EINVAL)?;
    if !raw_root.starts_with('/') {
        return Err(EINVAL);
    }
    let root = user_path(s, a[2], a[3])?;
    super::sandbox::validate_root(&root)?;
    let request = parse_spawn_request(s, leader, a[0], a[1], true, false)?;
    let SpawnRequest { path, name, argv, env, fds, .. } = request;
    let frame_limit = super::sandbox::default_frame_limit(crate::memory::frames::stats().total_frames);
    let policy = super::sandbox::Policy::restricted(&root, frame_limit);
    let mut options =
        SpawnOptions { argv, env, cwd: root.clone(), interp: None, fds, console_defaults: false, unpinned: false, trace: false };
    s.defer_fs(
        i,
        Box::new(move || {
            let directory = crate::fs::with(|vfs| match vfs.metadata(&root) {
                Ok(meta) if meta.kind == NodeKind::Directory => Ok(()),
                Ok(_) => Err(ENOTDIR),
                Err(error) => Err(fs_error(error)),
            });
            if let Err(code) = directory {
                return FsOutcome::Done(Err(code));
            }
            match super::resolve_program(&path, &options.argv) {
                Ok(program) => {
                    if let Some(argv) = program.argv {
                        options.argv = argv;
                    }
                    options.interp = program.interp;
                    let interp = options.interp.clone();
                    FsOutcome::SandboxSpawn { name, image: program.image, interp, options, policy }
                }
                Err(code) => FsOutcome::Done(Err(code)),
            }
        }),
    )
}

fn pipe(s: &mut Scheduler, leader: usize, a: [u64; 4]) -> Result<i64, i64> {
    writable_range(s, leader, a[0], 8)?;
    let (files, table) = parts(s, leader)?;
    let first = table.lowest_free(0).ok_or(EMFILE)?;
    let second = table.lowest_free(first + 1).ok_or(EMFILE)?;
    let (read, write) = files.create_pipe()?;
    // `create_pipe` hands over one reference to each end; the table takes over
    // those references instead of retaining new ones.
    table.set(first, stoat_fd::FdEntry { desc: read, cloexec: false });
    table.set(second, stoat_fd::FdEntry { desc: write, cloexec: false });
    let mut out = [0u8; 8];
    out[..4].copy_from_slice(&(first as i32).to_le_bytes());
    out[4..].copy_from_slice(&(second as i32).to_le_bytes());
    if s.tasks[leader].space.as_ref().ok_or(EFAULT)?.copy_out(a[0], &out).is_err() {
        let (files, table) = parts(s, leader)?;
        stoat_fd::close(files, table, first as u64)?;
        stoat_fd::close(files, table, second as u64)?;
        return Err(EFAULT);
    }
    Ok(0)
}

/// `fcntl`: duplicate with a minimum number, and read or change the descriptor
/// and open-file flags. Close-on-exec is recorded and reported, but there is no
/// exec for it to act on. Only `O_APPEND` and `O_NONBLOCK` can change.
fn fcntl(s: &mut Scheduler, leader: usize, a: [u64; 4]) -> Result<i64, i64> {
    use abi::fcntl::{F_DUPFD, F_GETFD, F_GETFL, F_SETFD, F_SETFL};
    let (fd, command, argument) = (a[0], a[1], a[2]);
    match command {
        F_DUPFD => {
            let minimum = usize::try_from(argument).ok().filter(|&m| m < stoat_fd::MAX_FDS).ok_or(EINVAL)?;
            let (files, table) = parts(s, leader)?;
            stoat_fd::dup(files, table, fd, minimum).map(|new| new as i64)
        }
        F_GETFD => {
            let entry = s.tasks[leader].fds.as_deref().ok_or(EBADF)?.get(fd)?;
            Ok(if entry.cloexec { abi::fcntl::FD_CLOEXEC as i64 } else { 0 })
        }
        F_SETFD => {
            let table = s.tasks[leader].fds.as_deref_mut().ok_or(EBADF)?;
            let entry = table.get(fd)?;
            table.set(fd as usize, stoat_fd::FdEntry { cloexec: argument & abi::fcntl::FD_CLOEXEC != 0, ..entry });
            Ok(0)
        }
        F_GETFL => Ok(i64::from(lookup(s, leader, fd)?.1.flags)),
        F_SETFL => {
            let (id, _) = lookup(s, leader, fd)?;
            let changeable = O_APPEND | O_NONBLOCK;
            let description = s.files.get_mut(id).ok_or(EBADF)?;
            description.flags = (description.flags & !changeable) | (argument as u32 & changeable);
            Ok(0)
        }
        _ => Err(EINVAL),
    }
}

fn clock_gettime(s: &Scheduler, a: [u64; 4]) -> Result<i64, i64> {
    let (seconds, nanos) = match a[0] {
        0 => crate::time::wall_clock_unix().ok_or(ENOSYS)?,
        1 => {
            let us = crate::time::monotonic_us();
            ((us / 1_000_000) as i64, ((us % 1_000_000) * 1000) as u32)
        }
        _ => return Err(EINVAL),
    };
    let mut out = [0u8; 16];
    out[..8].copy_from_slice(&seconds.to_le_bytes());
    out[8..].copy_from_slice(&u64::from(nanos).to_le_bytes());
    user_output(s, a[1], 16, &out).map(|_| 0)
}
