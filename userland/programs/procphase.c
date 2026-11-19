/*
 * Phase 26 child-lifecycle regressions.
 *
 * 1. POSIX requires `wait(-1)` to report ECHILD immediately when the caller has
 *    no children: WNOHANG returned 0 and a blocking call slept forever on an
 *    event nothing could raise.
 * 2. The legacy SPAWN call (9) resolved a shebang script's interpreter but
 *    dropped the interpreter's `[interp, script, ...]` argument vector, so tsh
 *    was started with no script and exited 2.
 * 3. A child whose parent has SIGCHLD set to SIG_IGN must be reaped
 *    automatically. Otherwise every such child kept one of the 128 process
 *    slots until the parent exited, and a launcher that ignores SIGCHLD could
 *    not start anything after about 120 children.
 */
// tiger-stack: 64
#include <errno.h>
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/wait.h>
#include <tiger/syscall.h>
#include <unistd.h>

#define SPAWN 9

static int failures;

static void check(int ok, const char *name, const char *detail)
{
    if (ok) {
        printf("procphase: ok %s\n", name);
        return;
    }
    printf("procphase: FAIL %s%s%s\n", name, detail && *detail ? ": " : "", detail ? detail : "");
    fflush(stdout);
    failures++;
}

static int expect_exit(pid_t pid, int expected, int *observed)
{
    if (pid <= 0) {
        return 0;
    }
    int status = 0;
    if (waitpid(pid, &status, 0) != pid || !WIFEXITED(status)) {
        return 0;
    }
    *observed = WEXITSTATUS(status);
    return *observed == expected;
}

int main(void)
{
    char detail[256];
    int status = 0;

    /* 1. No children at all. */
    errno = 0;
    int rc = waitpid(-1, &status, WNOHANG);
    snprintf(detail, sizeof detail, "waitpid=%d errno=%d", rc, errno);
    check(rc == -1 && errno == ECHILD, "no-child-echild", detail);

    /* 2. The legacy SPAWN call must keep a script's interpreter argv. */
    const char *script = "/home/tiger/phase25/hello.tsh";
    long pid = tiger_syscall(SPAWN, (long)script, (long)strlen(script), 0, 0);
    int observed = -1;
    int script_ok = expect_exit((pid_t)pid, 3, &observed);
    snprintf(detail, sizeof detail, "pid=%ld observed=%d", pid, observed);
    check(script_ok, "legacy-spawn-shebang", detail);

    /* Running out of children is still ECHILD after a reap. */
    errno = 0;
    rc = waitpid(-1, &status, WNOHANG);
    snprintf(detail, sizeof detail, "waitpid=%d errno=%d", rc, errno);
    check(rc == -1 && errno == ECHILD, "echild-after-reap", detail);

    /* 3. SIGCHLD ignored: every child must be reaped automatically, so no
     *    wait may still observe one (POSIX: waitpid reports ECHILD). */
    struct sigaction action;
    memset(&action, 0, sizeof action);
    sigemptyset(&action.sa_mask);
    action.sa_handler = SIG_IGN;
    if (sigaction(SIGCHLD, &action, NULL) != 0) {
        check(0, "sigchld-ignored-autoreap", "sigaction(SIGCHLD, SIG_IGN) failed");
        printf("procphase: FAIL %d check(s) failed\n", failures);
        return 1;
    }
    pid_t kids[32];
    int started = 0;
    for (int i = 0; i < 32; i++) {
        pid_t child = fork();
        if (child == 0) {
            _exit(0);
        }
        if (child < 0) {
            break;
        }
        kids[started++] = child;
        usleep(2000);
    }
    /* Let every child run and exit while SIGCHLD is still ignored. */
    usleep(500000);
    int unreaped = 0;
    for (int i = 0; i < started; i++) {
        int child_status = 0;
        errno = 0;
        if (waitpid(kids[i], &child_status, WNOHANG) != -1 || errno != ECHILD) {
            unreaped++;
        }
    }
    int any_status = 0;
    errno = 0;
    int any = waitpid(-1, &any_status, WNOHANG);
    int any_ok = any == -1 && errno == ECHILD;
    memset(&action, 0, sizeof action);
    sigemptyset(&action.sa_mask);
    action.sa_handler = SIG_DFL;
    sigaction(SIGCHLD, &action, NULL);
    snprintf(detail, sizeof detail, "started=%d unreaped=%d any=%d errno=%d", started, unreaped, any, errno);
    check(started == 32 && unreaped == 0 && any_ok, "sigchld-ignored-autoreap", detail);

    if (failures != 0) {
        printf("procphase: FAIL %d check(s) failed\n", failures);
        return 1;
    }
    printf("procphase: PASS\n");
    return 0;
}
