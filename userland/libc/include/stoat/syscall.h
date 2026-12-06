/*
 * StoatOS system call numbers and wire structures (ABI 1.16).
 *
 * The numbers 0-56 are ABI 1.0 and never change. Numbers 57-72 are the ABI 1.1
 * POSIX-style extension. A host test (stoat-protocol) checks every
 * `#define STOAT_SYS_<NAME> <number>` line below against the Rust list, so the
 * two cannot drift. Docs: docs/ABI.md.
 */
#ifndef STOAT_SYSCALL_H
#define STOAT_SYSCALL_H

#include <stoat/cdefs.h>
__BEGIN_DECLS

#include <stddef.h>
#include <stdint.h>

/* ABI 1.0 */
#define STOAT_SYS_VERSION_0 0
#define STOAT_SYS_EXIT_2 2
#define STOAT_SYS_SLEEP_3 3
#define STOAT_SYS_TIME_4 4
#define STOAT_SYS_GETPID_5 5
#define STOAT_SYS_REMOVE_8 8
#define STOAT_SYS_ALLOC_10 10
#define STOAT_SYS_YIELD_12 12
#define STOAT_SYS_WAIT_13 13
#define STOAT_SYS_FREE_15 15
#define STOAT_SYS_STAT_25 25
#define STOAT_SYS_MKDIR_26 26
#define STOAT_SYS_PROCESS_INFO_27 27
#define STOAT_SYS_KILL_28 28
#define STOAT_SYS_SEND_INPUT_29 29
#define STOAT_SYS_TRUNCATE_36 36
#define STOAT_SYS_RENAME_37 37
#define STOAT_SYS_SYNC_38 38
#define STOAT_SYS_THREAD_CREATE_46 46
#define STOAT_SYS_THREAD_EXIT_47 47
#define STOAT_SYS_THREAD_JOIN_48 48
#define STOAT_SYS_GETTID_49 49
#define STOAT_SYS_FUTEX_WAIT_50 50
#define STOAT_SYS_FUTEX_WAKE_51 51
#define STOAT_SYS_MONOTONIC_US_52 52
#define STOAT_SYS_MEMORY_INFO_53 53

/* ABI 1.1 */
#define STOAT_SYS_ABI_INFO 57
#define STOAT_SYS_OPEN 58
#define STOAT_SYS_CLOSE 59
#define STOAT_SYS_READ 60
#define STOAT_SYS_WRITE 61
#define STOAT_SYS_LSEEK 62
#define STOAT_SYS_FSTAT 63
#define STOAT_SYS_DUP 64
#define STOAT_SYS_DUP2 65
#define STOAT_SYS_READDIR 66
#define STOAT_SYS_SPAWNV 67
#define STOAT_SYS_CHDIR 68
#define STOAT_SYS_GETCWD 69
#define STOAT_SYS_PIPE 70
#define STOAT_SYS_CLOCK_GETTIME 71
#define STOAT_SYS_FCNTL 72

/* ABI 1.2 networking */
#define STOAT_SYS_SOCKET 73
#define STOAT_SYS_BIND 74
#define STOAT_SYS_CONNECT 75
#define STOAT_SYS_LISTEN 76
#define STOAT_SYS_ACCEPT 77
#define STOAT_SYS_SEND 78
#define STOAT_SYS_RECV 79
#define STOAT_SYS_SENDTO 80
#define STOAT_SYS_RECVFROM 81
#define STOAT_SYS_SHUTDOWN 82
#define STOAT_SYS_GETSOCKNAME 83
#define STOAT_SYS_GETPEERNAME 84
#define STOAT_SYS_SETSOCKOPT 85
#define STOAT_SYS_POLL 86
#define STOAT_SYS_RESOLVE 87
#define STOAT_SYS_NET_INFO 88
#define STOAT_SYS_NOTIFY 89
#define STOAT_SYS_MPROTECT 90
#define STOAT_SYS_MUNMAP 91
#define STOAT_SYS_MMAP 92

/* ABI 1.6 signals and shared memory */
#define STOAT_SYS_SIGRETURN 93
#define STOAT_SYS_SIGACTION 94
#define STOAT_SYS_SIGPROCMASK 95
#define STOAT_SYS_SHM_OPEN 96
#define STOAT_SYS_SHM_UNLINK 97
#define STOAT_SYS_SHM_TRUNCATE 98

/* ABI 1.7 coherent file cache */
#define STOAT_SYS_MSYNC 99
#define STOAT_SYS_FSYNC 100
#define STOAT_SYS_FORK 101
#define STOAT_SYS_SOCKETPAIR 102
#define STOAT_SYS_EXECVE 103
#define STOAT_SYS_SENDMSG 104
#define STOAT_SYS_RECVMSG 105
#define STOAT_SYS_EVENTFD 106
#define STOAT_SYS_EPOLL_CREATE 107
#define STOAT_SYS_EPOLL_CTL 108
#define STOAT_SYS_EPOLL_WAIT 109
#define STOAT_SYS_GETRANDOM 110

/* ABI 1.13: memory advice, sandboxing, entropy report and wait status */
#define STOAT_SYS_MADVISE 111
#define STOAT_SYS_SANDBOX_SPAWN 112
#define STOAT_SYS_SANDBOX_INFO 113
#define STOAT_SYS_RANDOM_INFO 114
#define STOAT_SYS_WAIT4 115
#define STOAT_SYS_FILE_LOCK 116
#define STOAT_SYS_SIGALTSTACK 117
#define STOAT_SYS_GETCPU 118

/* ABI 1.15: capacity-aware recvfrom. The old call has no socklen_t argument;
 * passing it a non-null address is now rejected with EINVAL. */
#define STOAT_SYS_RECVFROM2 119
struct stoat_recvfrom2 {
    uint32_t capacity; /* in: bytes available in address[] */
    uint32_t length;   /* out: sizeof(struct sockaddr_in), even if truncated */
    unsigned char address[16];
};

/* ABI 1.16: the system audio mixer. AUDIO_INFO fills struct
 * stoat_audio_info, AUDIO_WRITE accepts interleaved S16 stereo frames and
 * returns a short count when the ring is full, AUDIO_CONTROL sets volume
 * (0-100) and mute (0/1), with -1 meaning "leave unchanged". */
#define STOAT_SYS_AUDIO_INFO 120
#define STOAT_SYS_AUDIO_WRITE 121
#define STOAT_SYS_AUDIO_CONTROL 122

/* ABI 1.17: resize or move a private mapping without a user-space copy. */
#define STOAT_SYS_MREMAP 123

/* ABI 1.18: timer descriptors that poll and epoll report as readable. */
#define STOAT_SYS_TIMERFD_CREATE 124
#define STOAT_SYS_TIMERFD_SETTIME 125
#define STOAT_SYS_TIMERFD_GETTIME 126
#define STOAT_SYS_GETSOCKOPT 127

/* ABI 1.20: debugging an explicitly spawned child. TRACE_SPAWN takes the same
 * struct stoat_spawn_spec as SPAWNV. Stop and register records are arrays of
 * little-endian uint64_t fields; see <stoat/debug.h> for their layouts. */
#define STOAT_SYS_TRACE_SPAWN 128
#define STOAT_SYS_TRACE_WAIT 129
#define STOAT_SYS_TRACE_CONTINUE 130
#define STOAT_SYS_TRACE_STEP 131
#define STOAT_SYS_TRACE_GETREGS 132
#define STOAT_SYS_TRACE_READ_MEM 133
#define STOAT_SYS_TRACE_BREAK 134
#define STOAT_SYS_TRACE_KILL 135

/* ABI 1.21: install the real per-thread IA32_GS_BASE. StoatWin uses this to
 * point GS at a Windows TEB so compiled `gs:[0x58]` TLS indexing executes on
 * the CPU; it is not a software emulation. The address must be in the user
 * half and 16-byte aligned. Zero clears the base. */
#define STOAT_SYS_SET_GS_BASE 136

/* ABI 1.22: launch an installed package by id. `id` and `arg` are explicit
 * byte ranges; an empty argument range means no argument. Requires the LAUNCH
 * capability. The launched package receives no capability. */
#define STOAT_SYS_LAUNCH_PACKAGE 137
#define STOAT_SYS_SET_WALLPAPER 138
static inline long stoat_syscall(long number, long a, long b, long c, long d);
static inline int stoat_set_gs_base(void *base)
{
    long result = stoat_syscall(STOAT_SYS_SET_GS_BASE, (long)(uintptr_t)base, 0, 0, 0);
    return result < 0 ? (int)result : 0;
}

/* Raw trap: number in rax, arguments in rdi, rsi, rdx, r10; result in rax
 * (negative values are -errno). All other registers are preserved. */
static inline long stoat_syscall(long number, long a, long b, long c, long d)
{
    long result;
    register long r10 __asm__("r10") = d;
    __asm__ volatile("int $0x80"
                     : "=a"(result)
                     : "0"(number), "D"(a), "S"(b), "d"(c), "r"(r10)
                     : "memory", "cc");
    return result;
}

/* Six-argument form, used by MMAP (fd and offset occupy r8 and r9). */
static inline long stoat_syscall6(long number, long a, long b, long c, long d, long e, long f)
{
    long result;
    register long r10 __asm__("r10") = d;
    register long r8 __asm__("r8") = e;
    register long r9 __asm__("r9") = f;
    __asm__ volatile("int $0x80"
                     : "=a"(result)
                     : "0"(number), "D"(a), "S"(b), "d"(c), "r"(r10), "r"(r8), "r"(r9)
                     : "memory", "cc");
    return result;
}

/* FileInfo, the 40-byte result of STAT (25) and FSTAT (63). */
struct stoat_file_info {
    uint64_t size;
    uint32_t kind;      /* 0 file, 1 directory, 2 character device, 3 fifo, 4 socket */
    uint32_t read_only; /* 1 when the file system refuses writes */
    uint32_t persistent;
    uint32_t reserved;
    uint64_t total_bytes; /* capacity of the containing file system */
    uint64_t used_bytes;
};

/* One directory entry as returned by READDIR (66): 272 bytes. */
struct stoat_dir_record {
    uint32_t kind;
    uint32_t name_len;
    uint64_t size;
    char name[256];
};

/* ABI_INFO (57) result: eight 64-bit words. */
struct stoat_abi_info {
    uint64_t major, minor, features, max_fds, max_path, max_arg_bytes, max_args, pipe_capacity;
};

/* SPAWNV (67) argument block. See docs/ABI.md. */
struct stoat_spawn_spec {
    uint64_t path, path_len;
    uint64_t argv, argv_len, argc;
    uint64_t env, env_len, envc;
    uint64_t cwd, cwd_len;
    uint64_t map, map_count;
    uint64_t flags;
};

struct stoat_fd_map {
    int32_t child;
    int32_t parent;
};


__END_DECLS

#endif
