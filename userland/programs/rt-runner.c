/* Guest-side orchestrator of the firefox-runtime suite (TigerOS 3.0 phase 2).
 *
 * Started by the kernel at boot (/etc/startup-apps). Each test program runs as
 * a separate Ring 3 process with standard output captured through a pipe. The
 * programs print `rt: PASS <check>` / `rt: FAIL <check>` lines (userland/rt/rt.h);
 * this runner forwards them to the console untouched, adds `rt: PROGRAM-FAIL`
 * when a program exits non-zero, is killed or times out, and ends with
 * `rt: DONE`. The host harness (`cargo xtask firefox-runtime`) decides the
 * verdict from the serial log; the guest decides nothing on its behalf.
 */
// tiger-stack: 128
#include <errno.h>
#include <fcntl.h>
#include <poll.h>
#include <signal.h>
#include <stdarg.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/wait.h>
#include <time.h>
#include <tiger/tiger.h>
#include <unistd.h>

#define MAX_OUTPUT 65536

static int passed;
static int failed;

typedef struct {
    char text[MAX_OUTPUT];
    size_t length;
    int status;
    int signaled;
    int spawn_errno;
} Capture;

static const char *program_path(const char *name)
{
    static char path[64];
    snprintf(path, sizeof path, "/bin/c-%s.elf", name);
    return path;
}

static int run(const char *name, char *const arguments[], Capture *capture)
{
    memset(capture, 0, sizeof *capture);
    capture->status = -1;
    int out[2];
    if (pipe(out) != 0) {
        capture->spawn_errno = errno;
        return -1;
    }
    char path[64];
    snprintf(path, sizeof path, "%s", program_path(name));
    char *argv[8];
    int argc = 0;
    argv[argc++] = path;
    for (int i = 0; arguments && arguments[i] && argc < 7; i++) {
        argv[argc++] = arguments[i];
    }
    argv[argc] = NULL;
    struct tiger_fd_map map[1] = {{.child = 1, .parent = out[1]}};
    char *env[] = {NULL};
    pid_t pid = tiger_spawnv(path, argv, env, "/tmp", map, 1);
    int saved = errno;
    close(out[1]);
    if (pid < 0) {
        close(out[0]);
        capture->spawn_errno = saved;
        return -1;
    }
    /* Bounded drain: a program that stops producing but does not exit must not
     * hang the suite forever. */
    int flags = fcntl(out[0], F_GETFL, 0);
    if (flags >= 0) {
        fcntl(out[0], F_SETFL, flags | O_NONBLOCK);
    }
    int timed_out = 0;
    for (;;) {
        struct pollfd waiting = {.fd = out[0], .events = POLLIN, .revents = 0};
        int ready = poll(&waiting, 1, 45000);
        if (ready == 0) {
            timed_out = 1;
            break;
        }
        if (ready < 0) {
            break;
        }
        char chunk[2048];
        ssize_t n = read(out[0], chunk, sizeof chunk);
        if (n <= 0) {
            if (n < 0 && (errno == EAGAIN || errno == EWOULDBLOCK)) {
                continue;
            }
            break;
        }
        size_t room = sizeof capture->text - 1 - capture->length;
        size_t keep = (size_t)n < room ? (size_t)n : room;
        memcpy(capture->text + capture->length, chunk, keep);
        capture->length += keep;
    }
    capture->text[capture->length] = 0;
    close(out[0]);
    int status = 0;
    if (timed_out) {
        kill(pid, SIGKILL);
    }
    if (waitpid(pid, &status, 0) != pid) {
        capture->spawn_errno = errno;
        return -1;
    }
    if (WIFSIGNALED(status)) {
        capture->signaled = WTERMSIG(status);
    }
    capture->status = WIFEXITED(status) ? WEXITSTATUS(status) : -1;
    return timed_out ? -2 : 0;
}

static void explain(const Capture *capture, char *buffer, size_t size)
{
    char first[160];
    size_t n = strcspn(capture->text, "\n");
    snprintf(first, sizeof first, "%.*s", (int)(n < 150 ? n : 150), capture->text);
    snprintf(buffer, size, "status=%d signal=%d spawn_errno=%d output=[%s]", capture->status, capture->signaled,
             capture->spawn_errno, first);
}

static void test_program(const char *name, const char *arg)
{
    Capture capture;
    char *arguments[2] = {(char *)arg, NULL};
    int ran = run(name, arg ? arguments : NULL, &capture);
    /* Forward every check line verbatim, even when the program failed. */
    const char *cursor = capture.text;
    while (*cursor) {
        const char *end = strchr(cursor, '\n');
        size_t length = end ? (size_t)(end - cursor) : strlen(cursor);
        if (length >= 4 && strncmp(cursor, "rt: ", 4) == 0) {
            printf("%.*s\n", (int)length, cursor);
        }
        if (!end) {
            break;
        }
        cursor = end + 1;
    }
    if (ran != 0 || capture.status != 0) {
        char why[400];
        explain(&capture, why, sizeof why);
        printf("rt: PROGRAM-FAIL %s: %s (ran=%d)\n", name, why, ran);
        failed++;
    } else {
        printf("rt: PROGRAM-OK %s\n", name);
        passed++;
    }
}

int main(void)
{
    setvbuf(stdout, NULL, _IONBF, 0);
    printf("rt: suite start\n");
    static const char *const programs[] =
        {"rt-cxx", "rt-cxx-dso", "rust-std", "rt-sqlite", "rt-png", "dyntest", "rt-libm", "rt-posix"};
    for (size_t i = 0; i < sizeof programs / sizeof programs[0]; i++) {
        test_program(programs[i], NULL);
    }
    printf("rt: SUMMARY programs_ok=%d programs_failed=%d\n", passed, failed);
    printf("rt: DONE\n");
    fflush(stdout);
    return failed == 0 ? 0 : 1;
}
