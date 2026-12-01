/* Guest-side orchestrator of the Firefox foundation suite.
 *
 * Started by the kernel at boot (/etc/startup-apps). Each test program is a
 * separate Ring 3 process run with its standard output captured through a pipe.
 * This program reports `ff: PASS <name>` / `ff: FAIL <name>: <reason>` on the
 * console and finishes with `ff: DONE` and a summary, which the host harness
 * (`cargo xtask firefox-foundation`) reads from the serial line. Measurements
 * the tests print are forwarded so the host can record them verbatim.
 */
// stoat-stack: 128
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
#include <stoat/stoat.h>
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

static void report(const char *name, int ok, const char *format, ...)
{
    if (ok) {
        printf("ff: PASS %s\n", name);
        passed++;
        return;
    }
    char reason[400];
    va_list arguments;
    va_start(arguments, format);
    vsnprintf(reason, sizeof reason, format, arguments);
    va_end(arguments);
    printf("ff: FAIL %s: %s\n", name, reason);
    failed++;
}

static const char *program_path(const char *name)
{
    static char path[64];
    snprintf(path, sizeof path, "/bin/c-%s.elf", name);
    return path;
}

/* Prints the lines worth keeping: measurements and the program's own summary. */
static void forward(const Capture *capture, const char *name)
{
    char prefix[32];
    snprintf(prefix, sizeof prefix, "%s:", name);
    const char *cursor = capture->text;
    while (*cursor) {
        const char *end = strchr(cursor, '\n');
        size_t length = end ? (size_t)(end - cursor) : strlen(cursor);
        if ((length >= 8 && strncmp(cursor, "MEASURE ", 8) == 0) || (length >= strlen(prefix) && strncmp(cursor, prefix, strlen(prefix)) == 0)) {
            printf("%.*s\n", (int)length, cursor);
        }
        if (!end) {
            break;
        }
        cursor = end + 1;
    }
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
    struct stoat_fd_map map[1] = {{.child = 1, .parent = out[1]}};
    char *env[] = {NULL};
    pid_t pid = stoat_spawnv(path, argv, env, "/tmp", map, 1);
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
        int ready = poll(&waiting, 1, 120000);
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

static void test_simple(const char *name)
{
    Capture capture;
    int ran = run(name, NULL, &capture) == 0;
    int ok = ran && capture.status == 0;
    char why[400];
    explain(&capture, why, sizeof why);
    report(name, ok, "%s", why);
    /* Forward measurements even when a check failed: they are evidence about
     * the failure, and the host records them. */
    forward(&capture, name);
}

/* The kernel's own boot self-tests and the reports the tests rely on. These are
 * checked from a separate process reading /sys, not taken from the test
 * programs' own claims. */
static void test_kernel_surfaces(void)
{
    /* The kernel's boot self-tests run concurrently with the startup
     * applications, so the registry can still be filling while this reads it.
     * Wait for the line with a bound instead of assuming a particular order. */
    char tests[1024];
    ssize_t n = -1;
    for (int attempt = 0; attempt < 500; attempt++) {
        int fd = open("/sys/selftest", O_RDONLY);
        n = fd >= 0 ? read(fd, tests, sizeof tests - 1) : -1;
        if (fd >= 0) {
            close(fd);
        }
        if (n > 0) {
            tests[n] = 0;
            if (strstr(tests, "kernel-threads") != NULL) {
                break;
            }
        }
        struct timespec delay = {.tv_sec = 0, .tv_nsec = 10 * 1000 * 1000};
        nanosleep(&delay, NULL);
    }
    int threads = 0;
    if (n > 0) {
        tests[n] = 0;
        threads = strstr(tests, "kernel-threads") != NULL;
    }
    report("kernel-kernel-threads", threads, "kernel-thread self-test result absent from /sys/selftest (n=%ld)", (long)n);

    int fd = open("/sys/kmsg", O_RDONLY);
    char log[16384];
    n = fd >= 0 ? read(fd, log, sizeof log - 1) : -1;
    if (fd >= 0) {
        close(fd);
    }
    int exceptions = 0;
    if (n > 0) {
        log[n] = 0;
        exceptions = strstr(log, "KERNEL EXCEPTION") == NULL && strstr(log, "KERNEL PANIC") == NULL;
    }
    report("kernel-no-fatal", exceptions && n > 0, "fatal line in /sys/kmsg or log unreadable");

    /* The CPU model used for this suite is expected to offer SMEP/SMAP. The
     * kernel must report them as enabled, not merely list CPUID support: the
     * live CR4 value is what prevents Ring 0 from touching user pages without
     * an explicit supervisor-access window. On a CPU without the features the
     * report must say "unsupported"; silently claiming enforcement would fail
     * this check. */
    char cpu[4096];
    int cpu_fd = open("/sys/cpuinfo", O_RDONLY);
    ssize_t cpu_n = cpu_fd >= 0 ? read(cpu_fd, cpu, sizeof cpu - 1) : -1;
    if (cpu_fd >= 0) {
        close(cpu_fd);
    }
    int supervisor = 0;
    if (cpu_n > 0) {
        cpu[cpu_n] = 0;
        int advertises_smep = strstr(cpu, "smep") != NULL;
        int advertises_smap = strstr(cpu, "smap") != NULL;
        int enabled_smep = strstr(cpu, "SMEP=on") != NULL;
        int enabled_smap = strstr(cpu, "SMAP=on") != NULL;
        supervisor = (!advertises_smep || enabled_smep) && (!advertises_smap || enabled_smap)
            && (enabled_smep || strstr(cpu, "SMEP=unsupported") != NULL)
            && (enabled_smap || strstr(cpu, "SMAP=unsupported") != NULL);
    }
    report("kernel-supervisor-protections", supervisor, "/sys/cpuinfo does not show SMEP/SMAP enabled consistently (n=%ld)", (long)cpu_n);

    const char *files[] = {"/sys/sandbox", "/sys/random", "/sys/meminfo", "/sys/files", "/sys/selftest"};
    for (size_t i = 0; i < sizeof files / sizeof files[0]; i++) {
        int file = open(files[i], O_RDONLY);
        char text[1024];
        ssize_t got = file >= 0 ? read(file, text, sizeof text - 1) : -1;
        if (file >= 0) {
            close(file);
        }
        int ok = got > 0;
        if (ok) {
            text[got] = 0;
            if (strcmp(files[i], "/sys/sandbox") == 0) {
                ok = strstr(text, "PID CLASS ROOT") != NULL;
            } else if (strcmp(files[i], "/sys/random") == 0) {
                ok = strstr(text, "Strength:") != NULL && strstr(text, "Ready: yes") != NULL;
            }
        }
        report(files[i] + 1, ok, "unreadable or missing expected fields");
    }
}

int main(void)
{
    setvbuf(stdout, NULL, _IONBF, 0);
    printf("ff: suite start\n");
    test_kernel_surfaces();
    test_simple("ff-jit");
    test_simple("ff-ipc");
    test_simple("ff-sandbox");
    test_simple("ff-stress");
    test_simple("ff-mitigations");
    printf("ff: SUMMARY pass=%d fail=%d\n", passed, failed);
    printf("ff: DONE\n");
    fflush(stdout);
    return failed == 0 ? 0 : 1;
}
