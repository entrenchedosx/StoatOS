/* Small POSIX system-identity and resource interfaces used by NSPR.
 *
 * StoatOS is single-user and single-host: there are no credentials to report,
 * the host name is a fixed local name, and resource limits are constants the
 * kernel enforces. These functions report those facts instead of pretending a
 * configurable multi-user system exists. */
#include "internal.h"
#include <errno.h>
#include <fcntl.h>
#include <stdarg.h>
#include <string.h>
#include <sys/ioctl.h>
#include <sys/resource.h>
#include <sys/utsname.h>
#include <unistd.h>

#define COPY_FIELD(field, text)                                                                                                                        \
    do {                                                                                                                                               \
        size_t length = sizeof(text) - 1;                                                                                                               \
        memcpy(result->field, text, length);                                                                                                           \
        result->field[length] = 0;                                                                                                                     \
    } while (0)

int uname(struct utsname *result)
{
    if (!result) {
        errno = EFAULT;
        return -1;
    }
    memset(result, 0, sizeof *result);
    COPY_FIELD(sysname, "StoatOS");
    COPY_FIELD(nodename, "stoat");
    COPY_FIELD(release, "2.0");
    COPY_FIELD(version, "StoatOS 2.0");
    COPY_FIELD(machine, "x86_64");
    return 0;
}

int gethostname(char *name, size_t size)
{
    static const char hostname[] = "stoat";
    if (!name) {
        errno = EFAULT;
        return -1;
    }
    if (size < sizeof hostname) {
        errno = ENAMETOOLONG;
        return -1;
    }
    memcpy(name, hostname, sizeof hostname);
    return 0;
}

/* There are no users: everything runs with the same authority, and the kernel
 * has no setuid concept. Reporting 0 is the single-user model, not a bypass. */
uid_t getuid(void)
{
    return 0;
}

uid_t geteuid(void)
{
    return 0;
}

gid_t getgid(void)
{
    return 0;
}

gid_t getegid(void)
{
    return 0;
}

int getpagesize(void)
{
    return 4096;
}

int getrlimit(int resource, struct rlimit *limits)
{
    if (!limits) {
        errno = EFAULT;
        return -1;
    }
    switch (resource) {
    case RLIMIT_NOFILE:
        /* docs/ABI.md and docs/POSIX_COMPATIBILITY.md: 128 descriptors per
         * process. Every descriptor type shares this table. */
        limits->rlim_cur = 128;
        limits->rlim_max = 128;
        return 0;
    case RLIMIT_STACK:
        /* The default main stack is 64 KiB (PT_GNU_STACK may ask for more), and
         * a thread stack may be raised to 4 MiB by pthread_attr_setstacksize. */
        limits->rlim_cur = 65536;
        limits->rlim_max = 4UL << 20;
        return 0;
    case RLIMIT_NPROC:
        limits->rlim_cur = 128;
        limits->rlim_max = 128;
        return 0;
    default:
        errno = EINVAL;
        return -1;
    }
}

int setrlimit(int resource, const struct rlimit *limits)
{
    (void)resource;
    (void)limits;
    errno = EPERM; /* the kernel's limits are not adjustable from user space */
    return -1;
}

int ioctl(int fd, unsigned long request, ...)
{
    /* Rust's TcpStream::connect_timeout and portable nonblocking socket code
     * use the historical FIONBIO spelling.  The kernel's actual nonblocking
     * state lives in the descriptor flags, so translate it to F_GETFL/F_SETFL
     * rather than reporting a fake success. */
    if (request == FIONBIO) {
        va_list arguments;
        va_start(arguments, request);
        void *value = va_arg(arguments, void *);
        va_end(arguments);
        if (!value) {
            errno = EFAULT;
            return -1;
        }
        int enable = *(const int *)value != 0;
        int flags = fcntl(fd, F_GETFL, 0);
        if (flags < 0) {
            return -1;
        }
        flags = enable ? (flags | O_NONBLOCK) : (flags & ~O_NONBLOCK);
        return fcntl(fd, F_SETFL, flags);
    }

    /* Portable code uses the historical FIOCLEX spelling when SOCK_CLOEXEC
     * was not requested at creation time. */
    if (request == FIOCLEX) {
        return fcntl(fd, F_SETFD, FD_CLOEXEC);
    }

    errno = ENOTTY;
    return -1;
}
