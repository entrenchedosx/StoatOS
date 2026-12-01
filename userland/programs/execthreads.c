/* exec in a process with live sibling threads.
 *
 * POSIX would terminate the other threads and replace the image. StoatOS does
 * not implement that safely, so the kernel refuses with EAGAIN. This test
 * proves the refusal happens before any state changes: the calling thread
 * returns, its memory is untouched, the sibling thread is still alive and
 * usable, and it can be joined normally.
 */
// stoat-stack: 128
#include <errno.h>
#include <pthread.h>
#include <stdio.h>
#include <unistd.h>
#include "check.h"

static int channel[2];
static volatile int thread_ran;

static void *worker(void *argument)
{
    (void)argument;
    char byte = 0;
    ssize_t n = read(channel[0], &byte, 1);
    thread_ran = n == 1 && byte == 'x';
    return NULL;
}

int main(void)
{
    CHECK(pipe(channel) == 0);
    pthread_t thread;
    CHECK(pthread_create(&thread, NULL, worker, NULL) == 0);
    usleep(20000); /* let the sibling block in read */

    static volatile int canary = 0x5a5a;
    char *arguments[] = {"execprobe", "family", NULL};
    errno = 0;
    int result = execve("/bin/c-execprobe.elf", arguments, NULL);
    CHECK(result == -1 && errno == EAGAIN);
    CHECK(canary == 0x5a5a);

    /* The sibling thread is still blocked on the pipe and still works. */
    CHECK(write(channel[1], "x", 1) == 1);
    CHECK(pthread_join(thread, NULL) == 0);
    CHECK(thread_ran);
    printf("execthreads: exec refused EAGAIN, process and sibling thread intact\n");
    return 0;
}
