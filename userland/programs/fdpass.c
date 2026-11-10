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

int main(void)
{
    test_pass_file();
    test_pass_socket();
    test_pass_between_processes();
    test_errors();
    test_no_leak();
    printf("fdpass: PASS\n");
    fflush(stdout);
    return 0;
}
