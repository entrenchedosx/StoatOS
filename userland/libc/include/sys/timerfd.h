#ifndef _SYS_TIMERFD_H
#define _SYS_TIMERFD_H

#include <time.h>
#include <stoat/cdefs.h>

__BEGIN_DECLS

/* A timer descriptor becomes readable when the timer expires. read() returns
 * the number of expirations since the previous read as a 64-bit value, so a
 * late reader learns that several fired instead of losing them. */
#define TFD_NONBLOCK 0x800
#define TFD_CLOEXEC 0x80000
/* timerfd_settime() interprets it_value as a CLOCK_MONOTONIC deadline. */
#define TFD_TIMER_ABSTIME 1

struct itimerspec {
    struct timespec it_interval;
    struct timespec it_value;
};

/* Only CLOCK_MONOTONIC is supported: it is the one timeline the kernel
 * disciplines. An unsupported clock is refused with EINVAL rather than mapped
 * onto a clock with different semantics. */
int timerfd_create(int clockid, int flags);
int timerfd_settime(int fd, int flags, const struct itimerspec *new_value, struct itimerspec *old_value);
int timerfd_gettime(int fd, struct itimerspec *current_value);

__END_DECLS

#endif
