/* Event-driven I/O acceptance test: event counters and readiness sets.
 *
 * Checked here: the counter's accumulate/read-and-reset and semaphore modes and
 * its overflow behaviour; level-triggered and edge-triggered epoll reports for a
 * pipe, a socket and an event counter; the timeout of epoll_wait and of poll;
 * and the fact that closing a registered descriptor drops the registration
 * instead of reporting it forever.
 */
// stoat-stack: 128
#include <errno.h>
#include <poll.h>
#include <signal.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/epoll.h>
#include <sys/eventfd.h>
#include <sys/socket.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>
#include "check.h"

static long long milliseconds(void)
{
    struct timespec now;
    CHECK(clock_gettime(CLOCK_MONOTONIC, &now) == 0);
    return (long long)now.tv_sec * 1000 + now.tv_nsec / 1000000;
}

static void test_event_counter(void)
{
    int fd = eventfd(0, 0);
    CHECK(fd >= 0);

    eventfd_t value = 0;
    CHECK(eventfd_write(fd, 5) == 0);
    CHECK(eventfd_read(fd, &value) == 0 && value == 5);

    /* Values accumulate until a read resets them. */
    CHECK(eventfd_write(fd, 3) == 0);
    CHECK(eventfd_write(fd, 4) == 0);
    CHECK(eventfd_read(fd, &value) == 0 && value == 7);

    /* A zero counter with no data blocks a non-blocking read. */
    int nonblocking = eventfd(0, EFD_NONBLOCK);
    CHECK(nonblocking >= 0);
    errno = 0;
    CHECK(read(nonblocking, &value, sizeof value) == -1 && errno == EAGAIN);

    /* A counter at its limit refuses more, so a writer waits for a reader. */
    CHECK(eventfd_write(nonblocking, (eventfd_t)0xfffffffffffffffeULL) == 0);
    errno = 0;
    CHECK(eventfd_write(nonblocking, 1) == -1 && errno == EAGAIN);
    CHECK(eventfd_read(nonblocking, &value) == 0 && value == 0xfffffffffffffffeULL);

    /* A semaphore counter hands out one at a time. Non-blocking, so draining it
     * reports EAGAIN instead of waiting for another post. */
    int semaphore = eventfd(3, EFD_SEMAPHORE | EFD_NONBLOCK);
    CHECK(semaphore >= 0);
    CHECK(eventfd_read(semaphore, &value) == 0 && value == 1);
    CHECK(eventfd_read(semaphore, &value) == 0 && value == 1);
    CHECK(eventfd_read(semaphore, &value) == 0 && value == 1);
    errno = 0;
    CHECK(read(semaphore, &value, sizeof value) == -1 && errno == EAGAIN);

    /* poll() sees the counter's readiness. */
    CHECK(eventfd_write(fd, 1) == 0);
    struct pollfd watched = {.fd = fd, .events = POLLIN, .revents = 0};
    CHECK(poll(&watched, 1, 0) == 1);
    CHECK((watched.revents & POLLIN) != 0);
    CHECK(eventfd_read(fd, &value) == 0 && value == 1);
    watched.revents = 0;
    CHECK(poll(&watched, 1, 0) == 0);

    printf("iowait: eventfd accumulate=7 semaphore=1 overflow=refused\n");
    close(fd);
    close(nonblocking);
    close(semaphore);
}

static void test_epoll_basic(void)
{
    int epoll = epoll_create1(0);
    CHECK(epoll >= 0);
    int pipefd[2];
    CHECK(pipe(pipefd) == 0);
    int pair[2];
    CHECK(socketpair(AF_UNIX, SOCK_STREAM, 0, pair) == 0);
    int counter = eventfd(0, EFD_NONBLOCK);
    CHECK(counter >= 0);

    struct epoll_event registration;
    memset(&registration, 0, sizeof registration);
    registration.events = EPOLLIN;
    registration.data.u64 = 0x1111;
    CHECK(epoll_ctl(epoll, EPOLL_CTL_ADD, pipefd[0], &registration) == 0);
    registration.data.u64 = 0x2222;
    CHECK(epoll_ctl(epoll, EPOLL_CTL_ADD, pair[0], &registration) == 0);
    registration.data.u64 = 0x3333;
    CHECK(epoll_ctl(epoll, EPOLL_CTL_ADD, counter, &registration) == 0);

    /* Registering the same descriptor twice is an error, not a second entry. */
    errno = 0;
    CHECK(epoll_ctl(epoll, EPOLL_CTL_ADD, pipefd[0], &registration) == -1 && errno == EEXIST);
    errno = 0;
    CHECK(epoll_ctl(epoll, EPOLL_CTL_ADD, 99, &registration) == -1 && errno == EBADF);

    struct epoll_event events[8];
    memset(events, 0, sizeof events);
    CHECK(epoll_wait(epoll, events, 8, 0) == 0);

    CHECK(write(pipefd[1], "pipe", 4) == 4);
    int ready = epoll_wait(epoll, events, 8, 0);
    CHECK(ready == 1);
    CHECK(events[0].data.u64 == 0x1111);
    CHECK((events[0].events & EPOLLIN) != 0);

    /* Level-triggered: the data is still there, so it is reported again. */
    memset(events, 0, sizeof events);
    CHECK(epoll_wait(epoll, events, 8, 0) == 1 && events[0].data.u64 == 0x1111);
    char buffer[8] = {0};
    CHECK(read(pipefd[0], buffer, sizeof buffer) == 4);
    CHECK(epoll_wait(epoll, events, 8, 0) == 0);

    /* A socket and an event counter report through the same set. */
    CHECK(write(pair[1], "sock", 4) == 4);
    CHECK(eventfd_write(counter, 1) == 0);
    memset(events, 0, sizeof events);
    ready = epoll_wait(epoll, events, 8, 0);
    CHECK(ready == 2);
    int saw_socket = 0, saw_counter = 0;
    for (int i = 0; i < ready; i++) {
        saw_socket += events[i].data.u64 == 0x2222;
        saw_counter += events[i].data.u64 == 0x3333;
    }
    CHECK(saw_socket == 1 && saw_counter == 1);
    eventfd_t value = 0;
    CHECK(eventfd_read(counter, &value) == 0 && value == 1);
    CHECK(read(pair[0], buffer, sizeof buffer) == 4);

    /* Removing an interest is immediate. */
    CHECK(epoll_ctl(epoll, EPOLL_CTL_DEL, pipefd[0], NULL) == 0);
    errno = 0;
    CHECK(epoll_ctl(epoll, EPOLL_CTL_DEL, pipefd[0], NULL) == -1 && errno == ENOENT);
    CHECK(write(pipefd[1], "x", 1) == 1);
    CHECK(epoll_wait(epoll, events, 8, 0) == 0);

    /* A descriptor closed while registered is forgotten, not reported. Its peer
     * is gone too, so writing to it reports EPIPE once SIGPIPE is ignored. */
    CHECK(signal(SIGPIPE, SIG_IGN) != SIG_ERR);
    close(pair[0]);
    errno = 0;
    CHECK(write(pair[1], "y", 1) == -1 && errno == EPIPE);
    CHECK(epoll_wait(epoll, events, 8, 0) == 0);
    errno = 0;
    CHECK(epoll_ctl(epoll, EPOLL_CTL_DEL, pair[0], NULL) == -1 && errno == EBADF);
    /* A readiness set cannot be registered in another set. */
    int other = epoll_create1(0);
    CHECK(other >= 0);
    errno = 0;
    CHECK(epoll_ctl(other, EPOLL_CTL_ADD, epoll, &registration) == -1 && errno == EINVAL);

    printf("iowait: epoll level-triggered pipe=1 socket=1 eventfd=1 closed=forgotten\n");
    close(other);
    close(counter);
    close(pair[0]);
    close(pair[1]);
    close(pipefd[0]);
    close(pipefd[1]);
    close(epoll);
}

/* A registration belongs to the open description, not to the descriptor number:
 * closing a registered descriptor and reusing its number for another object must
 * not carry the old interest over (TOS-1.2-E1). */
static void test_descriptor_reuse(void)
{
    int epoll = epoll_create1(0);
    CHECK(epoll >= 0);
    struct epoll_event registration, events[4];
    memset(&registration, 0, sizeof registration);
    registration.events = EPOLLIN;
    registration.data.u64 = 0xDEAD;
    for (int round = 0; round < 24; round++) {
        int first[2];
        CHECK(pipe(first) == 0);
        CHECK(epoll_ctl(epoll, EPOLL_CTL_ADD, first[0], &registration) == 0);
        int number = first[0];
        close(first[0]);
        close(first[1]);
        /* The lowest free numbers are reused by the next pipe, with data ready. */
        int second[2];
        CHECK(pipe(second) == 0);
        CHECK(second[0] == number);
        CHECK(write(second[1], "z", 1) == 1);
        memset(events, 0, sizeof events);
        CHECK(epoll_wait(epoll, events, 4, 0) == 0);
        /* The new object can be registered under the same number. */
        registration.data.u64 = 0xBEEF;
        CHECK(epoll_ctl(epoll, EPOLL_CTL_ADD, second[0], &registration) == 0);
        CHECK(epoll_wait(epoll, events, 4, 0) == 1 && events[0].data.u64 == 0xBEEF);
        CHECK(epoll_ctl(epoll, EPOLL_CTL_DEL, second[0], NULL) == 0);
        registration.data.u64 = 0xDEAD;
        close(second[0]);
        close(second[1]);
    }
    printf("iowait: epoll descriptor reuse=no-stale-interest rounds=24\n");
    close(epoll);
}

/* A blocking writer parked on a full counter must be woken by the read that
 * makes room (TOS-1.2-E2). Without the wake-up it slept until some unrelated
 * descriptor event happened to arrive; here nothing else is going on. */
static void test_blocked_writer_wakes(void)
{
    int counter = eventfd(0, 0);
    CHECK(counter >= 0);
    CHECK(eventfd_write(counter, 0xfffffffffffffffeULL) == 0);
    int done[2];
    CHECK(pipe(done) == 0);
    pid_t child = fork();
    CHECK(child >= 0);
    if (child == 0) {
        /* The sum would be u64::MAX, which the counter refuses: this blocks. */
        if (eventfd_write(counter, 1) != 0) {
            _exit(2);
        }
        _exit(write(done[1], "w", 1) == 1 ? 0 : 3);
    }
    usleep(150000);
    struct pollfd watched = {.fd = done[0], .events = POLLIN, .revents = 0};
    CHECK(poll(&watched, 1, 0) == 0); /* still parked */
    eventfd_t value = 0;
    CHECK(eventfd_read(counter, &value) == 0 && value == 0xfffffffffffffffeULL);
    CHECK(poll(&watched, 1, 3000) == 1); /* the write went through promptly */
    int status = -1;
    CHECK(waitpid(child, &status, 0) == child);
    CHECK(WIFEXITED(status) && WEXITSTATUS(status) == 0);
    CHECK(eventfd_read(counter, &value) == 0 && value == 1);
    printf("iowait: blocked eventfd writer woken by a read\n");
    close(done[0]);
    close(done[1]);
    close(counter);
}

static void test_edge_triggered(void)
{
    int epoll = epoll_create1(0);
    CHECK(epoll >= 0);
    int pipefd[2];
    CHECK(pipe(pipefd) == 0);
    struct epoll_event registration;
    memset(&registration, 0, sizeof registration);
    registration.events = EPOLLIN | EPOLLET;
    registration.data.u64 = 0xE7;
    CHECK(epoll_ctl(epoll, EPOLL_CTL_ADD, pipefd[0], &registration) == 0);

    struct epoll_event events[4];
    memset(events, 0, sizeof events);
    CHECK(epoll_wait(epoll, events, 4, 0) == 0);
    CHECK(write(pipefd[1], "a", 1) == 1);
    CHECK(epoll_wait(epoll, events, 4, 0) == 1);
    /* Edge-triggered: unread data is not reported again until it changes. */
    CHECK(epoll_wait(epoll, events, 4, 0) == 0);
    char buffer[8];
    CHECK(read(pipefd[0], buffer, 1) == 1);
    CHECK(epoll_wait(epoll, events, 4, 0) == 0);
    CHECK(write(pipefd[1], "b", 1) == 1);
    CHECK(epoll_wait(epoll, events, 4, 0) == 1);
    printf("iowait: epoll edge-triggered reports each change once\n");
    close(pipefd[0]);
    close(pipefd[1]);
    close(epoll);
}

static void test_timeouts(void)
{
    int epoll = epoll_create1(0);
    CHECK(epoll >= 0);
    int pair[2];
    CHECK(socketpair(AF_UNIX, SOCK_STREAM, 0, pair) == 0);
    struct epoll_event registration;
    memset(&registration, 0, sizeof registration);
    registration.events = EPOLLIN;
    CHECK(epoll_ctl(epoll, EPOLL_CTL_ADD, pair[0], &registration) == 0);

    struct epoll_event events[2];
    long long start = milliseconds();
    /* Nothing will happen: the wait must end by itself, not hang. */
    CHECK(epoll_wait(epoll, events, 2, 40) == 0);
    long long elapsed = milliseconds() - start;
    CHECK(elapsed >= 30);
    printf("iowait: epoll timeout after %lldms\n", elapsed);

    /* poll() reports a timeout as zero ready descriptors, not as an error. */
    struct pollfd watched = {.fd = pair[0], .events = POLLIN, .revents = 0};
    start = milliseconds();
    errno = 0;
    CHECK(poll(&watched, 1, 40) == 0);
    elapsed = milliseconds() - start;
    CHECK(elapsed >= 30);

    /* A readiness wait is woken by another process producing data. */
    pid_t child = fork();
    CHECK(child >= 0);
    if (child == 0) {
        usleep(30 * 1000);
        if (write(pair[1], "late", 4) != 4) {
            _exit(1);
        }
        _exit(0);
    }
    start = milliseconds();
    int ready = epoll_wait(epoll, events, 2, 4000);
    CHECK(ready == 1);
    char buffer[8] = {0};
    CHECK(read(pair[0], buffer, sizeof buffer) == 4);
    CHECK(strcmp(buffer, "late") == 0);
    elapsed = milliseconds() - start;
    printf("iowait: epoll woken by a child after %lldms\n", elapsed);
    close(pair[0]);
    close(pair[1]);
    close(epoll);
}

int main(void)
{
    test_event_counter();
    test_epoll_basic();
    test_descriptor_reuse();
    test_blocked_writer_wakes();
    test_edge_triggered();
    test_timeouts();
    printf("iowait: PASS\n");
    fflush(stdout);
    return 0;
}
