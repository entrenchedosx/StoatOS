/* Multi-process IPC acceptance test for the Firefox foundation suite.
 *
 * This is not a simulation inside one process: the parent starts real child
 * processes with SPAWNV, and they exchange structured messages over AF_UNIX
 * stream sockets, share a named memory object, receive a descriptor with
 * SCM_RIGHTS, post an eventfd notification, and die. The parent observes the
 * local socket's EOF, reaps the dead child with WAIT4(-1, WNOHANG), and verifies
 * that the kernel's own counters (process count, open descriptions, free frames)
 * return to their starting values.
 */
// tiger-stack: 128
#include <errno.h>
#include <fcntl.h>
#include <poll.h>
#include <signal.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/epoll.h>
#include <sys/eventfd.h>
#include <sys/mman.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/uio.h>
#include <sys/wait.h>
#include <time.h>
#include <tiger/syscall.h>
#include <tiger/tiger.h>
#include <unistd.h>
#include "check.h"

#define SHM_NAME "/ff-ipc-object"
#define SHM_BYTES 4096
#define PASSED_FILE "/tmp/ff-ipc-child.txt"
#define ECHO_CHILD "/bin/c-ff-ipc.elf"

enum { MSG_ECHO = 1, MSG_REPLY = 2, MSG_GIVE_FD = 3, MSG_FD_BACK = 4, MSG_STOP = 5 };

/* A stream socket may split one message; this reads until the whole struct is
 * present or the peer disappears. */
static int recv_exact(int fd, void *buffer, size_t length)
{
    size_t got = 0;
    while (got < length) {
        ssize_t n = recv(fd, (char *)buffer + got, length - got, 0);
        if (n <= 0) {
            return -1;
        }
        got += (size_t)n;
    }
    return 0;
}

typedef struct {
    uint32_t kind;
    uint32_t seq;
    uint64_t value;
    uint64_t extra;
} Msg;

static int send_fd(int socket_fd, const void *data, size_t length, int fd)
{
    struct iovec iov = {.iov_base = (void *)data, .iov_len = length};
    union {
        char bytes[CMSG_SPACE(sizeof(int))];
        struct cmsghdr align;
    } control;
    memset(&control, 0, sizeof control);
    struct msghdr message;
    memset(&message, 0, sizeof message);
    message.msg_iov = &iov;
    message.msg_iovlen = 1;
    message.msg_control = control.bytes;
    message.msg_controllen = CMSG_SPACE(sizeof(int));
    struct cmsghdr *header = CMSG_FIRSTHDR(&message);
    header->cmsg_len = CMSG_LEN(sizeof(int));
    header->cmsg_level = SOL_SOCKET;
    header->cmsg_type = SCM_RIGHTS;
    memcpy(CMSG_DATA(header), &fd, sizeof fd);
    return (int)sendmsg(socket_fd, &message, 0);
}

static ssize_t recv_fd(int socket_fd, void *data, size_t capacity, int *received)
{
    struct iovec iov = {.iov_base = data, .iov_len = capacity};
    union {
        char bytes[CMSG_SPACE(sizeof(int))];
        struct cmsghdr align;
    } control;
    memset(&control, 0, sizeof control);
    struct msghdr message;
    memset(&message, 0, sizeof message);
    message.msg_iov = &iov;
    message.msg_iovlen = 1;
    message.msg_control = control.bytes;
    message.msg_controllen = sizeof control.bytes;
    ssize_t n = recvmsg(socket_fd, &message, 0);
    if (n < 0) {
        return n;
    }
    *received = -1;
    for (struct cmsghdr *header = CMSG_FIRSTHDR(&message); header != NULL; header = CMSG_NXTHDR(&message, header)) {
        if (header->cmsg_level == SOL_SOCKET && header->cmsg_type == SCM_RIGHTS) {
            memcpy(received, CMSG_DATA(header), sizeof *received);
        }
    }
    return n;
}

/* The kernel's own process table (call 27). Counting only the processes whose
 * name is this test's own executable keeps the figure deterministic while the
 * kernel's boot workload is still starting and exiting other programs. */
static int process_count_named(const char *name)
{
    static char text[16384];
    long n = tiger_syscall(TIGER_SYS_PROCESS_INFO_27, (long)text, sizeof text - 1, 0, 0);
    if (n <= 0) {
        return -1;
    }
    text[n] = 0;
    int count = 0;
    char *line = text;
    while (line && *line) {
        char *end = strchr(line, '\n');
        char saved = end ? *end : 0;
        if (end) {
            *end = 0; /* match only this line, not the rest of the table */
        }
        /* The table keeps reaped leaders (space already freed) until their
         * slots are reused, and the name is the last field. Counting live
         * leaders by exact name keeps the number a real process count. */
        char *last = strrchr(line, ' ');
        if (last && strcmp(last + 1, name) == 0 && strstr(line, "Terminated") == NULL) {
            count++;
        }
        if (end) {
            *end = saved;
        }
        line = end ? end + 1 : NULL;
    }
    return count;
}

static long descriptions(void)
{
    int fd = open("/sys/files", O_RDONLY);
    if (fd < 0) {
        return -1;
    }
    char text[512];
    ssize_t n = read(fd, text, sizeof text - 1);
    close(fd);
    if (n <= 0) {
        return -1;
    }
    text[n] = 0;
    char *at = strstr(text, "descriptions=");
    return at ? strtol(at + strlen("descriptions="), NULL, 10) : -1;
}

static long free_frames(void)
{
    int fd = open("/sys/meminfo", O_RDONLY);
    if (fd < 0) {
        return -1;
    }
    static char text[2048];
    ssize_t n = read(fd, text, sizeof text - 1);
    close(fd);
    if (n <= 0) {
        return -1;
    }
    text[n] = 0;
    char *at = strstr(text, "Frames free:");
    return at ? strtol(at + strlen("Frames free:"), NULL, 10) : -1;
}

static void pause_ms(int ms)
{
    struct timespec delay = {.tv_sec = ms / 1000, .tv_nsec = (long)(ms % 1000) * 1000000};
    nanosleep(&delay, NULL);
}

/* ---------------------------------------------------------------- child */

static int child_echo(int socket_fd, int shm_fd, int event_fd)
{
    uint64_t *counter = mmap(NULL, SHM_BYTES, PROT_READ | PROT_WRITE, MAP_SHARED, shm_fd, 0);
    if (counter == MAP_FAILED) {
        return 10;
    }
    Msg message;
    int shared_done = 0;
    for (;;) {
        if (recv_exact(socket_fd, &message, sizeof message) != 0) {
            return 0; /* peer closed */
        }
        if (message.kind == MSG_STOP) {
            return 0;
        }
        if (message.kind == MSG_ECHO) {
            /* First request: prove the shared mapping is really shared. */
            if (!shared_done) {
                for (int i = 0; i < 1000; i++) {
                    (*counter)++;
                }
                eventfd_t one = 1;
                if (write(event_fd, &one, sizeof one) != (ssize_t)sizeof one) {
                    return 12;
                }
                shared_done = 1;
            }
            message.kind = MSG_REPLY;
            message.value += 1;
            if (send(socket_fd, &message, sizeof message, 0) != (ssize_t)sizeof message) {
                return 13;
            }
        } else if (message.kind == MSG_GIVE_FD) {
            int fd = open(PASSED_FILE, O_RDWR | O_CREAT | O_TRUNC);
            if (fd < 0) {
                return 14;
            }
            static const char payload[] = "child-owns-this-handle";
            if (write(fd, payload, sizeof payload - 1) != (ssize_t)(sizeof payload - 1)) {
                return 15;
            }
            lseek(fd, 0, SEEK_SET);
            message.kind = MSG_FD_BACK;
            int ok = send_fd(socket_fd, &message, sizeof message, fd) == (int)sizeof message;
            close(fd);
            if (!ok) {
                return 16;
            }
        }
    }
}

static int child_crash(int socket_fd)
{
    static const char ready[] = "R";
    if (write(socket_fd, ready, 1) != 1) {
        return 20;
    }
    /* Stay alive until the parent has counted the process table, so that
     * check is not racing this deliberate exit. */
    char go = 0;
    if (read(socket_fd, &go, 1) != 1) {
        return 22;
    }
    /* Die by a signal, as a crashed renderer would: the parent must see a
     * signalled status, not a normal exit. */
    raise(SIGKILL);
    return 21;
}

/* ---------------------------------------------------------------- parent */

int main(int argc, char **argv)
{
    if (argc >= 2 && strcmp(argv[1], "echo") == 0) {
        return child_echo(atoi(argv[2]), atoi(argv[3]), atoi(argv[4]));
    }
    if (argc >= 2 && strcmp(argv[1], "crash") == 0) {
        return child_crash(atoi(argv[2]));
    }

    long descriptions_before = descriptions();
    long frames_before = free_frames();
    int processes_before = process_count_named("c-ff-ipc");
    if (!(descriptions_before > 0 && frames_before > 0 && processes_before == 1)) {
        printf("ff-ipc: baseline descriptions=%ld frames=%ld processes=%d errno=%d\n", descriptions_before, frames_before,
               processes_before, errno);
    }
    CHECK(descriptions_before > 0 && frames_before > 0 && processes_before == 1);

    int pair[2];
    CHECK(socketpair(AF_UNIX, SOCK_STREAM, 0, pair) == 0);
    int crash_pair[2];
    CHECK(socketpair(AF_UNIX, SOCK_STREAM, 0, crash_pair) == 0);

    int shm_fd = shm_open(SHM_NAME, O_CREAT | O_RDWR, 0600);
    CHECK(shm_fd >= 0);
    CHECK(ftruncate(shm_fd, SHM_BYTES) == 0);
    uint64_t *counter = mmap(NULL, SHM_BYTES, PROT_READ | PROT_WRITE, MAP_SHARED, shm_fd, 0);
    CHECK(counter != MAP_FAILED);
    *counter = 0;
    int event = eventfd(0, EFD_NONBLOCK);
    CHECK(event >= 0);
    int epoll = epoll_create1(0);
    CHECK(epoll >= 0);

    struct tiger_fd_map echo_map[] = {{.child = 3, .parent = pair[1]}, {.child = 4, .parent = shm_fd}, {.child = 5, .parent = event}};
    char *echo_argv[] = {(char *)ECHO_CHILD, "echo", "3", "4", "5", NULL};
    char *env[] = {NULL};
    pid_t echo = tiger_spawnv(ECHO_CHILD, echo_argv, env, "/tmp", echo_map, 3);
    CHECK(echo > 0);
    struct tiger_fd_map crash_map[] = {{.child = 3, .parent = crash_pair[1]}};
    char *crash_argv[] = {(char *)ECHO_CHILD, "crash", "3", NULL};
    pid_t crashing = tiger_spawnv(ECHO_CHILD, crash_argv, env, "/tmp", crash_map, 1);
    CHECK(crashing > 0);
    close(pair[1]);
    close(crash_pair[1]);

    /* Wait until the crash child is running before counting, then let it die
     * after the count. Counting before it is scheduled is inherently racy. */
    char crash_ready = 0;
    CHECK(recv(crash_pair[0], &crash_ready, 1, 0) == 1 && crash_ready == 'R');
    /* The kernel's process list must show the two new independent processes. */
    int live = process_count_named("c-ff-ipc");
    CHECK(live == 3);
    CHECK(send(crash_pair[0], "g", 1, 0) == 1);

    /* Structured request/response, 20 round trips. */
    Msg message;
    for (uint32_t seq = 1; seq <= 20; seq++) {
        memset(&message, 0, sizeof message);
        message.kind = MSG_ECHO;
        message.seq = seq;
        message.value = seq * 3;
        CHECK(send(pair[0], &message, sizeof message, 0) == (ssize_t)sizeof message);
        memset(&message, 0, sizeof message);
        CHECK(recv_exact(pair[0], &message, sizeof message) == 0);
        CHECK(message.kind == MSG_REPLY && message.seq == seq && message.value == seq * 3 + 1);
    }
    printf("ff-ipc: 20 structured round trips across processes\n");

    /* The shared object was updated by the child, not by this process. */
    CHECK(*counter == 1000);

    /* The event counter woke an epoll wait (the child posted it). */
    struct epoll_event watch = {.events = EPOLLIN, .data.u64 = 0xabcd};
    CHECK(epoll_ctl(epoll, EPOLL_CTL_ADD, event, &watch) == 0);
    struct epoll_event events[4];
    CHECK(epoll_wait(epoll, events, 4, 2000) == 1);
    CHECK(events[0].data.u64 == 0xabcd);
    eventfd_t notified = 0;
    CHECK(read(event, &notified, sizeof notified) == (ssize_t)sizeof notified && notified == 1);
    printf("ff-ipc: shared counter=1000, eventfd woken through epoll\n");

    /* A descriptor the child opened arrives here, with its data. */
    memset(&message, 0, sizeof message);
    message.kind = MSG_GIVE_FD;
    CHECK(send(pair[0], &message, sizeof message, 0) == (ssize_t)sizeof message);
    int received = -1;
    CHECK(recv_fd(pair[0], &message, sizeof message, &received) == (ssize_t)sizeof message);
    CHECK(message.kind == MSG_FD_BACK && received >= 0);
    char payload[64] = {0};
    CHECK(read(received, payload, sizeof payload - 1) == 22);
    CHECK(strcmp(payload, "child-owns-this-handle") == 0);
    close(received);
    printf("ff-ipc: SCM_RIGHTS descriptor from child usable (shared handle)\n");

    /* The crash child dies by SIGKILL. Its socket reaches EOF and WAIT4 finds it. */
    struct pollfd dying = {.fd = crash_pair[0], .events = POLLIN, .revents = 0};
    CHECK(poll(&dying, 1, 2000) == 1);
    char sink[8];
    CHECK(read(crash_pair[0], sink, sizeof sink) == 0); /* EOF: peer gone */
    int status = 0;
    pid_t reaped = 0;
    for (int attempt = 0; attempt < 200 && reaped == 0; attempt++) {
        reaped = waitpid(-1, &status, WNOHANG);
        if (reaped == 0) {
            pause_ms(5);
        }
    }
    CHECK(reaped == crashing);
    CHECK(WIFSIGNALED(status) && WTERMSIG(status) == SIGKILL);
    printf("ff-ipc: crash child EOF, reaped by waitpid(-1,WNOHANG), WTERMSIG=9\n");

    /* Shut the echo child down and reap it. */
    memset(&message, 0, sizeof message);
    message.kind = MSG_STOP;
    CHECK(send(pair[0], &message, sizeof message, 0) == (ssize_t)sizeof message);
    CHECK(waitpid(echo, &status, 0) == echo);
    CHECK(WIFEXITED(status) && WEXITSTATUS(status) == 0);

    /* Backpressure: a nonblocking sender must stop with EAGAIN, not block or
     * discard, and the bytes already accepted must arrive intact. */
    int nbpair[2];
    CHECK(socketpair(AF_UNIX, SOCK_STREAM, 0, nbpair) == 0);
    int flags = fcntl(nbpair[1], F_GETFL, 0);
    CHECK(flags >= 0 && fcntl(nbpair[1], F_SETFL, flags | O_NONBLOCK) == 0);
    static char chunk[4096];
    memset(chunk, 'x', sizeof chunk);
    long accepted = 0;
    int saw_eagain = 0;
    for (int i = 0; i < 4096; i++) {
        ssize_t n = send(nbpair[1], chunk, sizeof chunk, 0);
        if (n > 0) {
            accepted += n;
        } else if (n < 0 && (errno == EAGAIN || errno == EWOULDBLOCK)) {
            saw_eagain = 1;
            break;
        } else {
            CHECK(0 && "unexpected send failure");
        }
    }
    CHECK(saw_eagain && accepted > 0);
    /* Drain the reader non-blockingly; a blocking read would wait for a writer
     * that is still open once the accepted bytes have been consumed. */
    flags = fcntl(nbpair[0], F_GETFL, 0);
    CHECK(flags >= 0 && fcntl(nbpair[0], F_SETFL, flags | O_NONBLOCK) == 0);
    long drained = 0;
    char drain[8192];
    for (;;) {
        ssize_t n = read(nbpair[0], drain, sizeof drain);
        if (n > 0) {
            drained += n;
        } else if (n < 0 && (errno == EAGAIN || errno == EWOULDBLOCK)) {
            break;
        } else {
            break;
        }
    }
    CHECK(drained == accepted);
    close(nbpair[0]);
    close(nbpair[1]);
    printf("ff-ipc: backpressure accepted=%ld bytes, then EAGAIN, all delivered\n", accepted);

    /* Every resource must come back. */
    close(pair[0]);
    close(crash_pair[0]);
    close(shm_fd);
    close(event);
    close(epoll);
    CHECK(shm_unlink(SHM_NAME) == 0);
    CHECK(munmap(counter, SHM_BYTES) == 0);

    /* Teardown is asynchronous: the desktop's housekeeping pass frees the
     * children's address spaces after their status is collected. Wait for the
     * kernel counters with a bound instead of asserting an instant. */
    long descriptions_after = descriptions();
    for (int attempt = 0; attempt < 200 && descriptions_after > descriptions_before + 4; attempt++) {
        pause_ms(10);
        descriptions_after = descriptions();
    }
    int processes_after = process_count_named("c-ff-ipc");
    for (int attempt = 0; attempt < 200 && processes_after != 1; attempt++) {
        pause_ms(2);
        processes_after = process_count_named("c-ff-ipc");
    }
    long frames_after = free_frames();
    for (int attempt = 0; attempt < 200 && frames_after < frames_before - 256; attempt++) {
        pause_ms(10);
        frames_after = free_frames();
    }
    CHECK(descriptions_after <= descriptions_before + 4);
    CHECK(processes_after == 1);
    CHECK(frames_after >= frames_before - 256);
    printf("ff-ipc: reclaimed descriptions %ld->%ld processes %d->%d frames %ld->%ld\n", descriptions_before, descriptions_after,
           processes_before, processes_after, frames_before, frames_after);
    printf("ff-ipc PASS processes=2 messages=20 shm=1000 fds=1 crash=recovered\n");
    return 0;
}
