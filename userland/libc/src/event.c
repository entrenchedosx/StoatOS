/* Event counters and readiness sets over the ABI 1.11 calls. */
#include "internal.h"
#include <errno.h>
#include <stdint.h>
#include <sys/epoll.h>
#include <sys/eventfd.h>
#include <stoat/syscall.h>
#include <unistd.h>

#define SYS(n, a, b, c, d) stoat_syscall((n), (long)(a), (long)(b), (long)(c), (long)(d))

int eventfd(unsigned int initial, int flags)
{
    return (int)__stoat_result(SYS(STOAT_SYS_EVENTFD, initial, flags, 0, 0));
}

int eventfd_read(int fd, eventfd_t *value)
{
    if (!value) {
        errno = EFAULT;
        return -1;
    }
    if (read(fd, value, sizeof *value) != (ssize_t)sizeof *value) {
        return -1;
    }
    return 0;
}

int eventfd_write(int fd, eventfd_t value)
{
    if (write(fd, &value, sizeof value) != (ssize_t)sizeof value) {
        return -1;
    }
    return 0;
}

int epoll_create1(int flags)
{
    if (flags & ~EPOLL_CLOEXEC) {
        errno = EINVAL;
        return -1;
    }
    return (int)__stoat_result(SYS(STOAT_SYS_EPOLL_CREATE, flags, 0, 0, 0));
}

int epoll_ctl(int epoll_fd, int operation, int fd, struct epoll_event *event)
{
    if (operation != EPOLL_CTL_DEL && !event) {
        errno = EFAULT;
        return -1;
    }
    return (int)__stoat_result(SYS(STOAT_SYS_EPOLL_CTL, epoll_fd, operation, fd, event));
}

int epoll_wait(int epoll_fd, struct epoll_event *events, int max_events, int timeout_ms)
{
    if (!events || max_events <= 0) {
        errno = EINVAL;
        return -1;
    }
    return (int)__stoat_result(SYS(STOAT_SYS_EPOLL_WAIT, epoll_fd, events, max_events, timeout_ms));
}
