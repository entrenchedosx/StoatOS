/* Timer descriptors over the ABI 1.18 calls. */
#include "internal.h"
#include <errno.h>
#include <stdint.h>
#include <sys/timerfd.h>
#include <stoat/syscall.h>

/* The wire record is four 64-bit fields: interval seconds and nanoseconds,
 * then value seconds and nanoseconds. */
#define SPEC_FIELDS 4

static void pack(uint64_t *words, const struct itimerspec *spec)
{
    words[0] = (uint64_t)spec->it_interval.tv_sec;
    words[1] = (uint64_t)spec->it_interval.tv_nsec;
    words[2] = (uint64_t)spec->it_value.tv_sec;
    words[3] = (uint64_t)spec->it_value.tv_nsec;
}

static void unpack(const uint64_t *words, struct itimerspec *spec)
{
    spec->it_interval.tv_sec = (time_t)words[0];
    spec->it_interval.tv_nsec = (long)words[1];
    spec->it_value.tv_sec = (time_t)words[2];
    spec->it_value.tv_nsec = (long)words[3];
}

int timerfd_create(int clockid, int flags)
{
    return (int)__stoat_result(stoat_syscall(STOAT_SYS_TIMERFD_CREATE, clockid, flags, 0, 0));
}

int timerfd_settime(int fd, int flags, const struct itimerspec *new_value, struct itimerspec *old_value)
{
    if (!new_value) {
        errno = EFAULT;
        return -1;
    }
    /* POSIX reports the previous setting; the kernel reports the state before
     * arming, so a caller that only wants to replace the timer can pass NULL. */
    if (old_value && timerfd_gettime(fd, old_value) != 0) {
        return -1;
    }
    uint64_t words[SPEC_FIELDS];
    pack(words, new_value);
    return (int)__stoat_result(stoat_syscall(STOAT_SYS_TIMERFD_SETTIME, fd, flags, (long)words, 0));
}

int timerfd_gettime(int fd, struct itimerspec *current_value)
{
    if (!current_value) {
        errno = EFAULT;
        return -1;
    }
    uint64_t words[SPEC_FIELDS];
    long result = stoat_syscall(STOAT_SYS_TIMERFD_GETTIME, fd, (long)words, 0, 0);
    if (result < 0) {
        errno = (int)-result;
        return -1;
    }
    unpack(words, current_value);
    return 0;
}
