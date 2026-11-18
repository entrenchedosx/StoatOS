/* timerfd: a real descriptor in poll, epoll and read; one-shot, periodic,
 * absolute and disarmed timers; and the refusals. The timing assertions are
 * deliberately loose because QEMU/TCG coalesces host time, but the ordering
 * assertions (not ready before, ready after) are exact. */
// tiger-stack: 128
#include <errno.h>
#include <poll.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>
#include <sys/epoll.h>
#include <sys/timerfd.h>
#include <time.h>
#include <unistd.h>
#include "check.h"

static struct itimerspec every(long interval_ms, long value_ms)
{
    struct itimerspec spec;
    memset(&spec, 0, sizeof spec);
    spec.it_interval.tv_sec = interval_ms / 1000;
    spec.it_interval.tv_nsec = (interval_ms % 1000) * 1000000L;
    spec.it_value.tv_sec = value_ms / 1000;
    spec.it_value.tv_nsec = (value_ms % 1000) * 1000000L;
    return spec;
}

static void sleep_ms(long milliseconds)
{
    struct timespec nap = {milliseconds / 1000, (milliseconds % 1000) * 1000000L};
    nanosleep(&nap, NULL);
}

int main(void)
{
    /* 1. A fresh timer is disarmed: poll is silent and a non-blocking read says
     * there is nothing yet, not zero expirations. */
    int fd = timerfd_create(CLOCK_MONOTONIC, TFD_NONBLOCK | TFD_CLOEXEC);
    CHECK(fd >= 0);
    struct pollfd waiting = {.fd = fd, .events = POLLIN};
    CHECK(poll(&waiting, 1, 0) == 0);
    CHECK(waiting.revents == 0);
    uint64_t count = 999;
    CHECK(read(fd, &count, sizeof count) == -1);
    CHECK(errno == EAGAIN);

    /* 2. A one-shot timer reports the pending time, then becomes readable once
     * and goes quiet. */
    struct itimerspec spec = every(0, 40);
    CHECK(timerfd_settime(fd, 0, &spec, NULL) == 0);
    struct itimerspec current;
    CHECK(timerfd_gettime(fd, &current) == 0);
    CHECK(current.it_value.tv_sec == 0);
    CHECK(current.it_value.tv_nsec > 0 && current.it_value.tv_nsec <= 40 * 1000000L);
    CHECK(poll(&waiting, 1, 0) == 0);
    sleep_ms(60);
    CHECK(poll(&waiting, 1, 0) == 1);
    CHECK((waiting.revents & POLLIN) != 0);
    CHECK(read(fd, &count, sizeof count) == (ssize_t)sizeof count);
    CHECK(count == 1);
    CHECK(poll(&waiting, 1, 0) == 0);
    CHECK(read(fd, &count, sizeof count) == -1 && errno == EAGAIN);

    /* 3. A blocking read waits for the deadline. */
    int blocking = timerfd_create(CLOCK_MONOTONIC, 0);
    CHECK(blocking >= 0);
    struct itimerspec soon = every(0, 30);
    CHECK(timerfd_settime(blocking, 0, &soon, NULL) == 0);
    count = 0;
    CHECK(read(blocking, &count, sizeof count) == (ssize_t)sizeof count);
    CHECK(count == 1);

    /* 4. A periodic timer accumulates expirations instead of losing the ones
     * that fired while nobody was reading. */
    int periodic = timerfd_create(CLOCK_MONOTONIC, TFD_NONBLOCK);
    CHECK(periodic >= 0);
    struct itimerspec tick = every(20, 20);
    CHECK(timerfd_settime(periodic, 0, &tick, NULL) == 0);
    sleep_ms(90);
    CHECK(read(periodic, &count, sizeof count) == (ssize_t)sizeof count);
    CHECK(count >= 2);
    CHECK(timerfd_gettime(periodic, &current) == 0);
    CHECK(current.it_interval.tv_nsec == 20 * 1000000L);

    /* 5. epoll reports the descriptor through the same readiness rule as poll,
     * with the caller's data preserved. */
    int ep = epoll_create1(0);
    CHECK(ep >= 0);
    struct epoll_event interest;
    memset(&interest, 0, sizeof interest);
    interest.events = EPOLLIN;
    interest.data.u64 = 0x1234;
    CHECK(epoll_ctl(ep, EPOLL_CTL_ADD, periodic, &interest) == 0);
    /* Re-arm so nothing is pending when the wait starts: the epoll waiter must
     * actually sleep and be woken by the timer's deadline, not find the timer
     * already readable. */
    CHECK(timerfd_settime(periodic, 0, &tick, NULL) == 0);
    struct timespec started, finished;
    CHECK(clock_gettime(CLOCK_MONOTONIC, &started) == 0);
    struct epoll_event ready;
    int epoll_result = epoll_wait(ep, &ready, 1, 500);
    CHECK(clock_gettime(CLOCK_MONOTONIC, &finished) == 0);
    long waited_ms = (finished.tv_sec - started.tv_sec) * 1000L + (finished.tv_nsec - started.tv_nsec) / 1000000L;
    CHECK(epoll_result == 1);
    CHECK(waited_ms >= 5);
    CHECK((ready.events & EPOLLIN) != 0);
    CHECK(ready.data.u64 == 0x1234);
    CHECK(read(periodic, &count, sizeof count) == (ssize_t)sizeof count && count >= 1);

    /* 6. An absolute deadline in the past is already expired. */
    int absolute = timerfd_create(CLOCK_MONOTONIC, TFD_NONBLOCK);
    CHECK(absolute >= 0);
    struct itimerspec past = every(0, 1);
    CHECK(timerfd_settime(absolute, TFD_TIMER_ABSTIME, &past, NULL) == 0);
    CHECK(read(absolute, &count, sizeof count) == (ssize_t)sizeof count);
    CHECK(count >= 1);

    /* 7. Disarming drops the interval and makes the descriptor quiet again. */
    struct itimerspec off = every(0, 0);
    CHECK(timerfd_settime(periodic, 0, &off, NULL) == 0);
    CHECK(read(periodic, &count, sizeof count) == -1 && errno == EAGAIN);
    struct pollfd disarmed = {.fd = periodic, .events = POLLIN};
    CHECK(poll(&disarmed, 1, 0) == 0 && disarmed.revents == 0);

    /* 8. Refusals: an unsupported clock, unknown flags, a bad specification, a
     * descriptor that is not a timer, and a short read. */
    CHECK(timerfd_create(CLOCK_REALTIME, 0) == -1 && errno == EINVAL);
    CHECK(timerfd_create(99, 0) == -1 && errno == EINVAL);
    CHECK(timerfd_create(CLOCK_MONOTONIC, 0x4000) == -1 && errno == EINVAL);
    struct itimerspec invalid = every(0, 1);
    invalid.it_value.tv_nsec = 1000000000L;
    CHECK(timerfd_settime(fd, 0, &invalid, NULL) == -1 && errno == EINVAL);
    CHECK(timerfd_settime(1, 0, &spec, NULL) == -1 && errno == EINVAL);
    CHECK(timerfd_settime(fd, 0x40, &spec, NULL) == -1 && errno == EINVAL);
    CHECK(timerfd_settime(fd, 0, NULL, NULL) == -1 && errno == EFAULT);
    CHECK(timerfd_gettime(fd, NULL) == -1 && errno == EFAULT);
    uint32_t narrow = 0;
    CHECK(read(fd, &narrow, sizeof narrow) == -1 && errno == EINVAL);
    CHECK(write(fd, &count, sizeof count) == -1 && errno == EINVAL);

    /* 9. Closing a descriptor releases it; using it afterwards is EBADF. */
    CHECK(close(fd) == 0);
    CHECK(read(fd, &count, sizeof count) == -1 && errno == EBADF);
    CHECK(timerfd_gettime(fd, &current) == -1 && errno == EBADF);

    CHECK(close(blocking) == 0);
    CHECK(close(periodic) == 0);
    CHECK(close(absolute) == 0);
    CHECK(close(ep) == 0);
    PASS("timerfdtest");
}
