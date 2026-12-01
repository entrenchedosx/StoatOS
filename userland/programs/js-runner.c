/* Runs the genuine Mozilla SpiderMonkey shell as a child process inside
 * StoatOS. Kept out of the base image: the shell is large and is supplied by
 * the `cargo xtask js` test image only. */
#include <errno.h>
#include <stdio.h>
#include <sys/wait.h>
#include <stoat/stoat.h>
#include <unistd.h>

int main(int argc, char **argv)
{
    const char *script = argc > 1 ? argv[1] : "/js/smoke.js";
    /* Force both JIT tiers so the acceptance image exercises generated code,
     * not only the interpreter. StoatOS supplies W^X code pages through
     * mprotect(RX), so no RWX mapping is needed. */
    char *arguments[] = {(char *)"/bin/js.elf", (char *)"--baseline-eager", (char *)"--ion-eager", (char *)script, NULL};
    char *environment[] = {NULL};
    /* SPAWNV starts with every descriptor closed unless the map names it;
     * the shell needs the same console 0/1/2 this runner writes to. */
    struct stoat_fd_map map[] = {{0, 0}, {1, 1}, {2, 2}};

    for (int run = 0; run < 2; run++) {
        printf("js-runner: launch %d /bin/js.elf %s\n", run + 1, script);
        fflush(stdout);
        pid_t child = stoat_spawnv("/bin/js.elf", arguments, environment, NULL, map, 3);
        if (child < 0) {
            printf("js-runner: SPAWN-FAIL errno=%d\n", errno);
            printf("js-runner: DONE\n");
            return 2;
        }
        int status = 0;
        if (waitpid(child, &status, 0) != child) {
            printf("js-runner: WAIT-FAIL errno=%d\n", errno);
            printf("js-runner: DONE\n");
            return 3;
        }
        if (WIFEXITED(status)) {
            printf("js-runner: EXIT %d\n", WEXITSTATUS(status));
        } else if (WIFSIGNALED(status)) {
            printf("js-runner: SIGNALED %d\n", WTERMSIG(status));
        } else {
            printf("js-runner: STATUS %d\n", status);
        }
        if (!WIFEXITED(status) || WEXITSTATUS(status) != 0) {
            printf("js-runner: DONE\n");
            fflush(stdout);
            return 1;
        }
    }
    printf("js-runner: DONE\n");
    fflush(stdout);
    return 0;
}
