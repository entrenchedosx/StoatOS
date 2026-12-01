/* select() acceptance test.
 *
 * select() is implemented in the C library over the kernel's single readiness
 * primitive, poll(). This program is the permanent regression guard for that
 * translation: it checks read/write/except readiness for pipes and sockets, the
 * returned descriptor count, the timeout (including a bare timeout with no
 * descriptors, which must behave as a sleep), the argument validation, and the
 * two POSIX error rules that a naive poll() wrapper gets wrong:
 *
 *   - a descriptor in a set that names no open file is an error (EBADF), not a
 *     silent non-ready result, and
 *   - an error condition (a broken pipe or a closed peer) makes the descriptor
 *     ready in the set that watched it, instead of returning a count with an
 *     empty set.
 */
// stoat-stack: 96
#include <errno.h>
#include <fcntl.h>
#include <poll.h>
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/select.h>
#include <sys/socket.h>
#include <sys/wait.h>
#include <sys/time.h>
#include <time.h>
#include <unistd.h>
#include "check.h"

static long long milliseconds(void)
{
    struct timespec now;
    CHECK(clock_gettime(CLOCK_MONOTONIC, &now) == 0);
    return (long long)now.tv_sec * 1000 + now.tv_nsec / 1000000;
}

static void test_readiness(void)
{
    int pipefd[2];
    CHECK(pipe(pipefd) == 0);

    /* Nothing written yet: read readiness is false and the set is emptied. */
    fd_set reads;
    FD_ZERO(&reads);
    FD_SET(pipefd[0], &reads);
    struct timeval immediate = {0, 0};
    CHECK(select(pipefd[0] + 1, &reads, NULL, NULL, &immediate) == 0);
    CHECK(!FD_ISSET(pipefd[0], &reads));

    /* A readable descriptor is reported once, and only in readfds. */
    CHECK(write(pipefd[1], "abc", 3) == 3);
    fd_set writes;
    FD_ZERO(&reads);
    FD_ZERO(&writes);
    FD_SET(pipefd[0], &reads);
    FD_SET(pipefd[1], &writes);
    int ready = select(pipefd[1] + 1, &reads, &writes, NULL, &immediate);
    CHECK(ready == 2);
    CHECK(FD_ISSET(pipefd[0], &reads));
    CHECK(!FD_ISSET(pipefd[0], &writes));
    CHECK(FD_ISSET(pipefd[1], &writes));
    CHECK(!FD_ISSET(pipefd[1], &reads));
    char buffer[8] = {0};
    CHECK(read(pipefd[0], buffer, sizeof buffer) == 3);
    CHECK(memcmp(buffer, "abc", 3) == 0);

    /* An empty pipe accepts a write: only writefds is ready. */
    FD_ZERO(&reads);
    FD_ZERO(&writes);
    FD_SET(pipefd[1], &writes);
    CHECK(select(pipefd[1] + 1, NULL, &writes, NULL, &immediate) == 1);
    CHECK(FD_ISSET(pipefd[1], &writes));

    /* FD_CLR removes an interest. */
    FD_SET(pipefd[0], &reads);
    FD_CLR(pipefd[0], &reads);
    CHECK(!FD_ISSET(pipefd[0], &reads));

    close(pipefd[0]);
    close(pipefd[1]);
    printf("selecttest: readiness read=1 write=1 both=2\n");
}

static void test_multiple_descriptors(void)
{
    int first[2];
    int second[2];
    CHECK(pipe(first) == 0);
    CHECK(pipe(second) == 0);
    CHECK(write(second[1], "x", 1) == 1);

    fd_set reads;
    FD_ZERO(&reads);
    FD_SET(first[0], &reads);
    FD_SET(second[0], &reads);
    int highest = first[0] > second[0] ? first[0] : second[0];
    struct timeval immediate = {0, 0};
    /* Only the second pipe has data; the count is descriptors, not events. */
    CHECK(select(highest + 1, &reads, NULL, NULL, &immediate) == 1);
    CHECK(!FD_ISSET(first[0], &reads));
    CHECK(FD_ISSET(second[0], &reads));

    char byte = 0;
    CHECK(read(second[0], &byte, 1) == 1);
    close(first[0]);
    close(first[1]);
    close(second[0]);
    close(second[1]);
    printf("selecttest: multiple descriptors report only the ready one\n");
}

static void test_except(void)
{
    /* No descriptor on this system reports POLLPRI, so a quiet descriptor in
     * exceptfds must be cleared and must not count as ready. */
    int pipefd[2];
    CHECK(pipe(pipefd) == 0);
    fd_set excepts;
    FD_ZERO(&excepts);
    FD_SET(pipefd[0], &excepts);
    struct timeval immediate = {0, 0};
    CHECK(select(pipefd[0] + 1, NULL, NULL, &excepts, &immediate) == 0);
    CHECK(!FD_ISSET(pipefd[0], &excepts));
    close(pipefd[0]);
    close(pipefd[1]);
    printf("selecttest: exceptfds stays empty over poll\n");
}

static void test_hangup_and_error(void)
{
    /* A pipe with no writers left is readable (EOF), so a waiter on readfds
     * must be woken instead of blocking forever. */
    int pipefd[2];
    CHECK(pipe(pipefd) == 0);
    CHECK(close(pipefd[1]) == 0);
    fd_set reads;
    FD_ZERO(&reads);
    FD_SET(pipefd[0], &reads);
    struct timeval immediate = {0, 0};
    CHECK(select(pipefd[0] + 1, &reads, NULL, NULL, &immediate) == 1);
    CHECK(FD_ISSET(pipefd[0], &reads));
    char byte = 0;
    CHECK(read(pipefd[0], &byte, 1) == 0); /* EOF */
    close(pipefd[0]);

    /* A pipe with no readers left reports an error condition. A caller waiting
     * for write readiness must be told, with the descriptor marked in writefds;
     * returning 1 while no bit is set leaves the caller spinning. */
    CHECK(pipe(pipefd) == 0);
    CHECK(close(pipefd[0]) == 0);
    fd_set writes;
    FD_ZERO(&writes);
    FD_SET(pipefd[1], &writes);
    int ready = select(pipefd[1] + 1, NULL, &writes, NULL, &immediate);
    CHECK(ready == 1);
    CHECK(FD_ISSET(pipefd[1], &writes));
    close(pipefd[1]);
    printf("selecttest: hangup readable error marked in writefds\n");
}

static void test_invalid_descriptor(void)
{
    /* POSIX: a member of any set that is not an open descriptor makes select
     * fail with EBADF. Reporting "not ready" instead hides a closed descriptor
     * from programs that rely on select to notice it. */
    int pipefd[2];
    CHECK(pipe(pipefd) == 0);
    int closed = pipefd[0];
    CHECK(close(pipefd[0]) == 0);
    CHECK(close(pipefd[1]) == 0);

    fd_set reads;
    FD_ZERO(&reads);
    FD_SET(closed, &reads);
    struct timeval immediate = {0, 0};
    errno = 0;
    CHECK(select(closed + 1, &reads, NULL, NULL, &immediate) == -1);
    CHECK(errno == EBADF);

    /* The same rule for writefds. */
    fd_set writes;
    FD_ZERO(&writes);
    FD_SET(closed, &writes);
    errno = 0;
    CHECK(select(closed + 1, NULL, &writes, NULL, &immediate) == -1);
    CHECK(errno == EBADF);
    printf("selecttest: closed descriptor reports EBADF\n");
}

static void test_arguments(void)
{
    fd_set set;
    FD_ZERO(&set);
    struct timeval immediate = {0, 0};

    /* nfds above FD_SETSIZE cannot be scanned. */
    errno = 0;
    CHECK(select(FD_SETSIZE + 1, &set, NULL, NULL, &immediate) == -1);
    CHECK(errno == EINVAL);

    /* A negative count is invalid too. */
    errno = 0;
    CHECK(select(-1, &set, NULL, NULL, &immediate) == -1);
    CHECK(errno == EINVAL);

    /* A timeval with tv_usec >= 1000000 or a negative field is invalid. */
    struct timeval bad = {0, 1000000};
    errno = 0;
    CHECK(select(0, NULL, NULL, NULL, &bad) == -1);
    CHECK(errno == EINVAL);
    bad.tv_sec = -1;
    bad.tv_usec = 0;
    errno = 0;
    CHECK(select(0, NULL, NULL, NULL, &bad) == -1);
    CHECK(errno == EINVAL);

    /* No descriptors and a zero timeout returns immediately. */
    CHECK(select(0, NULL, NULL, NULL, &immediate) == 0);
    printf("selecttest: nfds and timeval validation\n");
}

static void test_timeout(void)
{
    /* With no descriptor at all, select is a sleep: it must wait for the
     * requested time and report zero ready descriptors. */
    struct timeval timeout = {0, 60000};
    long long start = milliseconds();
    CHECK(select(0, NULL, NULL, NULL, &timeout) == 0);
    long long elapsed = milliseconds() - start;
    CHECK(elapsed >= 45);
    printf("selecttest: bare timeout slept %lldms\n", elapsed);

    /* The same wait on a quiet descriptor honours the timeout. */
    int pipefd[2];
    CHECK(pipe(pipefd) == 0);
    fd_set reads;
    FD_ZERO(&reads);
    FD_SET(pipefd[0], &reads);
    struct timeval next = {0, 60000};
    start = milliseconds();
    CHECK(select(pipefd[0] + 1, &reads, NULL, NULL, &next) == 0);
    elapsed = milliseconds() - start;
    CHECK(elapsed >= 45);
    CHECK(!FD_ISSET(pipefd[0], &reads));
    close(pipefd[0]);
    close(pipefd[1]);
    printf("selecttest: descriptor timeout after %lldms\n", elapsed);
}

static volatile sig_atomic_t interrupted;

static void on_signal(int number)
{
    (void)number;
    interrupted = 1;
}

/* A blocked select must return EINTR when a signal arrives, not restart
 * silently. The parent started the child, so the parent may signal it; the
 * reverse direction needs KILL_ANY and is refused by design. The child reports
 * the exact result through its exit status. */
static void test_interrupted(void)
{
    int pipefd[2];
    CHECK(pipe(pipefd) == 0);
    pid_t child = fork();
    CHECK(child >= 0);
    if (child == 0) {
        interrupted = 0;
        if (signal(SIGUSR1, on_signal) == SIG_ERR) {
            _exit(10);
        }
        fd_set reads;
        FD_ZERO(&reads);
        FD_SET(pipefd[0], &reads);
        struct timeval timeout = {5, 0};
        errno = 0;
        int result = select(pipefd[0] + 1, &reads, NULL, NULL, &timeout);
        int saved = errno;
        if (result != -1) {
            _exit(11);
        }
        if (saved != EINTR) {
            _exit(12);
        }
        _exit(interrupted == 1 ? 0 : 13);
    }
    /* Let the child enter the wait, then interrupt it. */
    usleep(60 * 1000);
    CHECK(kill(child, SIGUSR1) == 0);
    int status = 0;
    long long start = milliseconds();
    CHECK(waitpid(child, &status, 0) == child);
    long long elapsed = milliseconds() - start;
    CHECK(WIFEXITED(status));
    CHECK(WEXITSTATUS(status) == 0);
    /* The wait ended on the signal, not on its five-second timeout. */
    CHECK(elapsed < 2000);
    close(pipefd[0]);
    close(pipefd[1]);
    printf("selecttest: blocked wait interrupted with EINTR after %lldms\n", elapsed);
}

int main(void)
{
    test_readiness();
    test_multiple_descriptors();
    test_except();
    test_hangup_and_error();
    test_invalid_descriptor();
    test_arguments();
    test_timeout();
    test_interrupted();
    printf("selecttest: PASS\n");
    fflush(stdout);
    return 0;
}
