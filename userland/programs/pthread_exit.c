/*
 * What happens to the process when threads end in different ways. The runner
 * starts this program once per mode and checks the exit status and the output.
 *
 *   main-exit         the main thread calls pthread_exit while two workers are
 *                     still running; the process must go on until the last
 *                     thread has finished, then exit with status 0 after
 *                     running atexit handlers and flushing stdout
 *   exit-from-thread  a worker calls exit(7) while the main thread waits in
 *                     pthread_join and another thread sleeps forever: the
 *                     whole process ends with status 7
 *   crash-in-thread   a worker dereferences null: the kernel contains the
 *                     fault, ends the process and reports 128 + vector 14
 */
// tiger-stack: 64
#include <pthread.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

static void report_exit(void)
{
    printf("atexit ran\n");
}

static void *worker(void *argument)
{
    usleep(20000);
    printf("%s done\n", (const char *)argument);
    return NULL;
}

static void *last_worker(void *argument)
{
    usleep(40000);
    printf("%s done\n", (const char *)argument);
    printf("no newline at the end"); /* only the exit-time flush can deliver this */
    return NULL;
}

static pthread_mutex_t forever_lock = PTHREAD_MUTEX_INITIALIZER;
static pthread_cond_t forever_cond = PTHREAD_COND_INITIALIZER;

static void *sleep_forever(void *argument)
{
    (void)argument;
    pthread_mutex_lock(&forever_lock);
    for (;;) {
        pthread_cond_wait(&forever_cond, &forever_lock);
    }
}

static void *exit_with_seven(void *argument)
{
    (void)argument;
    usleep(20000);
    printf("worker exiting\n");
    exit(7);
}

static void *dereference_null(void *argument)
{
    (void)argument;
    usleep(20000);
    printf("worker about to crash\n");
    fflush(stdout);
    *(volatile int *)0 = 1;
    return NULL;
}

int main(int argc, char **argv)
{
    const char *mode = argc > 1 ? argv[1] : "main-exit";
    pthread_t a, b, c;
    if (strcmp(mode, "main-exit") == 0) {
        atexit(report_exit);
        pthread_attr_t detached;
        pthread_attr_init(&detached);
        pthread_attr_setdetachstate(&detached, PTHREAD_CREATE_DETACHED);
        if (pthread_create(&a, NULL, worker, "worker-a") != 0 || pthread_create(&b, &detached, last_worker, "worker-b") != 0) {
            return 2;
        }
        printf("main exiting first\n");
        pthread_exit(NULL); /* the workers keep the process alive */
    }
    if (strcmp(mode, "exit-from-thread") == 0) {
        if (pthread_create(&a, NULL, sleep_forever, NULL) != 0 || pthread_create(&b, NULL, exit_with_seven, NULL) != 0) {
            return 2;
        }
        pthread_join(b, NULL); /* never returns: exit(7) ends the process first */
        printf("unreachable\n");
        return 99;
    }
    if (strcmp(mode, "crash-in-thread") == 0) {
        if (pthread_create(&c, NULL, dereference_null, NULL) != 0) {
            return 2;
        }
        pthread_join(c, NULL);
        printf("unreachable\n");
        return 99;
    }
    return 0; /* an unknown mode simply exits cleanly */
}
