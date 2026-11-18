/* A native program launcher: fork, execve, wait.
 *
 * The Terminal starts this program once. Everything it launches is a real
 * child process whose image replaces the forked copy through execve(), and the
 * exit status the caller sees is the launched program's own status. That is the
 * ordinary UNIX process-execution path, not a second kernel-side spawn.
 *
 * Usage: execrun [--cwd DIR] [--env NAME=VALUE]... [--] PROGRAM [ARGS...]
 *
 * On failure the child reports the program and the errno text on standard
 * error and exits 127 when the image was missing, 126 for any other refusal.
 * A program ended by a signal is reported as 128 + the signal number, the same
 * convention a shell uses.
 */
// tiger-stack: 96
#include <errno.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/wait.h>
#include <unistd.h>

#define MAX_ARGUMENTS 64

static void usage(void)
{
    static const char text[] = "usage: execrun [--cwd DIR] [--env NAME=VALUE]... [--] PROGRAM [ARGS...]\n";
    write(2, text, sizeof text - 1);
}

int main(int argc, char **argv)
{
    const char *directory = NULL;
    int at = 1;
    while (at < argc) {
        const char *option = argv[at];
        if (strcmp(option, "--") == 0) {
            at++;
            break;
        }
        if (strcmp(option, "--cwd") == 0 && at + 1 < argc) {
            directory = argv[at + 1];
            at += 2;
        } else if (strcmp(option, "--env") == 0 && at + 1 < argc) {
            char *assignment = argv[at + 1];
            char *equals = strchr(assignment, '=');
            if (!equals || equals == assignment) {
                fprintf(stderr, "execrun: --env needs NAME=VALUE\n");
                return 126;
            }
            *equals = 0;
            if (setenv(assignment, equals + 1, 1) != 0) {
                fprintf(stderr, "execrun: cannot set %s: %s\n", assignment, strerror(errno));
                return 126;
            }
            *equals = '=';
            at += 2;
        } else if (option[0] == '-' && option[1] != 0) {
            usage();
            return 126;
        } else {
            break;
        }
    }
    if (at >= argc) {
        usage();
        return 126;
    }
    const char *program = argv[at];
    char *child[MAX_ARGUMENTS];
    int count = 0;
    child[count++] = (char *)program;
    for (int i = at + 1; i < argc; i++) {
        if (count >= MAX_ARGUMENTS - 1) {
            fprintf(stderr, "execrun: too many arguments (limit %d)\n", MAX_ARGUMENTS - 1);
            return 126;
        }
        child[count++] = argv[i];
    }
    child[count] = NULL;

    if (directory) {
        if (chdir(directory) != 0) {
            fprintf(stderr, "execrun: %s: %s\n", directory, strerror(errno));
            return 126;
        }
    }
    fflush(NULL);
    pid_t child_pid = fork();
    if (child_pid < 0) {
        fprintf(stderr, "execrun: fork: %s\n", strerror(errno));
        return 126;
    }
    if (child_pid == 0) {
        execv(program, child);
        int failure = errno;
        fprintf(stderr, "execrun: %s: %s\n", program, strerror(failure));
        _exit(failure == ENOENT ? 127 : 126);
    }
    int status = 0;
    if (waitpid(child_pid, &status, 0) != child_pid) {
        fprintf(stderr, "execrun: waitpid: %s\n", strerror(errno));
        return 126;
    }
    if (WIFSIGNALED(status)) {
        fprintf(stderr, "execrun: %s: killed by signal %d\n", program, WTERMSIG(status));
        return 128 + WTERMSIG(status);
    }
    return WEXITSTATUS(status);
}
