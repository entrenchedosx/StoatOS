//! Open-file descriptions, per-process descriptor tables and pipes.
//!
//! A *description* is what an open file is: an object (console, file path,
//! directory, pipe end), the open flags and a position. A *descriptor* is a
//! small per-process number that refers to a description. `dup` and spawn
//! inheritance make several descriptors share one description, so they share
//! its position, exactly as POSIX specifies. A description disappears when its
//! last descriptor is closed.
//!
//! Everything here is bounded: at most [`MAX_DESCRIPTIONS`] descriptions and
//! [`MAX_PIPES`] pipes exist system-wide, a process has at most [`MAX_FDS`]
//! descriptors, and a pipe buffers at most [`PIPE_CAPACITY`] bytes. The module
//! owns no kernel state and never blocks; the kernel decides what to do when an
//! operation reports that it would block.
//!
//! Files are identified by path. The VFS has no inode handle, so an open file
//! follows its path: renaming or deleting it while open is visible to the
//! holder. This is the documented limit of the model, not a hidden one.
#![cfg_attr(not(test), no_std)]

extern crate alloc;

pub mod stack;

use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;
use tiger_protocol::abi::errno::{EBADF, EINVAL, EMFILE, ENFILE, EPIPE};
use tiger_protocol::abi::kind;
use tiger_protocol::abi::open::{O_ACCMODE, O_RDONLY, O_RDWR, O_WRONLY};
pub use tiger_protocol::abi::{MAX_DESCRIPTIONS, MAX_FDS, MAX_PIPES, PIPE_CAPACITY};

/// A reference to a description. The generation makes a stale id (one whose
/// description was freed and its slot reused) fail instead of aliasing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DescId {
    index: u32,
    generation: u32,
}

/// What an open description refers to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Object {
    /// The process's standard input queue (one per process).
    ConsoleIn,
    /// Standard output (`error == false`) or standard error, shown in the log.
    ConsoleOut {
        error: bool,
    },
    File {
        path: String,
    },
    Dir {
        path: String,
    },
    PipeRead {
        pipe: u32,
    },
    PipeWrite {
        pipe: u32,
    },
    /// A kernel networking socket. The kernel closes it when the last
    /// description referring to it is released.
    Socket {
        id: u32,
    },
    /// A named shared-memory object (ABI 1.6). The kernel drops the object
    /// reference when the last description referring to it is released.
    Shm {
        id: u64,
    },
    /// An event counter (ABI 1.11): `read` returns and clears the count, `write`
    /// adds to it. The kernel frees the counter with the last reference.
    Event {
        id: u32,
    },
    /// A readiness set (ABI 1.11). The kernel frees it with the last reference.
    Epoll {
        id: u32,
    },
    /// A timer descriptor (ABI 1.18): it becomes readable when the timer
    /// expires, and `read` returns how many expirations have accumulated.
    Timer {
        id: u32,
    },
    /// `/dev/urandom`: reads return kernel CSPRNG bytes.
    Random,
    /// `/dev/null`: reads reach end-of-file and writes are discarded.
    Null,
}

impl Object {
    /// The `kind` reported by FSTAT.
    pub fn stat_kind(&self) -> u32 {
        match self {
            Object::ConsoleIn | Object::ConsoleOut { .. } => kind::CHAR_DEVICE,
            Object::File { .. } => kind::FILE,
            Object::Dir { .. } => kind::DIRECTORY,
            Object::PipeRead { .. } | Object::PipeWrite { .. } => kind::FIFO,
            Object::Socket { .. } => kind::SOCKET,
            Object::Shm { .. } => kind::FILE,
            Object::Event { .. } => kind::FILE,
            Object::Epoll { .. } => kind::FILE,
            Object::Timer { .. } => kind::FILE,
            Object::Random | Object::Null => kind::CHAR_DEVICE,
        }
    }

    pub fn is_pipe(&self) -> bool {
        matches!(self, Object::PipeRead { .. } | Object::PipeWrite { .. })
    }
}

#[derive(Clone, Debug)]
pub struct Description {
    pub object: Object,
    /// Access mode plus `O_APPEND`/`O_NONBLOCK`.
    pub flags: u32,
    /// File position, or the byte offset into a directory listing.
    pub offset: u64,
    /// Set while a queued file operation on this description is in flight, so a
    /// second thread cannot start one that would read the same position.
    pub busy: bool,
    refs: u32,
}

impl Description {
    pub fn readable(&self) -> bool {
        matches!(self.flags & O_ACCMODE, O_RDONLY | O_RDWR)
    }

    pub fn writable(&self) -> bool {
        matches!(self.flags & O_ACCMODE, O_WRONLY | O_RDWR)
    }

    pub fn refs(&self) -> u32 {
        self.refs
    }
}

struct Slot {
    generation: u32,
    desc: Option<Description>,
}

struct Pipe {
    buffer: Box<[u8]>,
    head: usize,
    len: usize,
    /// Read and write ends are single descriptions; these are 1 until released.
    readers: u32,
    writers: u32,
}

/// Outcome of a pipe transfer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PipeIo {
    /// This many bytes were moved. For a read, `Done(0)` with `eof` semantics is
    /// reported separately as [`PipeIo::Eof`].
    Done(usize),
    /// Nothing can move now; a blocking caller should sleep and retry.
    WouldBlock,
    /// The write end is closed and the buffer is empty.
    Eof,
    /// Every read end is closed (`EPIPE`).
    Broken,
}

/// The system-wide open-file table and pipe table.
pub struct OpenFiles {
    slots: Vec<Slot>,
    pipes: Vec<Option<Pipe>>,
    live: usize,
    max_descriptions: usize,
    max_pipes: usize,
    /// Socket ids whose last description was released. The kernel drains this
    /// after close/dup2/process exit and tears the socket down.
    closed_sockets: Vec<u32>,
    /// Shared-memory object ids whose last description was released.
    closed_shm: Vec<u64>,
    /// Event counters and readiness sets whose last description was released.
    closed_events: Vec<u32>,
    closed_epolls: Vec<u32>,
    closed_timers: Vec<u32>,
}

impl Default for OpenFiles {
    fn default() -> Self {
        Self::new()
    }
}

impl OpenFiles {
    pub fn new() -> Self {
        Self::with_limits(MAX_DESCRIPTIONS, MAX_PIPES)
    }

    pub fn with_limits(max_descriptions: usize, max_pipes: usize) -> Self {
        Self {
            slots: Vec::new(),
            pipes: Vec::new(),
            live: 0,
            max_descriptions,
            max_pipes,
            closed_sockets: Vec::new(),
            closed_shm: Vec::new(),
            closed_events: Vec::new(),
            closed_epolls: Vec::new(),
            closed_timers: Vec::new(),
        }
    }

    /// Descriptions currently open.
    pub fn live(&self) -> usize {
        self.live
    }

    pub fn pipes_live(&self) -> usize {
        self.pipes.iter().flatten().count()
    }

    /// Creates a description with one reference.
    pub fn create(&mut self, object: Object, flags: u32) -> Result<DescId, i64> {
        let description = Description { object, flags, offset: 0, busy: false, refs: 1 };
        if let Some(index) = self.slots.iter().position(|slot| slot.desc.is_none()) {
            let slot = &mut self.slots[index];
            slot.generation = slot.generation.wrapping_add(1);
            slot.desc = Some(description);
            self.live += 1;
            return Ok(DescId { index: index as u32, generation: slot.generation });
        }
        if self.slots.len() >= self.max_descriptions {
            return Err(ENFILE);
        }
        self.slots.try_reserve(1).map_err(|_| tiger_protocol::abi::errno::ENOMEM)?;
        self.slots.push(Slot { generation: 1, desc: Some(description) });
        self.live += 1;
        Ok(DescId { index: (self.slots.len() - 1) as u32, generation: 1 })
    }

    pub fn get(&self, id: DescId) -> Option<&Description> {
        let slot = self.slots.get(id.index as usize)?;
        if slot.generation == id.generation { slot.desc.as_ref() } else { None }
    }

    pub fn get_mut(&mut self, id: DescId) -> Option<&mut Description> {
        let slot = self.slots.get_mut(id.index as usize)?;
        if slot.generation == id.generation { slot.desc.as_mut() } else { None }
    }

    /// The description that holds socket `id`, if any is open. Used by the
    /// kernel's in-flight descriptor collector to relate an endpoint to the
    /// references that keep it alive.
    pub fn find_socket(&self, id: u32) -> Option<DescId> {
        self.slots.iter().enumerate().find_map(|(index, slot)| match slot.desc.as_ref()?.object {
            Object::Socket { id: held } if held == id => Some(DescId { index: index as u32, generation: slot.generation }),
            _ => None,
        })
    }

    /// Takes another reference. Returns false for a stale id.
    pub fn retain(&mut self, id: DescId) -> bool {
        match self.get_mut(id) {
            Some(desc) => {
                desc.refs += 1;
                true
            }
            None => false,
        }
    }

    /// Drops one reference. Returns true when a pipe changed state (an end was
    /// closed), so sleeping readers or writers must be woken.
    pub fn release(&mut self, id: DescId) -> bool {
        let Some(slot) = self.slots.get_mut(id.index as usize).filter(|slot| slot.generation == id.generation) else {
            return false;
        };
        let Some(desc) = slot.desc.as_mut() else { return false };
        desc.refs -= 1;
        if desc.refs != 0 {
            return false;
        }
        let object = slot.desc.take().expect("checked above").object;
        self.live -= 1;
        match object {
            Object::PipeRead { pipe } => self.close_pipe_end(pipe, true),
            Object::PipeWrite { pipe } => self.close_pipe_end(pipe, false),
            Object::Socket { id } => {
                self.closed_sockets.push(id);
                false
            }
            Object::Shm { id } => {
                self.closed_shm.push(id);
                false
            }
            Object::Event { id } => {
                self.closed_events.push(id);
                true
            }
            Object::Epoll { id } => {
                self.closed_epolls.push(id);
                true
            }
            Object::Timer { id } => {
                self.closed_timers.push(id);
                true
            }
            _ => false,
        }
    }

    /// Socket ids whose last description has been released. The caller owns
    /// tearing those sockets down; repeated calls never return the same id.
    pub fn drain_closed_sockets(&mut self) -> Vec<u32> {
        core::mem::take(&mut self.closed_sockets)
    }

    /// Shared-memory objects whose last description has been released.
    pub fn drain_closed_shm(&mut self) -> Vec<u64> {
        core::mem::take(&mut self.closed_shm)
    }

    /// Event counters whose last description has been released.
    pub fn drain_closed_events(&mut self) -> Vec<u32> {
        core::mem::take(&mut self.closed_events)
    }

    /// Readiness sets whose last description has been released.
    pub fn drain_closed_epolls(&mut self) -> Vec<u32> {
        core::mem::take(&mut self.closed_epolls)
    }

    /// Timer descriptors whose last description has been released.
    pub fn drain_closed_timers(&mut self) -> Vec<u32> {
        core::mem::take(&mut self.closed_timers)
    }

    /// `(buffered bytes, read ends, write ends)` of a pipe, for readiness.
    pub fn pipe_state(&self, pipe: u32) -> Option<(usize, u32, u32)> {
        let state = self.pipes.get(pipe as usize)?.as_ref()?;
        Some((state.len, state.readers, state.writers))
    }

    fn close_pipe_end(&mut self, pipe: u32, read: bool) -> bool {
        let Some(slot) = self.pipes.get_mut(pipe as usize) else { return false };
        let Some(state) = slot.as_mut() else { return false };
        if read {
            state.readers = 0;
        } else {
            state.writers = 0;
        }
        if state.readers == 0 && state.writers == 0 {
            *slot = None;
        }
        true
    }

    /// Creates a pipe and returns its (read, write) descriptions.
    pub fn create_pipe(&mut self) -> Result<(DescId, DescId), i64> {
        let index = match self.pipes.iter().position(Option::is_none) {
            Some(index) => index,
            None if self.pipes.len() < self.max_pipes => {
                self.pipes.try_reserve(1).map_err(|_| tiger_protocol::abi::errno::ENOMEM)?;
                self.pipes.push(None);
                self.pipes.len() - 1
            }
            None => return Err(ENFILE),
        };
        let mut buffer = Vec::new();
        buffer.try_reserve_exact(PIPE_CAPACITY).map_err(|_| tiger_protocol::abi::errno::ENOMEM)?;
        buffer.resize(PIPE_CAPACITY, 0u8);
        self.pipes[index] = Some(Pipe { buffer: buffer.into_boxed_slice(), head: 0, len: 0, readers: 1, writers: 1 });
        let read = match self.create(Object::PipeRead { pipe: index as u32 }, O_RDONLY) {
            Ok(id) => id,
            Err(error) => {
                self.pipes[index] = None;
                return Err(error);
            }
        };
        match self.create(Object::PipeWrite { pipe: index as u32 }, O_WRONLY) {
            Ok(write) => Ok((read, write)),
            Err(error) => {
                // Dropping the read description closes its end and frees the pipe.
                self.release(read);
                self.pipes[index] = None;
                Err(error)
            }
        }
    }

    /// Bytes buffered in `pipe`.
    pub fn pipe_len(&self, pipe: u32) -> usize {
        self.pipes.get(pipe as usize).and_then(Option::as_ref).map_or(0, |p| p.len)
    }

    pub fn pipe_read(&mut self, pipe: u32, out: &mut [u8]) -> PipeIo {
        let Some(state) = self.pipes.get_mut(pipe as usize).and_then(Option::as_mut) else { return PipeIo::Eof };
        if out.is_empty() {
            return PipeIo::Done(0);
        }
        if state.len == 0 {
            return if state.writers == 0 { PipeIo::Eof } else { PipeIo::WouldBlock };
        }
        let count = out.len().min(state.len);
        for byte in out.iter_mut().take(count) {
            *byte = state.buffer[state.head];
            state.head = (state.head + 1) % PIPE_CAPACITY;
        }
        state.len -= count;
        PipeIo::Done(count)
    }

    /// A write of at most [`PIPE_CAPACITY`] bytes is atomic: it moves all of
    /// `data` or none (`WouldBlock`). A longer write moves as much as fits.
    pub fn pipe_write(&mut self, pipe: u32, data: &[u8]) -> PipeIo {
        let Some(state) = self.pipes.get_mut(pipe as usize).and_then(Option::as_mut) else { return PipeIo::Broken };
        if state.readers == 0 {
            return PipeIo::Broken;
        }
        if data.is_empty() {
            return PipeIo::Done(0);
        }
        let free = PIPE_CAPACITY - state.len;
        if free == 0 || (data.len() <= PIPE_CAPACITY && free < data.len()) {
            return PipeIo::WouldBlock;
        }
        let count = data.len().min(free);
        let mut tail = (state.head + state.len) % PIPE_CAPACITY;
        for &byte in &data[..count] {
            state.buffer[tail] = byte;
            tail = (tail + 1) % PIPE_CAPACITY;
        }
        state.len += count;
        PipeIo::Done(count)
    }
}

/// `EPIPE` as the error a failed pipe write reports.
pub const BROKEN_PIPE: i64 = EPIPE;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FdEntry {
    pub desc: DescId,
    pub cloexec: bool,
}

/// A process's descriptor numbers.
#[derive(Clone)]
pub struct FdTable {
    entries: [Option<FdEntry>; MAX_FDS],
}

impl Default for FdTable {
    fn default() -> Self {
        Self::new()
    }
}

impl FdTable {
    pub const fn new() -> Self {
        Self { entries: [None; MAX_FDS] }
    }

    pub fn get(&self, fd: u64) -> Result<FdEntry, i64> {
        usize::try_from(fd).ok().and_then(|index| self.entries.get(index).copied().flatten()).ok_or(EBADF)
    }

    pub fn lowest_free(&self, minimum: usize) -> Option<usize> {
        (minimum..MAX_FDS).find(|&fd| self.entries[fd].is_none())
    }

    pub fn set(&mut self, fd: usize, entry: FdEntry) -> Option<FdEntry> {
        self.entries[fd].replace(entry)
    }

    pub fn take(&mut self, fd: usize) -> Option<FdEntry> {
        self.entries.get_mut(fd).and_then(Option::take)
    }

    pub fn iter(&self) -> impl Iterator<Item = (usize, FdEntry)> + '_ {
        self.entries.iter().enumerate().filter_map(|(fd, entry)| entry.map(|entry| (fd, entry)))
    }

    pub fn open_count(&self) -> usize {
        self.entries.iter().flatten().count()
    }
}

/// Creates a description and binds it to the lowest free descriptor.
pub fn open(files: &mut OpenFiles, table: &mut FdTable, object: Object, flags: u32, cloexec: bool) -> Result<usize, i64> {
    let fd = table.lowest_free(0).ok_or(EMFILE)?;
    let desc = files.create(object, flags)?;
    table.set(fd, FdEntry { desc, cloexec });
    Ok(fd)
}

/// Binds an existing description (taking a reference) to the lowest free descriptor.
pub fn bind(files: &mut OpenFiles, table: &mut FdTable, desc: DescId, cloexec: bool) -> Result<usize, i64> {
    let fd = table.lowest_free(0).ok_or(EMFILE)?;
    if !files.retain(desc) {
        return Err(EBADF);
    }
    table.set(fd, FdEntry { desc, cloexec });
    Ok(fd)
}

/// `dup`: a new descriptor, at least `minimum`, sharing the description.
pub fn dup(files: &mut OpenFiles, table: &mut FdTable, old: u64, minimum: usize) -> Result<usize, i64> {
    let entry = table.get(old)?;
    let fd = table.lowest_free(minimum).ok_or(EMFILE)?;
    if !files.retain(entry.desc) {
        return Err(EBADF);
    }
    table.set(fd, FdEntry { desc: entry.desc, cloexec: false });
    Ok(fd)
}

/// `dup2`: makes `new` refer to `old`'s description, closing what `new` held.
/// Returns the descriptor and whether a pipe changed state.
pub fn dup2(files: &mut OpenFiles, table: &mut FdTable, old: u64, new: u64) -> Result<(usize, bool), i64> {
    let entry = table.get(old)?;
    let new = usize::try_from(new).ok().filter(|&n| n < MAX_FDS).ok_or(EBADF)?;
    if new as u64 == old {
        return Ok((new, false));
    }
    if !files.retain(entry.desc) {
        return Err(EBADF);
    }
    let changed = table.set(new, FdEntry { desc: entry.desc, cloexec: false }).is_some_and(|previous| files.release(previous.desc));
    Ok((new, changed))
}

/// Closes `fd`. Returns whether a pipe changed state.
pub fn close(files: &mut OpenFiles, table: &mut FdTable, fd: u64) -> Result<bool, i64> {
    table.get(fd)?;
    let entry = table.take(fd as usize).ok_or(EBADF)?;
    Ok(files.release(entry.desc))
}

/// Closes every descriptor (process exit). Returns whether a pipe changed state.
pub fn close_all(files: &mut OpenFiles, table: &mut FdTable) -> bool {
    let mut changed = false;
    for fd in 0..MAX_FDS {
        if let Some(entry) = table.take(fd) {
            changed |= files.release(entry.desc);
        }
    }
    changed
}

/// Validates the flags of an open request. Returns them unchanged.
pub fn check_open_flags(flags: u64) -> Result<u32, i64> {
    let flags = u32::try_from(flags).map_err(|_| EINVAL)?;
    if flags & !tiger_protocol::abi::open::KNOWN != 0 || flags & O_ACCMODE == 3 {
        return Err(EINVAL);
    }
    Ok(flags)
}

/// Resolves `lseek`. `size` is the file size for `SEEK_END`.
pub fn seek_target(current: u64, size: u64, offset: i64, whence: u64) -> Result<u64, i64> {
    use tiger_protocol::abi::seek;
    let base = match whence {
        seek::SET => 0i128,
        seek::CUR => i128::from(current),
        seek::END => i128::from(size),
        _ => return Err(EINVAL),
    };
    let target = base + i128::from(offset);
    if !(0..=i128::from(i64::MAX)).contains(&target) { Err(EINVAL) } else { Ok(target as u64) }
}

/// Splits a block of NUL-terminated strings into exactly `count` entries.
/// A block that is unterminated, holds a different number of strings, or is
/// non-empty with `count == 0` is rejected.
pub fn split_block(block: &[u8], count: usize) -> Result<Vec<&[u8]>, i64> {
    if count == 0 {
        return if block.is_empty() { Ok(Vec::new()) } else { Err(EINVAL) };
    }
    if block.last() != Some(&0) {
        return Err(EINVAL);
    }
    let mut parts: Vec<&[u8]> = block[..block.len() - 1].split(|&b| b == 0).collect();
    if parts.len() != count {
        return Err(EINVAL);
    }
    parts.shrink_to_fit();
    Ok(parts)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tiger_protocol::abi::open::{O_APPEND, O_CREAT, O_NONBLOCK};
    use tiger_protocol::abi::seek;

    fn file(path: &str) -> Object {
        Object::File { path: path.into() }
    }

    #[test]
    fn descriptors_are_allocated_lowest_first_and_numbers_are_reused() {
        let mut files = OpenFiles::new();
        let mut table = FdTable::new();
        let a = open(&mut files, &mut table, file("/a"), O_RDONLY, false).unwrap();
        let b = open(&mut files, &mut table, file("/b"), O_RDONLY, false).unwrap();
        let c = open(&mut files, &mut table, file("/c"), O_RDONLY, false).unwrap();
        assert_eq!((a, b, c), (0, 1, 2));
        close(&mut files, &mut table, 1).unwrap();
        assert_eq!(open(&mut files, &mut table, file("/d"), O_RDONLY, false).unwrap(), 1, "closed number is reused first");
        assert_eq!(open(&mut files, &mut table, file("/e"), O_RDONLY, false).unwrap(), 3);
        assert_eq!(files.live(), 4);
    }

    #[test]
    fn closing_twice_and_invalid_numbers_report_ebadf() {
        let mut files = OpenFiles::new();
        let mut table = FdTable::new();
        let fd = open(&mut files, &mut table, file("/a"), O_RDONLY, false).unwrap() as u64;
        assert_eq!(close(&mut files, &mut table, fd), Ok(false));
        assert_eq!(close(&mut files, &mut table, fd), Err(EBADF));
        for bad in [64, 65, 1000, u64::MAX, 1u64 << 32] {
            assert_eq!(close(&mut files, &mut table, bad), Err(EBADF), "{bad}");
            assert_eq!(table.get(bad).unwrap_err(), EBADF);
        }
        assert_eq!(files.live(), 0, "closing the last descriptor frees the description");
    }

    #[test]
    fn the_per_process_descriptor_limit_is_enforced_and_recoverable() {
        let mut files = OpenFiles::new();
        let mut table = FdTable::new();
        for _ in 0..MAX_FDS {
            open(&mut files, &mut table, file("/a"), O_RDONLY, false).unwrap();
        }
        assert_eq!(open(&mut files, &mut table, file("/a"), O_RDONLY, false), Err(EMFILE));
        assert_eq!(files.live(), MAX_FDS, "a refused open leaks no description");
        close(&mut files, &mut table, 10).unwrap();
        assert_eq!(open(&mut files, &mut table, file("/a"), O_RDONLY, false), Ok(10));
    }

    #[test]
    fn the_system_wide_description_limit_returns_enfile_without_leaking() {
        let mut files = OpenFiles::with_limits(3, 2);
        let mut tables = [FdTable::new(), FdTable::new()];
        open(&mut files, &mut tables[0], file("/a"), O_RDONLY, false).unwrap();
        open(&mut files, &mut tables[0], file("/b"), O_RDONLY, false).unwrap();
        open(&mut files, &mut tables[1], file("/c"), O_RDONLY, false).unwrap();
        assert_eq!(open(&mut files, &mut tables[1], file("/d"), O_RDONLY, false), Err(ENFILE));
        assert_eq!(tables[1].open_count(), 1);
        close_all(&mut files, &mut tables[0]);
        assert_eq!(files.live(), 1);
        open(&mut files, &mut tables[1], file("/d"), O_RDONLY, false).unwrap();
    }

    #[test]
    fn dup_shares_the_description_and_its_position() {
        let mut files = OpenFiles::new();
        let mut table = FdTable::new();
        let a = open(&mut files, &mut table, file("/a"), O_RDWR, false).unwrap();
        let b = dup(&mut files, &mut table, a as u64, 0).unwrap();
        assert_ne!(a, b);
        let id = table.get(a as u64).unwrap().desc;
        assert_eq!(table.get(b as u64).unwrap().desc, id);
        files.get_mut(id).unwrap().offset = 42;
        assert_eq!(files.get(table.get(b as u64).unwrap().desc).unwrap().offset, 42);
        assert_eq!(files.get(id).unwrap().refs(), 2);
        close(&mut files, &mut table, a as u64).unwrap();
        assert!(files.get(id).is_some(), "the description lives while any descriptor refers to it");
        close(&mut files, &mut table, b as u64).unwrap();
        assert!(files.get(id).is_none());
        assert_eq!(dup(&mut files, &mut table, 9, 0), Err(EBADF));
    }

    #[test]
    fn dup_honours_the_minimum_number_and_dup2_replaces_atomically() {
        let mut files = OpenFiles::new();
        let mut table = FdTable::new();
        let a = open(&mut files, &mut table, file("/a"), O_RDONLY, false).unwrap();
        let b = open(&mut files, &mut table, file("/b"), O_RDONLY, false).unwrap();
        assert_eq!(dup(&mut files, &mut table, a as u64, 10).unwrap(), 10);
        let old = table.get(b as u64).unwrap().desc;
        assert_eq!(dup2(&mut files, &mut table, a as u64, b as u64).unwrap(), (b, false));
        assert!(files.get(old).is_none(), "the description dup2 displaced was released");
        assert_eq!(table.get(b as u64).unwrap().desc, table.get(a as u64).unwrap().desc);
        assert_eq!(dup2(&mut files, &mut table, a as u64, a as u64).unwrap(), (a, false), "dup2(fd, fd) is a no-op");
        assert_eq!(dup2(&mut files, &mut table, 30, 5), Err(EBADF));
        assert_eq!(dup2(&mut files, &mut table, a as u64, MAX_FDS as u64), Err(EBADF));
        assert_eq!(files.get(table.get(a as u64).unwrap().desc).unwrap().refs(), 3);
    }

    #[test]
    fn a_stale_description_id_never_aliases_a_reused_slot() {
        let mut files = OpenFiles::with_limits(1, 1);
        let first = files.create(file("/a"), O_RDONLY).unwrap();
        assert!(!files.release(first));
        let second = files.create(file("/b"), O_RDONLY).unwrap();
        assert!(files.get(first).is_none(), "same slot, new generation");
        assert!(!files.retain(first));
        assert!(files.get(second).is_some());
        assert!(!files.release(first), "releasing a stale id does nothing");
        assert_eq!(files.live(), 1);
    }

    #[test]
    fn access_modes_are_reported() {
        let mut files = OpenFiles::new();
        let r = files.create(file("/a"), O_RDONLY).unwrap();
        let w = files.create(file("/a"), O_WRONLY | O_APPEND).unwrap();
        let rw = files.create(file("/a"), O_RDWR | O_CREAT).unwrap();
        assert!(files.get(r).unwrap().readable() && !files.get(r).unwrap().writable());
        assert!(!files.get(w).unwrap().readable() && files.get(w).unwrap().writable());
        assert!(files.get(rw).unwrap().readable() && files.get(rw).unwrap().writable());
    }

    #[test]
    fn open_flag_validation_rejects_unknown_bits_and_bad_access_mode() {
        assert_eq!(check_open_flags(0), Ok(0));
        assert_eq!(check_open_flags(u64::from(O_WRONLY | O_CREAT | O_APPEND)), Ok(O_WRONLY | O_CREAT | O_APPEND));
        assert_eq!(check_open_flags(3), Err(EINVAL), "access mode 3 is invalid");
        assert_eq!(check_open_flags(1 << 20), Err(EINVAL));
        assert_eq!(check_open_flags(1 << 40), Err(EINVAL));
    }

    #[test]
    fn lseek_arithmetic_is_checked() {
        assert_eq!(seek_target(10, 100, 5, seek::SET), Ok(5));
        assert_eq!(seek_target(10, 100, -3, seek::CUR), Ok(7));
        assert_eq!(seek_target(10, 100, -1, seek::END), Ok(99));
        assert_eq!(seek_target(10, 100, 50, seek::END), Ok(150), "seeking past the end is allowed");
        assert_eq!(seek_target(10, 100, -11, seek::CUR), Err(EINVAL), "negative result");
        assert_eq!(seek_target(0, 0, -1, seek::SET), Err(EINVAL));
        assert_eq!(seek_target(0, 0, 0, 9), Err(EINVAL));
        assert_eq!(seek_target(i64::MAX as u64, 0, 1, seek::CUR), Err(EINVAL), "no overflow past i64::MAX");
        assert_eq!(seek_target(0, u64::MAX, i64::MAX, seek::END), Err(EINVAL));
    }

    #[test]
    fn pipe_moves_bytes_in_order_and_wraps() {
        let mut files = OpenFiles::new();
        let (read, write) = files.create_pipe().unwrap();
        let (Object::PipeRead { pipe }, Object::PipeWrite { pipe: same }) =
            (files.get(read).unwrap().object.clone(), files.get(write).unwrap().object.clone())
        else {
            panic!("pipe ends")
        };
        assert_eq!(pipe, same);
        let mut out = [0u8; 8];
        assert_eq!(files.pipe_read(pipe, &mut out), PipeIo::WouldBlock, "empty with a live writer blocks");
        assert_eq!(files.pipe_write(pipe, b"hello"), PipeIo::Done(5));
        assert_eq!(files.pipe_read(pipe, &mut out[..3]), PipeIo::Done(3));
        assert_eq!(&out[..3], b"hel");
        // Fill across the wrap point.
        let fill = vec![7u8; PIPE_CAPACITY - 2];
        assert_eq!(files.pipe_write(pipe, &fill), PipeIo::Done(PIPE_CAPACITY - 2));
        assert_eq!(files.pipe_len(pipe), PIPE_CAPACITY);
        assert_eq!(files.pipe_write(pipe, b"x"), PipeIo::WouldBlock, "full");
        let mut all = vec![0u8; PIPE_CAPACITY];
        assert_eq!(files.pipe_read(pipe, &mut all), PipeIo::Done(PIPE_CAPACITY));
        assert_eq!(&all[..2], b"lo");
        assert!(all[2..].iter().all(|&b| b == 7));
    }

    #[test]
    fn small_pipe_writes_are_atomic_and_large_ones_make_progress() {
        let mut files = OpenFiles::new();
        let (read, _write) = files.create_pipe().unwrap();
        let Object::PipeRead { pipe } = files.get(read).unwrap().object.clone() else { panic!() };
        assert_eq!(files.pipe_write(pipe, &vec![1u8; PIPE_CAPACITY - 10]), PipeIo::Done(PIPE_CAPACITY - 10));
        assert_eq!(files.pipe_write(pipe, &[2u8; 11]), PipeIo::WouldBlock, "11 bytes do not fit, so none are written");
        assert_eq!(files.pipe_len(pipe), PIPE_CAPACITY - 10);
        assert_eq!(files.pipe_write(pipe, &[2u8; 10]), PipeIo::Done(10));
        let mut sink = vec![0u8; PIPE_CAPACITY];
        files.pipe_read(pipe, &mut sink);
        assert_eq!(files.pipe_write(pipe, &vec![3u8; PIPE_CAPACITY * 2]), PipeIo::Done(PIPE_CAPACITY), "oversize writes are partial");
    }

    #[test]
    fn closing_the_write_end_gives_eof_after_the_data_drains() {
        let mut files = OpenFiles::new();
        let mut table = FdTable::new();
        let (read, write) = files.create_pipe().unwrap();
        let r = bind(&mut files, &mut table, read, false).unwrap();
        let w = bind(&mut files, &mut table, write, false).unwrap();
        // `create_pipe` returned one reference to each; binding took a second.
        files.release(read);
        files.release(write);
        let Object::PipeRead { pipe } = files.get(read).unwrap().object.clone() else { panic!() };
        assert_eq!(files.pipe_write(pipe, b"tail"), PipeIo::Done(4));
        assert_eq!(close(&mut files, &mut table, w as u64), Ok(true), "closing a pipe end reports a state change");
        let mut out = [0u8; 16];
        assert_eq!(files.pipe_read(pipe, &mut out), PipeIo::Done(4), "buffered data is still delivered");
        assert_eq!(files.pipe_read(pipe, &mut out), PipeIo::Eof);
        assert_eq!(close(&mut files, &mut table, r as u64), Ok(true));
        assert_eq!(files.pipes_live(), 0, "a pipe with both ends closed is freed");
        assert_eq!(files.live(), 0);
    }

    #[test]
    fn writing_to_a_pipe_with_no_reader_is_a_broken_pipe() {
        let mut files = OpenFiles::new();
        let (read, write) = files.create_pipe().unwrap();
        let Object::PipeRead { pipe } = files.get(read).unwrap().object.clone() else { panic!() };
        assert!(files.release(read));
        assert_eq!(files.pipe_write(pipe, b"x"), PipeIo::Broken);
        assert_eq!(files.pipe_write(pipe, b""), PipeIo::Broken);
        assert_eq!(BROKEN_PIPE, EPIPE);
        assert!(files.release(write));
        assert_eq!(files.pipes_live(), 0);
    }

    #[test]
    fn a_shared_write_end_keeps_the_pipe_open_until_every_holder_closes() {
        let mut files = OpenFiles::new();
        let mut parent = FdTable::new();
        let mut child = FdTable::new();
        let (read, write) = files.create_pipe().unwrap();
        bind(&mut files, &mut parent, read, false).unwrap();
        let w = bind(&mut files, &mut parent, write, false).unwrap();
        files.release(read);
        files.release(write);
        // The child inherits the write end (spawn mapping).
        let inherited = bind(&mut files, &mut child, table_desc(&parent, w), false).unwrap();
        assert_eq!(close(&mut files, &mut parent, w as u64), Ok(false), "the child still holds the write end");
        let Object::PipeRead { pipe } = files.get(table_desc(&parent, 0)).unwrap().object.clone() else { panic!() };
        let mut out = [0u8; 4];
        assert_eq!(files.pipe_read(pipe, &mut out), PipeIo::WouldBlock);
        assert!(close_all(&mut files, &mut child), "child exit closes the last writer");
        assert_eq!(files.pipe_read(pipe, &mut out), PipeIo::Eof);
        let _ = inherited;
    }

    fn table_desc(table: &FdTable, fd: usize) -> DescId {
        table.get(fd as u64).unwrap().desc
    }

    #[test]
    fn pipe_table_exhaustion_is_reported_and_recovers() {
        let mut files = OpenFiles::with_limits(16, 2);
        let a = files.create_pipe().unwrap();
        let b = files.create_pipe().unwrap();
        assert_eq!(files.create_pipe().unwrap_err(), ENFILE);
        assert_eq!(files.live(), 4, "the failed attempt leaves no description behind");
        files.release(a.0);
        files.release(a.1);
        files.create_pipe().unwrap();
        let _ = b;
    }

    #[test]
    fn pipe_creation_failing_on_the_description_table_rolls_back_fully() {
        let mut files = OpenFiles::with_limits(1, 4);
        assert_eq!(files.create_pipe().unwrap_err(), ENFILE);
        assert_eq!(files.live(), 0);
        assert_eq!(files.pipes_live(), 0);
    }

    #[test]
    fn close_all_releases_everything_and_reports_pipe_wakeups() {
        let mut files = OpenFiles::new();
        let mut table = FdTable::new();
        open(&mut files, &mut table, file("/a"), O_RDONLY, false).unwrap();
        let (r, w) = files.create_pipe().unwrap();
        bind(&mut files, &mut table, r, false).unwrap();
        bind(&mut files, &mut table, w, false).unwrap();
        files.release(r);
        files.release(w);
        assert!(close_all(&mut files, &mut table));
        assert_eq!(table.open_count(), 0);
        assert_eq!(files.live(), 0);
        assert_eq!(files.pipes_live(), 0);
        assert!(!close_all(&mut files, &mut table), "nothing left to release");
    }

    #[test]
    fn nonblocking_flag_is_preserved_on_the_description() {
        let mut files = OpenFiles::new();
        let id = files.create(Object::ConsoleIn, O_RDONLY | O_NONBLOCK).unwrap();
        assert_eq!(files.get(id).unwrap().flags & O_NONBLOCK, O_NONBLOCK);
        assert_eq!(files.get(id).unwrap().object.stat_kind(), kind::CHAR_DEVICE);
    }

    #[test]
    fn split_block_requires_exact_counts_and_terminators() {
        assert_eq!(split_block(b"", 0).unwrap().len(), 0);
        assert_eq!(split_block(b"a\0bc\0", 2).unwrap(), [&b"a"[..], &b"bc"[..]]);
        assert_eq!(split_block(b"\0", 1).unwrap(), [&b""[..]], "an empty string is a valid argument");
        assert_eq!(split_block(b"a\0b", 2), Err(EINVAL), "unterminated");
        assert_eq!(split_block(b"a\0b\0", 1), Err(EINVAL), "too many strings");
        assert_eq!(split_block(b"a\0", 2), Err(EINVAL), "too few strings");
        assert_eq!(split_block(b"a\0", 0), Err(EINVAL), "bytes without entries");
    }

    #[test]
    fn many_open_and_close_cycles_do_not_leak_descriptions() {
        let mut files = OpenFiles::new();
        let mut table = FdTable::new();
        for round in 0..2000 {
            let fd = open(&mut files, &mut table, file("/a"), O_RDONLY, false).unwrap();
            if round % 3 == 0 {
                let copy = dup(&mut files, &mut table, fd as u64, 0).unwrap();
                close(&mut files, &mut table, copy as u64).unwrap();
            }
            close(&mut files, &mut table, fd as u64).unwrap();
        }
        assert_eq!(files.live(), 0);
        assert_eq!(table.open_count(), 0);
    }
}
