/* Sleeps for the given number of milliseconds without printing anything, so
 * the runner can measure what a minimal C process costs while it is alive. With
 * the argument "heap" it first touches the allocator, which maps its first arena. */
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

int main(int argc, char **argv)
{
    long milliseconds = argc > 1 ? atol(argv[1]) : 0;
    if (argc > 2 && strcmp(argv[2], "heap") == 0) {
        volatile char *p = malloc(100);
        if (p) {
            p[0] = 1;
        }
    }
    usleep((useconds_t)milliseconds * 1000);
    return 0;
}
