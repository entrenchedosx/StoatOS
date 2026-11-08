/* Opens descriptors and pipes and never closes them, then ends: normally, by
 * crashing, or by being killed. The kernel must release all of it. The runner
 * compares /sys/files before and after. */
#include <fcntl.h>
#include <stdio.h>
#include <string.h>
#include <unistd.h>

int main(int argc, char **argv)
{
    int opened = 0;
    for (int i = 0; i < 30; i++) {
        if (open("/etc/motd", O_RDONLY) >= 0) {
            opened++;
        }
    }
    for (int i = 0; i < 4; i++) {
        int p[2];
        if (pipe(p) == 0) {
            opened += 2;
            write(p[1], "unread data", 11); /* data left in a pipe must go with it */
        }
    }
    int dup_of_stdout = dup(1);
    opened += dup_of_stdout >= 0;
    printf("opened=%d\n", opened);
    fflush(stdout);
    if (argc > 1 && strcmp(argv[1], "crash") == 0) {
        *(volatile int *)0 = 1;
    }
    if (argc > 1 && strcmp(argv[1], "wait") == 0) {
        for (;;) {
            sleep(1); /* the runner kills this process */
        }
    }
    return 0;
}
