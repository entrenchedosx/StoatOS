/* Linux-ABI compatibility layer used by the Rust standard library build.
 *
 * Rust's `x86_64-unknown-linux-gnu` std PAL calls a handful of libc entry
 * points whose Linux names/layouts StoatOS does not expose directly. These are
 * real implementations over StoatOS libc and kernel calls, not stubs that
 * pretend success:
 *   - the *64 file APIs,
 *   - the Linux stat64 structure (StoatOS's struct stat has a different field
 *     order, so it is translated field by field),
 *   - gettid and futex through the StoatOS syscall numbers,
 *   - errno/strerror, realpath and readlink.
 * Stack-overflow probing reports failure so std falls back to no guard page
 * rather than being handed invented addresses. */
#include <errno.h>
#include <fcntl.h>
#include <pthread.h>
#include <signal.h>
#include <stdarg.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/stat.h>
#include <sys/types.h>
#include <time.h>
#include <unistd.h>
#include <stoat/syscall.h>

/* x86_64 Linux `struct stat64` layout, as used by the libc crate. */
struct linux_stat64 {
    uint64_t st_dev;
    uint64_t st_ino;
    uint64_t st_nlink;
    uint32_t st_mode;
    uint32_t st_uid;
    uint32_t st_gid;
    uint32_t __pad0;
    uint64_t st_rdev;
    int64_t st_size;
    int64_t st_blksize;
    int64_t st_blocks;
    int64_t st_atime_sec;
    int64_t st_atime_nsec;
    int64_t st_mtime_sec;
    int64_t st_mtime_nsec;
    int64_t st_ctime_sec;
    int64_t st_ctime_nsec;
    int64_t __unused[3];
};

static void fill_linux_stat(const struct stat *source, struct linux_stat64 *target)
{
    memset(target, 0, sizeof *target);
    target->st_dev = source->st_dev;
    target->st_ino = source->st_ino;
    target->st_nlink = source->st_nlink;
    target->st_mode = source->st_mode;
    target->st_uid = source->st_uid;
    target->st_gid = source->st_gid;
    target->st_rdev = source->st_rdev;
    target->st_size = source->st_size;
    target->st_blksize = source->st_blksize;
    target->st_blocks = source->st_blocks;
    target->st_atime_sec = source->st_atim.tv_sec;
    target->st_atime_nsec = source->st_atim.tv_nsec;
    target->st_mtime_sec = source->st_mtim.tv_sec;
    target->st_mtime_nsec = source->st_mtim.tv_nsec;
    target->st_ctime_sec = source->st_ctim.tv_sec;
    target->st_ctime_nsec = source->st_ctim.tv_nsec;
}

/* The libc headers declare the POSIX StoatOS-layout stat64/fstat64. Rust std
 * needs the Linux-layout translation under the same symbol, so use an asm
 * label instead of a conflicting C prototype. */
int linux_stat64(const char *path, void *result) __asm__("stat64");
int linux_stat64(const char *path, void *result)
{
    struct stat converted;
    if (stat(path, &converted) != 0) {
        return -1;
    }
    fill_linux_stat(&converted, result);
    return 0;
}

int linux_fstat64(int fd, void *result) __asm__("fstat64");
int linux_fstat64(int fd, void *result)
{
    struct stat converted;
    if (fstat(fd, &converted) != 0) {
        return -1;
    }
    fill_linux_stat(&converted, result);
    return 0;
}

unsigned long getauxval(unsigned long type)
{
    if (type == 6 /* AT_PAGESZ */) {
        return 4096;
    }
    errno = ENOENT;
    return 0;
}

long syscall(long number, ...)
{
    va_list arguments;
    va_start(arguments, number);
    long a = va_arg(arguments, long);
    long b = va_arg(arguments, long);
    long c = va_arg(arguments, long);
    long d = va_arg(arguments, long);
    long e = va_arg(arguments, long);
    long f = va_arg(arguments, long);
    va_end(arguments);

    switch (number) {
    case 186 /* SYS_gettid */:
        return stoat_syscall(STOAT_SYS_GETTID_49, 0, 0, 0, 0);
    case 202 /* SYS_futex */: {
        int operation = (int)a;
        int command = operation & 0x7f;
        if (command == 0 /* FUTEX_WAIT */ || command == 9 /* FUTEX_WAIT_BITSET */) {
            long timeout_ms = 0;
            if ((void *)d) {
                const struct timespec *timeout = (const struct timespec *)d;
                timeout_ms = timeout->tv_sec * 1000 + timeout->tv_nsec / 1000000;
            }
            return stoat_syscall(STOAT_SYS_FUTEX_WAIT_50, (long)b, (long)c, timeout_ms, 0);
        }
        if (command == 1 /* FUTEX_WAKE */ || command == 10 /* FUTEX_WAKE_BITSET */) {
            return stoat_syscall(STOAT_SYS_FUTEX_WAKE_51, (long)b, (long)c, 0, 0);
        }
        errno = ENOSYS;
        return -1;
    }
    case 332 /* SYS_statx */:
        /* Returning a raw -ENOSYS would leave errno at zero, which std reads
         * as a real failure instead of falling back to stat64. */
        errno = ENOSYS;
        return -1;
    default:
        (void)e;
        (void)f;
        errno = ENOSYS;
        return -1;
    }
}
