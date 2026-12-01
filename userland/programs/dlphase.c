/*
 * Phase 25 acceptance: executable PIE loading, PT_INTERP dynamic execution,
 * real shebang interpretation, descriptor inheritance across exec, failed-exec
 * rollback, and child-exit collection.
 *
 * Every child is a separate executable started with fork + execve, so each
 * check enters the kernel's loader exactly as a real launcher would.
 */
// stoat-stack: 128
#include <errno.h>
#include <fcntl.h>
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/wait.h>
#include <unistd.h>

static int failures;

static void check(int ok, const char *name, const char *detail)
{
    if (ok) {
        printf("dlphase: ok %s\n", name);
        return;
    }
    printf("dlphase: FAIL %s%s%s\n", name, detail && *detail ? ": " : "", detail ? detail : "");
    fflush(stdout);
    failures++;
}

typedef struct {
    char text[8192];
    size_t length;
    int status;
} Result;

/* Runs `path` with stdout (and optionally stderr) on a pipe. The child keeps
 * every descriptor this process has, except close-on-exec ones, exactly as
 * execve specifies. */
static void run(const char *path, char *const argv[], char *const envp[], int capture_stderr, Result *result)
{
    memset(result, 0, sizeof *result);
    result->status = -1;
    int pipe_fds[2];
    if (pipe(pipe_fds) != 0) {
        return;
    }
    pid_t child = fork();
    if (child == 0) {
        close(pipe_fds[0]);
        dup2(pipe_fds[1], 1);
        if (capture_stderr) {
            dup2(pipe_fds[1], 2);
        }
        if (pipe_fds[1] > 2) {
            close(pipe_fds[1]);
        }
        execve(path, argv, envp);
        dprintf(2, "exec-failed: errno=%d %s\n", errno, strerror(errno));
        _exit(126);
    }
    close(pipe_fds[1]);
    if (child < 0) {
        close(pipe_fds[0]);
        return;
    }
    ssize_t count;
    while ((count = read(pipe_fds[0], result->text + result->length, sizeof result->text - 1 - result->length)) > 0) {
        result->length += (size_t)count;
    }
    result->text[result->length] = 0;
    close(pipe_fds[0]);
    int status = 0;
    if (waitpid(child, &status, 0) == child) {
        result->status = WIFSIGNALED(status) ? 128 + WTERMSIG(status) : WEXITSTATUS(status);
    }
}

static int contains(const Result *result, const char *text)
{
    return strstr(result->text, text) != NULL;
}

static char *const environment[] = {(char *)"PATH=/bin:/usr/bin", NULL};

/* ------------------------------------------------------------- PIE loading */

static void test_pie(void)
{
    char *argv[] = {(char *)"/bin/c-piehello.elf", (char *)"pie", NULL};
    Result first, second, third;
    run("/bin/c-piehello.elf", argv, environment, 0, &first);
    run("/bin/c-piehello.elf", argv, environment, 0, &second);
    run("/bin/c-piehello.elf", argv, environment, 0, &third);
    char detail[256];
    snprintf(detail, sizeof detail, "status=%d output=[%s]", first.status, first.text);
    check(first.status == 7 && contains(&first, "alpha,beta") && contains(&first, "counter=13"), "pie-execution", detail);
    /* Three loads, so a single collision of the random bias cannot fail the gate. */
    snprintf(detail, sizeof detail, "statuses=%d/%d/%d first=[%s] second=[%s] third=[%s]", first.status, second.status, third.status, first.text,
             second.text, third.text);
    check(second.status == 7 && third.status == 7 && (strcmp(first.text, second.text) != 0 || strcmp(first.text, third.text) != 0),
          "pie-randomized-bias", detail);
}

/* A static PIE without libc: __stoat_start normally relocates the image again
 * using the RELA addends, which would hide a kernel that reads the addend from
 * the destination word. This image has no startup code, so the kernel's own
 * relocation is the only one. */
static void test_kernel_pie_relocations(void)
{
    char *argv[] = {(char *)"/bin/c-piereloc.elf", NULL};
    Result result;
    run("/bin/c-piereloc.elf", argv, environment, 0, &result);
    char detail[256];
    snprintf(detail, sizeof detail, "status=%d output=[%s]", result.status, result.text);
    check(result.status == 0, "kernel-pie-relocations", detail);
}

/* ---------------------------------------------------- PT_INTERP execution */

static void test_dynamic(void)
{
    int kept = open("/tmp/dlphase-fd", O_RDONLY | O_CREAT, 0644);
    if (kept >= 0 && kept != 3) {
        dup2(kept, 3);
        close(kept);
    }
    if (kept >= 0) {
        fcntl(3, F_SETFD, 0);
    }
    int closing = open("/tmp/dlphase-fd", O_RDONLY | O_CREAT, 0644);
    if (closing >= 0 && closing != 4) {
        dup2(closing, 4);
        close(closing);
    }
    if (closing >= 0) {
        fcntl(4, F_SETFD, FD_CLOEXEC);
    }
    char *argv[] = {(char *)"/bin/c-dynmain.elf", (char *)"--fd", NULL};
    Result result;
    run("/bin/c-dynmain.elf", argv, environment, 1, &result);
    char detail[512];
    snprintf(detail, sizeof detail, "status=%d output=[%s]", result.status, result.text);
    check(result.status == 42 && contains(&result, "libnative-7") && contains(&result, "add=42") && contains(&result, "ctor=1"),
          "pt-interp-execution", detail);
    check(contains(&result, "native: ctor ran"), "shared-object-constructor", detail);
    check(contains(&result, "native: fini ran bss=B"), "shared-object-destructor", detail);
    check(kept >= 0 && closing >= 0 && contains(&result, "fd3=0") && contains(&result, "fd4=-1") &&
              contains(&result, "fd4_errno=9"),
          "descriptor-inheritance", detail);
    if (kept >= 0) {
        close(3);
    }
    if (closing >= 0) {
        close(4);
    }

    Result missing;
    char *missing_argv[] = {(char *)"/bin/c-dynmissing.elf", NULL};
    run("/bin/c-dynmissing.elf", missing_argv, environment, 1, &missing);
    snprintf(detail, sizeof detail, "status=%d output=[%s]", missing.status, missing.text);
    check(missing.status == 127 && contains(&missing, "libmissing"), "missing-shared-library", detail);
}

/* --------------------------------------------------------- shebang scripts */

static void test_scripts(void)
{
    char *hello[] = {(char *)"/home/stoat/phase25/hello.tsh", (char *)"ignored", NULL};
    Result result;
    run("/home/stoat/phase25/hello.tsh", hello, environment, 0, &result);
    char detail[512];
    snprintf(detail, sizeof detail, "status=%d output=[%s]", result.status, result.text);
    check(result.status == 3 && contains(&result, "hello from script"), "shebang-execution", detail);

    char *trace[] = {(char *)"/home/stoat/phase25/trace.tsh", NULL};
    run("/home/stoat/phase25/trace.tsh", trace, environment, 1, &result);
    snprintf(detail, sizeof detail, "status=%d output=[%s]", result.status, result.text);
    check(result.status == 5 && contains(&result, "traced") && contains(&result, "+ exit 5"), "shebang-interpreter-argument", detail);

    char *missing[] = {(char *)"/home/stoat/phase25/missing.tsh", NULL};
    run("/home/stoat/phase25/missing.tsh", missing, environment, 1, &result);
    snprintf(detail, sizeof detail, "status=%d output=[%s]", result.status, result.text);
    check(result.status == 126 && contains(&result, "errno=2"), "missing-interpreter", detail);

    char *looping[] = {(char *)"/home/stoat/phase25/loop.tsh", NULL};
    run("/home/stoat/phase25/loop.tsh", looping, environment, 1, &result);
    snprintf(detail, sizeof detail, "status=%d output=[%s]", result.status, result.text);
    check(result.status == 126 && contains(&result, "errno=40"), "interpreter-loop-refused", detail);

    char *bad[] = {(char *)"/home/stoat/phase25/bad.tsh", NULL};
    run("/home/stoat/phase25/bad.tsh", bad, environment, 1, &result);
    snprintf(detail, sizeof detail, "status=%d output=[%s]", result.status, result.text);
    check(result.status == 126 && contains(&result, "errno=8"), "malformed-shebang", detail);

    char *plain[] = {(char *)"/home/stoat/phase25/plain.txt", NULL};
    run("/home/stoat/phase25/plain.txt", plain, environment, 1, &result);
    snprintf(detail, sizeof detail, "status=%d output=[%s]", result.status, result.text);
    check(result.status == 126 && contains(&result, "errno=8"), "non-executable-text", detail);
}

/* -------------------------------------------------- failed exec is atomic */

static void test_rollback(char *const original_argv[])
{
    int fd = open("/tmp/dlphase-fd", O_RDONLY | O_CREAT, 0644);
    errno = 0;
    char *arguments[] = {(char *)"/home/stoat/phase25/plain.txt", NULL};
    int rc = execve(arguments[0], arguments, environment);
    int failure = errno;
    char detail[160];
    snprintf(detail, sizeof detail, "rc=%d errno=%d pid=%d argv0=%s", rc, failure, (int)getpid(), original_argv[0]);
    check(rc == -1 && failure == ENOEXEC && fd >= 0 && strcmp(original_argv[0], "/bin/c-dlphase.elf") == 0, "failed-exec-rollback",
          detail);
    if (fd >= 0) {
        check(fcntl(fd, F_GETFD) >= 0, "failed-exec-descriptors-intact", detail);
        close(fd);
    }
}

/* ---------------------------------------------- child lifecycle and reaping */

static void test_child_lifecycle(void)
{
    pid_t crash = fork();
    if (crash == 0) {
        *(volatile int *)0 = 1;
        _exit(0);
    }
    int status = 0;
    char detail[160];
    int crashed = crash > 0 && waitpid(crash, &status, 0) == crash && WIFSIGNALED(status) && WTERMSIG(status) == SIGSEGV;
    snprintf(detail, sizeof detail, "pid=%d status=%d", (int)crash, status);
    check(crashed, "child-crash-reaped", detail);

    pid_t killed = fork();
    if (killed == 0) {
        for (;;) {
            usleep(10000);
        }
    }
    if (killed > 0) {
        kill(killed, SIGKILL);
    }
    status = 0;
    int signalled = killed > 0 && waitpid(killed, &status, 0) == killed && WIFSIGNALED(status) && WTERMSIG(status) == SIGKILL;
    snprintf(detail, sizeof detail, "pid=%d status=%d", (int)killed, status);
    check(signalled, "child-signal-reaped", detail);

    pid_t quick = fork();
    if (quick == 0) {
        _exit(5);
    }
    status = -1;
    pid_t collected = 0;
    for (int attempt = 0; attempt < 500 && collected == 0; attempt++) {
        collected = waitpid(quick, &status, WNOHANG);
        if (collected == 0) {
            usleep(1000);
        }
    }
    snprintf(detail, sizeof detail, "pid=%d collected=%d status=%d", (int)quick, (int)collected, status);
    check(quick > 0 && collected == quick && WIFEXITED(status) && WEXITSTATUS(status) == 5, "wnohang-before-exit", detail);
    errno = 0;
    int again = waitpid(quick, &status, 0);
    snprintf(detail, sizeof detail, "again=%d errno=%d", again, errno);
    check(again == -1 && errno == ECHILD, "double-reap-refused", detail);

    /* The parent survived a crash and can still start and reap a normal child. */
    char *after[] = {(char *)"/bin/c-exitcode.elf", (char *)"9", NULL};
    Result result;
    run("/bin/c-exitcode.elf", after, environment, 0, &result);
    snprintf(detail, sizeof detail, "status=%d", result.status);
    check(result.status == 9, "parent-healthy-after-crash", detail);
}

/* ------------------------------------------------------ repeated execution */

static void test_repeated_dynamic_execution(void)
{
    char *argv[] = {(char *)"/bin/c-dynmain.elf", NULL};
    int ok = 1;
    for (int round = 0; round < 6 && ok; round++) {
        Result result;
        run("/bin/c-dynmain.elf", argv, environment, 1, &result);
        ok = result.status == 42 && contains(&result, "libnative-7");
    }
    check(ok, "repeated-dynamic-exec", ok ? "" : "a later round did not exit 42");
}

int main(int argc, char **argv)
{
    (void)argc;
    test_pie();
    test_kernel_pie_relocations();
    test_dynamic();
    test_scripts();
    test_child_lifecycle();
    test_repeated_dynamic_execution();
    test_rollback(argv);
    if (failures != 0) {
        printf("dlphase: FAIL %d check(s) failed\n", failures);
        return 1;
    }
    printf("dlphase: PASS\n");
    return 0;
}
