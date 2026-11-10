/* fork() and COW acceptance test.
 *
 * A single-threaded process forks. The child modifies a data-segment global,
 * a heap page and its inherited file descriptor, then exits with status 7.
 * The parent verifies that its private memory stayed untouched, that the
 * descriptor description (and its offset) was inherited, and that waitpid
 * reports the child's exit status.
 */
// tiger-stack: 96
#include <errno.h>
#include <fcntl.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <sys/wait.h>
#include <unistd.h>
#include "check.h"

#define PATH "/tmp/forktest-file"
static int global_value = 11;

int main(void)
{
    int fd = open(PATH, O_RDWR | O_CREAT | O_TRUNC);
    CHECK(fd >= 0);
    CHECK(write(fd, "P", 1) == 1);
    int *heap = malloc(4096);
    CHECK(heap != NULL);
    heap[0] = 21;

    pid_t parent = getpid();
    pid_t child = fork();
    CHECK(child >= 0);
    if (child == 0) {
        CHECK(getpid() != parent);
        global_value = 22;
        heap[0] = 33;
        CHECK(write(fd, "C", 1) == 1);
        _exit(7);
    }

    int status = -1;
    CHECK(waitpid(child, &status, 0) == child);
    CHECK(WIFEXITED(status) && WEXITSTATUS(status) == 7);
    /* COW: neither the data segment nor the inherited heap page changed. */
    CHECK(global_value == 11);
    CHECK(heap[0] == 21);

    /* The child shared the open description, including its file offset. */
    int verify = open(PATH, O_RDONLY);
    CHECK(verify >= 0);
    char bytes[4] = {0};
    CHECK(read(verify, bytes, sizeof bytes) == 2);
    CHECK(bytes[0] == 'P' && bytes[1] == 'C');
    CHECK(close(verify) == 0);
    CHECK(close(fd) == 0);
    CHECK(unlink(PATH) == 0);
    printf("forktest PASS COW isolation, descriptor inheritance, wait status\n");
    return 0;
}
