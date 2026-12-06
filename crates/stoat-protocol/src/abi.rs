//! StoatOS ABI 1.1: the POSIX-style process and file-descriptor extension.
//!
//! ABI major version 1 (syscall 0 returns `1`) is unchanged. Minor version 1
//! adds the calls 57-72 below and a System V initial process stack. Existing
//! calls keep their numbers, arguments and results, so every program built
//! for ABI 1.0 keeps running. The same numbers are exported to C by
//! `userland/libc/include/stoat/syscall.h`; a host test keeps both lists equal.
//!
//! Error values are negative Linux-compatible `errno` numbers, so a C library
//! translates a failure by negating it. Open flags and `lseek` origins also
//! use the Linux x86-64 values, which keeps ported source code unchanged.

pub const ABI_MAJOR: u32 = 1;
pub const ABI_MINOR: u32 = 23;

/// Syscall numbers added by ABI 1.1.
pub mod syscall {
    pub const ABI_INFO: u64 = 57;
    pub const OPEN: u64 = 58;
    pub const CLOSE: u64 = 59;
    pub const READ: u64 = 60;
    pub const WRITE: u64 = 61;
    pub const LSEEK: u64 = 62;
    pub const FSTAT: u64 = 63;
    pub const DUP: u64 = 64;
    pub const DUP2: u64 = 65;
    pub const READDIR: u64 = 66;
    pub const SPAWNV: u64 = 67;
    pub const CHDIR: u64 = 68;
    pub const GETCWD: u64 = 69;
    pub const PIPE: u64 = 70;
    pub const CLOCK_GETTIME: u64 = 71;
    pub const FCNTL: u64 = 72;
    pub const SOCKET: u64 = 73;
    pub const BIND: u64 = 74;
    pub const CONNECT: u64 = 75;
    pub const LISTEN: u64 = 76;
    pub const ACCEPT: u64 = 77;
    pub const SEND: u64 = 78;
    pub const RECV: u64 = 79;
    pub const SENDTO: u64 = 80;
    pub const RECVFROM: u64 = 81;
    pub const SHUTDOWN: u64 = 82;
    pub const GETSOCKNAME: u64 = 83;
    pub const GETPEERNAME: u64 = 84;
    pub const SETSOCKOPT: u64 = 85;
    pub const POLL: u64 = 86;
    pub const RESOLVE: u64 = 87;
    pub const NET_INFO: u64 = 88;
    /// Posts a desktop notification (ABI 1.3).
    pub const NOTIFY: u64 = 89;
    /// Changes the protection of memory obtained from `ALLOC` (ABI 1.4).
    pub const MPROTECT: u64 = 90;
    /// Releases any page-aligned part of memory obtained from `ALLOC` (ABI 1.4).
    pub const MUNMAP: u64 = 91;
    /// Reserves anonymous, private file-backed or shared memory with demand
    /// paging (ABI 1.5).
    pub const MMAP: u64 = 92;
    /// Returns from a signal handler, restoring the saved user context (ABI 1.6).
    pub const SIGRETURN: u64 = 93;
    /// Installs a signal disposition (ABI 1.6).
    pub const SIGACTION: u64 = 94;
    /// Changes the blocked-signal mask (ABI 1.6).
    pub const SIGPROCMASK: u64 = 95;
    /// Creates or opens a named shared-memory object (ABI 1.6).
    pub const SHM_OPEN: u64 = 96;
    /// Removes a shared-memory name (ABI 1.6).
    pub const SHM_UNLINK: u64 = 97;
    /// Resizes a shared-memory object (ABI 1.6).
    pub const SHM_TRUNCATE: u64 = 98;
    /// Writes dirty shared file mapping pages back to the file (ABI 1.7).
    pub const MSYNC: u64 = 99;
    /// Flushes a regular file's dirty page-cache pages and the filesystem (ABI 1.7).
    pub const FSYNC: u64 = 100;
    /// Creates a child process with copy-on-write private memory (ABI 1.8).
    pub const FORK: u64 = 101;
    /// Creates a pair of connected local stream sockets (ABI 1.9).
    pub const SOCKETPAIR: u64 = 102;
    /// Replaces the calling process's image with a new executable (ABI 1.10).
    pub const EXECVE: u64 = 103;
    /// Sends a message and optional `SCM_RIGHTS` descriptors (ABI 1.10).
    pub const SENDMSG: u64 = 104;
    /// Receives a message and any descriptors attached to it (ABI 1.10).
    pub const RECVMSG: u64 = 105;
    /// Creates an event counter descriptor (ABI 1.11).
    pub const EVENTFD: u64 = 106;
    /// Creates an epoll instance (ABI 1.11).
    pub const EPOLL_CREATE: u64 = 107;
    /// Adds, changes or removes an interest in an epoll instance (ABI 1.11).
    pub const EPOLL_CTL: u64 = 108;
    /// Waits for ready descriptors registered with an epoll instance (ABI 1.11).
    pub const EPOLL_WAIT: u64 = 109;
    /// Fills a buffer with cryptographically secure random bytes (ABI 1.12).
    pub const GETRANDOM: u64 = 110;
    /// Discards private pages in a mapping while keeping the reservation (ABI 1.13).
    pub const MADVISE: u64 = 111;
    /// Starts a kernel-restricted child process (ABI 1.13).
    pub const SANDBOX_SPAWN: u64 = 112;
    /// Reports the caller's sandbox class, quota and file-system root (ABI 1.13).
    pub const SANDBOX_INFO: u64 = 113;
    /// Reports the entropy sources and their assessed strength (ABI 1.13).
    pub const RANDOM_INFO: u64 = 114;
    /// Waits for a child and returns a POSIX wait status (ABI 1.13).
    pub const WAIT4: u64 = 115;
    /// Advisory record and whole-file locks, non-blocking (ABI 1.14).
    pub const FILE_LOCK: u64 = 116;
    /// Registers a per-thread signal stack (ABI 1.14).
    pub const SIGALTSTACK: u64 = 117;
    /// Returns the logical CPU executing the calling thread (ABI 1.10).
    pub const GETCPU: u64 = 118;
    /// Receives a datagram and a source address with an explicit capacity (ABI 1.15).
    ///
    /// The fourth argument points to [`crate::abi::net::RECVFROM2_ADDRESS_BYTES`]
    /// bytes: `capacity: u32`, `length: u32`, then 16 address bytes. The old
    /// RECVFROM has no capacity argument, so it now rejects a non-null address
    /// rather than writing 16 bytes into a caller buffer of unknown size.
    pub const RECVFROM2: u64 = 119;

    /// ABI 1.16: the system audio mixer. `AUDIO_INFO` fills a 32-byte
    /// [`crate::abi::audio::INFO_BYTES`] record, `AUDIO_WRITE` accepts
    /// interleaved signed 16-bit stereo frames and returns a short count when
    /// the ring is full, and `AUDIO_CONTROL` sets and reads volume and mute.
    pub const AUDIO_INFO: u64 = 120;
    pub const AUDIO_WRITE: u64 = 121;
    pub const AUDIO_CONTROL: u64 = 122;

    /// ABI 1.17: resizes a private mapping, moving it to a new address when
    /// asked and when the range cannot grow in place. The pages keep their
    /// frames, so the data survives without a user-space copy.
    pub const MREMAP: u64 = 123;

    /// ABI 1.18: a descriptor that becomes readable when a timer expires.
    /// `TIMERFD_CREATE` takes a clock and flags, `TIMERFD_SETTIME` arms or
    /// disarms it from a 32-byte `itimerspec`, and `TIMERFD_GETTIME` reports the
    /// remaining time in the same layout.
    pub const TIMERFD_CREATE: u64 = 124;
    pub const TIMERFD_SETTIME: u64 = 125;
    pub const TIMERFD_GETTIME: u64 = 126;
    /// `GETSOCKOPT` reports a socket option. `SO_ERROR` returns and clears the
    /// pending socket error, the call portable runtimes use to complete a
    /// nonblocking connect (ABI 1.19).
    pub const GETSOCKOPT: u64 = 127;

    /// ABI 1.20: narrow debugging of an explicitly spawned child. These are
    /// not ptrace and do not provide attach, job control or code injection.
    /// `TRACE_SPAWN` takes the SPAWNV request block; `TRACE_WAIT` fills one
    /// 64-byte [`crate::abi::debug::STOP_BYTES`] record; `TRACE_CONTINUE`
    /// takes `(pid, signal)`; `TRACE_STEP` takes `(pid, 0)`; `TRACE_GETREGS`
    /// fills the 192-byte register record; `TRACE_READ_MEM` reads
    /// `(pid, address, buffer, length)` only while stopped; `TRACE_BREAK`
    /// takes `(pid, address, operation)`; `TRACE_KILL` takes `(pid, 0)`.
    pub const TRACE_SPAWN: u64 = 128;
    pub const TRACE_WAIT: u64 = 129;
    pub const TRACE_CONTINUE: u64 = 130;
    pub const TRACE_STEP: u64 = 131;
    pub const TRACE_GETREGS: u64 = 132;
    pub const TRACE_READ_MEM: u64 = 133;
    pub const TRACE_BREAK: u64 = 134;
    pub const TRACE_KILL: u64 = 135;

    /// ABI 1.21: install the real IA32_GS_BASE for the calling thread. Used by
    /// Windows PE runtimes to point GS at a TEB so `gs:[0x58]` TLS indexing
    /// works on genuine instructions. Zero clears it.
    pub const SET_GS_BASE: u64 = 136;

    /// ABI 1.22: launch an installed package by id, with an optional argument.
    /// Requires the same LAUNCH capability as `LAUNCH_APP`; the launched
    /// package still runs with no capabilities of its own.
    pub const LAUNCH_PACKAGE: u64 = 137;

    /// ABI 1.23: make a picture the desktop wallpaper. `path` names a baseline
    /// JPEG the caller can read; the kernel validates and copies it to the
    /// user's wallpaper file, then applies it through the desktop settings.
    /// Requires the WALLPAPER capability.
    pub const SET_WALLPAPER: u64 = 138;

    /// Every ABI 1.x call with its C-header name, for the consistency test.
    pub const ALL: [(&str, u64); 82] = [
        ("ABI_INFO", ABI_INFO),
        ("OPEN", OPEN),
        ("CLOSE", CLOSE),
        ("READ", READ),
        ("WRITE", WRITE),
        ("LSEEK", LSEEK),
        ("FSTAT", FSTAT),
        ("DUP", DUP),
        ("DUP2", DUP2),
        ("READDIR", READDIR),
        ("SPAWNV", SPAWNV),
        ("CHDIR", CHDIR),
        ("GETCWD", GETCWD),
        ("PIPE", PIPE),
        ("CLOCK_GETTIME", CLOCK_GETTIME),
        ("FCNTL", FCNTL),
        ("SOCKET", SOCKET),
        ("BIND", BIND),
        ("CONNECT", CONNECT),
        ("LISTEN", LISTEN),
        ("ACCEPT", ACCEPT),
        ("SEND", SEND),
        ("RECV", RECV),
        ("SENDTO", SENDTO),
        ("RECVFROM", RECVFROM),
        ("SHUTDOWN", SHUTDOWN),
        ("GETSOCKNAME", GETSOCKNAME),
        ("GETPEERNAME", GETPEERNAME),
        ("SETSOCKOPT", SETSOCKOPT),
        ("POLL", POLL),
        ("RESOLVE", RESOLVE),
        ("NET_INFO", NET_INFO),
        ("NOTIFY", NOTIFY),
        ("MPROTECT", MPROTECT),
        ("MUNMAP", MUNMAP),
        ("MMAP", MMAP),
        ("SIGRETURN", SIGRETURN),
        ("SIGACTION", SIGACTION),
        ("SIGPROCMASK", SIGPROCMASK),
        ("SHM_OPEN", SHM_OPEN),
        ("SHM_UNLINK", SHM_UNLINK),
        ("SHM_TRUNCATE", SHM_TRUNCATE),
        ("MSYNC", MSYNC),
        ("FSYNC", FSYNC),
        ("FORK", FORK),
        ("SOCKETPAIR", SOCKETPAIR),
        ("EXECVE", EXECVE),
        ("SENDMSG", SENDMSG),
        ("RECVMSG", RECVMSG),
        ("EVENTFD", EVENTFD),
        ("EPOLL_CREATE", EPOLL_CREATE),
        ("EPOLL_CTL", EPOLL_CTL),
        ("EPOLL_WAIT", EPOLL_WAIT),
        ("GETRANDOM", GETRANDOM),
        ("MADVISE", MADVISE),
        ("SANDBOX_SPAWN", SANDBOX_SPAWN),
        ("SANDBOX_INFO", SANDBOX_INFO),
        ("RANDOM_INFO", RANDOM_INFO),
        ("WAIT4", WAIT4),
        ("FILE_LOCK", FILE_LOCK),
        ("SIGALTSTACK", SIGALTSTACK),
        ("GETCPU", GETCPU),
        ("RECVFROM2", RECVFROM2),
        ("AUDIO_INFO", AUDIO_INFO),
        ("AUDIO_WRITE", AUDIO_WRITE),
        ("AUDIO_CONTROL", AUDIO_CONTROL),
        ("MREMAP", MREMAP),
        ("TIMERFD_CREATE", TIMERFD_CREATE),
        ("TIMERFD_SETTIME", TIMERFD_SETTIME),
        ("TIMERFD_GETTIME", TIMERFD_GETTIME),
        ("GETSOCKOPT", GETSOCKOPT),
        ("TRACE_SPAWN", TRACE_SPAWN),
        ("TRACE_WAIT", TRACE_WAIT),
        ("TRACE_CONTINUE", TRACE_CONTINUE),
        ("TRACE_STEP", TRACE_STEP),
        ("TRACE_GETREGS", TRACE_GETREGS),
        ("TRACE_READ_MEM", TRACE_READ_MEM),
        ("TRACE_BREAK", TRACE_BREAK),
        ("TRACE_KILL", TRACE_KILL),
        ("SET_GS_BASE", SET_GS_BASE),
        ("LAUNCH_PACKAGE", LAUNCH_PACKAGE),
        ("SET_WALLPAPER", SET_WALLPAPER),
    ];
}

/// Wire contract of the ABI 1.20 child-debugging calls.
///
/// A trace belongs to exactly one explicitly spawned child. There is no attach
/// call: the tracer is the process that called `TRACE_SPAWN`, and every later
/// operation checks that identity. Breakpoints are installed by the kernel on
/// executable pages; they never change a page's protection bits.
pub mod debug {
    /// Bytes `TRACE_WAIT` writes: eight little-endian `u64` fields.
    pub const STOP_BYTES: usize = 64;
    /// Bytes `TRACE_GETREGS` writes: 24 little-endian `u64` fields.
    pub const REGS_BYTES: usize = 192;
    /// Most software breakpoints one debugged process may hold.
    pub const MAX_BREAKPOINTS: usize = 32;
    /// Largest single `TRACE_READ_MEM` transfer.
    pub const MAX_READ: usize = 4096;

    /// `TRACE_WAIT` event field.
    pub mod event {
        pub const EXIT: u64 = 0;
        /// The child has been created and has not executed an instruction.
        pub const INITIAL: u64 = 1;
        pub const BREAKPOINT: u64 = 2;
        pub const STEP: u64 = 3;
        /// A hardware fault was contained; `fault_addr` and `vector` describe it.
        pub const FAULT: u64 = 4;
    }

    /// `TRACE_BREAK` operation field.
    pub mod breakpoint {
        pub const SET: u64 = 0;
        pub const CLEAR: u64 = 1;
    }

    /// The x86 instruction that arms a software breakpoint. It is always
    /// restored before the target resumes past that instruction.
    pub const INT3: u8 = 0xcc;
    /// RFLAGS trap flag: single-step one instruction and take vector 1 (#DB).
    pub const TRAP_FLAG: u64 = 1 << 8;
}

/// Wire contract of the ABI 1.18 timer descriptors. The four `u64`s of a
/// specification are `interval_sec`, `interval_nsec`, `value_sec`, `value_nsec`,
/// the same layout as POSIX `struct itimerspec` with 64-bit fields.
pub mod timer {
    pub const CLOCK_REALTIME: u64 = 0;
    pub const CLOCK_MONOTONIC: u64 = 1;
    /// The only clock with a disciplined, suspend-free timeline in StoatOS.
    pub const SUPPORTED_CLOCK: u64 = CLOCK_MONOTONIC;
    /// `read` never blocks (the value is `O_NONBLOCK`, Linux's 0x800).
    pub const TFD_NONBLOCK: u64 = 0x800;
    /// The descriptor closes on `exec` (Linux's `O_CLOEXEC`, 0x80000).
    pub const TFD_CLOEXEC: u64 = 0x80000;
    /// `TIMERFD_SETTIME` interprets the value as an absolute deadline.
    pub const TFD_TIMER_ABSTIME: u64 = 1;
    /// Bytes of one `itimerspec` record.
    pub const SPEC_BYTES: usize = 32;
    /// Nanoseconds in one second, for validating a specification.
    pub const NANOS_PER_SEC: u64 = 1_000_000_000;
}

/// Wire contract of the ABI 1.16 audio calls. The C header and the kernel
/// build their constants from the same numbers.
pub mod audio {
    /// Bytes `AUDIO_INFO` writes: eight little-endian `u32` fields.
    pub const INFO_BYTES: usize = 32;
    /// Largest single `AUDIO_WRITE`, in bytes.
    pub const MAX_WRITE: usize = 16 * 1024;
    /// Interleaved signed 16-bit left and right.
    pub const FRAME_BYTES: usize = 4;
    pub const RATE: u32 = 48_000;
    pub const CHANNELS: u32 = 2;
    /// `AUDIO_CONTROL` argument meaning "leave this value alone".
    pub const UNCHANGED: u64 = u64::MAX;
}

/// Negative error numbers, identical to the Linux values.
pub mod errno {
    pub const EPERM: i64 = -1;
    pub const ENOENT: i64 = -2;
    pub const ESRCH: i64 = -3;
    pub const EINTR: i64 = -4;
    pub const ENOEXEC: i64 = -8;
    pub const EIO: i64 = -5;
    pub const E2BIG: i64 = -7;
    pub const EBADF: i64 = -9;
    pub const ECHILD: i64 = -10;
    pub const EAGAIN: i64 = -11;
    pub const ENOMEM: i64 = -12;
    pub const EACCES: i64 = -13;
    pub const EFAULT: i64 = -14;
    pub const EBUSY: i64 = -16;
    pub const EEXIST: i64 = -17;
    pub const ENOTDIR: i64 = -20;
    pub const EISDIR: i64 = -21;
    pub const EINVAL: i64 = -22;
    pub const ENFILE: i64 = -23;
    pub const EMFILE: i64 = -24;
    pub const ENOTTY: i64 = -25;
    pub const EFBIG: i64 = -27;
    pub const ENOSPC: i64 = -28;
    pub const ESPIPE: i64 = -29;
    pub const EROFS: i64 = -30;
    pub const EPIPE: i64 = -32;
    pub const ENAMETOOLONG: i64 = -36;
    pub const ENOLCK: i64 = -37;
    pub const ENOSYS: i64 = -38;
    pub const ENOTEMPTY: i64 = -39;
    pub const EOPNOTSUPP: i64 = -95;
    pub const ENOTSOCK: i64 = -88;
    pub const EDESTADDRREQ: i64 = -89;
    pub const EMSGSIZE: i64 = -90;
    pub const EPROTONOSUPPORT: i64 = -93;
    pub const EAFNOSUPPORT: i64 = -97;
    pub const EADDRINUSE: i64 = -98;
    pub const EADDRNOTAVAIL: i64 = -99;
    pub const ENETDOWN: i64 = -100;
    pub const ENETUNREACH: i64 = -101;
    pub const ECONNABORTED: i64 = -103;
    pub const ECONNRESET: i64 = -104;
    pub const ENOBUFS: i64 = -105;
    pub const EISCONN: i64 = -106;
    pub const ENOTCONN: i64 = -107;
    pub const ETIMEDOUT: i64 = -110;
    pub const ECONNREFUSED: i64 = -111;
    pub const EHOSTUNREACH: i64 = -113;
    pub const EALREADY: i64 = -114;
    pub const EINPROGRESS: i64 = -115;
}

/// Event-driven I/O constants (ABI 1.11), with the Linux x86-64 values so
/// ported source keeps working.
pub mod event {
    pub const EFD_SEMAPHORE: u64 = 1;
    pub const EFD_CLOEXEC: u64 = 0x8_0000;
    pub const EFD_NONBLOCK: u64 = 0x800;

    pub const EPOLL_CLOEXEC: u64 = 0x8_0000;
    pub const EPOLL_CTL_ADD: u64 = 1;
    pub const EPOLL_CTL_DEL: u64 = 2;
    pub const EPOLL_CTL_MOD: u64 = 3;

    pub const EPOLLIN: u32 = 0x001;
    pub const EPOLLOUT: u32 = 0x004;
    pub const EPOLLERR: u32 = 0x008;
    pub const EPOLLHUP: u32 = 0x010;
    pub const EPOLLRDHUP: u32 = 0x2000;
    pub const EPOLLET: u32 = 1 << 31;
    pub const EPOLLONESHOT: u32 = 1 << 30;

    pub const MAX_EPOLL_EVENTS: usize = 64;
    /// `struct epoll_event` is packed on x86-64: four status bytes and eight
    /// bytes of caller data.
    pub const EPOLL_EVENT_BYTES: usize = 12;

    /// The `poll` mask corresponding to an epoll interest set.
    pub const fn mask(events: u32) -> i16 {
        let mut result = 0i16;
        if events & EPOLLIN != 0 {
            result |= 0x001;
        }
        if events & EPOLLOUT != 0 {
            result |= 0x004;
        }
        result
    }

    /// The epoll status bits corresponding to a `poll` result.
    pub const fn from_poll(revents: i16) -> u32 {
        let mut result = 0u32;
        if revents & 0x001 != 0 {
            result |= EPOLLIN;
        }
        if revents & 0x004 != 0 {
            result |= EPOLLOUT;
        }
        if revents & 0x008 != 0 {
            result |= EPOLLERR;
        }
        if revents & 0x010 != 0 {
            result |= EPOLLHUP;
        }
        result
    }
}

/// BSD socket constants and wire sizes (Linux x86-64 values, AF_INET).
pub mod net {
    /// Generation bits of a kernel network socket id (`generation << 8 | slot`).
    /// Bit 31 of an id marks an AF_UNIX endpoint, so a network generation must
    /// stay below bit 23: with 24 bits a recycled slot eventually produced an id
    /// with bit 31 set that was routed to the wrong socket table.
    pub const SOCKET_GENERATION_MASK: u32 = 0x007f_ffff;

    /// The generation a recycled network socket slot takes next; never zero, so
    /// a never-used slot's id cannot match a freshly issued one.
    pub const fn next_socket_generation(previous: u32) -> u32 {
        let next = previous.wrapping_add(1) & SOCKET_GENERATION_MASK;
        if next == 0 { 1 } else { next }
    }

    pub const AF_INET: u16 = 2;
    pub const AF_UNIX: u16 = 1;
    pub const SOCK_STREAM: u64 = 1;
    pub const SOCK_DGRAM: u64 = 2;
    pub const SOCK_RAW: u64 = 3;
    pub const IPPROTO_ICMP: u64 = 1;
    pub const IPPROTO_TCP: u64 = 6;
    pub const IPPROTO_UDP: u64 = 17;
    pub const SOCKADDR_IN_BYTES: usize = 16;
    /// `struct stoat_recvfrom2`: capacity, written length, then a full
    /// `sockaddr_in`. The capacity is read before the kernel writes anything.
    pub const RECVFROM2_ADDRESS_BYTES: usize = 24;
    pub const POLLFD_BYTES: usize = 8;
    pub const POLLIN: i16 = 1;
    pub const POLLOUT: i16 = 4;
    pub const POLLERR: i16 = 8;
    pub const POLLHUP: i16 = 16;
    pub const POLLNVAL: i16 = 32;
    pub const SHUT_RD: u64 = 0;
    pub const SHUT_WR: u64 = 1;
    pub const SHUT_RDWR: u64 = 2;
    /// `msg_flags` bits and `sendmsg`/`recvmsg` flags (Linux values).
    pub const MSG_CTRUNC: u32 = 0x08;
    pub const MSG_DONTWAIT: u32 = 0x40;
    pub const MSG_NOSIGNAL: u32 = 0x4000;
    pub const SOL_SOCKET_LEVEL: i32 = 1;
    pub const SCM_RIGHTS: i32 = 1;
    /// `struct msghdr` and `struct iovec` on x86-64, and the ancillary header.
    pub const MSGHDR_BYTES: usize = 56;
    pub const IOVEC_BYTES: usize = 16;
    pub const CMSG_HEADER_BYTES: usize = 16;
    pub const MAX_IOV: usize = 8;
    /// Descriptors one `sendmsg` may carry (Linux allows 253; the receive
    /// buffer of an endpoint bounds the total in flight).
    pub const MAX_PASS_FDS: usize = 32;
    pub const SOL_SOCKET: u64 = 1;
    pub const SO_REUSEADDR: u64 = 2;
    pub const SO_ERROR: u64 = 4;
    pub const SO_RCVTIMEO: u64 = 20;
    pub const SO_SNDTIMEO: u64 = 21;
    pub const TCP_NODELAY: u64 = 1;
    /// Largest `poll` array one call accepts.
    pub const MAX_POLL_FDS: usize = 32;
}

/// `open` flags (Linux x86-64 values).
pub mod open {
    pub const O_RDONLY: u32 = 0;
    pub const O_WRONLY: u32 = 1;
    pub const O_RDWR: u32 = 2;
    pub const O_ACCMODE: u32 = 3;
    pub const O_CREAT: u32 = 0o100;
    pub const O_EXCL: u32 = 0o200;
    pub const O_TRUNC: u32 = 0o1000;
    pub const O_APPEND: u32 = 0o2000;
    pub const O_NONBLOCK: u32 = 0o4000;
    pub const O_DIRECTORY: u32 = 0o200000;
    pub const O_CLOEXEC: u32 = 0o2000000;
    /// Every flag the kernel understands; anything else is `EINVAL`.
    pub const KNOWN: u32 = O_ACCMODE | O_CREAT | O_EXCL | O_TRUNC | O_APPEND | O_NONBLOCK | O_DIRECTORY | O_CLOEXEC;
}

/// Flags of `MREMAP` (ABI 1.17).
///
/// `MAYMOVE` allows the kernel to return a different address; `FIXED` requires
/// the address passed as the fifth argument, and is only valid with `MAYMOVE`.
/// A fixed destination must be free inside the user half: the call never
/// unmaps memory it was not asked to resize.
pub mod remap {
    pub const MAYMOVE: u64 = 1;
    pub const FIXED: u64 = 2;
}

/// `fcntl` commands (Linux values).
pub mod fcntl {
    pub const F_DUPFD: u64 = 0;
    pub const F_GETFD: u64 = 1;
    pub const F_SETFD: u64 = 2;
    pub const F_GETFL: u64 = 3;
    pub const F_SETFL: u64 = 4;
    pub const FD_CLOEXEC: u64 = 1;
}

pub mod seek {
    pub const SET: u64 = 0;
    pub const CUR: u64 = 1;
    pub const END: u64 = 2;
}

/// Values of the `kind` field of `FileInfo` (offset 8). `FILE` and `DIRECTORY`
/// are the ABI 1.0 values; descriptors can also refer to the other two.
pub mod kind {
    pub const FILE: u32 = 0;
    pub const DIRECTORY: u32 = 1;
    pub const CHAR_DEVICE: u32 = 2;
    pub const FIFO: u32 = 3;
    pub const SOCKET: u32 = 4;
}

/// Bits of `AbiInfo::features`.
pub mod feature {
    pub const FILE_DESCRIPTORS: u64 = 1 << 0;
    pub const SPAWNV: u64 = 1 << 1;
    pub const PIPES: u64 = 1 << 2;
    pub const WORKING_DIRECTORY: u64 = 1 << 3;
    pub const CLOCK_GETTIME: u64 = 1 << 4;
    /// The initial stack holds `argc`, `argv`, `envp` and auxv (System V layout).
    pub const STACK_ARGUMENTS: u64 = 1 << 5;
    /// `fs:0` holds the thread pointer, as the System V TLS ABI requires.
    pub const TLS_SELF_POINTER: u64 = 1 << 6;
    /// `PT_GNU_STACK` `p_memsz` selects the main stack size.
    pub const ELF_STACK_SIZE: u64 = 1 << 7;
    /// BSD sockets, TCP/UDP/ICMP, DNS and the interface report (ABI 1.2).
    pub const NETWORKING: u64 = 1 << 8;
    /// `NOTIFY` posts a desktop notification (ABI 1.3).
    pub const NOTIFICATIONS: u64 = 1 << 9;
    /// `MPROTECT` and `MUNMAP` on anonymous memory (ABI 1.4).
    pub const MEMORY_MAPPING: u64 = 1 << 10;
    /// Anonymous reservations are committed lazily by the page-fault handler
    /// (ABI 1.5).
    pub const DEMAND_PAGING: u64 = 1 << 11;
    /// `MMAP` accepts a readable descriptor and maps a private snapshot of the
    /// file (ABI 1.5).
    pub const FILE_MAPPING: u64 = 1 << 12;
    /// `SIGACTION`, `SIGPROCMASK`, `SIGRETURN` and signal-death statuses (ABI 1.6).
    pub const SIGNALS: u64 = 1 << 13;
    /// `SHM_OPEN`, `SHM_UNLINK`, `SHM_TRUNCATE` and `MAP_SHARED` mappings of a
    /// shared-memory object (ABI 1.6).
    pub const SHARED_MEMORY: u64 = 1 << 14;
    /// Coherent shared regular-file mappings, `MSYNC` and `FSYNC` (ABI 1.7).
    pub const FILE_CACHE: u64 = 1 << 15;
    /// `FORK` with COW private memory (ABI 1.8).
    pub const PROCESS_FORK: u64 = 1 << 16;
    /// `SOCKETPAIR` and AF_UNIX stream sockets (ABI 1.9).
    pub const UNIX_SOCKETS: u64 = 1 << 17;
    /// `EXECVE` replaces the calling image in place (ABI 1.10).
    pub const PROCESS_EXEC: u64 = 1 << 18;
    /// `SENDMSG`/`RECVMSG` with `SCM_RIGHTS` descriptor passing (ABI 1.10).
    pub const DESCRIPTOR_PASSING: u64 = 1 << 19;
    /// `EVENTFD`, `EPOLL_CREATE`, `EPOLL_CTL` and `EPOLL_WAIT` (ABI 1.11).
    pub const EVENT_DRIVEN_IO: u64 = 1 << 20;
    /// `GETRANDOM` returns secure random bytes (ABI 1.12).
    pub const SECURE_RANDOM: u64 = 1 << 21;
    /// `MADVISE` with `MADV_DONTNEED` discards committed private pages (ABI 1.13).
    pub const MEMORY_ADVICE: u64 = 1 << 22;
    /// `SANDBOX_SPAWN` and `SANDBOX_INFO`: kernel-enforced restricted processes
    /// with a private file-system root and resource quota (ABI 1.13).
    pub const SANDBOX: u64 = 1 << 23;
    /// `RANDOM_INFO` reports the entropy sources and their assessed strength,
    /// instead of only the `/sys/random` text (ABI 1.13).
    pub const ENTROPY_REPORT: u64 = 1 << 24;
    /// `WAIT4` returns a POSIX wait status and supports `-1` and `WNOHANG`, so a
    /// supervisor can reap any child without polling by PID (ABI 1.13).
    pub const WAIT_STATUS: u64 = 1 << 25;
    /// `MREMAP` grows, shrinks or moves a private mapping (ABI 1.17).
    pub const MEMORY_REMAP: u64 = 1 << 26;
    /// `TIMERFD_CREATE`, `TIMERFD_SETTIME` and `TIMERFD_GETTIME`, and timer
    /// descriptors that report readable through `poll`/`epoll` (ABI 1.18).
    pub const TIMERS: u64 = 1 << 27;
    /// `GETSOCKOPT` with `SO_ERROR`, the socket-error report a portable runtime
    /// reads to finish a connect (ABI 1.19).
    pub const SOCKET_OPTIONS: u64 = 1 << 28;
    /// `TRACE_SPAWN`, `TRACE_WAIT`, `TRACE_CONTINUE`, `TRACE_STEP`,
    /// `TRACE_GETREGS`, `TRACE_READ_MEM`, `TRACE_BREAK` and `TRACE_KILL`
    /// (ABI 1.20). This is a debugging capability for an explicitly spawned
    /// child, not an attach or kernel-memory interface.
    pub const TRACING: u64 = 1 << 29;
    /// `SET_GS_BASE` installs a real per-thread `IA32_GS_BASE` for a user
    /// address (ABI 1.21), the primitive a Windows TEB needs for `gs:[0x58]`
    /// TLS indexing. It is not an emulation and grants no kernel access.
    pub const GS_BASE: u64 = 1 << 30;
    /// `LAUNCH_PACKAGE` starts an installed package by id and passes it one
    /// optional argument, for file associations declared by third-party
    /// packages (ABI 1.22). It requires `caps::LAUNCH` and grants the launched
    /// program no capability.
    pub const PACKAGE_LAUNCH: u64 = 1 << 31;
    pub const ALL: u64 = FILE_DESCRIPTORS
        | SPAWNV
        | PIPES
        | WORKING_DIRECTORY
        | CLOCK_GETTIME
        | STACK_ARGUMENTS
        | TLS_SELF_POINTER
        | ELF_STACK_SIZE
        | NETWORKING
        | NOTIFICATIONS
        | MEMORY_MAPPING
        | DEMAND_PAGING
        | FILE_MAPPING
        | SIGNALS
        | SHARED_MEMORY
        | FILE_CACHE
        | PROCESS_FORK
        | UNIX_SOCKETS
        | PROCESS_EXEC
        | DESCRIPTOR_PASSING
        | EVENT_DRIVEN_IO
        | SECURE_RANDOM
        | MEMORY_ADVICE
        | SANDBOX
        | ENTROPY_REPORT
        | WAIT_STATUS
        | MEMORY_REMAP
        | TIMERS
        | SOCKET_OPTIONS
        | TRACING
        | GS_BASE
        | PACKAGE_LAUNCH;
}

pub const MAX_FDS: usize = 128;
pub const MAX_DESCRIPTIONS: usize = 1024;
pub const MAX_PIPES: usize = 64;
pub const PIPE_CAPACITY: usize = 4096;
pub const MAX_PATH: usize = 255;
pub const MAX_ARGS: usize = 256;
pub const MAX_ENV: usize = 128;
/// Bytes of argument and environment strings, terminators included.
pub const MAX_ARG_BYTES: usize = 32 * 1024;
pub const MAX_FD_MAP: usize = 16;
pub const DEFAULT_STACK_BYTES: u64 = 64 * 1024;
pub const MIN_STACK_BYTES: u64 = 16 * 1024;
pub const MAX_STACK_BYTES: u64 = 512 * 1024;

pub const ABI_INFO_BYTES: usize = 64;

/// Result of ABI_INFO: eight little-endian `u64`s.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AbiInfo {
    pub major: u64,
    pub minor: u64,
    pub features: u64,
    pub max_fds: u64,
    pub max_path: u64,
    pub max_arg_bytes: u64,
    pub max_args: u64,
    pub pipe_capacity: u64,
}

impl AbiInfo {
    pub const fn current() -> Self {
        Self {
            major: ABI_MAJOR as u64,
            minor: ABI_MINOR as u64,
            features: feature::ALL,
            max_fds: MAX_FDS as u64,
            max_path: MAX_PATH as u64,
            max_arg_bytes: MAX_ARG_BYTES as u64,
            max_args: MAX_ARGS as u64,
            pipe_capacity: PIPE_CAPACITY as u64,
        }
    }

    pub fn to_bytes(&self) -> [u8; ABI_INFO_BYTES] {
        let mut bytes = [0; ABI_INFO_BYTES];
        let words =
            [self.major, self.minor, self.features, self.max_fds, self.max_path, self.max_arg_bytes, self.max_args, self.pipe_capacity];
        for (index, word) in words.into_iter().enumerate() {
            bytes[index * 8..index * 8 + 8].copy_from_slice(&word.to_le_bytes());
        }
        bytes
    }

    pub fn from_bytes(bytes: &[u8; ABI_INFO_BYTES]) -> Self {
        let word = |index: usize| u64::from_le_bytes(bytes[index * 8..index * 8 + 8].try_into().unwrap());
        Self {
            major: word(0),
            minor: word(1),
            features: word(2),
            max_fds: word(3),
            max_path: word(4),
            max_arg_bytes: word(5),
            max_args: word(6),
            pipe_capacity: word(7),
        }
    }
}

/// `madvise` advice values (Linux x86-64 values).
pub mod advice {
    pub const MADV_NORMAL: u64 = 0;
    pub const MADV_RANDOM: u64 = 1;
    pub const MADV_SEQUENTIAL: u64 = 2;
    pub const MADV_WILLNEED: u64 = 3;
    pub const MADV_DONTNEED: u64 = 4;
    pub const MADV_FREE: u64 = 8;
}

/// Wait options of `WAIT4`.
pub const WNOHANG: u64 = 1;
/// `wait4` status encoding: a normal exit is `code << 8`, a signal death is the
/// signal number; `WIFEXITED` is true when the low seven bits are zero.
pub const fn wait_status_exit(code: i32) -> i32 {
    (code & 0xff) << 8
}

pub fn wait_status_signal(signal: i32) -> i32 {
    signal & 0x7f
}

/// `SANDBOX_INFO` class values.
pub const SANDBOX_TRUSTED: u64 = 0;
pub const SANDBOX_RESTRICTED: u64 = 1;
/// `SANDBOX_INFO` flag bits: what a restricted process may still do.
pub mod sandbox_flag {
    /// The process may start further processes (always false for a restricted
    /// one: a content process cannot create an unsandboxed child).
    pub const MAY_SPAWN: u64 = 1 << 0;
    /// The process may read the small allowlist of `/sys` information files.
    pub const MAY_READ_SYSTEM_INFO: u64 = 1 << 1;
    /// The process may create and attach a graphical window.
    pub const MAY_USE_WINDOW: u64 = 1 << 2;
}

pub const SANDBOX_INFO_BYTES: usize = 64;
pub const SANDBOX_ROOT_MAX: usize = 255;

/// Result of `SANDBOX_INFO`: eight little-endian `u64`s. The root path itself is
/// copied to the caller's second buffer, which receives at most its size and
/// whose return value is the root's length in bytes (without a terminator).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SandboxInfo {
    pub class: u64,
    pub flags: u64,
    pub frame_limit: u64,
    pub frames_committed: u64,
    pub thread_limit: u64,
    pub live_threads: u64,
    pub root_bytes: u64,
    pub reserved: u64,
}

impl SandboxInfo {
    pub fn to_bytes(&self) -> [u8; SANDBOX_INFO_BYTES] {
        let mut bytes = [0; SANDBOX_INFO_BYTES];
        let words = [
            self.class,
            self.flags,
            self.frame_limit,
            self.frames_committed,
            self.thread_limit,
            self.live_threads,
            self.root_bytes,
            self.reserved,
        ];
        for (index, word) in words.into_iter().enumerate() {
            bytes[index * 8..index * 8 + 8].copy_from_slice(&word.to_le_bytes());
        }
        bytes
    }

    pub fn from_bytes(bytes: &[u8; SANDBOX_INFO_BYTES]) -> Self {
        let word = |index: usize| u64::from_le_bytes(bytes[index * 8..index * 8 + 8].try_into().unwrap());
        Self {
            class: word(0),
            flags: word(1),
            frame_limit: word(2),
            frames_committed: word(3),
            thread_limit: word(4),
            live_threads: word(5),
            root_bytes: word(6),
            reserved: word(7),
        }
    }
}

pub const RANDOM_INFO_BYTES: usize = 64;

/// Result of `RANDOM_INFO`: eight little-endian `u64`s. `ready` means the
/// generator will answer requests; `strong` means it has absorbed a hardware
/// seed and is not running on timing jitter alone. `quality_bits` is the
/// conservatively assessed entropy credit, not a proof of cryptographic strength.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RandomInfo {
    pub ready: u64,
    pub strong: u64,
    pub quality_bits: u64,
    pub reserved: u64,
    pub rdrand_words: u64,
    pub jitter_samples: u64,
    pub requests: u64,
    pub bytes: u64,
}

impl RandomInfo {
    pub fn to_bytes(&self) -> [u8; RANDOM_INFO_BYTES] {
        let mut bytes = [0; RANDOM_INFO_BYTES];
        let words =
            [self.ready, self.strong, self.quality_bits, self.reserved, self.rdrand_words, self.jitter_samples, self.requests, self.bytes];
        for (index, word) in words.into_iter().enumerate() {
            bytes[index * 8..index * 8 + 8].copy_from_slice(&word.to_le_bytes());
        }
        bytes
    }

    pub fn from_bytes(bytes: &[u8; RANDOM_INFO_BYTES]) -> Self {
        let word = |index: usize| u64::from_le_bytes(bytes[index * 8..index * 8 + 8].try_into().unwrap());
        Self {
            ready: word(0),
            strong: word(1),
            quality_bits: word(2),
            reserved: word(3),
            rdrand_words: word(4),
            jitter_samples: word(5),
            requests: word(6),
            bytes: word(7),
        }
    }
}

pub const SPAWN_SPEC_BYTES: usize = 104;
pub const FD_MAP_ENTRY_BYTES: usize = 8;

/// Argument block of SPAWNV. Every field is a little-endian `u64`.
///
/// `argv` and `env` are blocks of NUL-terminated strings with `argc`/`envc`
/// entries; `cwd_len == 0` inherits the caller's directory. `map` points at
/// `map_count` pairs of `i32` (child descriptor, caller descriptor): the child
/// receives its own reference to the caller's open file at that number. A
/// caller descriptor of `-1` leaves the child descriptor closed. Without a
/// pair for 0, 1 or 2 the child inherits the caller's descriptor of that number.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SpawnSpec {
    pub path_ptr: u64,
    pub path_len: u64,
    pub argv_ptr: u64,
    pub argv_len: u64,
    pub argc: u64,
    pub env_ptr: u64,
    pub env_len: u64,
    pub envc: u64,
    pub cwd_ptr: u64,
    pub cwd_len: u64,
    pub map_ptr: u64,
    pub map_count: u64,
    /// Reserved: must be zero.
    pub flags: u64,
}

impl SpawnSpec {
    pub fn to_bytes(&self) -> [u8; SPAWN_SPEC_BYTES] {
        let mut bytes = [0; SPAWN_SPEC_BYTES];
        for (index, word) in self.words().into_iter().enumerate() {
            bytes[index * 8..index * 8 + 8].copy_from_slice(&word.to_le_bytes());
        }
        bytes
    }

    pub fn from_bytes(bytes: &[u8; SPAWN_SPEC_BYTES]) -> Self {
        let word = |index: usize| u64::from_le_bytes(bytes[index * 8..index * 8 + 8].try_into().unwrap());
        Self {
            path_ptr: word(0),
            path_len: word(1),
            argv_ptr: word(2),
            argv_len: word(3),
            argc: word(4),
            env_ptr: word(5),
            env_len: word(6),
            envc: word(7),
            cwd_ptr: word(8),
            cwd_len: word(9),
            map_ptr: word(10),
            map_count: word(11),
            flags: word(12),
        }
    }

    fn words(&self) -> [u64; 13] {
        [
            self.path_ptr,
            self.path_len,
            self.argv_ptr,
            self.argv_len,
            self.argc,
            self.env_ptr,
            self.env_len,
            self.envc,
            self.cwd_ptr,
            self.cwd_len,
            self.map_ptr,
            self.map_count,
            self.flags,
        ]
    }
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;

    #[test]
    fn spawn_spec_round_trips_every_field() {
        let spec = SpawnSpec {
            path_ptr: 1,
            path_len: 2,
            argv_ptr: 3,
            argv_len: 4,
            argc: 5,
            env_ptr: 6,
            env_len: 7,
            envc: 8,
            cwd_ptr: 9,
            cwd_len: 10,
            map_ptr: 11,
            map_count: 12,
            flags: 13,
        };
        assert_eq!(SpawnSpec::from_bytes(&spec.to_bytes()), spec);
        assert_eq!(spec.to_bytes().len(), SPAWN_SPEC_BYTES);
    }

    #[test]
    fn abi_info_round_trips_and_advertises_every_feature() {
        let info = AbiInfo::current();
        assert_eq!(AbiInfo::from_bytes(&info.to_bytes()), info);
        assert_eq!((info.major, info.minor), (u64::from(ABI_MAJOR), u64::from(ABI_MINOR)));
        assert_eq!(info.features.count_ones(), 32);
    }

    #[test]
    fn new_wire_structs_round_trip_and_stay_64_bytes() {
        let sandbox = SandboxInfo {
            class: SANDBOX_RESTRICTED,
            flags: sandbox_flag::MAY_READ_SYSTEM_INFO,
            frame_limit: 4096,
            frames_committed: 17,
            thread_limit: 8,
            live_threads: 2,
            root_bytes: 20,
            reserved: 0,
        };
        assert_eq!(SandboxInfo::from_bytes(&sandbox.to_bytes()), sandbox);
        assert_eq!(sandbox.to_bytes().len(), SANDBOX_INFO_BYTES);
        let random = RandomInfo {
            ready: 1,
            strong: 1,
            quality_bits: 1024,
            reserved: 0,
            rdrand_words: 64,
            jitter_samples: 4096,
            requests: 3,
            bytes: 192,
        };
        assert_eq!(RandomInfo::from_bytes(&random.to_bytes()), random);
        assert_eq!(random.to_bytes().len(), RANDOM_INFO_BYTES);
    }

    #[test]
    fn syscall_numbers_are_dense_and_follow_the_abi_1_0_range() {
        for (index, &(_, number)) in syscall::ALL.iter().enumerate() {
            assert_eq!(number, 57 + index as u64);
        }
    }

    /// The C header is the other half of the ABI. A drift between the two
    /// number lists would send a C program to the wrong kernel handler.
    #[test]
    fn c_header_numbers_match_the_rust_list() {
        let header = include_str!("../../../userland/libc/include/stoat/syscall.h");
        for (name, number) in syscall::ALL {
            let wanted = std::format!("#define STOAT_SYS_{name} {number}");
            assert!(header.lines().any(|line| line.trim() == wanted), "stoat/syscall.h must contain `{wanted}`");
        }
    }

    #[test]
    fn debug_wire_sizes_and_events_are_stable() {
        assert_eq!(debug::STOP_BYTES, 8 * 8);
        assert_eq!(debug::REGS_BYTES, 24 * 8);
        assert_eq!(debug::INT3, 0xcc);
        assert_eq!(debug::TRAP_FLAG, 1 << 8);
        let events = [debug::event::EXIT, debug::event::INITIAL, debug::event::BREAKPOINT, debug::event::STEP, debug::event::FAULT];
        for (index, event) in events.into_iter().enumerate() {
            assert_eq!(event, index as u64);
        }
        assert_ne!(debug::breakpoint::SET, debug::breakpoint::CLEAR);
        // The C side must agree on the layout, not just the syscall numbers.
        let header = include_str!("../../../userland/libc/include/stoat/debug.h");
        assert!(header.contains("#define STOAT_TRACE_STOP_BYTES 64"));
        assert!(header.contains("#define STOAT_TRACE_REGS_BYTES 192"));
        assert!(header.contains("#define STOAT_TRACE_MAX_BREAKPOINTS 32"));
        assert!(header.contains("struct stoat_trace_stop"));
        assert_eq!(header.matches("uint64_t event;").count(), 1);
    }

    #[test]
    fn open_flag_values_match_linux() {
        assert_eq!(open::O_CREAT, 64);
        assert_eq!(open::O_EXCL, 128);
        assert_eq!(open::O_TRUNC, 512);
        assert_eq!(open::O_APPEND, 1024);
        assert_eq!(open::O_NONBLOCK, 2048);
        // TOS-1.2-N1: no network socket id may ever look like an AF_UNIX id.
        let mut generation = 0u32;
        for _ in 0..=(net::SOCKET_GENERATION_MASK as u64 * 2 + 8) {
            generation = net::next_socket_generation(generation);
            assert!((1..=net::SOCKET_GENERATION_MASK).contains(&generation));
            for slot in [0u32, 0xff] {
                assert_eq!((generation << 8 | slot) & 0x8000_0000, 0, "generation {generation:#x} aliases the AF_UNIX flag");
            }
        }
        assert_eq!(net::next_socket_generation(net::SOCKET_GENERATION_MASK), 1);
        assert_eq!(open::O_DIRECTORY, 65536);
        assert_eq!(open::O_CLOEXEC, 524288);
    }
}
