//! Minimal safe Rust wrappers for StoatOS userspace ABI v1 (`int 0x80`).
#![no_std]

use protocol::{CreateSpec, DirRecord, Event, FileInfo, FileIo, PresentSpec};
pub use stoat_protocol as protocol;
#[cfg(all(target_os = "none", not(test)))]
mod allocator;

pub const ABI_VERSION: usize = 1;
pub mod number {
    pub const VERSION: usize = 0;
    pub const WRITE: usize = 1;
    pub const EXIT: usize = 2;
    pub const SLEEP: usize = 3;
    pub const TIME: usize = 4;
    pub const GETPID: usize = 5;
    pub const READ_FILE: usize = 6;
    pub const WRITE_FILE: usize = 7;
    pub const REMOVE: usize = 8;
    pub const SPAWN: usize = 9;
    pub const ALLOC: usize = 10;
    pub const GUI_TEXT: usize = 11;
    pub const YIELD: usize = 12;
    pub const WAIT: usize = 13;
    pub const READ_INPUT: usize = 14;
    pub const FREE: usize = 15;
    pub const WINDOW_CREATE: usize = 16;
    pub const WINDOW_DESTROY: usize = 17;
    pub const WINDOW_PRESENT: usize = 18;
    pub const WINDOW_EVENT: usize = 19;
    pub const WINDOW_TITLE: usize = 20;
    pub const CLIP_SET: usize = 21;
    pub const CLIP_GET: usize = 22;
    pub const GUI_WAIT: usize = 23;
    pub const READ_DIR: usize = 24;
    pub const STAT: usize = 25;
    pub const MKDIR: usize = 26;
    pub const PROCESS_INFO: usize = 27;
    pub const KILL: usize = 28;
    pub const SEND_INPUT: usize = 29;
    pub const LAUNCH_APP: usize = 30;
    /// ABI 1.22: start a signed installed package by id, optionally with one
    /// argument. The caller needs the LAUNCH capability.
    pub const LAUNCH_PACKAGE: usize = 137;
    pub const LAUNCH_ARG: usize = 31;
    pub const POWER: usize = 32;
    pub const SYSTEM_INFO: usize = 33;
    pub const READ_AT: usize = 34;
    pub const WRITE_AT: usize = 35;
    pub const TRUNCATE: usize = 36;
    pub const RENAME: usize = 37;
    pub const SYNC: usize = 38;
    pub const WINDOW_CANCEL_CLOSE: usize = 39;
    pub const SETTINGS_GET: usize = 40;
    pub const SETTINGS_SET: usize = 41;
    pub const SET_WALLPAPER: usize = 138;
    pub const PROCESS_MESSAGES: usize = 42;
    pub const SURFACE_MAP: usize = 43;
    pub const SURFACE_PRESENT: usize = 44;
    pub const SURFACE_UNMAP: usize = 45;
    pub const THREAD_CREATE: usize = 46;
    pub const THREAD_EXIT: usize = 47;
    pub const THREAD_JOIN: usize = 48;
    pub const GETTID: usize = 49;
    pub const FUTEX_WAIT: usize = 50;
    pub const FUTEX_WAKE: usize = 51;
    /// Calibrated elapsed microseconds; PIT resolution when TSC is unavailable.
    pub const MONOTONIC_US: usize = 52;
    pub const MEMORY_INFO: usize = 53;
    /// Begin a validated cross-window file drag owned by the caller's window.
    pub const DRAG_BEGIN: usize = 54;
    /// Read the payload of a drag that entered (or dropped on) this window.
    pub const DRAG_GET: usize = 55;
    /// Cancel a drag the caller started.
    pub const DRAG_CANCEL: usize = 56;
    // ABI 1.1 (see `protocol::abi` and docs/ABI.md).
    pub const ABI_INFO: usize = 57;
    pub const OPEN: usize = 58;
    pub const CLOSE: usize = 59;
    pub const READ: usize = 60;
    /// WRITE (1) is the ABI 1.0 console write; this is the descriptor write.
    pub const FD_WRITE: usize = 61;
    pub const LSEEK: usize = 62;
    pub const FSTAT: usize = 63;
    pub const DUP: usize = 64;
    pub const DUP2: usize = 65;
    pub const READDIR: usize = 66;
    pub const SPAWNV: usize = 67;
    /// ABI 1.13: start a child under a kernel-enforced sandbox policy.
    pub const SANDBOX_SPAWN: usize = 112;
    pub const CHDIR: usize = 68;
    pub const GETCWD: usize = 69;
    pub const PIPE: usize = 70;
    pub const CLOCK_GETTIME: usize = 71;
    pub const FCNTL: usize = 72;
    /// ABI 1.10: logical CPU executing the calling thread.
    pub const GETCPU: usize = 118;
    /// CPU microseconds consumed by the calling process.
    pub const CPU_TIME: usize = 139;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Error(pub i64);
pub type Result<T> = core::result::Result<T, Error>;

/// Invoke the ABI directly. Prefer the typed wrappers below.
///
/// # Safety
/// All passed user buffers must remain valid for the complete call and obey
/// the operation's read/write aliasing requirements. Invalid-pointer tests may
/// deliberately pass unmapped addresses, which the kernel must reject.
#[inline(always)]
pub unsafe fn syscall(number: usize, a: usize, b: usize, c: usize, d: usize) -> i64 {
    let result: i64;
    // SAFETY: caller provides the operation-specific pointer/aliasing contract.
    // int80 preserves GPRs other than rax; flags and memory may change.
    unsafe {
        core::arch::asm!("int 0x80", inlateout("rax") number as i64 => result,
            in("rdi") a, in("rsi") b, in("rdx") c, in("r10") d);
    }
    result
}

fn call(n: usize, a: usize, b: usize, c: usize, d: usize) -> Result<usize> {
    // SAFETY: the safe wrappers supply valid slices or scalar-only arguments.
    let value = unsafe { syscall(n, a, b, c, d) };
    if value < 0 { Err(Error(value)) } else { Ok(value as usize) }
}

pub fn version() -> Result<usize> {
    call(number::VERSION, 0, 0, 0, 0)
}
pub fn write(bytes: &[u8]) -> Result<usize> {
    call(number::WRITE, bytes.as_ptr() as usize, bytes.len(), 0, 0)
}
pub fn print(text: &str) {
    let _ = write(text.as_bytes());
}
pub fn sleep(ms: usize) -> Result<()> {
    call(number::SLEEP, ms, 0, 0, 0).map(|_| ())
}
pub fn time_ms() -> usize {
    call(number::TIME, 0, 0, 0, 0).unwrap_or(0)
}
/// Nondecreasing elapsed microseconds. A calibrated TSC supplies sub-tick
/// resolution; without it the kernel falls back to its PIT counter. Older
/// kernels without this extension fall back to the millisecond clock.
/// Measure an interval using this clock alone, rather than mixing with TIME.
pub fn time_us() -> u64 {
    call(number::MONOTONIC_US, 0, 0, 0, 0).map_or_else(|_| (time_ms() as u64).saturating_mul(1000), |us| us as u64)
}
/// Successful heap allocations in this process. The application runner uses it
/// to prove that a paint path does not allocate after its warm-up frames.
#[cfg(all(target_os = "none", not(test)))]
pub fn allocation_count() -> u64 {
    allocator::allocation_count()
}

/// Host builds have no userspace allocator; the paint-budget check only runs in
/// the guest.
#[cfg(any(not(target_os = "none"), test))]
pub fn allocation_count() -> u64 {
    0
}

/// Committed memory belonging to the calling process. Shared surfaces are
/// excluded, and heap_bytes includes reserved allocator arenas.
pub fn memory_info() -> Result<protocol::MemoryInfo> {
    let mut bytes = [0; protocol::MEMORY_INFO_BYTES];
    call(number::MEMORY_INFO, bytes.as_mut_ptr() as usize, bytes.len(), 0, 0)?;
    Ok(protocol::MemoryInfo::from_bytes(&bytes))
}
pub fn pid() -> usize {
    call(number::GETPID, 0, 0, 0, 0).unwrap_or(0)
}

/// CPU microseconds consumed by this process, including system time. Host
/// tests have no kernel and get zero.
pub fn cpu_time_us() -> u64 {
    #[cfg(all(target_os = "none", not(test)))]
    {
        call(number::CPU_TIME, 0, 0, 0, 0).unwrap_or(0) as u64
    }
    #[cfg(any(not(target_os = "none"), test))]
    {
        0
    }
}

/// Logical CPU index executing the calling thread. This is the kernel's stable
/// per-CPU slot, so a test can prove that two threads ran on different
/// processors rather than inferring it from timing.
pub fn cpu_index() -> usize {
    call(number::GETCPU, 0, 0, 0, 0).unwrap_or(0)
}
pub fn yield_now() {
    let _ = call(number::YIELD, 0, 0, 0, 0);
}
pub fn wait(pid: usize) -> Result<usize> {
    call(number::WAIT, pid, 0, 0, 0)
}
pub fn read_file(path: &str, output: &mut [u8]) -> Result<usize> {
    call(number::READ_FILE, path.as_ptr() as usize, path.len(), output.as_mut_ptr() as usize, output.len())
}
pub fn write_file(path: &str, contents: &[u8]) -> Result<usize> {
    call(number::WRITE_FILE, path.as_ptr() as usize, path.len(), contents.as_ptr() as usize, contents.len())
}
pub fn remove(path: &str) -> Result<()> {
    call(number::REMOVE, path.as_ptr() as usize, path.len(), 0, 0).map(|_| ())
}
pub fn spawn(path: &str) -> Result<usize> {
    call(number::SPAWN, path.as_ptr() as usize, path.len(), 0, 0)
}
pub fn gui_text(text: &str) -> Result<()> {
    call(number::GUI_TEXT, text.as_ptr() as usize, text.len(), 0, 0).map(|_| ())
}
pub fn read_input(output: &mut [u8]) -> Result<usize> {
    call(number::READ_INPUT, output.as_mut_ptr() as usize, output.len(), 0, 0)
}

pub fn window_create(spec: &CreateSpec) -> Result<usize> {
    spec.validate().map_err(|_| Error(-22))?;
    call(number::WINDOW_CREATE, spec as *const _ as usize, core::mem::size_of::<CreateSpec>(), 0, 0)
}
pub fn window_destroy(handle: usize) -> Result<()> {
    call(number::WINDOW_DESTROY, handle, 0, 0, 0).map(|_| ())
}
/// Cancel the shell's pending close deadline while presenting a save dialog.
pub fn window_cancel_close(handle: usize) -> Result<()> {
    call(number::WINDOW_CANCEL_CLOSE, handle, 0, 0, 0).map(|_| ())
}
/// The source slice is borrowed for the complete copy; it is never mapped into the kernel compositor.
pub fn window_present(handle: usize, x: u32, y: u32, width: u32, height: u32, stride: u32, pixels: &[u32]) -> Result<()> {
    let byte_len = pixels.len().checked_mul(4).ok_or(Error(-22))?;
    let spec = PresentSpec {
        x,
        y,
        w: width,
        h: height,
        stride,
        format: protocol::ARGB8888,
        pixels: pixels.as_ptr() as u64,
        byte_len: byte_len as u64,
    };
    spec.validate(protocol::MAX_WIDTH, protocol::MAX_HEIGHT).map_err(|_| Error(-22))?;
    call(number::WINDOW_PRESENT, handle, &spec as *const _ as usize, core::mem::size_of::<PresentSpec>(), 0).map(|_| ())
}
/// Asks the kernel to back `handle`'s window with shared-memory buffers and
/// maps them into this process (or, if already mapped, returns the current
/// mapping, picking up a new one after a resize). The reply is checked for
/// consistency before it is returned, so a caller can index the buffers it
/// describes.
pub fn surface_map(handle: usize) -> Result<protocol::SurfaceInfo> {
    let mut raw = [0u8; protocol::SURFACE_INFO_BYTES];
    call(number::SURFACE_MAP, handle, raw.as_mut_ptr() as usize, raw.len(), 0)?;
    let info = protocol::SurfaceInfo::from_bytes(&raw);
    if info.is_consistent() { Ok(info) } else { Err(Error(-5)) }
}
/// Finishes the buffer named in `request` and makes it the one on screen.
/// Returns the buffer to draw into next (0 or 1), or [`protocol::SURFACE_STALE`]
/// when the mapping predates a resize and nothing was presented.
pub fn surface_present(handle: usize, request: &protocol::SurfacePresent) -> Result<i64> {
    let raw = request.to_bytes();
    // SAFETY: `raw` is a live local array of the size the call is told.
    let value = unsafe { syscall(number::SURFACE_PRESENT, handle, raw.as_ptr() as usize, raw.len(), 0) };
    if value < 0 { Err(Error(value)) } else { Ok(value) }
}
/// Returns the window to the copying path and unmaps the shared buffers.
pub fn surface_unmap(handle: usize) -> Result<()> {
    call(number::SURFACE_UNMAP, handle, 0, 0, 0).map(|_| ())
}
pub fn window_event(handle: usize) -> Result<Option<Event>> {
    let mut event = Event::default();
    match call(number::WINDOW_EVENT, handle, &mut event as *mut _ as usize, core::mem::size_of::<Event>(), 0)? {
        0 => Ok(None),
        1 => Ok(Some(event)),
        _ => Err(Error(-5)),
    }
}
pub fn window_title(handle: usize, title: &str) -> Result<()> {
    if title.len() >= protocol::TITLE_CAPACITY || title.as_bytes().contains(&0) {
        return Err(Error(-22));
    }
    call(number::WINDOW_TITLE, handle, title.as_ptr() as usize, title.len(), 0).map(|_| ())
}
pub fn gui_wait(handle: usize, timeout_ms: usize) -> Result<()> {
    call(number::GUI_WAIT, handle, timeout_ms, 0, 0).map(|_| ())
}
pub fn clipboard_set(text: &str) -> Result<()> {
    call(number::CLIP_SET, text.as_ptr() as usize, text.len(), 0, 0).map(|_| ())
}
pub fn clipboard_get(output: &mut [u8]) -> Result<usize> {
    call(number::CLIP_GET, output.as_mut_ptr() as usize, output.len(), 0, 0)
}
/// Starts a cross-window drag from `window`. The payload is validated by the
/// kernel and copied into kernel memory; no pointer into this process survives.
pub fn drag_begin(window: usize, payload: &str, copy: bool) -> Result<()> {
    let operation = if copy { protocol::TRANSFER_COPY } else { protocol::TRANSFER_MOVE };
    call(number::DRAG_BEGIN, window, payload.as_ptr() as usize, payload.len(), operation as usize).map(|_| ())
}
/// Reads a drag payload for `window` into `output`. Fails when the drag did not
/// target this window or the buffer is too small.
pub fn drag_get(window: usize, output: &mut [u8]) -> Result<usize> {
    call(number::DRAG_GET, window, output.as_mut_ptr() as usize, output.len(), 0)
}
pub fn drag_cancel(window: usize) -> Result<()> {
    call(number::DRAG_CANCEL, window, 0, 0, 0).map(|_| ())
}
pub fn read_dir(path: &str, output: &mut [DirRecord]) -> Result<usize> {
    let capacity = core::mem::size_of_val(output);
    if capacity > protocol::MAX_FILE_IO {
        return Err(Error(-22));
    }
    let bytes = call(number::READ_DIR, path.as_ptr() as usize, path.len(), output.as_mut_ptr() as usize, capacity)?;
    if bytes > capacity || bytes % core::mem::size_of::<DirRecord>() != 0 {
        return Err(Error(-5));
    }
    Ok(bytes / core::mem::size_of::<DirRecord>())
}

/// Reads one page of a directory listing. `offset` is a byte offset into the
/// 272-byte record sequence and must be a multiple of `size_of::<DirRecord>()`.
/// Returns the number of records written; zero means the end of the listing.
pub fn read_dir_page(path: &str, offset: u64, output: &mut [DirRecord]) -> Result<usize> {
    let bytes = core::mem::size_of_val(output);
    // SAFETY: `DirRecord` is repr(C) and contains only integers and bytes, so
    // every bit pattern is valid; u8 has the weakest alignment. The slice
    // covers exactly `output`, and the kernel only writes complete records.
    let raw = unsafe { core::slice::from_raw_parts_mut(output.as_mut_ptr() as *mut u8, bytes) };
    let written = read_at(path, offset, raw)?;
    let record = core::mem::size_of::<DirRecord>();
    if written > bytes || written % record != 0 {
        return Err(Error(-5));
    }
    Ok(written / record)
}
pub fn stat(path: &str) -> Result<FileInfo> {
    let mut info = FileInfo::default();
    call(number::STAT, path.as_ptr() as usize, path.len(), &mut info as *mut _ as usize, core::mem::size_of::<FileInfo>())?;
    Ok(info)
}
pub fn mkdir(path: &str) -> Result<()> {
    call(number::MKDIR, path.as_ptr() as usize, path.len(), 0, 0).map(|_| ())
}
pub fn process_info(output: &mut [u8]) -> Result<usize> {
    call(number::PROCESS_INFO, output.as_mut_ptr() as usize, output.len(), 0, 0)
}
pub fn system_info(output: &mut [u8]) -> Result<usize> {
    call(number::SYSTEM_INFO, output.as_mut_ptr() as usize, output.len(), 0, 0)
}
pub fn kill(pid: usize) -> Result<()> {
    call(number::KILL, pid, 0, 0, 0).map(|_| ())
}
pub fn send_input(pid: usize, bytes: &[u8]) -> Result<usize> {
    call(number::SEND_INPUT, pid, bytes.as_ptr() as usize, bytes.len(), 0)
}
pub fn launch_app(kind: usize, arg: Option<&str>) -> Result<usize> {
    let arg = arg.unwrap_or("");
    call(number::LAUNCH_APP, kind, arg.as_ptr() as usize, arg.len(), 0)
}
/// Starts an installed package by id, optionally passing one argument.
/// Requires the LAUNCH capability; the package itself still receives none.
pub fn launch_package(id: &str, arg: Option<&str>) -> Result<usize> {
    let arg = arg.unwrap_or("");
    call(number::LAUNCH_PACKAGE, id.as_ptr() as usize, id.len(), arg.as_ptr() as usize, arg.len())
}
/// Posts a desktop notification (ABI 1.3, call 89). The kernel limits how many
/// a system may show, so a refused or dropped notice is not an error worth acting on.
pub fn notify(title: &str, message: &str) -> Result<()> {
    call(89, title.as_ptr() as usize, title.len(), message.as_ptr() as usize, message.len()).map(|_| ())
}
pub fn launch_arg(output: &mut [u8]) -> Result<usize> {
    call(number::LAUNCH_ARG, output.as_mut_ptr() as usize, output.len(), 0, 0)
}
/// Reads the desktop settings in force as `key=value` config text.
pub fn settings_get(output: &mut [u8]) -> Result<usize> {
    call(number::SETTINGS_GET, output.as_mut_ptr() as usize, output.len(), 0, 0)
}
/// Submits new desktop settings (requires the SETTINGS capability). Returns the
/// revision number the change will be announced with.
pub fn settings_set(text: &str) -> Result<usize> {
    call(number::SETTINGS_SET, text.as_ptr() as usize, text.len(), 0, 0)
}
/// Makes a baseline JPEG the desktop wallpaper (requires the WALLPAPER
/// capability). The kernel copies the file into the user's wallpaper slot, so
/// later edits or deletion of the source do not break the desktop.
pub fn set_wallpaper(path: &str) -> Result<usize> {
    call(number::SET_WALLPAPER, path.as_ptr() as usize, path.len(), 0, 0)
}
/// Status lines graphical processes published with GUI_TEXT, as records of
/// `pid`, newline, message, then the ASCII record separator 0x1E.
pub fn process_messages(output: &mut [u8]) -> Result<usize> {
    call(number::PROCESS_MESSAGES, output.as_mut_ptr() as usize, output.len(), 0, 0)
}
pub fn power(reboot: bool) -> Result<()> {
    call(number::POWER, usize::from(reboot), 0, 0, 0).map(|_| ())
}
pub fn read_at(path: &str, offset: u64, output: &mut [u8]) -> Result<usize> {
    if output.len() > protocol::MAX_FILE_IO {
        return Err(Error(-22));
    }
    let request = FileIo {
        path: path.as_ptr() as u64,
        path_len: path.len() as u64,
        offset,
        buffer: output.as_mut_ptr() as u64,
        length: output.len() as u64,
        flags: 0,
    };
    call(number::READ_AT, &request as *const _ as usize, core::mem::size_of::<FileIo>(), 0, 0)
}
pub fn write_at(path: &str, offset: u64, bytes: &[u8]) -> Result<usize> {
    if bytes.len() > protocol::MAX_FILE_IO {
        return Err(Error(-22));
    }
    let request = FileIo {
        path: path.as_ptr() as u64,
        path_len: path.len() as u64,
        offset,
        buffer: bytes.as_ptr() as u64,
        length: bytes.len() as u64,
        flags: 0,
    };
    call(number::WRITE_AT, &request as *const _ as usize, core::mem::size_of::<FileIo>(), 0, 0)
}
pub fn truncate(path: &str, length: u64) -> Result<()> {
    call(number::TRUNCATE, path.as_ptr() as usize, path.len(), length as usize, 0).map(|_| ())
}
pub fn rename(from: &str, to: &str) -> Result<()> {
    call(number::RENAME, from.as_ptr() as usize, from.len(), to.as_ptr() as usize, to.len()).map(|_| ())
}
pub fn sync() -> Result<()> {
    call(number::SYNC, 0, 0, 0, 0).map(|_| ())
}

/// An owned page allocation. Dropping it releases its physical memory.
pub struct Pages {
    address: usize,
    pages: usize,
}
impl Pages {
    pub fn allocate(pages: usize) -> Result<Self> {
        if pages == 0 || pages > 4096 {
            return Err(Error(-22));
        }
        let address = call(number::ALLOC, pages, 0, 0, 0)?;
        Ok(Self { address, pages })
    }
    pub fn as_slice(&self) -> &[u8] {
        // SAFETY: ALLOC supplied these private mapped pages until Drop.
        unsafe { core::slice::from_raw_parts(self.address as *const u8, self.pages * 4096) }
    }
    pub fn as_mut_slice(&mut self) -> &mut [u8] {
        // SAFETY: exclusive borrow of the owned allocation; no shared aliases.
        unsafe { core::slice::from_raw_parts_mut(self.address as *mut u8, self.pages * 4096) }
    }
}
impl Drop for Pages {
    fn drop(&mut self) {
        let _ = call(number::FREE, self.address, self.pages, 0, 0);
    }
}

pub fn exit(code: usize) -> ! {
    let _ = call(number::EXIT, code, 0, 0, 0);
    loop {
        core::hint::spin_loop();
    }
}

/// Native threads, TLS and ordinary process-wide exit. A process's threads
/// share one address space, heap and window set; each has a private user stack
/// and an FS-relative initial-exec TLS image supplied by the ELF loader.
pub mod thread {
    use super::{Result, call, number};

    /// Creates a thread starting at `entry(arg)`. The entry function must not
    /// return; [`super::thread::exit`] unwinds it through the kernel.
    pub fn spawn(entry: extern "C" fn(usize) -> !, arg: usize) -> Result<usize> {
        call(number::THREAD_CREATE, entry as usize, arg, 0, 0)
    }

    /// Ends only the calling thread. The last thread ends the process with
    /// `status`; use [`super::exit`] to end every thread immediately.
    pub fn exit(status: usize) -> ! {
        // SAFETY: the kernel validates no pointers for THREAD_EXIT and never
        // returns from it while the thread remains live.
        let _ = unsafe { super::syscall(number::THREAD_EXIT, status & 255, 0, 0, 0) };
        loop {
            core::hint::spin_loop();
        }
    }

    /// Waits for a sibling thread and returns its exit status. The target's
    /// stack and TLS mappings are released before this call returns.
    pub fn join(tid: usize) -> Result<usize> {
        call(number::THREAD_JOIN, tid, 0, 0, 0)
    }

    pub fn current() -> usize {
        call(number::GETTID, 0, 0, 0, 0).unwrap_or(0)
    }

    pub fn yield_now() {
        super::yield_now();
    }
}

pub mod futex {
    use super::{Error, Result, call, number};
    use core::sync::atomic::AtomicU32;

    /// Sleeps while `word == expected`. `timeout_ms == 0` means no timeout.
    /// Returns `-11` if the value changed before the kernel checked it and
    /// `-110` on timeout.
    pub fn wait(word: &AtomicU32, expected: u32, timeout_ms: usize) -> Result<()> {
        call(number::FUTEX_WAIT, word as *const _ as usize, expected as usize, timeout_ms, 0).map(|_| ())
    }

    /// Wakes at most `count` waiters (`0` = all) on `word`.
    pub fn wake(word: &AtomicU32, count: usize) -> Result<usize> {
        call(number::FUTEX_WAKE, word as *const _ as usize, count, 0, 0)
    }

    pub fn wait_forever(word: &AtomicU32, expected: u32) -> Result<()> {
        wait(word, expected, 0)
    }

    pub fn wake_all(word: &AtomicU32) -> Result<usize> {
        wake(word, 0)
    }

    pub const TIMED_OUT: i64 = -110;
    pub fn timed_out(error: Error) -> bool {
        error.0 == TIMED_OUT
    }
}

pub mod sync {
    use crate::{Error, futex};
    use core::cell::UnsafeCell;
    use core::hint::spin_loop;
    use core::ops::{Deref, DerefMut};
    use core::sync::atomic::{AtomicU32, Ordering};

    /// A futex-backed mutex. State 1 is held without waiters and state 2 is
    /// held with waiters, so an unlock wakes exactly the sleepers it must.
    pub struct Mutex<T> {
        state: AtomicU32,
        value: UnsafeCell<T>,
    }
    // SAFETY: the futex state serialises all access to `value`.
    unsafe impl<T: Send> Sync for Mutex<T> {}
    // SAFETY: ownership of T moves with the mutex.
    unsafe impl<T: Send> Send for Mutex<T> {}

    impl<T> Mutex<T> {
        pub const fn new(value: T) -> Self {
            Self { state: AtomicU32::new(0), value: UnsafeCell::new(value) }
        }

        pub fn lock(&self) -> MutexGuard<'_, T> {
            self.lock_raw();
            MutexGuard { mutex: self }
        }

        fn lock_raw(&self) {
            if self.state.compare_exchange(0, 1, Ordering::Acquire, Ordering::Relaxed).is_ok() {
                return;
            }
            loop {
                // A contended owner must keep state 2 after acquiring: other
                // waiters may still be asleep, and its unlock must pass the
                // wake to one of them. Reacquiring as state 1 loses that chain.
                if self.state.swap(2, Ordering::Acquire) == 0 {
                    return;
                }
                let _ = futex::wait_forever(&self.state, 2);
            }
        }

        pub fn try_lock(&self) -> Option<MutexGuard<'_, T>> {
            self.state.compare_exchange(0, 1, Ordering::Acquire, Ordering::Relaxed).is_ok().then_some(MutexGuard { mutex: self })
        }

        fn unlock_raw(&self) {
            if self.state.swap(0, Ordering::Release) == 2 {
                let _ = futex::wake(&self.state, 1);
            }
        }

        fn relock_raw(&self) {
            self.lock_raw();
        }
    }

    pub struct MutexGuard<'a, T> {
        mutex: &'a Mutex<T>,
    }
    impl<T> Deref for MutexGuard<'_, T> {
        type Target = T;
        fn deref(&self) -> &T {
            // SAFETY: the guard proves exclusive access.
            unsafe { &*self.mutex.value.get() }
        }
    }
    impl<T> DerefMut for MutexGuard<'_, T> {
        fn deref_mut(&mut self) -> &mut T {
            // SAFETY: the guard proves exclusive access.
            unsafe { &mut *self.mutex.value.get() }
        }
    }
    impl<T> Drop for MutexGuard<'_, T> {
        fn drop(&mut self) {
            self.mutex.unlock_raw();
        }
    }

    /// A condition variable whose sequence word is also its futex key. A
    /// waiter observes the sequence before unlocking, so a notification that
    /// races the unlock still changes the word and prevents a lost wake-up.
    pub struct Condvar {
        sequence: AtomicU32,
    }
    impl Condvar {
        pub const fn new() -> Self {
            Self { sequence: AtomicU32::new(0) }
        }

        pub fn wait<T>(&self, guard: &mut MutexGuard<'_, T>) {
            let observed = self.sequence.load(Ordering::Acquire);
            guard.mutex.unlock_raw();
            let _ = futex::wait_forever(&self.sequence, observed);
            guard.mutex.relock_raw();
        }

        /// Waits until notified or `timeout_ms` elapses. The guard is locked
        /// again on every path. Returns false on timeout.
        pub fn wait_timeout<T>(&self, guard: &mut MutexGuard<'_, T>, timeout_ms: usize) -> bool {
            let observed = self.sequence.load(Ordering::Acquire);
            guard.mutex.unlock_raw();
            let result = futex::wait(&self.sequence, observed, timeout_ms);
            guard.mutex.relock_raw();
            !matches!(result, Err(Error(-110)))
        }

        pub fn notify_one(&self) {
            self.sequence.fetch_add(1, Ordering::Release);
            let _ = futex::wake(&self.sequence, 1);
        }

        pub fn notify_all(&self) {
            self.sequence.fetch_add(1, Ordering::Release);
            let _ = futex::wake_all(&self.sequence);
        }
    }
    impl Default for Condvar {
        fn default() -> Self {
            Self::new()
        }
    }

    pub fn spin_hint() {
        spin_loop();
    }
}

pub mod time {
    pub use core::time::Duration;

    #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
    pub struct Instant(u64);
    impl Instant {
        pub fn now() -> Self {
            Self(super::time_us())
        }
        pub fn elapsed(&self) -> Duration {
            Duration::from_micros(super::time_us().saturating_sub(self.0))
        }
        pub fn duration_since(&self, earlier: Instant) -> Duration {
            Duration::from_micros(self.0.saturating_sub(earlier.0))
        }
    }
    pub fn sleep(duration: Duration) {
        let ms = sleep_millis(duration);
        let _ = super::sleep(ms);
    }

    fn sleep_millis(duration: Duration) -> usize {
        duration.as_nanos().div_ceil(1_000_000).min(86_400_000) as usize
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn intervals_retain_sub_millisecond_precision() {
            assert_eq!(Instant(1_000_007).duration_since(Instant(1_000_001)), Duration::from_micros(6));
            assert_eq!(Instant(2_010_000).duration_since(Instant(1_000_000)), Duration::from_micros(1_010_000));
            assert_eq!(Instant(1).duration_since(Instant(2)), Duration::ZERO);
        }

        #[test]
        fn sleep_rounds_up_to_the_scheduler_resolution() {
            assert_eq!(sleep_millis(Duration::ZERO), 0);
            assert_eq!(sleep_millis(Duration::from_nanos(1)), 1);
            assert_eq!(sleep_millis(Duration::from_micros(1000)), 1);
            assert_eq!(sleep_millis(Duration::from_micros(1001)), 2);
            assert_eq!(sleep_millis(Duration::MAX), 86_400_000);
        }
    }
}

pub mod process {
    pub use super::{exit, pid, spawn, wait};
}

pub mod fs {
    pub use super::{mkdir, read_at, read_dir, read_file, remove, rename, stat, sync, truncate, write_at, write_file};
}

/// ABI 1.1: file descriptors, pipes, argument-carrying spawn, working
/// directory and clocks. Descriptors are small integers owned by the process;
/// descriptors 0, 1 and 2 start as the console unless the parent redirected them.
pub mod posix {
    pub use super::protocol::abi::{SpawnSpec, open};
    use super::{Error, Result, call, number, protocol::abi};

    pub const FD_MAP_ENTRY: usize = abi::FD_MAP_ENTRY_BYTES;

    pub fn abi_info() -> Result<abi::AbiInfo> {
        let mut bytes = [0u8; abi::ABI_INFO_BYTES];
        call(number::ABI_INFO, bytes.as_mut_ptr() as usize, bytes.len(), 0, 0)?;
        Ok(abi::AbiInfo::from_bytes(&bytes))
    }

    /// Opens `path` with `flags` (see [`open`]); returns the descriptor.
    pub fn open_file(path: &str, flags: u32) -> Result<usize> {
        call(number::OPEN, path.as_ptr() as usize, path.len(), flags as usize, 0)
    }

    pub fn close(fd: usize) -> Result<()> {
        call(number::CLOSE, fd, 0, 0, 0).map(|_| ())
    }

    pub fn read(fd: usize, buffer: &mut [u8]) -> Result<usize> {
        call(number::READ, fd, buffer.as_mut_ptr() as usize, buffer.len(), 0)
    }

    pub fn write(fd: usize, bytes: &[u8]) -> Result<usize> {
        call(number::FD_WRITE, fd, bytes.as_ptr() as usize, bytes.len(), 0)
    }

    pub fn lseek(fd: usize, offset: i64, whence: u64) -> Result<u64> {
        call(number::LSEEK, fd, offset as usize, whence as usize, 0).map(|position| position as u64)
    }

    pub fn dup(fd: usize) -> Result<usize> {
        call(number::DUP, fd, 0, 0, 0)
    }

    pub fn dup2(old: usize, new: usize) -> Result<usize> {
        call(number::DUP2, old, new, 0, 0)
    }

    /// Creates a pipe and returns `(read end, write end)`.
    pub fn pipe() -> Result<(usize, usize)> {
        let mut fds = [0i32; 2];
        call(number::PIPE, fds.as_mut_ptr() as usize, 0, 0, 0)?;
        Ok((fds[0] as usize, fds[1] as usize))
    }

    pub fn fcntl(fd: usize, command: u64, argument: usize) -> Result<usize> {
        call(number::FCNTL, fd, command as usize, argument, 0)
    }

    /// Makes reads and writes on `fd` return `-11` instead of waiting.
    pub fn set_nonblocking(fd: usize, nonblocking: bool) -> Result<()> {
        let flags = fcntl(fd, abi::fcntl::F_GETFL, 0)? as u32;
        let wanted = if nonblocking { flags | open::O_NONBLOCK } else { flags & !open::O_NONBLOCK };
        fcntl(fd, abi::fcntl::F_SETFL, wanted as usize).map(|_| ())
    }

    pub fn chdir(path: &str) -> Result<()> {
        call(number::CHDIR, path.as_ptr() as usize, path.len(), 0, 0).map(|_| ())
    }

    /// Copies the working directory (without the terminating NUL) into `buffer`.
    pub fn getcwd(buffer: &mut [u8]) -> Result<usize> {
        call(number::GETCWD, buffer.as_mut_ptr() as usize, buffer.len(), 0, 0).map(|length| length.saturating_sub(1))
    }

    /// Spawns a process from an already built request; see [`SpawnSpec`].
    ///
    /// # Safety
    /// Every pointer in `spec` must stay valid for the call and describe the
    /// lengths and counts it carries. The kernel validates them, so a mistake is
    /// an error return, not memory unsafety, but the contract is the caller's.
    pub unsafe fn spawnv_raw(spec: &SpawnSpec) -> Result<usize> {
        let bytes = spec.to_bytes();
        call(number::SPAWNV, bytes.as_ptr() as usize, bytes.len(), 0, 0)
    }

    /// Spawns a process under a kernel-enforced restricted policy rooted at
    /// `root`. The kernel validates the root (an absolute, normalised directory
    /// below `/home` or `/tmp`), gives the child no launcher capabilities and
    /// confines every path lookup, signal, process creation and network entry
    /// to the policy. The child inherits only the descriptors named in `spec`.
    ///
    /// # Safety
    /// Every pointer in `spec` must stay valid for the call and describe the
    /// lengths and counts it carries, and `root` must be a valid path string.
    pub unsafe fn sandbox_spawnv_raw(spec: &SpawnSpec, root: &str) -> Result<usize> {
        let bytes = spec.to_bytes();
        call(number::SANDBOX_SPAWN, bytes.as_ptr() as usize, bytes.len(), root.as_ptr() as usize, root.len())
    }

    /// Seconds and nanoseconds on clock 0 (wall clock) or 1 (monotonic).
    pub fn clock_gettime(clock: u64) -> Result<(i64, u32)> {
        let mut out = [0u8; 16];
        call(number::CLOCK_GETTIME, clock as usize, out.as_mut_ptr() as usize, 0, 0)?;
        let seconds = i64::from_le_bytes(out[..8].try_into().map_err(|_| Error(-22))?);
        let nanos = u64::from_le_bytes(out[8..].try_into().map_err(|_| Error(-22))?);
        Ok((seconds, nanos as u32))
    }
}

/// Declare a freestanding process entry. The kernel supplies a user stack;
/// assembly establishes the SysV call alignment before entering Rust.
#[macro_export]
macro_rules! entry {
    ($main:path) => {
        core::arch::global_asm!(
            ".global _start", ".type _start,@function", "_start:",
            "and rsp, -16", "xor ebp, ebp", "call {main}", "ud2",
            main = sym $main,
        );
    };
}

#[cfg(all(target_os = "none", not(test)))]
#[panic_handler]
fn panic(info: &core::panic::PanicInfo<'_>) -> ! {
    // Keep the diagnostic tiny: formatting machinery would grow every userspace
    // binary, and the boot image has a hard 2856 KiB module bound.
    if let Some(location) = info.location() {
        print("userspace panic at ");
        print(location.file());
        print(":");
        let mut digits = [0u8; 20];
        let mut end = digits.len();
        let mut line = location.line();
        loop {
            end -= 1;
            digits[end] = b'0' + (line % 10) as u8;
            line /= 10;
            if line == 0 {
                break;
            }
        }
        if let Ok(text) = core::str::from_utf8(&digits[end..]) {
            print(text);
        }
        print("\n");
    } else {
        print("userspace panic\n");
    }
    exit(101)
}
