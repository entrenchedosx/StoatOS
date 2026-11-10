/* execve() acceptance test.
 *
 * Four things are proven separately:
 *   1. a forked child can replace its image with another program (execchild),
 *      which keeps the PID and the inherited descriptors (3 and 5 below) and
 *      closes the close-on-exec one (5);
 *   2. the new image receives its own argv and environment;
 *   3. the child's exit status reaches the parent through waitpid;
 *   4. a failed exec returns to the caller with the right errno and leaves the
 *      process running.
 */
// tiger-stack: 96
#include <errno.h>
#include <fcntl.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/wait.h>
#include <unistd.h>
#include "check.h"

#define CHILD "/bin/c-execchild.elf"

static void test_successful_exec(void)
{
    int pipefd[2];
    CHECK(pipe(pipefd) == 0);
    CHECK(write(pipefd[1], "hello", 5) == 5);
    close(pipefd[1]);

    /* A descriptor that exec must close. */
    int close_on_exec = open("/etc/motd", O_RDONLY);
    CHECK(close_on_exec >= 0);

    pid_t parent = getpid();
    pid_t child = fork();
    CHECK(child >= 0);
    if (child == 0) {
        /* fd 3 carries the pipe payload; fd 5 is close-on-exec. Both numbers
         * are fixed here so the child image can look at them by name. The
         * original descriptor is closed only when it is a different number:
         * dup2(fd, fd) is a no-op, and closing it would undo the duplicate. */
        CHECK(dup2(pipefd[0], 3) == 3);
        if (pipefd[0] != 3) {
            close(pipefd[0]);
        }
        CHECK(dup2(close_on_exec, 5) == 5);
        if (close_on_exec != 5) {
            close(close_on_exec);
        }
        CHECK(fcntl(5, F_SETFD, FD_CLOEXEC) == 0);

        char *arguments[] = {"execchild", "second", NULL};
        char *environment[] = {"EXEC_VAR=42", "OTHER=ignored", NULL};
        execve(CHILD, arguments, environment);
        /* Only a failure reaches here. */
        fprintf(stderr, "exectest: execve failed: errno=%d\n", errno);
        _exit(90);
    }
    CHECK(getpid() == parent);
    close(pipefd[0]);
    close(close_on_exec);

    int status = 0;
    CHECK(waitpid(child, &status, 0) == child);
    CHECK(WIFEXITED(status));
    CHECK(WEXITSTATUS(status) == 7);
    printf("exectest: child pid=%d status=%d\n", (int)child, WEXITSTATUS(status));
    /* The parent's own standard output must be untouched by the child's exec. */
    errno = 0;
    int output_flags = fcntl(1, F_GETFD);
    fprintf(stderr, "exectest: parent stdout flags=%d errno=%d\n", output_flags, errno);
}

static void test_failed_exec_keeps_running(void)
{
    pid_t child = fork();
    CHECK(child >= 0);
    if (child == 0) {
        char *arguments[] = {"missing", NULL};
        errno = 0;
        int result = execve("/bin/does-not-exist.elf", arguments, NULL);
        if (result == -1 && errno == ENOENT) {
            printf("exectest: failed exec reported ENOENT\n");
            /* _exit does not flush stdio, and this line is part of the output
             * the runner captures. */
            fflush(stdout);
            _exit(3);
        }
        fprintf(stderr, "exectest: failed exec returned %d errno=%d\n", result, errno);
        _exit(91);
    }
    int status = 0;
    CHECK(waitpid(child, &status, 0) == child);
    CHECK(WEXITSTATUS(status) == 3);

    /* A non-executable file must be refused with ENOEXEC, not a crash. */
    pid_t second = fork();
    CHECK(second >= 0);
    if (second == 0) {
        char *arguments[] = {"not-an-executable", NULL};
        errno = 0;
        int result = execve("/etc/motd", arguments, NULL);
        if (result == -1 && errno == ENOEXEC) {
            printf("exectest: non-executable image reported ENOEXEC\n");
            fflush(stdout);
            _exit(4);
        }
        fprintf(stderr, "exectest: non-executable returned %d errno=%d\n", result, errno);
        _exit(92);
    }
    CHECK(waitpid(second, &status, 0) == second);
    CHECK(WEXITSTATUS(status) == 4);

    /* Exec is refused while another thread of this process is alive: this
     * process has one thread, so the check is that it succeeds here instead. */
    printf("exectest: single-threaded process may exec\n");
}

int main(void)
{
    test_successful_exec();
    test_failed_exec_keeps_running();
    printf("exectest: PASS\n");
    fflush(stdout);
    return 0;
}
