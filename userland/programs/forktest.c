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

/* Free page frames from /sys/meminfo. Used to prove repeated forks do not
 * leak COW references after every child has exited. */
static long free_frames(void)
{
    char text[1024];
    int fd = open("/sys/meminfo", O_RDONLY);
    if (fd < 0) {
        return -1;
    }
    ssize_t got = read(fd, text, sizeof text - 1);
    close(fd);
    if (got <= 0) {
        return -1;
    }
    text[got] = 0;
    char *at = strstr(text, "Frames free:");
    return at ? strtol(at + strlen("Frames free:"), NULL, 10) : -1;
}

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

    /* Every later fork of this parent finds its private pages already COW.
     * Each child must add exactly one reference and drop exactly one, or a
     * long-lived process leaks a frame per page per fork. */
    long frames_before = free_frames();
    CHECK(frames_before > 0);
    for (int round = 0; round < 24; round++) {
        int expected = global_value + round;
        global_value = expected;
        pid_t repeated = fork();
        CHECK(repeated >= 0);
        if (repeated == 0) {
            global_value = -1;
            _exit(0);
        }
        int repeated_status = -1;
        CHECK(waitpid(repeated, &repeated_status, 0) == repeated);
        CHECK(WIFEXITED(repeated_status) && WEXITSTATUS(repeated_status) == 0);
        CHECK(global_value == expected);
    }
    long frames_after = free_frames();
    /* Process teardown runs in the desktop's housekeeping pass after wait(). */
    for (int attempt = 0; attempt < 200 && frames_after < frames_before - 64; attempt++) {
        usleep(2000);
        frames_after = free_frames();
    }
    if (frames_before > 0 && frames_after > 0) {
        CHECK(frames_after >= frames_before - 64);
    }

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
