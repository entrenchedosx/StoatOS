/* select() over poll().
 *
 * The kernel exposes one readiness primitive, poll(). This translation keeps
 * POSIX's fd_set interface working for read/write/except readiness. Exceptional
 * conditions are reported through POLLPRI; there is no separate kernel
 * exception queue, so a descriptor with no POLLPRI never appears in exceptfds.
 */
#include "internal.h"
#include <poll.h>
#include <string.h>
#include <sys/select.h>

int select(int nfds, fd_set *readfds, fd_set *writefds, fd_set *exceptfds, struct timeval *timeout)
{
    if (nfds < 0 || nfds > FD_SETSIZE) {
        errno = EINVAL;
        return -1;
    }
    if (timeout && (timeout->tv_sec < 0 || timeout->tv_usec < 0 || timeout->tv_usec >= 1000000)) {
        errno = EINVAL;
        return -1;
    }

    struct pollfd descriptors[FD_SETSIZE];
    int fd_map[FD_SETSIZE];
    int count = 0;
    for (int fd = 0; fd < nfds; fd++) {
        short events = 0;
        if (readfds && FD_ISSET(fd, readfds)) {
            events |= POLLIN;
        }
        if (writefds && FD_ISSET(fd, writefds)) {
            events |= POLLOUT;
        }
        if (exceptfds && FD_ISSET(fd, exceptfds)) {
            events |= POLLPRI;
        }
        if (events) {
            descriptors[count].fd = fd;
            descriptors[count].events = events;
            descriptors[count].revents = 0;
            fd_map[count] = fd;
            count++;
        }
    }

    int milliseconds = -1;
    if (timeout) {
        long long microseconds = (long long)timeout->tv_sec * 1000000 + timeout->tv_usec;
        long long rounded = (microseconds + 999) / 1000;
        milliseconds = rounded > 0x7fffffffLL ? 0x7fffffff : (int)rounded;
    }
    int ready = poll(descriptors, (nfds_t)count, milliseconds);
    if (ready < 0) {
        return -1;
    }

    if (readfds) {
        FD_ZERO(readfds);
    }
    if (writefds) {
        FD_ZERO(writefds);
    }
    if (exceptfds) {
        FD_ZERO(exceptfds);
    }
    int reported = 0;
    for (int index = 0; index < count; index++) {
        short revents = descriptors[index].revents;
        int fd = fd_map[index];
        int any = 0;
        /* A member of any of the caller's sets that names no open description
         * is an error, not a descriptor that is merely not ready. `poll` has
         * already told us with POLLNVAL; POSIX requires select to fail. */
        if (revents & POLLNVAL) {
            errno = EBADF;
            return -1;
        }
        /* An error or hangup condition satisfies both kinds of interest: a
         * caller waiting only for write readiness on a pipe with no readers
         * must be told, not handed a count with an empty set. `any` counts a
         * descriptor only when the set the caller passed was actually marked. */
        if (revents & (POLLIN | POLLHUP | POLLERR)) {
            if (readfds) {
                FD_SET(fd, readfds);
                any = 1;
            }
        }
        if (revents & (POLLOUT | POLLHUP | POLLERR)) {
            if (writefds) {
                FD_SET(fd, writefds);
                any = 1;
            }
        }
        if (revents & POLLPRI) {
            if (exceptfds) {
                FD_SET(fd, exceptfds);
            }
            any = 1;
        }
        reported += any;
    }
    return reported;
}
