/* Two genuine images communicating after fork + execve.
 *
 * The parent creates an AF_UNIX socketpair, forks, and the child replaces its
 * image with this same executable in `child` mode, inheriting one endpoint as
 * descriptor 3. The parent sends structured requests; the exec'd image replies
 * and finally exits with a fixed status. This exercises the combination a
 * browser process model needs: process creation, image replacement, descriptor
 * inheritance and two-way IPC, with the parent reaping the child.
 */
// stoat-stack: 96
#include <errno.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/wait.h>
#include <unistd.h>
#include "check.h"

#define SELF "/bin/c-execipc.elf"
#define ROUNDS 8

typedef struct {
    uint32_t kind;
    uint32_t sequence;
    uint64_t value;
} Message;

enum { REQUEST = 1, REPLY = 2, STOP = 3 };

static int read_exact(int fd, void *buffer, size_t length)
{
    size_t got = 0;
    while (got < length) {
        ssize_t n = read(fd, (char *)buffer + got, length - got);
        if (n <= 0) {
            return -1;
        }
        got += (size_t)n;
    }
    return 0;
}

static int child_loop(int fd)
{
    Message message;
    for (;;) {
        if (read_exact(fd, &message, sizeof message) != 0) {
            return 10;
        }
        if (message.kind == STOP) {
            return 7;
        }
        if (message.kind != REQUEST) {
            return 11;
        }
        message.kind = REPLY;
        message.value += 1;
        if (write(fd, &message, sizeof message) != (ssize_t)sizeof message) {
            return 12;
        }
    }
}

int main(int argc, char **argv)
{
    if (argc >= 3 && strcmp(argv[1], "child") == 0) {
        return child_loop(atoi(argv[2]));
    }

    int pair[2];
    CHECK(socketpair(AF_UNIX, SOCK_STREAM, 0, pair) == 0);
    fflush(NULL);
    pid_t child = fork();
    CHECK(child >= 0);
    if (child == 0) {
        if (dup2(pair[1], 3) != 3) {
            _exit(20);
        }
        /* `socketpair` may have returned descriptor 3 as the other end;
         * dup2 has just replaced it, so closing it now would close the copy. */
        if (pair[1] != 3) {
            close(pair[1]);
        }
        if (pair[0] != 3) {
            close(pair[0]);
        }
        char *arguments[] = {(char *)SELF, "child", "3", NULL};
        char *environment[] = {"EXECIPC=1", NULL};
        execve(SELF, arguments, environment);
        _exit(21);
    }
    close(pair[1]);
    for (int round = 1; round <= ROUNDS; round++) {
        Message message = {.kind = REQUEST, .sequence = (uint32_t)round, .value = (uint64_t)round * 5};
        CHECK(write(pair[0], &message, sizeof message) == (ssize_t)sizeof message);
        Message reply;
        memset(&reply, 0, sizeof reply);
        CHECK(read_exact(pair[0], &reply, sizeof reply) == 0);
        CHECK(reply.kind == REPLY && reply.sequence == (uint32_t)round && reply.value == (uint64_t)round * 5 + 1);
    }
    Message stop = {.kind = STOP, .sequence = 0, .value = 0};
    CHECK(write(pair[0], &stop, sizeof stop) == (ssize_t)sizeof stop);
    int status = 0;
    CHECK(waitpid(child, &status, 0) == child);
    CHECK(WIFEXITED(status) && WEXITSTATUS(status) == 7);
    close(pair[0]);
    printf("execipc: %d round trips with an exec'd image, child status=7\n", ROUNDS);
    printf("execipc: PASS\n");
    fflush(stdout);
    return 0;
}
