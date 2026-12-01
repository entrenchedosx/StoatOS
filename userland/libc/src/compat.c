/* Compatibility entry points used by Rust std and Mozilla: the *64 aliases,
 * AT_FDCWD directory operations, accept4, preadv, errno access and the stack
 * protector runtime. Operations that StoatOS cannot express for a non-current
 * directory descriptor fail honestly with ENOTSUP. */
#include "internal.h"
#include <dirent.h>
#include <errno.h>
#include <fcntl.h>
#include <grp.h>
#include <limits.h>
#include <pwd.h>
#include <signal.h>
#include <spawn.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/random.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/uio.h>
#include <time.h>
#include <unistd.h>

int openat(int dirfd, const char *path, int flags, ...)
{
    if (dirfd != AT_FDCWD) {
        errno = ENOTSUP;
        return -1;
    }
    return open(path, flags);
}

int open64(const char *path, int flags, ...)
{
    return open(path, flags);
}

int openat64(int dirfd, const char *path, int flags, ...)
{
    return openat(dirfd, path, flags);
}

/* Rust std's Linux PAL supplies the same symbols with its own struct stat
 * layout. Keep the libc versions weak so that a program which links that
 * translation gets it, while ordinary StoatOS programs still use these. */
__attribute__((weak)) int fstat64(int fd, struct stat *result)
{
    return fstat(fd, result);
}

int lstat64(const char *path, struct stat *result)
{
    return lstat(path, result);
}

int ftruncate64(int fd, off_t length)
{
    return ftruncate(fd, length);
}

void *mmap64(void *address, size_t length, int protection, int flags, int fd, off_t offset)
{
    return mmap(address, length, protection, flags, fd, offset);
}

ssize_t pread64(int fd, void *buffer, size_t count, off_t offset)
{
    return pread(fd, buffer, count, offset);
}

ssize_t preadv(int fd, const struct iovec *iov, int count, off_t offset)
{
    if (count < 0 || count > 1024) {
        errno = EINVAL;
        return -1;
    }
    ssize_t total = 0;
    for (int i = 0; i < count; i++) {
        ssize_t got = pread(fd, iov[i].iov_base, iov[i].iov_len, offset + total);
        if (got < 0) {
            return total > 0 ? total : -1;
        }
        total += got;
        if ((size_t)got != iov[i].iov_len) {
            break;
        }
    }
    return total;
}

int fchmodat(int dirfd, const char *path, mode_t mode, int flags)
{
    (void)flags; /* StoatOS has no symbolic links, so NOFOLLOW is equivalent. */
    if (dirfd != AT_FDCWD) {
        errno = ENOTSUP;
        return -1;
    }
    return chmod(path, mode);
}

int renameat(int old_dirfd, const char *old_path, int new_dirfd, const char *new_path)
{
    if (old_dirfd != AT_FDCWD || new_dirfd != AT_FDCWD) {
        errno = ENOTSUP;
        return -1;
    }
    return rename(old_path, new_path);
}

int unlinkat(int dirfd, const char *path, int flags)
{
    if (dirfd != AT_FDCWD) {
        errno = ENOTSUP;
        return -1;
    }
    if (flags & AT_REMOVEDIR) {
        return rmdir(path);
    }
    return unlink(path);
}

off_t lseek64(int fd, off_t offset, int whence)
{
    return lseek(fd, offset, whence);
}

ssize_t pwrite64(int fd, const void *buffer, size_t count, off_t offset)
{
    return pwrite(fd, buffer, count, offset);
}

ssize_t pwritev(int fd, const struct iovec *iov, int count, off_t offset)
{
    if (count < 0 || count > 1024) {
        errno = EINVAL;
        return -1;
    }
    ssize_t total = 0;
    for (int i = 0; i < count; i++) {
        ssize_t wrote = pwrite(fd, iov[i].iov_base, iov[i].iov_len, offset + total);
        if (wrote < 0) {
            return total > 0 ? total : -1;
        }
        total += wrote;
        if ((size_t)wrote != iov[i].iov_len) {
            break;
        }
    }
    return total;
}

__attribute__((weak)) int stat64(const char *path, struct stat *result)
{
    return stat(path, result);
}

int mkfifo(const char *path, mode_t mode)
{
    (void)path;
    (void)mode;
    errno = ENOSYS;
    return -1;
}

int chroot(const char *path)
{
    (void)path;
    errno = ENOSYS;
    return -1;
}

int linkat(int old_dirfd, const char *old_path, int new_dirfd, const char *new_path, int flags)
{
    (void)old_dirfd;
    (void)old_path;
    (void)new_dirfd;
    (void)new_path;
    (void)flags;
    errno = ENOSYS;
    return -1;
}

int utimensat(int dirfd, const char *path, const struct timespec times[2], int flags)
{
    (void)dirfd;
    (void)path;
    (void)times;
    (void)flags;
    errno = ENOSYS;
    return -1;
}

int futimens(int fd, const struct timespec times[2])
{
    (void)fd;
    (void)times;
    errno = ENOSYS;
    return -1;
}

int clock_nanosleep(clockid_t clock, int flags, const struct timespec *request, struct timespec *remaining)
{
    (void)clock;
    if ((flags & TIMER_ABSTIME) == 0) {
        return nanosleep(request, remaining) == 0 ? 0 : errno;
    }
    struct timespec now;
    if (clock_gettime(clock, &now) != 0) {
        return errno;
    }
    struct timespec delta;
    delta.tv_sec = request->tv_sec - now.tv_sec;
    delta.tv_nsec = request->tv_nsec - now.tv_nsec;
    if (delta.tv_nsec < 0) {
        delta.tv_sec--;
        delta.tv_nsec += 1000000000L;
    }
    if (delta.tv_sec < 0) {
        return 0;
    }
    return nanosleep(&delta, remaining) == 0 ? 0 : errno;
}

pid_t getppid(void)
{
    errno = ENOSYS;
    return -1;
}

int pause(void)
{
    errno = ENOSYS;
    return -1;
}

__attribute__((weak)) unsigned long getauxval(unsigned long type)
{
    (void)type;
    errno = ENOENT;
    return 0;
}

const char *gnu_get_libc_version(void)
{
    /* A compatibility identity for software that probes glibc, not a claim
     * that StoatOS is glibc. The stable ABI level is the oldest useful one. */
    return "2.17";
}

struct dirent *readdir64(DIR *directory)
{
    return readdir(directory);
}

DIR *fdopendir(int fd)
{
    (void)fd;
    errno = ENOTSUP;
    return NULL;
}

int sched_getaffinity(pid_t pid, size_t size, unsigned long *mask)
{
    (void)pid;
    if (!mask || size < sizeof(unsigned long)) {
        errno = EINVAL;
        return -1;
    }
    memset(mask, 0, size);
    mask[0] = 1; /* StoatOS currently runs on the boot CPU only. */
    return 0;
}

int posix_spawnattr_init(posix_spawnattr_t *attributes)
{
    if (!attributes) {
        return EINVAL;
    }
    *attributes = 0;
    return 0;
}

int posix_spawnattr_destroy(posix_spawnattr_t *attributes)
{
    (void)attributes;
    return 0;
}

int posix_spawnattr_setflags(posix_spawnattr_t *attributes, short flags)
{
    if (!attributes) {
        return EINVAL;
    }
    *attributes = flags;
    return 0;
}

int posix_spawnattr_setpgroup(posix_spawnattr_t *attributes, pid_t pgroup)
{
    (void)attributes;
    (void)pgroup;
    return 0;
}

int getaddrinfo(const char *node, const char *service, const void *hints, void *result)
{
    (void)node;
    (void)service;
    (void)hints;
    (void)result;
    return -11; /* EAI_SYSTEM */
}

void freeaddrinfo(void *result)
{
    (void)result;
}

const char *gai_strerror(int error)
{
    (void)error;
    return "address lookup is not available";
}

int __res_init(void)
{
    return 0;
}

int getpwuid_r(uid_t uid, struct passwd *entry, char *buffer, size_t size, struct passwd **result)
{
    (void)uid;
    (void)entry;
    (void)buffer;
    (void)size;
    if (result) {
        *result = NULL;
    }
    errno = ENOENT;
    return ENOENT;
}

int setuid(uid_t uid)
{
    (void)uid;
    errno = ENOSYS;
    return -1;
}

int setgid(gid_t gid)
{
    (void)gid;
    errno = ENOSYS;
    return -1;
}

int setgroups(size_t count, const gid_t *groups)
{
    (void)count;
    (void)groups;
    errno = ENOSYS;
    return -1;
}

int setpgid(pid_t pid, pid_t pgroup)
{
    (void)pid;
    (void)pgroup;
    errno = ENOSYS;
    return -1;
}

int setsid(void)
{
    errno = ENOSYS;
    return -1;
}

int killpg(pid_t pgroup, int number)
{
    if (pgroup <= 0) {
        errno = EINVAL;
        return -1;
    }
    return kill(-pgroup, number);
}

int waitid(int idtype, unsigned int id, siginfo_t *info, int options)
{
    (void)idtype;
    (void)id;
    (void)info;
    (void)options;
    errno = ENOSYS;
    return -1;
}

int pipe2(int fds[2], int flags)
{
    if (pipe(fds) != 0) {
        return -1;
    }
    if ((flags & O_CLOEXEC) != 0) {
        fcntl(fds[0], F_SETFD, FD_CLOEXEC);
        fcntl(fds[1], F_SETFD, FD_CLOEXEC);
    }
    if ((flags & O_NONBLOCK) != 0) {
        fcntl(fds[0], F_SETFL, fcntl(fds[0], F_GETFL) | O_NONBLOCK);
        fcntl(fds[1], F_SETFL, fcntl(fds[1], F_GETFL) | O_NONBLOCK);
    }
    return 0;
}

int fstatat64(int dirfd, const char *path, struct stat *result, int flags)
{
    (void)flags; /* StoatOS has no symbolic links. */
    if (dirfd != AT_FDCWD) {
        errno = ENOTSUP;
        return -1;
    }
    return stat(path, result);
}

/* No symbolic links exist here, so canonicalising a path is lexical: make it
 * absolute, collapse "." and "..", drop empty components, then check that the
 * result names an existing file. `resolved` may be NULL (the result is then
 * allocated for the caller). */
char *realpath(const char *path, char *resolved)
{
    if (path == NULL || path[0] == '\0') {
        errno = ENOENT;
        return NULL;
    }
    char working[PATH_MAX];
    if (path[0] == '/') {
        if (strlen(path) >= sizeof working) {
            errno = ENAMETOOLONG;
            return NULL;
        }
        strcpy(working, path);
    } else {
        if (getcwd(working, sizeof working) == NULL) {
            return NULL;
        }
        size_t used = strlen(working);
        if (used + 1 + strlen(path) >= sizeof working) {
            errno = ENAMETOOLONG;
            return NULL;
        }
        working[used++] = '/';
        strcpy(working + used, path);
    }

    char canonical[PATH_MAX];
    size_t used = 0;
    canonical[used++] = '/';
    const char *at = working;
    while (*at != '\0') {
        while (*at == '/') {
            at++;
        }
        if (*at == '\0') {
            break;
        }
        const char *component = at;
        while (*at != '\0' && *at != '/') {
            at++;
        }
        size_t length = (size_t)(at - component);
        if (length == 1 && component[0] == '.') {
            continue;
        }
        if (length == 2 && component[0] == '.' && component[1] == '.') {
            if (used > 1) {
                used--;
                while (used > 1 && canonical[used - 1] == '/') {
                    used--;
                }
            }
            continue;
        }
        if (used > 1) {
            if (used + 1 >= sizeof canonical) {
                errno = ENAMETOOLONG;
                return NULL;
            }
            canonical[used++] = '/';
        }
        if (used + length >= sizeof canonical) {
            errno = ENAMETOOLONG;
            return NULL;
        }
        memcpy(canonical + used, component, length);
        used += length;
    }
    canonical[used] = '\0';

    // Programs such as foremost call realpath() on an output directory that
    // does not exist yet and use the buffer even when NULL is returned. POSIX
    // leaves the buffer unspecified on failure, so filling it with the
    // canonical path is allowed and is what those callers expect.
    char *out = resolved != NULL ? resolved : malloc(used + 1);
    if (out == NULL) {
        errno = ENOMEM;
        return NULL;
    }
    memcpy(out, canonical, used + 1);
    struct stat info;
    if (stat(canonical, &info) < 0) {
        int error = errno;
        if (resolved == NULL) {
            free(out);
        }
        errno = error;
        return NULL;
    }
    return out;
}

ssize_t sendfile64(int out_fd, int in_fd, off_t *offset, size_t count)
{
    (void)out_fd;
    (void)in_fd;
    (void)offset;
    (void)count;
    errno = ENOSYS;
    return -1;
}

ssize_t splice(int in_fd, off_t *in_offset, int out_fd, off_t *out_offset, size_t count, unsigned int flags)
{
    (void)in_fd;
    (void)in_offset;
    (void)out_fd;
    (void)out_offset;
    (void)count;
    (void)flags;
    errno = ENOSYS;
    return -1;
}

int posix_spawnp(pid_t *pid, const char *path, const posix_spawn_file_actions_t *actions,
                 const posix_spawnattr_t *attributes, char *const arguments[], char *const environment[])
{
    return posix_spawn(pid, path, actions, attributes, arguments, environment);
}

int posix_spawnattr_setsigdefault(posix_spawnattr_t *attributes, const sigset_t *signals)
{
    (void)attributes;
    (void)signals;
    return 0;
}

int accept4(int fd, struct sockaddr *address, socklen_t *length, int flags)
{
    int accepted = accept(fd, address, length);
    if (accepted < 0) {
        return -1;
    }
    if ((flags & SOCK_NONBLOCK) != 0) {
        int current = fcntl(accepted, F_GETFL);
        if (current < 0 || fcntl(accepted, F_SETFL, current | O_NONBLOCK) < 0) {
            close(accepted);
            return -1;
        }
    }
    if ((flags & SOCK_CLOEXEC) != 0) {
        if (fcntl(accepted, F_SETFD, FD_CLOEXEC) < 0) {
            close(accepted);
            return -1;
        }
    }
    return accepted;
}

/* glibc-compatible spelling used by Rust's Unix libc crate.  This is the
 * same per-thread errno object as the StoatOS-native symbol, not a new
 * error-state implementation. */
int *errno_location(void)
{
    return &errno;
}

int *__errno_location(void)
{
    return &errno;
}

int __xpg_strerror_r(int number, char *buffer, size_t size)
{
    return strerror_r(number, buffer, size);
}

/* GCC/Clang stack protector runtime. The guard is randomized from the kernel
 * entropy source before any instrumented function can return; the fixed value
 * is only a fallback for a failed getrandom. __stoat_start calls this before
 * dynamic linking and constructors, so even a constructor's own canary is
 * unpredictable. */
uintptr_t __stack_chk_guard = 0x9e3779b97f4a7c15ull;

__attribute__((no_stack_protector)) void __stoat_init_stack_guard(void)
{
    // Run once, before constructors. Re-randomizing later would invalidate the
    // canary already saved by a caller's prologue; the constructor exists only
    // for programs that reach it without the __stoat_start call.
    static int ready;
    if (ready) {
        return;
    }
    ready = 1;
    uintptr_t guard = 0;
    if (getrandom(&guard, sizeof guard, 0) == (ssize_t)sizeof guard && guard != 0) {
        __stack_chk_guard = guard;
    }
}

__attribute__((constructor)) static void initialize_stack_guard(void)
{
    __stoat_init_stack_guard();
}

__attribute__((no_stack_protector)) void __stack_chk_fail(void)
{
    static const char message[] = "*** stack smashing detected ***\n";
    write(2, message, sizeof message - 1);
    abort();
}
