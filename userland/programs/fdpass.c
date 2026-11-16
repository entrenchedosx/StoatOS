/* Descriptor passing over AF_UNIX stream sockets (SCM_RIGHTS).
 *
 * The receive side installs the sent descriptor as a real descriptor of the
 * receiving process, sharing the same open-file description (and therefore the
 * same file offset). Passing a file, passing a socket and crossing a process
 * boundary are tested separately, together with the error cases and a leak
 * check: closing a socket that still holds unread descriptors in its queue must
 * release them instead of keeping the references forever.
 */
// tiger-stack: 128
#include <errno.h>
#include <fcntl.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/uio.h>
#include <sys/wait.h>
#include <unistd.h>
#include "check.h"

#define FILE_PATH "/home/tiger/fdpass.txt"
#define MAX_PASSED 4

/* Receives one message and up to MAX_PASSED descriptors. Returns the byte count
 * and the descriptors in `fds`; `*count` is set to how many arrived. */
static ssize_t receive(int socket_fd, void *data, size_t capacity, int *fds, int *count)
{
    struct iovec iov = {.iov_base = data, .iov_len = capacity};
    union {
        char bytes[CMSG_SPACE(MAX_PASSED * sizeof(int))];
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
        return -1;
    }
    *count = 0;
    for (struct cmsghdr *header = CMSG_FIRSTHDR(&message); header != NULL; header = CMSG_NXTHDR(&message, header)) {
        if (header->cmsg_level != SOL_SOCKET || header->cmsg_type != SCM_RIGHTS) {
            continue;
        }
        size_t bytes = header->cmsg_len - CMSG_LEN(0);
        int *received = (int *)(void *)CMSG_DATA(header);
        for (size_t i = 0; i < bytes / sizeof(int) && *count < MAX_PASSED; i++) {
            fds[(*count)++] = received[i];
        }
    }
    if (message.msg_flags & MSG_CTRUNC) {
        fprintf(stderr, "fdpass: control data was truncated\n");
    }
    return n;
}

static ssize_t send_with_fd(int socket_fd, const void *data, size_t length, const int *fds, int count)
{
    struct iovec iov = {.iov_base = (void *)data, .iov_len = length};
    union {
        char bytes[CMSG_SPACE(MAX_PASSED * sizeof(int))];
        struct cmsghdr align;
    } control;
    memset(&control, 0, sizeof control);
    struct msghdr message;
    memset(&message, 0, sizeof message);
    message.msg_iov = &iov;
    message.msg_iovlen = 1;
    if (count > 0) {
        message.msg_control = control.bytes;
        message.msg_controllen = CMSG_SPACE((size_t)count * sizeof(int));
        struct cmsghdr *header = CMSG_FIRSTHDR(&message);
        header->cmsg_len = CMSG_LEN((size_t)count * sizeof(int));
        header->cmsg_level = SOL_SOCKET;
        header->cmsg_type = SCM_RIGHTS;
        memcpy(CMSG_DATA(header), fds, (size_t)count * sizeof(int));
    }
    return sendmsg(socket_fd, &message, 0);
}

/* The open-description count the kernel reports, so a leak is visible. */
static long description_count(void)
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
    if (!at) {
        return -1;
    }
    return strtol(at + strlen("descriptions="), NULL, 10);
}

static void test_pass_file(void)
{
    int sv[2];
    CHECK(socketpair(AF_UNIX, SOCK_STREAM, 0, sv) == 0);
    int file = open(FILE_PATH, O_RDWR | O_CREAT | O_TRUNC);
    CHECK(file >= 0);
    CHECK(write(file, "payload-from-file", 17) == 17);
    CHECK(lseek(file, 0, SEEK_SET) == 0);

    int sent = file;
    CHECK(send_with_fd(sv[0], "D", 1, &sent, 1) == 1);

    char data[8] = {0};
    int fds[MAX_PASSED];
    int count = 0;
    CHECK(receive(sv[1], data, sizeof data, fds, &count) == 1);
    CHECK(data[0] == 'D');
    CHECK(count == 1);

    /* The received descriptor is the same open-file description: reading it
     * moves the offset the sender still sees. */
    char payload[32] = {0};
    CHECK(read(fds[0], payload, sizeof payload - 1) == 17);
    CHECK(strcmp(payload, "payload-from-file") == 0);
    CHECK(lseek(file, 0, SEEK_CUR) == 17);
    printf("fdpass: file descriptor received, shared offset=%ld\n", (long)lseek(file, 0, SEEK_CUR));
    close(fds[0]);
    close(file);
    close(sv[0]);
    close(sv[1]);
}

static void test_pass_socket(void)
{
    int carrier[2];
    CHECK(socketpair(AF_UNIX, SOCK_STREAM, 0, carrier) == 0);
    int inner[2];
    CHECK(socketpair(AF_UNIX, SOCK_STREAM, 0, inner) == 0);

    int sent = inner[0];
    CHECK(send_with_fd(carrier[0], "S", 1, &sent, 1) == 1);

    char data[8] = {0};
    int fds[MAX_PASSED];
    int count = 0;
    CHECK(receive(carrier[1], data, sizeof data, fds, &count) == 1);
    CHECK(count == 1);

    /* Writing to the received end reaches the endpoint we kept. */
    CHECK(write(fds[0], "through", 7) == 7);
    char payload[16] = {0};
    CHECK(read(inner[1], payload, sizeof payload - 1) == 7);
    CHECK(strcmp(payload, "through") == 0);
    printf("fdpass: socket descriptor received and usable\n");
    close(fds[0]);
    close(inner[0]);
    close(inner[1]);
    close(carrier[0]);
    close(carrier[1]);
}

static void test_pass_between_processes(void)
{
    int sv[2];
    CHECK(socketpair(AF_UNIX, SOCK_STREAM, 0, sv) == 0);
    pid_t child = fork();
    CHECK(child >= 0);
    if (child == 0) {
        close(sv[1]);
        /* Read-write, because the receiving side reads it back; a write-only
         * description would be inherited as write-only, as POSIX requires. */
        int fd = open(FILE_PATH, O_RDWR | O_TRUNC);
        if (fd < 0) {
            _exit(80);
        }
        if (write(fd, "from-child", 10) != 10) {
            _exit(81);
        }
        if (lseek(fd, 0, SEEK_SET) != 0) {
            _exit(82);
        }
        int sent = fd;
        if (send_with_fd(sv[0], "C", 1, &sent, 1) != 1) {
            _exit(83);
        }
        close(sv[0]);
        _exit(0);
    }
    close(sv[0]);
    char data[8] = {0};
    int fds[MAX_PASSED];
    int count = 0;
    CHECK(receive(sv[1], data, sizeof data, fds, &count) == 1);
    CHECK(data[0] == 'C');
    CHECK(count == 1);
    char payload[32] = {0};
    CHECK(read(fds[0], payload, sizeof payload - 1) == 10);
    CHECK(strcmp(payload, "from-child") == 0);
    int status = 0;
    CHECK(waitpid(child, &status, 0) == child);
    CHECK(WEXITSTATUS(status) == 0);
    printf("fdpass: descriptor received from another process\n");
    close(fds[0]);
    close(sv[1]);
}

static void test_errors(void)
{
    int sv[2];
    CHECK(socketpair(AF_UNIX, SOCK_STREAM, 0, sv) == 0);
    errno = 0;
    int bad = 99;
    CHECK(send_with_fd(sv[0], "x", 1, &bad, 1) == -1 && errno == EBADF);

    /* SCM_CREDENTIALS is not implemented; it must be refused, not ignored. */
    struct iovec iov = {.iov_base = (void *)"c", .iov_len = 1};
    union {
        char bytes[CMSG_SPACE(sizeof(struct cmsghdr))];
        struct cmsghdr align;
    } control;
    memset(&control, 0, sizeof control);
    struct msghdr message;
    memset(&message, 0, sizeof message);
    message.msg_iov = &iov;
    message.msg_iovlen = 1;
    message.msg_control = control.bytes;
    message.msg_controllen = sizeof control.bytes;
    struct cmsghdr *header = CMSG_FIRSTHDR(&message);
    header->cmsg_len = CMSG_LEN(0);
    header->cmsg_level = SOL_SOCKET;
    header->cmsg_type = SCM_CREDENTIALS;
    errno = 0;
    CHECK(sendmsg(sv[0], &message, 0) == -1 && errno == EOPNOTSUPP);

    /* A length near SIZE_MAX used to wrap the kernel's end-offset addition.
     * The slice then panicked inside the syscall and took the machine down. */
    header->cmsg_len = (size_t)-1;
    errno = 0;
    CHECK(sendmsg(sv[0], &message, 0) == -1 && errno == EINVAL);
    printf("fdpass: invalid and unsupported control messages refused\n");
    close(sv[0]);
    close(sv[1]);
}

/* Closes the receiving end while descriptors are still queued unread. The
 * kernel must release them: the open-description count may not grow. */
static void test_no_leak(void)
{
    long before = description_count();
    CHECK(before > 0);
    for (int cycle = 0; cycle < 8; cycle++) {
        int sv[2];
        CHECK(socketpair(AF_UNIX, SOCK_STREAM, 0, sv) == 0);
        int fd = open(FILE_PATH, O_RDONLY);
        CHECK(fd >= 0);
        int sent = fd;
        CHECK(send_with_fd(sv[0], "L", 1, &sent, 1) == 1);
        close(fd);
        /* Receive nothing: close the reader and the carrier. */
        close(sv[1]);
        close(sv[0]);
    }
    long after = description_count();
    printf("fdpass: descriptions before=%ld after=%ld\n", before, after);
    CHECK(after == before);
}

/* A reader with no control buffer cannot receive the descriptor that came with
 * its byte. POSIX closes it; it must not stay queued, or every later read would
 * see a bogus end of file and the description would leak (TOS-1.2-F2). */
static void test_plain_read_discards(void)
{
    long before = description_count();
    int sv[2];
    CHECK(socketpair(AF_UNIX, SOCK_STREAM, 0, sv) == 0);
    int fd = open(FILE_PATH, O_RDONLY);
    CHECK(fd >= 0);
    int sent = fd;
    CHECK(send_with_fd(sv[0], "P", 1, &sent, 1) == 1);
    close(fd);
    char byte = 0;
    CHECK(read(sv[1], &byte, 1) == 1 && byte == 'P');
    /* Nothing more is queued: an open peer means "would block", not end of file. */
    errno = 0;
    CHECK(recv(sv[1], &byte, 1, MSG_DONTWAIT) == -1 && errno == EAGAIN);
    close(sv[0]);
    close(sv[1]);
    CHECK(description_count() == before);
    printf("fdpass: descriptor dropped by plain read, no bogus EOF\n");
}

/* A socket sent through its own peer is referenced only from its own receive
 * queue once both descriptors are closed. Reference counting alone can never
 * free it, so the kernel has to collect the cycle (TOS-1.2-F1). */
static void test_cycles_are_collected(void)
{
    long before = description_count();
    for (int round = 0; round < 12; round++) {
        int sv[2];
        CHECK(socketpair(AF_UNIX, SOCK_STREAM, 0, sv) == 0);
        int self = sv[1];
        CHECK(send_with_fd(sv[0], "C", 1, &self, 1) == 1);
        close(sv[0]);
        close(sv[1]);
        /* Two pairs that carry each other's ends. */
        int a[2], b[2];
        CHECK(socketpair(AF_UNIX, SOCK_STREAM, 0, a) == 0);
        CHECK(socketpair(AF_UNIX, SOCK_STREAM, 0, b) == 0);
        int fa = a[1], fb = b[1];
        CHECK(send_with_fd(a[0], "A", 1, &fb, 1) == 1);
        CHECK(send_with_fd(b[0], "B", 1, &fa, 1) == 1);
        close(a[0]);
        close(a[1]);
        close(b[0]);
        close(b[1]);
    }
    long after = description_count();
    printf("fdpass: descriptions before=%ld after=%ld (cycles collected)\n", before, after);
    CHECK(after == before);
    /* The endpoint table is not exhausted either: all 12 rounds used 3 pairs. */
    int sv[2];
    CHECK(socketpair(AF_UNIX, SOCK_STREAM, 0, sv) == 0);
    close(sv[0]);
    close(sv[1]);
}

/* A non-zero control length with a null control pointer is not a usable
 * ancillary buffer. The received descriptor must be closed and reported with
 * MSG_CTRUNC, not installed where the caller can never learn its number. */
static void test_null_control_discards(void)
{
    long before = description_count();
    CHECK(before > 0);
    int sv[2];
    CHECK(socketpair(AF_UNIX, SOCK_STREAM, 0, sv) == 0);
    int fd = open(FILE_PATH, O_RDONLY);
    CHECK(fd >= 0);
    int sent = fd;
    CHECK(send_with_fd(sv[0], "N", 1, &sent, 1) == 1);
    close(fd);

    char byte = 0;
    struct iovec iov = {.iov_base = &byte, .iov_len = 1};
    struct msghdr message;
    memset(&message, 0, sizeof message);
    message.msg_iov = &iov;
    message.msg_iovlen = 1;
    message.msg_control = NULL;
    message.msg_controllen = CMSG_SPACE(sizeof(int));
    CHECK(recvmsg(sv[1], &message, 0) == 1 && byte == 'N');
    CHECK((message.msg_flags & MSG_CTRUNC) != 0);
    close(sv[0]);
    close(sv[1]);
    CHECK(description_count() == before);
    printf("fdpass: null control buffer closes received descriptor\n");
}

/* recvmsg fails after the kernel has already installed the descriptor (the
 * control buffer is unwritable). The descriptor must not stay installed in a
 * process that was told the call failed (TOS-1.2-F3). */
static void test_failed_recvmsg_leaves_nothing(void)
{
    long before = description_count();
    int sv[2];
    CHECK(socketpair(AF_UNIX, SOCK_STREAM, 0, sv) == 0);
    int fd = open(FILE_PATH, O_RDONLY);
    CHECK(fd >= 0);
    int sent = fd;
    CHECK(send_with_fd(sv[0], "F", 1, &sent, 1) == 1);
    close(fd);
    int probe = dup(sv[0]);
    CHECK(probe >= 0);
    close(probe);

    char byte = 0;
    struct iovec iov = {.iov_base = &byte, .iov_len = 1};
    struct msghdr message;
    memset(&message, 0, sizeof message);
    message.msg_iov = &iov;
    message.msg_iovlen = 1;
    message.msg_control = (void *)0x10; /* unmapped */
    message.msg_controllen = CMSG_SPACE(sizeof(int));
    errno = 0;
    ssize_t n = recvmsg(sv[1], &message, 0);
    CHECK(n == -1);
    /* The next descriptor number is the one dup() handed out before: nothing
     * was installed behind the caller's back. */
    int again = dup(sv[0]);
    CHECK(again == probe);
    close(again);
    close(sv[0]);
    close(sv[1]);
    CHECK(description_count() == before);
    printf("fdpass: failed recvmsg installs nothing\n");
}

/* A descriptor that was received and then closed everywhere must be gone: the
 * queue's own reference used to survive the receive, so a passed file, socket
 * or pipe end was never freed (TOS-1.2-F4). A passed pipe write end shows it
 * best: the reader only sees end of file once every copy is closed. */
static void test_received_descriptors_are_freed(void)
{
    long before = description_count();
    int sv[2], channel[2];
    CHECK(socketpair(AF_UNIX, SOCK_STREAM, 0, sv) == 0);
    CHECK(pipe(channel) == 0);
    int writer = channel[1];
    CHECK(send_with_fd(sv[0], "W", 1, &writer, 1) == 1);
    CHECK(close(channel[1]) == 0);
    char data[4];
    int fds[MAX_PASSED];
    int count = 0;
    CHECK(receive(sv[1], data, sizeof data, fds, &count) == 1 && count == 1);
    CHECK(write(fds[0], "z", 1) == 1);
    CHECK(close(fds[0]) == 0);
    char byte = 0;
    CHECK(read(channel[0], &byte, 1) == 1 && byte == 'z');
    /* Every write end is closed now, so the reader must see end of file. */
    CHECK(read(channel[0], &byte, 1) == 0);
    CHECK(close(channel[0]) == 0);
    close(sv[0]);
    close(sv[1]);
    CHECK(description_count() == before);
    printf("fdpass: received pipe end closed, reader saw EOF, no description left\n");
}

int main(void)
{
    test_pass_file();
    test_pass_socket();
    test_pass_between_processes();
    test_errors();
    test_no_leak();
    test_plain_read_discards();
    test_cycles_are_collected();
    test_null_control_discards();
    test_failed_recvmsg_leaves_nothing();
    test_received_descriptors_are_freed();
    printf("fdpass: PASS\n");
    fflush(stdout);
    return 0;
}
