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
// stoat-stack: 128
#include <errno.h>
#include <pthread.h>
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/wait.h>
#include <stoat/syscall.h>
#include <unistd.h>

#define SPAWN 9

static int failures;

struct wait_probe {
    pid_t result;
    int error;
    int status;
};

static void *wait_probe_thread(void *argument)
{
    struct wait_probe *probe = argument;
    errno = 0;
    probe->result = waitpid(-1, &probe->status, 0);
    probe->error = errno;
    return NULL;
}

static void check(int ok, const char *name, const char *detail)
{
    if (ok) {
        printf("procphase: ok %s\n", name);
        fflush(stdout);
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
    setvbuf(stdout, NULL, _IONBF, 0);
    char detail[256];
    int status = 0;

    /* 1. No children at all. */
    errno = 0;
    int rc = waitpid(-1, &status, WNOHANG);
    snprintf(detail, sizeof detail, "waitpid=%d errno=%d", rc, errno);
    check(rc == -1 && errno == ECHILD, "no-child-echild", detail);

    /* A parent that blocks before its child exits must be woken once with the
     * child's status, and must not be able to collect the same child twice. */
    pid_t slow = fork();
    if (slow == 0) {
        usleep(150000);
        _exit(7);
    }
    int slow_status = 0;
    errno = 0;
    pid_t collected = slow > 0 ? waitpid(slow, &slow_status, 0) : -1;
    snprintf(detail, sizeof detail, "pid=%d result=%d status=%d errno=%d", (int)slow, (int)collected, slow_status, errno);
    check(slow > 0 && collected == slow && WIFEXITED(slow_status) && WEXITSTATUS(slow_status) == 7, "blocking-wait", detail);
    errno = 0;
    int again = waitpid(slow, &slow_status, WNOHANG);
    snprintf(detail, sizeof detail, "waitpid=%d errno=%d", again, errno);
    check(again == -1 && errno == ECHILD, "double-wait-echild", detail);

    /* Two threads waiting for the same child: exactly one may report success,
     * the other must observe ECHILD, and only the winner's status buffer may be
     * written. */
    pid_t shared_child = fork();
    if (shared_child == 0) {
        usleep(150000);
        _exit(42);
    }
    if (shared_child <= 0) {
        check(0, "concurrent-wait", "fork failed");
    } else {
        struct wait_probe first = {.result = -2, .error = 0, .status = -1};
        struct wait_probe second = {.result = -2, .error = 0, .status = -1};
        pthread_t first_thread;
        pthread_t second_thread;
        int made = pthread_create(&first_thread, NULL, wait_probe_thread, &first) == 0;
        made = made && pthread_create(&second_thread, NULL, wait_probe_thread, &second) == 0;
        if (made) {
            pthread_join(first_thread, NULL);
            pthread_join(second_thread, NULL);
            int winners = (first.result == shared_child) + (second.result == shared_child);
            int losers = (first.result == -1 && first.error == ECHILD) + (second.result == -1 && second.error == ECHILD);
            int statuses = (first.result == shared_child && WIFEXITED(first.status) && WEXITSTATUS(first.status) == 42)
                         + (second.result == shared_child && WIFEXITED(second.status) && WEXITSTATUS(second.status) == 42);
            int untouched = (first.result == shared_child || first.status == -1) && (second.result == shared_child || second.status == -1);
            snprintf(
                detail,
                sizeof detail,
                "first=%d/%d/%d second=%d/%d/%d winners=%d losers=%d",
                first.result,
                first.error,
                first.status,
                second.result,
                second.error,
                second.status,
                winners,
                losers);
            check(winners == 1 && losers == 1 && statuses == 1 && untouched, "concurrent-wait", detail);
        } else {
            check(0, "concurrent-wait", "pthread_create failed");
            waitpid(shared_child, NULL, 0);
        }
    }

    /* 2. The legacy SPAWN call must keep a script's interpreter argv. */
    const char *script = "/home/stoat/phase25/hello.tsh";
    long pid = stoat_syscall(SPAWN, (long)script, (long)strlen(script), 0, 0);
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

    /* SIG_IGN must also reap a child while the parent is blocked on a
     * different one. Treating any Waiting state as "this child is wanted" left
     * the unrelated child a zombie until the parent collected the other. */
    memset(&action, 0, sizeof action);
    sigemptyset(&action.sa_mask);
    action.sa_handler = SIG_IGN;
    if (sigaction(SIGCHLD, &action, NULL) != 0) {
        check(0, "sigchld-unrelated-autoreap", "sigaction(SIGCHLD, SIG_IGN) failed");
    } else {
        pid_t slow_child = fork();
        if (slow_child == 0) {
            usleep(400000);
            _exit(5);
        }
        pid_t quick_child = fork();
        if (quick_child == 0) {
            usleep(150000);
            _exit(6);
        }
        int blocked_status = 0;
        errno = 0;
        pid_t got = slow_child > 0 ? waitpid(slow_child, &blocked_status, 0) : -1;
        int quick_status = -1;
        errno = 0;
        int quick = quick_child > 0 ? waitpid(quick_child, &quick_status, WNOHANG) : 0;
        snprintf(
            detail,
            sizeof detail,
            "slow=%d/%d/%d quick=%d/%d/%d errno=%d",
            (int)slow_child,
            got,
            blocked_status,
            (int)quick_child,
            quick,
            quick_status,
            errno);
        check(
            got == slow_child && WIFEXITED(blocked_status) && WEXITSTATUS(blocked_status) == 5 && quick == -1 && errno == ECHILD,
            "sigchld-unrelated-autoreap",
            detail);
    }
    memset(&action, 0, sizeof action);
    sigemptyset(&action.sa_mask);
    action.sa_handler = SIG_DFL;
    sigaction(SIGCHLD, &action, NULL);

    if (failures != 0) {
        printf("procphase: FAIL %d check(s) failed\n", failures);
        return 1;
    }
    printf("procphase: PASS\n");
    return 0;
}
