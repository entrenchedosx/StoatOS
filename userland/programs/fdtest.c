/* Descriptor edge cases: invalid handles, closing twice, number reuse, limits,
 * permissions, access modes, pipes and their end-of-file and broken-pipe rules. */
// tiger-stack: 96
#include "check.h"
#include <fcntl.h>
#include <errno.h>
#include <signal.h>
#include <sys/socket.h>
#include <sys/uio.h>
#include <sys/stat.h>
#include <sys/wait.h>
#include <unistd.h>

static void invalid_handles(void)
{
    char byte;
    CHECK_FAILS(read(99, &byte, 1), EBADF);
    CHECK_FAILS(write(99, &byte, 1), EBADF);
    CHECK_FAILS(close(99), EBADF);
    CHECK_FAILS(close(-1), EBADF);
    CHECK_FAILS(lseek(99, 0, SEEK_SET), EBADF);
    CHECK_FAILS(dup(99), EBADF);
    CHECK_FAILS(dup2(99, 5), EBADF);
    CHECK_FAILS(dup2(1, 128), EBADF);
    CHECK_FAILS(dup2(1, -1), EBADF);
    struct stat st;
    CHECK_FAILS(fstat(99, &st), EBADF);
    CHECK_FAILS(read(1 << 20, &byte, 1), EBADF);
    errno = 0;
    CHECK(isatty(99) == 0 && errno == EBADF);
}

static void closing_twice_and_reuse(void)
{
    int fd = open("/etc/motd", O_RDONLY);
    CHECK(fd >= 3);
    CHECK(close(fd) == 0);
    CHECK_FAILS(close(fd), EBADF);
    CHECK(open("/etc/motd", O_RDONLY) == fd); /* the lowest free number is reused */
    int second = open("/etc/motd", O_RDONLY);
    CHECK(second == fd + 1);
    CHECK(close(fd) == 0);
    CHECK(open("/etc/motd", O_RDONLY) == fd); /* even when it is not the last one */
    CHECK(close(fd) == 0 && close(second) == 0);
}

static void standard_descriptors(void)
{
    struct stat st;
    CHECK(fstat(1, &st) == 0);
    CHECK(S_ISCHR(st.st_mode) || S_ISFIFO(st.st_mode)); /* console or a pipe from the runner */
    CHECK(write(2, "", 0) == 0);
    int copy = dup(1);
    CHECK(copy >= 3 && close(copy) == 0);
}

static void access_modes_and_permissions(void)
{
    int fd = open("/etc/motd", O_RDONLY);
    CHECK(fd >= 0);
    char byte;
    CHECK_FAILS(write(fd, "x", 1), EBADF); /* read-only descriptor */
    CHECK(read(fd, &byte, 1) == 1);
    CHECK(close(fd) == 0);

    /* The system directories are read-only to programs. */
    CHECK_FAILS(open("/bin/c-hello.elf", O_WRONLY), EACCES);
    CHECK_FAILS(open("/etc/motd", O_RDWR), EACCES);
    CHECK_FAILS(open("/etc/evil.txt", O_WRONLY | O_CREAT), EACCES);
    CHECK_FAILS(open("/etc/motd", O_RDONLY | O_TRUNC), EACCES);
    CHECK_FAILS(open("/home/../etc/evil", O_WRONLY | O_CREAT), EACCES); /* ".." is resolved first */
    CHECK_FAILS(open("/home", O_WRONLY | O_CREAT), EACCES);            /* the root of the writable area */
    CHECK_FAILS(unlink("/bin/c-hello.elf"), EACCES);
    CHECK_FAILS(mkdir("/etc/dir", 0755), EACCES);
    CHECK_FAILS(rename("/etc/motd", "/tmp/motd"), EACCES);
    CHECK_FAILS(truncate("/etc/motd", 0), EACCES);

    CHECK_FAILS(open("/no/such/file", O_RDONLY), ENOENT);
    CHECK_FAILS(open("/home/tiger/no-parent/new", O_WRONLY | O_CREAT), ENOENT);
    CHECK_FAILS(open("", O_RDONLY), EINVAL);
    CHECK_FAILS(open("/etc/motd", 0x40000000), EINVAL); /* unknown flag */
    CHECK_FAILS(open("/etc/motd", 3), EINVAL);          /* invalid access mode */
    CHECK_FAILS(open("/etc/motd", O_RDONLY | O_DIRECTORY), ENOTDIR);
    char longpath[300];
    memset(longpath, 'a', sizeof longpath - 1);
    longpath[sizeof longpath - 1] = 0;
    CHECK_FAILS(open(longpath, O_RDONLY), EINVAL);
    int dir = open("/etc", O_RDONLY | O_DIRECTORY);
    CHECK(dir >= 0);
    CHECK_FAILS(read(dir, &byte, 1), EISDIR);
    CHECK_FAILS(write(dir, "x", 1), EBADF);
    CHECK(close(dir) == 0);

    /* /tmp and /home are writable. */
    int tmp = open("/tmp/fdtest.tmp", O_RDWR | O_CREAT | O_TRUNC);
    CHECK(tmp >= 0 && write(tmp, "ok", 2) == 2 && close(tmp) == 0 && unlink("/tmp/fdtest.tmp") == 0);
}

static void descriptor_table_limit(void)
{
    int held[129];
    int count = 0;
    for (; count < 128; count++) {
        held[count] = open("/etc/motd", O_RDONLY);
        if (held[count] < 0) {
            break;
        }
    }
    CHECK(errno == EMFILE && count >= 100 && count < 128); /* 128 per process, three already used */
    CHECK(held[count] == -1);
    for (int i = 0; i < count; i++) {
        CHECK(close(held[i]) == 0);
    }
    int again = open("/etc/motd", O_RDONLY); /* and the table works again afterwards */
    CHECK(again == 3);
    CHECK(close(again) == 0);
}

static void flags_and_fcntl(void)
{
    int p[2];
    CHECK(pipe(p) == 0);
    CHECK(fcntl(p[0], F_GETFL) == O_RDONLY && fcntl(p[1], F_GETFL) == O_WRONLY);
    char byte;
    /* A non-blocking read end reports "try again" instead of waiting. */
    CHECK(fcntl(p[0], F_SETFL, O_NONBLOCK) == 0);
    CHECK((fcntl(p[0], F_GETFL) & O_NONBLOCK) != 0 && (fcntl(p[0], F_GETFL) & O_ACCMODE) == O_RDONLY);
    CHECK_FAILS(read(p[0], &byte, 1), EAGAIN);
    CHECK(write(p[1], "x", 1) == 1 && read(p[0], &byte, 1) == 1 && byte == 'x');
    CHECK(fcntl(p[0], F_SETFL, 0) == 0 && (fcntl(p[0], F_GETFL) & O_NONBLOCK) == 0);
    /* Flags belong to the description: the write end is unaffected, a duplicate shares them. */
    CHECK((fcntl(p[1], F_GETFL) & O_NONBLOCK) == 0);
    int d = dup(p[0]);
    CHECK(fcntl(p[0], F_SETFL, O_NONBLOCK) == 0 && (fcntl(d, F_GETFL) & O_NONBLOCK) != 0);
    CHECK(close(d) == 0);
    /* A non-blocking write end is refused when the pipe is full. */
    CHECK(fcntl(p[1], F_SETFL, O_NONBLOCK) == 0);
    static char block[4096];
    CHECK(write(p[1], block, sizeof block) == (ssize_t)sizeof block);
    CHECK_FAILS(write(p[1], "y", 1), EAGAIN);
    CHECK(fcntl(p[0], F_GETFD) == 0 && fcntl(p[0], F_SETFD, FD_CLOEXEC) == 0 && fcntl(p[0], F_GETFD) == FD_CLOEXEC);
    int high = fcntl(p[0], F_DUPFD, 20);
    CHECK(high == 20 && (fcntl(high, F_GETFD) == 0));
    CHECK(close(high) == 0);
    CHECK_FAILS(fcntl(p[0], F_DUPFD, 128), EINVAL);
    CHECK_FAILS(fcntl(p[0], 99), EINVAL);
    CHECK_FAILS(fcntl(77, F_GETFL), EBADF);
    CHECK(close(p[0]) == 0 && close(p[1]) == 0);
}

static void pipes(void)
{
    int p[2];
    CHECK(pipe(p) == 0 && p[0] >= 3 && p[1] == p[0] + 1);
    char buffer[16];
    CHECK_FAILS(read(p[1], buffer, 1), EBADF);  /* the write end is not readable */
    CHECK_FAILS(write(p[0], "x", 1), EBADF);    /* the read end is not writable */
    CHECK_FAILS(lseek(p[0], 0, SEEK_SET), ESPIPE);
    struct stat st;
    CHECK(fstat(p[0], &st) == 0 && S_ISFIFO(st.st_mode));
    CHECK(write(p[1], "pipe data", 9) == 9);
    CHECK(read(p[0], buffer, 4) == 4 && memcmp(buffer, "pipe", 4) == 0);
    CHECK(read(p[0], buffer, 16) == 5 && memcmp(buffer, " data", 5) == 0);
    int d = dup(p[1]);
    CHECK(close(p[1]) == 0);
    CHECK(write(d, "more", 4) == 4); /* a duplicate keeps the write end open */
    CHECK(read(p[0], buffer, 16) == 4);
    CHECK(close(d) == 0);
    CHECK(read(p[0], buffer, 16) == 0); /* every writer closed: end of file, not a hang */
    CHECK(close(p[0]) == 0);

    /* A broken pipe raises SIGPIPE as well as returning EPIPE. With the signal
     * ignored the write reports the error; with the default disposition it ends
     * the process with status 128+13, exactly as POSIX specifies. */
    CHECK(signal(SIGPIPE, SIG_IGN) != SIG_ERR);
    CHECK(pipe(p) == 0);
    CHECK(close(p[0]) == 0);
    CHECK_FAILS(write(p[1], "x", 1), EPIPE); /* no reader */
    CHECK(close(p[1]) == 0);

    pid_t child = fork();
    CHECK(child >= 0);
    if (child == 0) {
        signal(SIGPIPE, SIG_DFL);
        int dead[2];
        if (pipe(dead) != 0 || close(dead[0]) != 0) {
            _exit(1);
        }
        write(dead[1], "x", 1); /* the default action terminates this process */
        _exit(2);
    }
    int status = 0;
    CHECK(waitpid(child, &status, 0) == child);
    CHECK(WIFSIGNALED(status) && WTERMSIG(status) == SIGPIPE);
    CHECK(signal(SIGPIPE, SIG_DFL) != SIG_ERR);

    /* MSG_NOSIGNAL suppresses the signal per call (TOS-1.2-N2): the flag used to
     * be accepted and ignored, so a server writing to a closed peer died. Each
     * child keeps the default disposition. 0 is "reported EPIPE and survived",
     * a signal death would be 141. */
    for (int variant = 0; variant < 3; variant++) {
        pid_t sender = fork();
        CHECK(sender >= 0);
        if (sender == 0) {
            signal(SIGPIPE, SIG_DFL);
            int pair[2];
            if (socketpair(AF_UNIX, SOCK_STREAM, 0, pair) != 0 || close(pair[1]) != 0) {
                _exit(1);
            }
            ssize_t sent;
            if (variant == 0) {
                sent = send(pair[0], "x", 1, MSG_NOSIGNAL);
            } else if (variant == 1) {
                struct iovec iov = {.iov_base = "x", .iov_len = 1};
                struct msghdr message = {.msg_iov = &iov, .msg_iovlen = 1};
                sent = sendmsg(pair[0], &message, MSG_NOSIGNAL);
            } else {
                sent = send(pair[0], "x", 1, 0); /* no flag: the default action ends it */
            }
            _exit(sent == -1 && errno == EPIPE ? 0 : 2);
        }
        int outcome = 0;
        CHECK(waitpid(sender, &outcome, 0) == sender);
        CHECK(variant == 2 ? (WIFSIGNALED(outcome) && WTERMSIG(outcome) == SIGPIPE) : (WIFEXITED(outcome) && WEXITSTATUS(outcome) == 0));
    }

    /* MSG_DONTWAIT makes one call non-blocking on a blocking descriptor. */
    {
        int pair[2];
        CHECK(socketpair(AF_UNIX, SOCK_STREAM, 0, pair) == 0);
        char byte;
        CHECK_FAILS(recv(pair[0], &byte, 1, MSG_DONTWAIT), EAGAIN);
        close(pair[0]);
        close(pair[1]);
    }

    /* A pipe accepts exactly its capacity at once. A write that would not fit
     * blocks until a reader makes room; the runner exercises that with real
     * writers and readers in separate processes. */
    CHECK(pipe(p) == 0);
    static char big[4096], back[4096];
    memset(big, 'x', sizeof big);
    CHECK(write(p[1], big, sizeof big) == (ssize_t)sizeof big);
    CHECK(read(p[0], back, sizeof back) == (ssize_t)sizeof back && memcmp(big, back, sizeof big) == 0);
    CHECK(close(p[0]) == 0 && close(p[1]) == 0);
}

int main(void)
{
    invalid_handles();
    closing_twice_and_reuse();
    standard_descriptors();
    access_modes_and_permissions();
    descriptor_table_limit();
    flags_and_fcntl();
    pipes();
    PASS("fdtest");
}
