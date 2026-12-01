/* Parent exits before its forked child has exec'd.
 *
 * The child must survive reparenting and still replace its image and run. The
 * runner captures the pipe both processes hold: the child's hello output
 * arriving after the parent's line is the proof that exec completed after the
 * parent was gone.
 */
// stoat-stack: 96
#include <stdio.h>
#include <unistd.h>

int main(void)
{
    pid_t child = fork();
    if (child < 0) {
        return 1;
    }
    if (child == 0) {
        /* Delay so the parent is gone before this image is replaced. */
        usleep(150000);
        char *arguments[] = {"/bin/c-hello.elf", "orphan", NULL};
        execv("/bin/c-hello.elf", arguments);
        _exit(127);
    }
    printf("orphantest: parent %d exits before child %d\n", (int)getpid(), (int)child);
    fflush(stdout);
    return 0;
}
