/*
 * The guest-side test orchestrator.
 *
 * Started by the kernel at boot (/etc/startup-apps), it runs the other C
 * programs as separate processes with spawn, captures their output through
 * pipes, checks exit statuses, crashes, isolation, descriptor cleanup and
 * persistence, and reports every result on the console as
 *
 *     ctest: PASS <name>      or      ctest: FAIL <name>: <reason>
 *
 * followed by `ctest: SUMMARY pass=N fail=M`. The host harness (`cargo xtask
 * ctest`) reads that log from the serial port.
 *
 * Phase: if /home/stoat/ctest/persist.dat exists the machine has been
 * restarted since the previous run wrote it, and only the persistence check runs.
 */
// stoat-stack: 128
#include <errno.h>
#include <fcntl.h>
#include <signal.h>
#include <stdarg.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <sys/wait.h>
#include <stoat/stoat.h>
#include <unistd.h>

#define PERSIST_FILE "/home/stoat/ctest/persist.dat"

static int passed, failed;

static void report(const char *name, int ok, const char *format, ...)
{
    if (ok) {
        printf("ctest: PASS %s\n", name);
        passed++;
        return;
    }
    char reason[400];
    va_list arguments;
    va_start(arguments, format);
    vsnprintf(reason, sizeof reason, format, arguments);
    va_end(arguments);
    printf("ctest: FAIL %s: %s\n", name, reason);
    failed++;
}

typedef struct {
    char text[20000];
    size_t length;
    int status;
    int spawn_errno;
    pid_t pid;
} Capture;

static const char *program_path(const char *name)
{
    static char path[64];
    snprintf(path, sizeof path, "/bin/c-%s.elf", name);
    return path;
}

/* Reads everything the pipe delivers until its writers are all gone. */
static void drain(int fd, Capture *capture)
{
    char chunk[1024];
    ssize_t n;
    while ((n = read(fd, chunk, sizeof chunk)) > 0) {
        size_t room = sizeof capture->text - 1 - capture->length;
        size_t keep = (size_t)n < room ? (size_t)n : room;
        memcpy(capture->text + capture->length, chunk, keep);
        capture->length += keep;
    }
    capture->text[capture->length] = 0;
}

/*
 * Runs one program to completion. Standard output is captured; standard input
 * is `stdin_fd` when it is not negative. Returns 0 when the program ran and its
 * status is in the capture, or -1 when it could not be started.
 */
static int run(const char *name, char *const arguments[], char *const environment[], const char *cwd, int stdin_fd, Capture *capture)
{
    memset(capture, 0, sizeof *capture);
    capture->status = -1;
    char *argv[16];
    int argc = 0;
    argv[argc++] = (char *)program_path(name);
    for (int i = 0; arguments && arguments[i] && argc < 15; i++) {
        argv[argc++] = arguments[i];
    }
    argv[argc] = NULL;
    int out[2];
    if (pipe(out) != 0) {
        capture->spawn_errno = errno;
        return -1;
    }
    struct stoat_fd_map map[2] = {{.child = 1, .parent = out[1]}, {.child = 0, .parent = stdin_fd}};
    char *const no_environment[] = {NULL};
    pid_t pid = stoat_spawnv(program_path(name), argv, environment ? environment : no_environment, cwd, map,
                             stdin_fd >= 0 ? 2 : 1);
    int saved = errno;
    close(out[1]);
    if (pid < 0) {
        close(out[0]);
        capture->spawn_errno = saved;
        return -1;
    }
    capture->pid = pid;
    drain(out[0], capture);
    close(out[0]);
    int status = 0;
    if (waitpid(pid, &status, 0) != pid) {
        capture->spawn_errno = errno;
        return -1;
    }
    capture->status = WIFSIGNALED(status) ? 128 + WTERMSIG(status) : WEXITSTATUS(status);
    return 0;
}

static int contains(const Capture *capture, const char *text)
{
    return strstr(capture->text, text) != NULL;
}

/* A one-line summary of a program that did not behave. */
static void explain(const Capture *capture, char *buffer, size_t size)
{
    char first[160];
    size_t n = strcspn(capture->text, "\n");
    snprintf(first, sizeof first, "%.*s", (int)(n < 150 ? n : 150), capture->text);
    snprintf(buffer, size, "status=%d spawn_errno=%d output=[%s]", capture->status, capture->spawn_errno, first);
}

/* ---------------------------------------------------------------- tests */

static void test_hello_on_the_console(void)
{
    /* No capture: the program writes to this process's console descriptor, so
     * its text reaches the serial log directly. */
    char *argv[] = {(char *)program_path("hello"), "console", NULL};
    char *environment[] = {NULL};
    pid_t pid = stoat_spawnv(program_path("hello"), argv, environment, NULL, NULL, 0);
    int status = -1;
    int ok = pid > 0 && waitpid(pid, &status, 0) == pid && WEXITSTATUS(status) == 0;
    report("hello-console", ok, "pid=%d status=%d errno=%d", (int)pid, status, errno);
}

static void test_hello_captured(void)
{
    Capture c;
    int ran = run("hello", NULL, NULL, NULL, -1, &c) == 0;
    int ok = ran && c.status == 0 && strcmp(c.text, "Hello from C on StoatOS! argc=1 argv0=/bin/c-hello.elf\n") == 0;
    char why[300];
    explain(&c, why, sizeof why);
    report("hello-output", ok, "%s", why);
}

static void test_arguments_environment_cwd(void)
{
    Capture c;
    char *arguments[] = {"one", "two words", "", "last", NULL};
    char *environment[] = {"STOAT_TEST=hello env", "OTHER=1", NULL};
    int ran = run("args", arguments, environment, "/tmp", -1, &c) == 0;
    int ok = ran && c.status == 0 && contains(&c, "argc=5\n") && contains(&c, "argv[0]=[/bin/c-args.elf]\n") &&
             contains(&c, "argv[1]=[one]\n") && contains(&c, "argv[2]=[two words]\n") && contains(&c, "argv[3]=[]\n") &&
             contains(&c, "argv[4]=[last]\n") && contains(&c, "argv[argc]=NULL\n") && contains(&c, "STOAT_TEST=[hello env]\n") &&
             contains(&c, "environ=2\n") && contains(&c, "cwd=[/tmp]\n") && contains(&c, "abi=1.21 features=0x7fffffff\n");
    char why[300];
    explain(&c, why, sizeof why);
    report("arguments-environment-cwd", ok, "%s", why);

    /* The working directory is inherited when none is given. */
    int ran2 = run("args", NULL, NULL, NULL, -1, &c) == 0;
    report("cwd-inherited", ran2 && contains(&c, "cwd=[/home/stoat]\n") && contains(&c, "STOAT_TEST=[(unset)]\n") && contains(&c, "environ=0\n"),
           "output=[%s]", c.text);
}

static void test_exit_statuses(void)
{
    int codes[] = {0, 1, 42, 255, 256, 300};
    int expected[] = {0, 1, 42, 255, 0, 44};
    for (int i = 0; i < 6; i++) {
        char number[16];
        snprintf(number, sizeof number, "%d", codes[i]);
        char *arguments[] = {number, NULL};
        Capture c;
        run("exitcode", arguments, NULL, NULL, -1, &c);
        if (c.status != expected[i]) {
            report("exit-status", 0, "exit(%d) reported %d, wanted %d", codes[i], c.status, expected[i]);
            return;
        }
    }
    report("exit-status", 1, "");
}

/* How a multi-threaded process ends: the main thread leaving first, exit() from
 * a worker while others sleep, and a fault in a worker. */
static void test_pthread_process_endings(void)
{
    Capture c;
    char why[300];
    char *main_exit[] = {"main-exit", NULL};
    int ran = run("pthread_exit", main_exit, NULL, NULL, -1, &c) == 0;
    explain(&c, why, sizeof why);
    report("pthread-exit-main", ran && c.status == 0 && contains(&c, "main exiting first\n") && contains(&c, "worker-a done\n") &&
                                    contains(&c, "worker-b done\n") && contains(&c, "atexit ran\n") && contains(&c, "no newline at the end"),
           "%s", why);

    char *exit_from_thread[] = {"exit-from-thread", NULL};
    ran = run("pthread_exit", exit_from_thread, NULL, NULL, -1, &c) == 0;
    explain(&c, why, sizeof why);
    report("pthread-exit-status", ran && c.status == 7 && contains(&c, "worker exiting\n") && !contains(&c, "unreachable"), "%s", why);

    char *crash[] = {"crash-in-thread", NULL};
    ran = run("pthread_exit", crash, NULL, NULL, -1, &c) == 0;
    explain(&c, why, sizeof why);
    report("pthread-crash-contained", ran && c.status == 139 && contains(&c, "worker about to crash\n") && !contains(&c, "unreachable"), "%s", why);
}

static void test_crashes_are_contained(void)
{
    static const struct {
        const char *mode;
        int status;
    } cases[] = {{"null", 139}, {"kernel", 139}, {"div", 136}, {"ud", 132}, {"text", 139}, {"stack", 139}, {"abort", 134}, {"privileged", 139}, {"guard", 139}, {"readonly", 139}, {"nx", 139}, {"unmapped", 139}};
    int ok = 1;
    char why[300] = "";
    for (unsigned i = 0; i < sizeof cases / sizeof cases[0]; i++) {
        char *arguments[] = {(char *)cases[i].mode, NULL};
        Capture c;
        run("crash", arguments, NULL, NULL, -1, &c);
        if (c.status != cases[i].status) {
            ok = 0;
            snprintf(why, sizeof why, "crash %s reported %d, wanted %d (spawn errno %d)", cases[i].mode, c.status, cases[i].status, c.spawn_errno);
            break;
        }
    }
    report("crashes-contained", ok, "%s", why);
    Capture alive;
    report("kernel-survives-crashes", run("exitcode", NULL, NULL, NULL, -1, &alive) == 0 && alive.status == 0, "a new process could not run");
}

static void test_isolation(void)
{
    Capture a, b;
    int out_a[2], out_b[2];
    if (pipe(out_a) != 0 || pipe(out_b) != 0) {
        report("process-isolation", 0, "pipe failed: %d", errno);
        return;
    }
    char *env[] = {NULL};
    char *argv_a[] = {(char *)program_path("isolation"), "17", "40", NULL};
    char *argv_b[] = {(char *)program_path("isolation"), "200", "40", NULL};
    struct stoat_fd_map map_a = {.child = 1, .parent = out_a[1]};
    struct stoat_fd_map map_b = {.child = 1, .parent = out_b[1]};
    pid_t pa = stoat_spawnv(program_path("isolation"), argv_a, env, NULL, &map_a, 1);
    pid_t pb = stoat_spawnv(program_path("isolation"), argv_b, env, NULL, &map_b, 1);
    close(out_a[1]);
    close(out_b[1]);
    if (pa < 0 || pb < 0) {
        report("process-isolation", 0, "spawn failed (%d, %d) errno=%d", (int)pa, (int)pb, errno);
        return;
    }
    memset(&a, 0, sizeof a);
    memset(&b, 0, sizeof b);
    drain(out_a[0], &a);
    drain(out_b[0], &b);
    close(out_a[0]);
    close(out_b[0]);
    int sa = -1, sb = -1;
    waitpid(pa, &sa, 0);
    waitpid(pb, &sb, 0);
    const char *heap_a = strstr(a.text, "heap="), *heap_b = strstr(b.text, "heap=");
    int same_address = 0;
    char address_a[32] = "", address_b[32] = "";
    if (heap_a && heap_b) {
        sscanf(heap_a, "heap=%31s", address_a);
        sscanf(heap_b, "heap=%31s", address_b);
        same_address = address_a[0] && strcmp(address_a, address_b) == 0;
    }
    int ok = WEXITSTATUS(sa) == 0 && WEXITSTATUS(sb) == 0 && same_address && contains(&a, "isolation pattern=17 ok") &&
             contains(&b, "isolation pattern=200 ok");
    report("process-isolation", ok, "status %d/%d heap %s vs %s; A=[%s] B=[%s]", WEXITSTATUS(sa), WEXITSTATUS(sb), address_a, address_b, a.text, b.text);
    printf("ctest: isolation: two processes both mapped their heap at %s and each kept its own contents\n", address_a);
}

static void test_wide_io(void)
{
    Capture c;
    int ran = run("wide", NULL, NULL, NULL, -1, &c) == 0;
    int ok = ran && c.status == 0 && contains(&c, "wide PASS\n");
    char why[300];
    explain(&c, why, sizeof why);
    report("wide-io", ok, "%s", why);
}

static void test_program(const char *name, const char *expect)
{
    Capture c;
    int ran = run(name, NULL, NULL, NULL, -1, &c) == 0;
    char why[300];
    explain(&c, why, sizeof why);
    report(name, ran && c.status == 0 && contains(&c, expect), "%s", why);
    /* A program may report what it did in lines worth keeping in the log. */
    for (char *line = strtok(c.text, "\n"); line; line = strtok(NULL, "\n")) {
        if (strncmp(line, "lowmem: ", 8) == 0 || strncmp(line, "threads: ", 9) == 0 || strncmp(line, "pthreads: ", 10) == 0) {
            printf("ctest: MEASURE %s\n", line);
        }
    }
}

/* The C++ test: statics are constructed before main (the program checks the order),
 * the program passes, and the destructor of a static runs at exit (visible only
 * after main returned, so the runner looks for the line it prints). */
static void test_cxx(void)
{
    Capture c;
    int ran = run("cxxrt", NULL, NULL, NULL, -1, &c) == 0;
    char why[300];
    explain(&c, why, sizeof why);
    report("cxxrt", ran && c.status == 0 && contains(&c, "cxxrt PASS"), "%s", why);
    report("cxxrt-static-destructor-at-exit", ran && contains(&c, "cxxrt destructor ran at exit"), "%s", why);
}

static void read_counts(long *descriptions, long *pipes)
{
    *descriptions = *pipes = -1;
    int fd = open("/sys/files", O_RDONLY);
    if (fd < 0) {
        return;
    }
    char text[256];
    ssize_t n = read(fd, text, sizeof text - 1);
    close(fd);
    if (n <= 0) {
        return;
    }
    text[n] = 0;
    const char *d = strstr(text, "descriptions="), *p = strstr(text, "\npipes=");
    if (d) {
        *descriptions = atol(d + 13);
    }
    if (p) {
        *pipes = atol(p + 7);
    }
}

static void test_descriptor_cleanup(void)
{
    long d0, p0, d1, p1;
    read_counts(&d0, &p0);
    Capture c;
    int ran = run("fdleak", NULL, NULL, NULL, -1, &c) == 0;
    int normal = ran && c.status == 0 && contains(&c, "opened=");
    read_counts(&d1, &p1);
    int same_normal = d0 == d1 && p0 == p1;
    char *crash[] = {"crash", NULL};
    int ran_crash = run("fdleak", crash, NULL, NULL, -1, &c) == 0;
    int crashed = ran_crash && c.status == 139 && contains(&c, "opened=");
    read_counts(&d1, &p1);
    int same_crash = d0 == d1 && p0 == p1;

    /* A process that is killed while holding descriptors. */
    int out[2];
    int killed_ok = 0, same_kill = 0;
    if (pipe(out) == 0) {
        char *wait_argv[] = {(char *)program_path("fdleak"), "wait", NULL};
        char *env[] = {NULL};
        struct stoat_fd_map map = {.child = 1, .parent = out[1]};
        pid_t pid = stoat_spawnv(program_path("fdleak"), wait_argv, env, NULL, &map, 1);
        close(out[1]);
        if (pid > 0) {
            char line[64] = {0};
            ssize_t n = read(out[0], line, sizeof line - 1); /* "opened=N": it now holds many descriptors */
            long mid_d, mid_p;
            read_counts(&mid_d, &mid_p);
            int holding = n > 0 && mid_d > d0 + 30 && mid_p >= p0 + 4;
            stoat_syscall(STOAT_SYS_KILL_28, pid, 0, 0, 0);
            int status = 0;
            killed_ok = holding && waitpid(pid, &status, 0) == pid && WIFSIGNALED(status) && WTERMSIG(status) == SIGKILL;
        }
        close(out[0]);
        read_counts(&d1, &p1);
        same_kill = d0 == d1 && p0 == p1;
    }
    report("descriptor-cleanup-exit", normal && same_normal, "descriptions %ld->%ld pipes %ld->%ld status=%d", d0, d1, p0, p1, c.status);
    report("descriptor-cleanup-crash", crashed && same_crash, "crash run status=%d descriptions %ld->%ld", c.status, d0, d1);
    report("descriptor-cleanup-kill", killed_ok && same_kill, "killed=%d descriptions %ld->%ld pipes %ld->%ld", killed_ok, d0, d1, p0, p1);
}

static void test_pipeline_between_processes(void)
{
    /* gen | count: 20000 bytes through a 4096-byte pipe between two processes. */
    int link[2], out[2];
    if (pipe(link) != 0 || pipe(out) != 0) {
        report("pipeline", 0, "pipe failed: %d", errno);
        return;
    }
    char *env[] = {NULL};
    char *gen_argv[] = {(char *)program_path("gen"), "20000", NULL};
    char *count_argv[] = {(char *)program_path("count"), NULL};
    struct stoat_fd_map gen_map = {.child = 1, .parent = link[1]};
    struct stoat_fd_map count_map[2] = {{.child = 0, .parent = link[0]}, {.child = 1, .parent = out[1]}};
    pid_t gen = stoat_spawnv(program_path("gen"), gen_argv, env, NULL, &gen_map, 1);
    pid_t count = stoat_spawnv(program_path("count"), count_argv, env, NULL, count_map, 2);
    close(link[0]);
    close(link[1]);
    close(out[1]);
    Capture c;
    memset(&c, 0, sizeof c);
    drain(out[0], &c);
    close(out[0]);
    int sg = -1, sc = -1;
    int waited = gen > 0 && count > 0 && waitpid(gen, &sg, 0) == gen && waitpid(count, &sc, 0) == count;
    report("pipeline", waited && WEXITSTATUS(sg) == 0 && WEXITSTATUS(sc) == 0 && strcmp(c.text, "bytes=20000 lines=0 pattern=ok\n") == 0,
           "gen=%d count=%d output=[%s]", WEXITSTATUS(sg), WEXITSTATUS(sc), c.text);
}

static void test_stdin_redirection(void)
{
    /* Text through a pipe into a child's standard input. */
    int in[2];
    if (pipe(in) != 0) {
        report("stdin-pipe", 0, "pipe failed");
        return;
    }
    const char text[] = "mixed Case text, 123\nsecond line\n";
    write(in[1], text, sizeof text - 1);
    close(in[1]);
    Capture c;
    int ran = run("upper", NULL, NULL, NULL, in[0], &c) == 0;
    close(in[0]);
    report("stdin-pipe", ran && c.status == 0 && strcmp(c.text, "MIXED CASE TEXT, 123\nSECOND LINE\n") == 0, "output=[%s]", c.text);

    /* A 50000-byte file as standard input and its upper-case copy back through
     * a pipe that holds only 4096 bytes: the child blocks writing, this process
     * blocks reading, and every byte is compared as it arrives. */
    enum { LENGTH = 50000 };
    static char original[LENGTH];
    for (int i = 0; i < LENGTH; i++) {
        original[i] = (char)('a' + (i * 7) % 26);
    }
    int file = open("/tmp/ctest-input.txt", O_WRONLY | O_CREAT | O_TRUNC);
    int written = file >= 0 && write(file, original, LENGTH) == LENGTH;
    if (file >= 0) {
        close(file);
    }
    int input = open("/tmp/ctest-input.txt", O_RDONLY);
    int out[2];
    char *env[] = {NULL};
    char *argv[] = {(char *)program_path("upper"), NULL};
    long matched = 0;
    int mismatch = 0, status = -1;
    if (written && input >= 0 && pipe(out) == 0) {
        struct stoat_fd_map map[2] = {{.child = 0, .parent = input}, {.child = 1, .parent = out[1]}};
        pid_t pid = stoat_spawnv(program_path("upper"), argv, env, NULL, map, 2);
        close(out[1]);
        char chunk[700];
        ssize_t n;
        while (pid > 0 && (n = read(out[0], chunk, sizeof chunk)) > 0) {
            for (ssize_t i = 0; i < n; i++, matched++) {
                if (matched >= LENGTH || chunk[i] != original[matched] - ('a' - 'A')) {
                    mismatch = 1;
                }
            }
        }
        close(out[0]);
        if (pid > 0) {
            waitpid(pid, &status, 0);
        }
    }
    if (input >= 0) {
        close(input);
    }
    unlink("/tmp/ctest-input.txt");
    report("stdin-file-large", written && matched == LENGTH && !mismatch && WEXITSTATUS(status) == 0, "written=%d matched=%ld mismatch=%d status=%d", written, matched, mismatch,
           WEXITSTATUS(status));
}

static void test_stdout_redirected_to_a_file(void)
{
    int file = open("/tmp/ctest-gen.out", O_WRONLY | O_CREAT | O_TRUNC);
    char *env[] = {NULL};
    char *argv[] = {(char *)program_path("gen"), "123456", NULL};
    struct stoat_fd_map map = {.child = 1, .parent = file};
    pid_t pid = file >= 0 ? stoat_spawnv(program_path("gen"), argv, env, NULL, &map, 1) : -1;
    if (file >= 0) {
        close(file); /* the child holds its own reference */
    }
    int status = -1;
    int waited = pid > 0 && waitpid(pid, &status, 0) == pid;
    struct stat st;
    int sized = stat("/tmp/ctest-gen.out", &st) == 0 && st.st_size == 123456;
    int content_ok = 0;
    if (sized) {
        FILE *f = fopen("/tmp/ctest-gen.out", "rb");
        content_ok = f != NULL;
        for (long i = 0; f && i < 123456; i++) {
            if (fgetc(f) != 'a' + (int)(i % 26)) {
                content_ok = 0;
                break;
            }
        }
        if (f) {
            fclose(f);
        }
    }
    unlink("/tmp/ctest-gen.out");
    report("stdout-to-file", waited && WEXITSTATUS(status) == 0 && sized && content_ok, "status=%d sized=%d content=%d", WEXITSTATUS(status), sized, content_ok);
}

static void test_console_input(void)
{
    int out[2];
    if (pipe(out) != 0) {
        report("console-stdin", 0, "pipe failed");
        return;
    }
    char *argv[] = {(char *)program_path("readline"), NULL};
    char *env[] = {NULL};
    struct stoat_fd_map map = {.child = 1, .parent = out[1]};
    pid_t pid = stoat_spawnv(program_path("readline"), argv, env, NULL, &map, 1);
    close(out[1]);
    if (pid < 0) {
        close(out[0]);
        report("console-stdin", 0, "spawn failed: %d", errno);
        return;
    }
    usleep(60000); /* let the child block in its read first */
    const char line[] = "hello console\n";
    long sent = stoat_syscall(STOAT_SYS_SEND_INPUT_29, pid, (long)line, sizeof line - 1, 0);
    Capture c;
    memset(&c, 0, sizeof c);
    drain(out[0], &c);
    close(out[0]);
    int status = -1;
    int waited = waitpid(pid, &status, 0) == pid;
    report("console-stdin", sent == (long)sizeof line - 1 && waited && WEXITSTATUS(status) == 0 && strcmp(c.text, "got:[hello console]\n") == 0,
           "sent=%ld status=%d output=[%s]", sent, WEXITSTATUS(status), c.text);
}

static void test_spawn_failures(void)
{
    char *argv[] = {"x", NULL};
    char *env[] = {NULL};
    int ok = 1;
    char why[200] = "";
    struct {
        const char *path;
        int error;
    } cases[] = {{"/bin/missing-program.elf", ENOENT}, {"/bin", EISDIR}, {"/etc/motd", ENOEXEC}, {"/home/stoat/no-such-dir/x", ENOENT}};
    for (unsigned i = 0; i < sizeof cases / sizeof cases[0]; i++) {
        errno = 0;
        if (stoat_spawnv(cases[i].path, argv, env, NULL, NULL, 0) != -1 || errno != cases[i].error) {
            ok = 0;
            snprintf(why, sizeof why, "%s: errno %d, wanted %d", cases[i].path, errno, cases[i].error);
            break;
        }
    }
    errno = 0;
    if (ok && (stoat_spawnv(program_path("hello"), argv, env, "/no/such/dir", NULL, 0) != -1 || errno != ENOENT)) {
        ok = 0;
        snprintf(why, sizeof why, "bad cwd: errno %d", errno);
    }
    static char *many[300];
    for (int i = 0; i < 299; i++) {
        many[i] = "arg";
    }
    errno = 0;
    if (ok && (stoat_spawnv(program_path("hello"), many, env, NULL, NULL, 0) != -1 || errno != E2BIG)) {
        ok = 0;
        snprintf(why, sizeof why, "299 arguments: errno %d, wanted E2BIG", errno);
    }
    report("spawn-failures", ok, "%s", why);
}

/* Spawns programs built from damaged copies of a real executable. */
static void test_malformed_executables(void)
{
    FILE *f = fopen(program_path("hello"), "rb");
    static unsigned char image[40000];
    size_t size = f ? fread(image, 1, sizeof image, f) : 0;
    if (f) {
        fclose(f);
    }
    if (size < 4096) {
        report("malformed-executables", 0, "cannot read the template (%zu bytes)", size);
        return;
    }
    char *argv[] = {"damaged", NULL};
    char *env[] = {NULL};
    int tested = 0, rejected = 0, survived_with_crash = 0;
    static unsigned char copy[40000];
    /* Truncations and single-byte corruptions of the ELF and program headers. */
    size_t cuts[] = {0, 1, 4, 16, 63, 64, 100, 119, 120, 200, 4095, 4096, 5000};
    for (unsigned i = 0; i < sizeof cuts / sizeof cuts[0] && cuts[i] <= size; i++) {
        FILE *out = fopen("/tmp/damaged.elf", "wb");
        if (!out) {
            report("malformed-executables", 0, "cannot write /tmp/damaged.elf");
            return;
        }
        fwrite(image, 1, cuts[i], out);
        fclose(out);
        errno = 0;
        pid_t pid = stoat_spawnv("/tmp/damaged.elf", argv, env, NULL, NULL, 0);
        tested++;
        if (pid < 0) {
            rejected++;
        } else {
            int status = 0;
            waitpid(pid, &status, 0);
            survived_with_crash++;
        }
    }
    size_t positions[] = {0, 1, 4, 5, 16, 18, 20, 24, 32, 52, 54, 56, 64, 68, 72, 80, 88, 96, 104, 112, 120, 124, 128, 136, 144, 152};
    unsigned char values[] = {0x00, 0xff, 0x7f, 0x01};
    for (unsigned i = 0; i < sizeof positions / sizeof positions[0]; i++) {
        for (unsigned v = 0; v < sizeof values; v++) {
            memcpy(copy, image, size);
            copy[positions[i]] = values[v];
            FILE *out = fopen("/tmp/damaged.elf", "wb");
            if (!out) {
                report("malformed-executables", 0, "cannot write /tmp/damaged.elf");
                return;
            }
            fwrite(copy, 1, size, out);
            fclose(out);
            pid_t pid = stoat_spawnv("/tmp/damaged.elf", argv, env, NULL, NULL, 0);
            tested++;
            if (pid < 0) {
                rejected++;
            } else {
                int status = 0;
                waitpid(pid, &status, 0);
                survived_with_crash++;
            }
        }
    }
    unlink("/tmp/damaged.elf");
    Capture alive;
    int still_works = run("exitcode", NULL, NULL, NULL, -1, &alive) == 0 && alive.status == 0;
    report("malformed-executables", tested > 100 && rejected > 20 && still_works, "tested=%d rejected=%d ran=%d alive=%d", tested, rejected, survived_with_crash, still_works);
    printf("ctest: malformed: %d damaged executables: %d refused at spawn, %d started and ended on their own; the kernel kept running\n", tested, rejected, survived_with_crash);
}

static long process_frames(pid_t pid)
{
    char text[4096];
    long n = stoat_syscall(STOAT_SYS_PROCESS_INFO_27, (long)text, sizeof text - 1, 0, 0);
    if (n <= 0) {
        return -1;
    }
    text[n] = 0;
    char *line = strtok(text, "\n");
    while ((line = strtok(NULL, "\n"))) {
        long id = 0, parent = 0, frames = -1;
        char state[48];
        long switches = 0, preemptions = 0;
        if (sscanf(line, "%ld %ld %47s %ld %ld %ld", &id, &parent, state, &switches, &preemptions, &frames) == 6 && id == pid) {
            return frames;
        }
    }
    return -1;
}

static void test_process_memory(void)
{
    /* What a small C process costs while it is alive, from the kernel's own
     * per-process frame count (image, stack, TLS, heap and page tables). */
    char *env[] = {NULL};
    char *plain[] = {(char *)program_path("sleeper"), "400", NULL};
    char *with_heap[] = {(char *)program_path("sleeper"), "400", "heap", NULL};
    /* program_path() returns a shared buffer, so the small-stack variant keeps its own copy. */
    char small_path[64];
    snprintf(small_path, sizeof small_path, "%s", "/bin/c-sleeper_small.elf");
    char *small[] = {small_path, "400", NULL};
    pid_t a = stoat_spawnv(program_path("sleeper"), plain, env, NULL, NULL, 0);
    pid_t b = stoat_spawnv(program_path("sleeper"), with_heap, env, NULL, NULL, 0);
    pid_t c = stoat_spawnv(small_path, small, env, NULL, NULL, 0);
    usleep(80000);
    long frames_plain = a > 0 ? process_frames(a) : -1;
    long frames_heap = b > 0 ? process_frames(b) : -1;
    long frames_small = c > 0 ? process_frames(c) : -1;
    int status;
    pid_t children[3] = {a, b, c};
    for (int i = 0; i < 3; i++) {
        if (children[i] > 0) {
            waitpid(children[i], &status, 0);
        }
    }
    report("process-memory", frames_plain > 0 && frames_heap >= frames_plain && frames_small > 0 && frames_small < frames_plain,
           "plain=%ld heap=%ld small-stack=%ld", frames_plain, frames_heap, frames_small);
    printf("ctest: MEASURE minimal C process: %ld frames (%ld KiB); after first malloc: %ld frames (%ld KiB); with a 16 KiB stack: %ld frames (%ld KiB)\n",
           frames_plain, frames_plain * 4, frames_heap, frames_heap * 4, frames_small, frames_small * 4);
}

static void test_benchmarks(void)
{
    Capture c;
    int ran = run("bench", NULL, NULL, NULL, -1, &c) == 0;
    int complete = contains(&c, "console: longest system call during those writes");
    char why[300];
    explain(&c, why, sizeof why);
    report("benchmarks", ran && c.status == 0 && complete, "%s", why);
    for (char *line = strtok(c.text, "\n"); line; line = strtok(NULL, "\n")) {
        if (strncmp(line, "bench: ", 7) == 0) {
            printf("ctest: MEASURE %s\n", line + 7);
        }
    }
}

static void test_many_processes(void)
{
    /* Twenty processes one after another... */
    int fine = 1;
    for (int i = 0; i < 20 && fine; i++) {
        Capture c;
        fine = run("exitcode", NULL, NULL, NULL, -1, &c) == 0 && c.status == 0;
    }
    /* ...then until the process table refuses, which must be an error, not a crash. */
    char *env[] = {NULL};
    char *argv[] = {(char *)program_path("sleeper"), "30000", NULL};
    pid_t pids[129];
    int started = 0;
    errno = 0;
    for (; started < 129; started++) {
        pids[started] = stoat_spawnv(program_path("sleeper"), argv, env, NULL, NULL, 0);
        if (pids[started] < 0) {
            break;
        }
    }
    int refused = started < 129 && errno == ENOMEM;
    for (int i = 0; i < started; i++) {
        stoat_syscall(STOAT_SYS_KILL_28, pids[i], 0, 0, 0);
    }
    int reaped = 1;
    for (int i = 0; i < started; i++) {
        int status;
        if (waitpid(pids[i], &status, 0) != pids[i] || !WIFSIGNALED(status) || WTERMSIG(status) != SIGKILL) {
            reaped = 0;
        }
    }
    usleep(100000); /* the slots are released by the desktop's housekeeping */
    Capture c;
    int recovered = run("exitcode", NULL, NULL, NULL, -1, &c) == 0 && c.status == 0;
    report("many-processes", fine && started >= 64 && refused && reaped && recovered, "sequential=%d started=%d refused=%d reaped=%d recovered=%d", fine, started, refused, reaped, recovered);
}

/* ---- ported software: zlib 1.4's own test programs, built unmodified ---- */

static unsigned long checksum_file(const char *path, long *size)
{
    unsigned long hash = 1469598103934665603UL;
    FILE *f = fopen(path, "rb");
    *size = -1;
    if (!f) {
        return 0;
    }
    long n = 0;
    for (int c; (c = fgetc(f)) != EOF; n++) {
        hash = (hash ^ (unsigned long)c) * 1099511628211UL;
    }
    fclose(f);
    *size = n;
    return hash;
}

static void test_zlib_example(void)
{
    Capture c;
    char *arguments[] = {"/tmp/ctest-zlib.gz", NULL};
    int ran = run("zlib-example", arguments, NULL, "/tmp", -1, &c) == 0;
    int ok = ran && c.status == 0 && contains(&c, "zlib version 1.4") && contains(&c, "uncompress(): hello, hello!") &&
             contains(&c, "gzread(): hello, hello!") && contains(&c, "inflate(): hello, hello!") && contains(&c, "large_inflate(): OK") &&
             contains(&c, "after inflateSync(): hello, hello!") && contains(&c, "inflate with dictionary: hello, hello!");
    unlink("/tmp/ctest-zlib.gz");
    char why[300];
    explain(&c, why, sizeof why);
    report("zlib-example", ok, "%s", why);
    printf("ctest: zlib-example output: %.*s\n", (int)strcspn(c.text, "\n"), c.text);
}

static void make_text_file(const char *path, long length)
{
    FILE *f = fopen(path, "wb");
    static const char *words[] = {"stoat", "kernel", "descriptor", "pipe", "process", "memory", "scheduler", "filesystem"};
    long written = 0;
    for (unsigned i = 0; f && written < length; i++) {
        written += fprintf(f, "%s-%u %s\n", words[(i * 5) % 8], i % 97, words[(i * 3 + 1) % 8]);
    }
    if (f) {
        fclose(f);
    }
}

static void test_minigzip_files(void)
{
    make_text_file("/tmp/ctest-zin.txt", 300000);
    long original_size, restored_size, packed_size;
    unsigned long original = checksum_file("/tmp/ctest-zin.txt", &original_size);
    Capture c;
    char *compress[] = {"-9", "/tmp/ctest-zin.txt", NULL};
    int packed = run("minigzip", compress, NULL, NULL, -1, &c) == 0 && c.status == 0;
    unsigned char header[3] = {0, 0, 0};
    FILE *gz = fopen("/tmp/ctest-zin.txt.gz", "rb");
    int magic = gz && fread(header, 1, 3, gz) == 3 && header[0] == 0x1f && header[1] == 0x8b && header[2] == 8;
    if (gz) {
        fclose(gz);
    }
    checksum_file("/tmp/ctest-zin.txt.gz", &packed_size);
    int original_removed = access("/tmp/ctest-zin.txt", F_OK) != 0;
    char *decompress[] = {"-d", "/tmp/ctest-zin.txt.gz", NULL};
    int unpacked = run("minigzip", decompress, NULL, NULL, -1, &c) == 0 && c.status == 0;
    unsigned long restored = checksum_file("/tmp/ctest-zin.txt", &restored_size);
    unlink("/tmp/ctest-zin.txt");
    unlink("/tmp/ctest-zin.txt.gz");
    report("minigzip-files", packed && magic && packed_size > 100 && packed_size < original_size / 4 && original_removed && unpacked &&
                                 restored_size == original_size && restored == original,
           "packed=%d magic=%d sizes=%ld->%ld removed=%d unpacked=%d restored=%ld hash=%d", packed, magic, original_size, packed_size, original_removed,
           unpacked, restored_size, restored == original);
    printf("ctest: minigzip: %ld bytes -> %ld bytes gzip -> %ld bytes restored, contents identical: %s\n", original_size, packed_size, restored_size,
           restored == original ? "yes" : "no");
}

static void test_minigzip_streams(void)
{
    /* original --stdin--> minigzip --stdout--> file ; file --stdin--> minigzip -d --stdout--> pipe */
    make_text_file("/tmp/ctest-zin2.txt", 200000);
    long original_size;
    unsigned long original = checksum_file("/tmp/ctest-zin2.txt", &original_size);
    int source = open("/tmp/ctest-zin2.txt", O_RDONLY);
    int packed = open("/tmp/ctest-zin2.gz", O_WRONLY | O_CREAT | O_TRUNC);
    char *env[] = {NULL};
    char *pack_argv[] = {(char *)program_path("minigzip"), NULL};
    struct stoat_fd_map pack_map[2] = {{.child = 0, .parent = source}, {.child = 1, .parent = packed}};
    pid_t pack = source >= 0 && packed >= 0 ? stoat_spawnv(program_path("minigzip"), pack_argv, env, NULL, pack_map, 2) : -1;
    if (source >= 0) {
        close(source);
    }
    if (packed >= 0) {
        close(packed);
    }
    int status = -1;
    int pack_ok = pack > 0 && waitpid(pack, &status, 0) == pack && WEXITSTATUS(status) == 0;
    long packed_size;
    checksum_file("/tmp/ctest-zin2.gz", &packed_size);

    int input = open("/tmp/ctest-zin2.gz", O_RDONLY);
    int out[2];
    unsigned long hash = 1469598103934665603UL;
    long received = 0;
    int unpack_status = -1;
    if (pack_ok && input >= 0 && pipe(out) == 0) {
        char *unpack_argv[] = {(char *)program_path("minigzip"), "-d", NULL};
        struct stoat_fd_map map[2] = {{.child = 0, .parent = input}, {.child = 1, .parent = out[1]}};
        pid_t unpack = stoat_spawnv(program_path("minigzip"), unpack_argv, env, NULL, map, 2);
        close(out[1]);
        unsigned char chunk[900];
        ssize_t n;
        while (unpack > 0 && (n = read(out[0], chunk, sizeof chunk)) > 0) {
            for (ssize_t i = 0; i < n; i++) {
                hash = (hash ^ chunk[i]) * 1099511628211UL;
            }
            received += n;
        }
        close(out[0]);
        if (unpack > 0) {
            waitpid(unpack, &unpack_status, 0);
        }
    }
    if (input >= 0) {
        close(input);
    }
    unlink("/tmp/ctest-zin2.txt");
    unlink("/tmp/ctest-zin2.gz");
    report("minigzip-streams", pack_ok && WEXITSTATUS(unpack_status) == 0 && received == original_size && hash == original && packed_size < original_size / 4,
           "pack_ok=%d unpack_status=%d received=%ld of %ld hash_equal=%d packed=%ld", pack_ok, WEXITSTATUS(unpack_status), received, original_size,
           hash == original, packed_size);
}

/* Phase 25: PIE loading, PT_INTERP dynamic execution, shebang scripts and
 * child-lifecycle collection, all exercised by c-dlphase through fork+execve. */
static void test_dynamic_elf(void)
{
    Capture c;
    int ran = run("dlphase", NULL, NULL, NULL, -1, &c) == 0;
    char why[300];
    explain(&c, why, sizeof why);
    int ok = ran && c.status == 0 && contains(&c, "dlphase: PASS") && contains(&c, "dlphase: ok pt-interp-execution") &&
             contains(&c, "dlphase: ok shebang-execution") && contains(&c, "dlphase: ok child-crash-reaped");
    report("dynamic-elf", ok, "%s", why);
    printf("ctest: dynamic-elf: %s", c.text);
    if (c.text[0] && c.text[strlen(c.text) - 1] != '\n') {
        printf("\n");
    }
}

/* Phase 26 child-lifecycle regressions: ECHILD with no children, the legacy
 * SPAWN shebang argv, and automatic reaping when SIGCHLD is ignored. */
static void test_proc_lifecycle(void)
{
    Capture c;
    int ran = run("procphase", NULL, NULL, NULL, -1, &c) == 0;
    char why[300];
    explain(&c, why, sizeof why);
    int ok = ran && c.status == 0 && contains(&c, "procphase: PASS") && contains(&c, "procphase: ok legacy-spawn-shebang") &&
             contains(&c, "procphase: ok sigchld-ignored-autoreap");
    report("proc-lifecycle", ok, "%s", why);
    printf("ctest: proc-lifecycle: %s", c.text);
    if (c.text[0] && c.text[strlen(c.text) - 1] != '\n') {
        printf("\n");
    }
}

static void test_nspr(void)
{
    Capture c;
    int ran = run("nsprtest", NULL, NULL, NULL, -1, &c) == 0;
    /* The fixture-free gate runs the runtime, thread, file and poll checks and
     * skips the network block, so the count moves with the test; zero failures
     * and a completed run are the contract. */
    int ok = ran && c.status == 0 && contains(&c, "nspr: SUMMARY pass=") && contains(&c, " fail=0\n") && contains(&c, "nspr: DONE");
    char why[300];
    explain(&c, why, sizeof why);
    report("nspr", ok, "%s", why);
}

static void test_persistence(void)
{
    int exists = access(PERSIST_FILE, F_OK) == 0;
    char *phase[] = {exists ? "verify" : "write", NULL};
    Capture c;
    int ran = run("persist", phase, NULL, NULL, -1, &c) == 0;
    char why[300];
    explain(&c, why, sizeof why);
    printf("ctest: persistence phase %s\n", phase[0]);
    report(exists ? "persistence-verified-after-restart" : "persistence-written", ran && c.status == 0 && contains(&c, "persist PASS"), "%s", why);
    printf("ctest: %s", c.text);
}

/* A default-fatal signal must end only the process that received it. */
/*
 * exectest forks, and the child replaces its image with c-execchild.elf. Both
 * programs write to the captured pipe, so the child's own report is part of the
 * output this check inspects: the image really changed, the arguments and
 * environment arrived, the inherited descriptor survived, and the close-on-exec
 * descriptor did not.
 */
static void test_exec(void)
{
    Capture c;
    int ran = run("exectest", NULL, NULL, NULL, -1, &c) == 0;
    int ok = ran && c.status == 0 && contains(&c, "execchild: image=execchild") && contains(&c, "execchild: argv[0]=[execchild]") &&
             contains(&c, "execchild: argv[1]=[second]") && contains(&c, "execchild: env=[42]") &&
             contains(&c, "execchild: inherited=[hello] n=5") && contains(&c, "execchild: cloexec=closed") &&
             contains(&c, "execchild: counter=1") && contains(&c, "exectest: child pid=") && contains(&c, "status=7") &&
             contains(&c, "exectest: failed exec reported ENOENT") && contains(&c, "exectest: non-executable image reported ENOEXEC") &&
             /* Descriptor kinds surviving exec, and FD_CLOEXEC acted on only at
              * a successful commit. */
             contains(&c, "exectest: pipe, eventfd, timerfd and socket inherited") &&
             contains(&c, "exectest: pipe -> fork -> exec -> parent output ok") && contains(&c, "execprobe: fd3=[hello] ok") &&
             contains(&c, "execprobe: fd6=eventfd") && contains(&c, "execprobe: fd7=timerfd") &&
             contains(&c, "execprobe: fd8=[sock] ok") && contains(&c, "execprobe: cloexec=closed") &&
             contains(&c, "execprobe: pid-preserved=yes") && contains(&c, "exectest: empty argv accepted (argc=0)") &&
             contains(&c, "execprobe: empty-argv=ok") && contains(&c, "exectest: execl, execle, execvp PATH search and execvpe ok") &&
             contains(&c, "exectest: malformed images rejected=12") && contains(&c, "exectest: raw requests refused") &&
             contains(&c, "exectest: 4 concurrent children reaped by PID");
    char why[300];
    explain(&c, why, sizeof why);
    if (!ok) {
        /* The whole capture, so a missing line is visible in the log. */
        fprintf(stderr, "ctest: execve capture: %s\n", c.text);
    }
    report("execve", ok, "%s", why);
}

/* The Terminal's `run` command starts this launcher, and the launcher uses
 * fork + execve + waitpid. The launched image is a different executable and
 * the launcher forwards its exit status. */
static void test_exec_launcher(void)
{
    Capture c;
    char *arguments[] = {(char *)"/bin/c-execprobe.elf", "launcher", "tail", NULL};
    char *environment[] = {"PROBE_ENV=launcher", NULL};
    int ran = run("execrun", arguments, environment, NULL, -1, &c) == 0;
    int ok = ran && c.status == 0 && contains(&c, "execprobe: image=execprobe") && contains(&c, "execprobe: argv[0]=[/bin/c-execprobe.elf]") &&
             contains(&c, "execprobe: argv[1]=[launcher]") && contains(&c, "execprobe: argv[2]=[tail]") &&
             contains(&c, "execprobe: env=[launcher]");

    /* A missing program is reported by the launcher and exits 127. */
    Capture missing;
    char *missing_arguments[] = {(char *)"/bin/does-not-exist.elf", NULL};
    int missing_ran = run("execrun", missing_arguments, NULL, NULL, -1, &missing) == 0;
    int missing_ok = missing_ran && missing.status == 127;

    /* The launched program's own status is the launcher's status. */
    Capture forwarded;
    char *status_arguments[] = {(char *)"/bin/c-exitcode.elf", "9", NULL};
    int status_ran = run("execrun", status_arguments, NULL, NULL, -1, &forwarded) == 0;
    int status_ok = status_ran && forwarded.status == 9;

    char why[300];
    explain(&c, why, sizeof why);
    report("exec-launcher", ok && missing_ok && status_ok, "probe=%s missing=%d forwarded=%d", why, missing.status, forwarded.status);
}

/* A child whose parent has already exited must still exec and run. */
static void test_orphan_exec(void)
{
    Capture c;
    int ran = run("orphantest", NULL, NULL, NULL, -1, &c) == 0;
    int ok = ran && c.status == 0 && contains(&c, "orphantest: parent ") && contains(&c, "exits before child ") &&
             contains(&c, "Hello from C on StoatOS! argc=2 argv0=/bin/c-hello.elf");
    char why[300];
    explain(&c, why, sizeof why);
    if (!ok) {
        fprintf(stderr, "ctest: orphan-exec capture: %s\n", c.text);
    }
    report("orphan-exec", ok, "%s", why);
}

/* Two genuine images exchange structured messages after fork + exec, over a
 * socketpair inherited as descriptor 3. This is the process-model foundation a
 * browser's content process would use. */
static void test_exec_ipc(void)
{
    Capture c;
    int ran = run("execipc", NULL, NULL, NULL, -1, &c) == 0;
    int ok = ran && c.status == 0 && contains(&c, "execipc: 8 round trips with an exec'd image, child status=7") && contains(&c, "execipc: PASS");
    char why[300];
    explain(&c, why, sizeof why);
    report("exec-ipc", ok, "%s", why);
}

/* exec from a process with a live sibling thread is refused with EAGAIN and
 * changes nothing; the sibling remains usable and joinable. */
static void test_exec_threads(void)
{
    Capture c;
    int ran = run("execthreads", NULL, NULL, NULL, -1, &c) == 0;
    int ok = ran && c.status == 0 && contains(&c, "execthreads: exec refused EAGAIN, process and sibling thread intact");
    char why[300];
    explain(&c, why, sizeof why);
    report("exec-threads", ok, "%s", why);
}

static void test_signal_termination(void)
{
    char *arguments[] = {(char *)"unhandled", NULL};
    Capture c;
    int ran = run("sigtest", arguments, NULL, NULL, -1, &c) == 0;
    char why[300];
    explain(&c, why, sizeof why);
    report("sigtest-unhandled", ran && c.status == 143 && !contains(&c, "BUG"), "%s", why);
}

int main(void)
{
    printf("ctest: START pid=%d\n", getpid());
    struct stoat_abi_info info;
    report("abi-info", stoat_abi_info(&info) == 0 && info.major == 1 && info.minor == 21 && info.features == 0x7fffffff,
           "major=%lu minor=%lu features=%#lx", (unsigned long)info.major, (unsigned long)info.minor, (unsigned long)info.features);
    mkdir("/home/stoat/ctest", 0755);
    if (access(PERSIST_FILE, F_OK) == 0) {
        test_persistence();
    } else {
        test_hello_on_the_console();
        test_hello_captured();
        test_arguments_environment_cwd();
        test_exit_statuses();
        test_program("fileio", "fileio PASS");
        test_program("heap", "heap PASS");
        test_program("fmt", "fmt PASS");
        test_program("misc", "misc PASS");
        test_wide_io();
        test_program("fdtest", "fdtest PASS");
        test_program("badptr", "badptr PASS");
        test_program("threads", "threads PASS");
        test_program("mmaptest", "mmaptest PASS");
        test_program("mremaptest", "mremaptest PASS");
        test_program("timerfdtest", "timerfdtest PASS");
        test_program("vmtest", "vmtest PASS");
        test_program("cachetest", "cachetest PASS");
        test_program("forktest", "forktest PASS");
        test_exec();
        test_exec_launcher();
        test_orphan_exec();
        test_exec_threads();
        test_exec_ipc();
        test_dynamic_elf();
        test_proc_lifecycle();
        test_program("fdpass", "fdpass: PASS");
        test_program("iowait", "iowait: PASS");
        test_program("selecttest", "selecttest: PASS");
        test_program("randtest", "randtest PASS");
        test_program("unixsockettest", "unixsockettest PASS");
        test_program("sigtest", "sigtest PASS");
        test_signal_termination();
        test_program("shmtest", "shmtest PASS");
        test_program("shmiso", "shmiso PASS");
        test_cxx();
        test_program("pthreads", "pthreads PASS");
        test_pthread_process_endings();
        test_crashes_are_contained();
        test_isolation();
        test_descriptor_cleanup();
        test_pipeline_between_processes();
        test_stdin_redirection();
        test_stdout_redirected_to_a_file();
        test_console_input();
        test_spawn_failures();
        test_malformed_executables();
        test_process_memory();
        test_program("lowmem", "lowmem PASS");
        test_many_processes();
        test_benchmarks();
        test_zlib_example();
        test_minigzip_files();
        test_minigzip_streams();
        test_nspr();
        test_persistence();
    }
    printf("ctest: SUMMARY pass=%d fail=%d\n", passed, failed);
    printf("ctest: DONE\n");
    return failed == 0 ? 0 : 1;
}
