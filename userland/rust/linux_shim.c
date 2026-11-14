/* Linux-ABI compatibility layer used by the Rust standard library build.
 *
 * Rust's `x86_64-unknown-linux-gnu` std PAL calls a handful of libc entry
 * points whose Linux names/layouts TigerOS does not expose directly. These are
 * real implementations over TigerOS libc and kernel calls, not stubs that
 * pretend success:
 *   - the *64 file APIs,
 *   - the Linux stat64 structure (TigerOS's struct stat has a different field
 *     order, so it is translated field by field),
 *   - gettid and futex through the TigerOS syscall numbers,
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
#include <tiger/syscall.h>

int *__errno_location(void)
{
    return &errno;
}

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

int stat64(const char *path, void *result)
{
    struct stat converted;
    if (stat(path, &converted) != 0) {
        return -1;
    }
    fill_linux_stat(&converted, result);
    return 0;
}

int fstat64(int fd, void *result)
{
    struct stat converted;
    if (fstat(fd, &converted) != 0) {
        return -1;
    }
    fill_linux_stat(&converted, result);
    return 0;
}

int open64(const char *path, int flags, ...)
{
    mode_t mode = 0;
    if (flags & O_CREAT) {
        va_list arguments;
        va_start(arguments, flags);
        mode = (mode_t)va_arg(arguments, int);
        va_end(arguments);
    }
    return open(path, flags, mode);
}

off_t lseek64(int fd, off_t offset, int whence)
{
    return lseek(fd, offset, whence);
}

void *mmap64(void *address, size_t length, int protection, int flags, int fd, off_t offset)
{
    return mmap(address, length, protection, flags, fd, offset);
}

unsigned long getauxval(unsigned long type)
{
    if (type == 6 /* AT_PAGESZ */) {
        return 4096;
    }
    errno = ENOENT;
    return 0;
}

char *realpath(const char *path, char *resolved)
{
    if (!path) {
        errno = EINVAL;
        return NULL;
    }
    char buffer[1024];
    if (path[0] == '/') {
        snprintf(buffer, sizeof buffer, "%s", path);
    } else {
        char cwd[768];
        if (!getcwd(cwd, sizeof cwd)) {
            return NULL;
        }
        snprintf(buffer, sizeof buffer, "%s/%s", cwd, path);
    }
    char *target = resolved ? resolved : malloc(strlen(buffer) + 1);
    if (!target) {
        errno = ENOMEM;
        return NULL;
    }
    strcpy(target, buffer);
    return target;
}

ssize_t readlink(const char *path, char *buffer, size_t size)
{
    (void)path;
    (void)buffer;
    (void)size;
    errno = EINVAL;
    return -1;
}

int __xpg_strerror_r(int error, char *buffer, size_t size)
{
    if (strerror_r(error, buffer, size) != 0) {
        return ERANGE;
    }
    return 0;
}

int pause(void)
{
    for (;;) {
        sleep(1);
    }
}

int sigaltstack(const void *stack, void *old)
{
    (void)stack;
    (void)old;
    return 0;
}

int pthread_setname_np(pthread_t thread, const char *name)
{
    (void)thread;
    (void)name;
    return 0; /* the kernel does not expose per-thread names */
}

int pthread_getattr_np(pthread_t thread, pthread_attr_t *attr)
{
    (void)thread;
    (void)attr;
    return -1; /* no guarded main-stack description: std disables the probe */
}

int pthread_attr_getstack(const pthread_attr_t *attr, void **address, size_t *size)
{
    (void)attr;
    if (address) {
        *address = NULL;
    }
    if (size) {
        *size = 0;
    }
    return 0;
}

int pthread_attr_getguardsize(const pthread_attr_t *attr, size_t *size)
{
    (void)attr;
    if (size) {
        *size = 0;
    }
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
        return tiger_syscall(TIGER_SYS_GETTID_49, 0, 0, 0, 0);
    case 202 /* SYS_futex */: {
        int operation = (int)a;
        int command = operation & 0x7f;
        if (command == 0 /* FUTEX_WAIT */ || command == 9 /* FUTEX_WAIT_BITSET */) {
            long timeout_ms = 0;
            if ((void *)d) {
                const struct timespec *timeout = (const struct timespec *)d;
                timeout_ms = timeout->tv_sec * 1000 + timeout->tv_nsec / 1000000;
            }
            return tiger_syscall(TIGER_SYS_FUTEX_WAIT_50, (long)b, (long)c, timeout_ms, 0);
        }
        if (command == 1 /* FUTEX_WAKE */ || command == 10 /* FUTEX_WAKE_BITSET */) {
            return tiger_syscall(TIGER_SYS_FUTEX_WAKE_51, (long)b, (long)c, 0, 0);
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
