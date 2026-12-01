/* Native fork + execve + waitpid acceptance test.
 *
 * Each property is proven separately:
 *   1. a forked child replaces its image with another program (execchild),
 *      keeping the PID and the inherited descriptors and closing the
 *      close-on-exec one;
 *   2. the new image receives its own argv and environment;
 *   3. the child's exit status reaches the parent through waitpid;
 *   4. a failed exec returns to the caller with the right errno, keeps its
 *      memory and descriptors intact, and the process keeps running;
 *   5. every descriptor kind (pipe, eventfd, timerfd, socket) survives exec,
 *      and FD_CLOEXEC is acted on only at a successful commit;
 *   6. the empty argument list works (argc = 0);
 *   7. execl/execle/execvp/execvpe work, including PATH search;
 *   8. malformed ELF images are rejected as ENOEXEC without harming the caller;
 *   9. raw request blocks are validated (EFAULT, EINVAL, E2BIG, EISDIR);
 *  10. several children can be launched and reaped by PID;
 *  11. repeated exec and repeated failed exec give every frame back.
 */
// stoat-stack: 128
#include <errno.h>
#include <fcntl.h>
#include <poll.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/eventfd.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/timerfd.h>
#include <sys/wait.h>
#include <stoat/syscall.h>
#include <unistd.h>
#include "check.h"

#define CHILD "/bin/c-execchild.elf"
#define PROBE "/bin/c-execprobe.elf"
#define EXITCODE "/bin/c-exitcode.elf"
#define MAX_IMAGE (64 * 1024)

/* Collects a child and returns its status the way a shell would: the exit code,
 * or 128 + signal. */
static int reap(pid_t child, int *status)
{
    if (waitpid(child, status, 0) != child) {
        return -1;
    }
    return WIFEXITED(*status) ? WEXITSTATUS(*status) : 128 + WTERMSIG(*status);
}

static int reap_expect(pid_t child, int expected)
{
    int status = 0;
    int got = reap(child, &status);
    if (got != expected) {
        fprintf(stderr, "exectest: child %d gave status %d, wanted %d\n", (int)child, got, expected);
    }
    return got == expected;
}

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
    fflush(NULL);
    pid_t child = fork();
    CHECK(child >= 0);
    if (child == 0) {
        /* fd 3 carries the pipe payload; fd 5 is close-on-exec. Both numbers
         * are fixed here so the child image can look at them by name. */
        if (dup2(pipefd[0], 3) != 3) {
            _exit(80);
        }
        if (pipefd[0] != 3) {
            close(pipefd[0]);
        }
        if (dup2(close_on_exec, 5) != 5) {
            _exit(81);
        }
        if (close_on_exec != 5) {
            close(close_on_exec);
        }
        if (fcntl(5, F_SETFD, FD_CLOEXEC) != 0) {
            _exit(82);
        }
        char *arguments[] = {"execchild", "second", NULL};
        char *environment[] = {"EXEC_VAR=42", "OTHER=ignored", NULL};
        execve(CHILD, arguments, environment);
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
            fflush(stdout);
            _exit(3);
        }
        _exit(91);
    }
    CHECK(reap_expect(child, 3));

    /* A non-executable file must be refused with ENOEXEC, not a crash. */
    child = fork();
    CHECK(child >= 0);
    if (child == 0) {
        char *arguments[] = {"not-an-executable", NULL};
        errno = 0;
        int result = execve("/etc/motd", arguments, NULL);
        if (result == -1 && errno == ENOEXEC) {
            printf("exectest: non-executable image reported ENOEXEC\n");
            fflush(stdout);
            _exit(4);
        }
        _exit(92);
    }
    CHECK(reap_expect(child, 4));
    printf("exectest: single-threaded process may exec\n");
}

/* Moves a descriptor above the fixed numbers this test uses, so assigning the
 * fixed numbers can never overwrite a source descriptor. */
static int move_high(int fd)
{
    int high = fcntl(fd, F_DUPFD, 20);
    if (high >= 0) {
        close(fd);
    }
    return high;
}

/* Pipe, eventfd, timerfd and socket descriptors are inherited by exec; the
 * close-on-exec descriptor is not. A failed exec first proves that no
 * descriptor is closed and no payload is consumed before the commit point. */
static void test_descriptor_inheritance(void)
{
    int pipefd[2];
    CHECK(pipe(pipefd) == 0);
    CHECK(write(pipefd[1], "hellohello", 10) == 10);
    close(pipefd[1]);

    int event = eventfd(0, EFD_NONBLOCK);
    CHECK(event >= 0);
    eventfd_t one = 1;
    CHECK(write(event, &one, sizeof one) == (ssize_t)sizeof one);

    int timer = timerfd_create(CLOCK_MONOTONIC, 0);
    CHECK(timer >= 0);
    struct itimerspec schedule;
    memset(&schedule, 0, sizeof schedule);
    schedule.it_value.tv_nsec = 20 * 1000 * 1000;
    CHECK(timerfd_settime(timer, 0, &schedule, NULL) == 0);

    int pair[2];
    CHECK(socketpair(AF_UNIX, SOCK_STREAM, 0, pair) == 0);
    CHECK(write(pair[0], "sock", 4) == 4);

    int close_on_exec = open("/etc/motd", O_RDONLY);
    CHECK(close_on_exec >= 0);

    int high_pipe = move_high(pipefd[0]);
    int high_event = move_high(event);
    int high_timer = move_high(timer);
    int high_socket = move_high(pair[1]);
    int high_close = move_high(close_on_exec);
    CHECK(high_pipe >= 0 && high_event >= 0 && high_timer >= 0 && high_socket >= 0 && high_close >= 0);

    CHECK(dup2(high_pipe, 3) == 3);
    CHECK(dup2(high_close, 5) == 5);
    CHECK(dup2(high_event, 6) == 6);
    CHECK(dup2(high_timer, 7) == 7);
    CHECK(dup2(high_socket, 8) == 8);
    close(high_pipe);
    close(high_close);
    close(high_event);
    close(high_timer);
    close(high_socket);
    CHECK(fcntl(5, F_SETFD, FD_CLOEXEC) == 0);

    fflush(NULL);
    pid_t child = fork();
    CHECK(child >= 0);
    if (child == 0) {
        /* A failed exec must leave the descriptor table alone. */
        char *bad[] = {"motd", NULL};
        errno = 0;
        if (execve("/etc/motd", bad, NULL) != -1 || errno != ENOEXEC) {
            _exit(60);
        }
        char first[8] = {0};
        if (read(3, first, 5) != 5 || memcmp(first, "hello", 5) != 0) {
            _exit(61);
        }
        if (fcntl(3, F_GETFD) < 0 || fcntl(5, F_GETFD) < 0) {
            _exit(62);
        }
        char expected[64];
        snprintf(expected, sizeof expected, "EXPECT_PID=%d", (int)getpid());
        char *environment[] = {"PROBE_ENV=42", expected, NULL};
        char *arguments[] = {"execprobe", "fds", NULL};
        execve(PROBE, arguments, environment);
        _exit(63);
    }
    close(3);
    close(5);
    close(6);
    close(7);
    close(8);
    CHECK(reap_expect(child, 0));
    close(pair[0]);
    printf("exectest: pipe, eventfd, timerfd and socket inherited; CLOEXEC closed\n");
}

/* The conventional pipeline composition: the parent creates a pipe, forks,
 * the child puts the ends on descriptors 0 and 1 and execs a real filter, and
 * the parent reads the transformed output and reaps the child. */
static void test_pipeline_exec(void)
{
    int input[2], output[2];
    CHECK(pipe(input) == 0);
    CHECK(pipe(output) == 0);
    fflush(NULL);
    pid_t child = fork();
    CHECK(child >= 0);
    if (child == 0) {
        close(input[1]);
        close(output[0]);
        if (dup2(input[0], 0) != 0 || dup2(output[1], 1) != 1) {
            _exit(95);
        }
        close(input[0]);
        close(output[1]);
        char *arguments[] = {"upper", NULL};
        execve("/bin/c-upper.elf", arguments, NULL);
        _exit(96);
    }
    close(input[0]);
    close(output[1]);
    CHECK(write(input[1], "exec pipeline\n", 14) == 14);
    close(input[1]);
    char text[64];
    memset(text, 0, sizeof text);
    size_t got = 0;
    ssize_t n;
    while (got < sizeof text - 1 && (n = read(output[0], text + got, sizeof text - 1 - got)) > 0) {
        got += (size_t)n;
    }
    close(output[0]);
    CHECK(got == 14 && strcmp(text, "EXEC PIPELINE\n") == 0);
    CHECK(reap_expect(child, 0));
    printf("exectest: pipe -> fork -> exec -> parent output ok\n");
}

static void test_empty_argument_list(void)
{
    fflush(NULL);
    pid_t child = fork();
    CHECK(child >= 0);
    if (child == 0) {
        char *environment[] = {"PROBE_ENV=empty", NULL};
        execve(PROBE, NULL, environment);
        _exit(70);
    }
    CHECK(reap_expect(child, 0));
    printf("exectest: empty argv accepted (argc=0)\n");
}

static void test_exec_family(void)
{
    fflush(NULL);
    pid_t child = fork();
    CHECK(child >= 0);
    if (child == 0) {
        execl(PROBE, "execprobe", "family", (char *)0);
        _exit(71);
    }
    CHECK(reap_expect(child, 0));

    /* execvp searches PATH for a name without '/'. */
    child = fork();
    CHECK(child >= 0);
    if (child == 0) {
        setenv("PATH", "/bin", 1);
        char *arguments[] = {"c-exitcode.elf", "7", NULL};
        execvp("c-exitcode.elf", arguments);
        _exit(72);
    }
    CHECK(reap_expect(child, 7));

    child = fork();
    CHECK(child >= 0);
    if (child == 0) {
        setenv("PATH", "/bin", 1);
        char *arguments[] = {"not-a-real-program-xyz", NULL};
        errno = 0;
        if (execvp("not-a-real-program-xyz", arguments) == -1 && errno == ENOENT) {
            _exit(73);
        }
        _exit(74);
    }
    CHECK(reap_expect(child, 73));

    /* Many arguments and an explicitly empty environment are both supported. */
    child = fork();
    CHECK(child >= 0);
    if (child == 0) {
        char *arguments[66];
        for (int i = 0; i < 64; i++) {
            arguments[i] = (char *)"argument";
        }
        arguments[0] = (char *)"execprobe";
        arguments[1] = (char *)"family";
        arguments[64] = (char *)"last";
        arguments[65] = NULL;
        char *empty[] = {NULL};
        execve(PROBE, arguments, empty);
        _exit(77);
    }
    CHECK(reap_expect(child, 0));

    /* execvpe searches PATH using the supplied environment. */
    child = fork();
    CHECK(child >= 0);
    if (child == 0) {
        char *environment[] = {"PATH=/bin", "PROBE_ENV=vpe", NULL};
        char *arguments[] = {"c-execprobe.elf", "family", NULL};
        execvpe("c-execprobe.elf", arguments, environment);
        _exit(75);
    }
    CHECK(reap_expect(child, 0));

    child = fork();
    CHECK(child >= 0);
    if (child == 0) {
        char *environment[] = {"PROBE_ENV=le", NULL};
        execle(PROBE, "execprobe", "family", (char *)0, environment);
        _exit(76);
    }
    CHECK(reap_expect(child, 0));
    printf("exectest: execl, execle, execvp PATH search and execvpe ok\n");
}

static uint32_t read_u32(const unsigned char *image, size_t offset)
{
    return (uint32_t)image[offset] | ((uint32_t)image[offset + 1] << 8) | ((uint32_t)image[offset + 2] << 16) |
           ((uint32_t)image[offset + 3] << 24);
}

static uint64_t read_u64(const unsigned char *image, size_t offset)
{
    uint64_t value = 0;
    for (int i = 7; i >= 0; i--) {
        value = (value << 8) | image[offset + (size_t)i];
    }
    return value;
}

static void write_u16(unsigned char *image, size_t offset, uint16_t value)
{
    image[offset] = (unsigned char)value;
    image[offset + 1] = (unsigned char)(value >> 8);
}

static void write_u32(unsigned char *image, size_t offset, uint32_t value)
{
    for (int i = 0; i < 4; i++) {
        image[offset + (size_t)i] = (unsigned char)(value >> (8 * i));
    }
}

static void write_u64(unsigned char *image, size_t offset, uint64_t value)
{
    for (int i = 0; i < 8; i++) {
        image[offset + (size_t)i] = (unsigned char)(value >> (8 * i));
    }
}

/* Writes one damaged copy of a real executable and checks that execve refuses
 * it with ENOEXEC while the calling process keeps its memory and descriptors. */
/* The first PT_LOAD program header. Program header 0 is often PT_PHDR, so
 * mutating it would leave the executable valid and prove nothing. */
static size_t first_load(const unsigned char *base, size_t table)
{
    size_t count = (size_t)base[56] | ((size_t)base[57] << 8);
    for (size_t i = 0; i < count; i++) {
        if (read_u32(base, table + i * 56) == 1) {
            return table + i * 56;
        }
    }
    return table;
}

static int malformed_case(const unsigned char *base, size_t size, int which, unsigned char *work)
{
    memcpy(work, base, size);
    size_t length = size;
    size_t table = (size_t)read_u64(base, 32);
    size_t load = first_load(base, table);
    if (which == 0) {
        length = 32; /* truncated header */
    } else if (which == 1) {
        work[4] = 1; /* ELFCLASS32 */
    } else if (which == 2) {
        write_u16(work, 18, 3); /* ET_REL on a different machine */
    } else if (which == 3) {
        write_u16(work, 16, 3); /* ET_DYN */
    } else if (which == 4) {
        write_u64(work, 24, 0x1000); /* entry outside any executable segment */
    } else if (which == 5) {
        write_u64(work, load + 16, 0xffffffff80000000ull); /* kernel address */
    } else if (which == 6) {
        write_u32(work, load + 4, 7); /* writable and executable */
    } else if (which == 7) {
        uint64_t memory = read_u64(base, load + 40);
        write_u64(work, load + 32, memory + 1); /* filesz > memsz */
    } else if (which == 8) {
        write_u64(work, 32, size); /* program-header table past the file */
    } else if (which == 9) {
        write_u16(work, 56, 0); /* no program headers */
    } else if (which == 10) {
        write_u64(work, load + 8, 1); /* unaligned segment offset */
    } else {
        /* PT_INTERP is always refused: the kernel never launches an
         * interpreter. Append a header so this is independent of what the
         * first header happens to be. */
        size_t count = (size_t)base[56] | ((size_t)base[57] << 8);
        size_t extra = table + count * 56;
        memcpy(work + extra, base + table, 56);
        write_u32(work, extra, 3);
        write_u16(work, 56, (uint16_t)(count + 1));
    }
    if (length > MAX_IMAGE) {
        return -1;
    }
    int fd = open("/tmp/exec-bad.elf", O_WRONLY | O_CREAT | O_TRUNC);
    if (fd < 0) {
        return -1;
    }
    ssize_t written = write(fd, work, length);
    close(fd);
    if (written != (ssize_t)length) {
        return -1;
    }
    fflush(NULL);
    pid_t child = fork();
    if (child < 0) {
        return -1;
    }
    if (child == 0) {
        static volatile int canary = 0x5a5a;
        canary = 0x1234;
        int keep = open("/etc/motd", O_RDONLY);
        char *arguments[] = {"damaged", NULL};
        errno = 0;
        int result = execve("/tmp/exec-bad.elf", arguments, NULL);
        if (result == -1 && errno == ENOEXEC && canary == 0x1234 && keep >= 0 && fcntl(keep, F_GETFD) >= 0) {
            _exit(40 + which);
        }
        _exit(93);
    }
    int status = 0;
    int got = reap(child, &status);
    return got == 40 + which ? 1 : 0;
}

static void test_malformed_images(void)
{
    static unsigned char base[MAX_IMAGE];
    static unsigned char work[MAX_IMAGE];
    int fd = open("/bin/c-hello.elf", O_RDONLY);
    CHECK(fd >= 0);
    ssize_t size = read(fd, base, sizeof base);
    close(fd);
    CHECK(size > 128);
    int rejected = 0;
    for (int which = 0; which < 12; which++) {
        if (malformed_case(base, (size_t)size, which, work)) {
            rejected++;
        }
    }
    CHECK(rejected == 12);
    printf("exectest: malformed images rejected=%d, caller intact\n", rejected);
}

/* Raw request blocks: the syscall interface must validate every pointer and
 * bound itself, not rely on the libc wrapper. Every request here has to fail;
 * the process is still alive afterwards, with its memory intact. */
static void test_raw_requests(void)
{
    struct stoat_spawn_spec spec;
    const char *path = PROBE;
    char block[3] = {'a', 'b', 'c'};
    int pair[2] = {0, 0};
    static volatile int canary = 0x5a5a;

    CHECK_RAW(stoat_syscall(STOAT_SYS_EXECVE, 0x10, sizeof spec, 0, 0), -14);

    memset(&spec, 0, sizeof spec);
    spec.path = (uint64_t)path;
    spec.path_len = strlen(path);
    spec.argv = (uint64_t)block;
    spec.argv_len = 3;
    spec.argc = 1;
    CHECK_RAW(stoat_syscall(STOAT_SYS_EXECVE, (long)&spec, sizeof spec - 1, 0, 0), -22);
    CHECK_RAW(stoat_syscall(STOAT_SYS_EXECVE, (long)&spec, sizeof spec, 0, 0), -22); /* unterminated block */

    spec.argv = 0xdead0000;
    spec.argv_len = 8;
    CHECK_RAW(stoat_syscall(STOAT_SYS_EXECVE, (long)&spec, sizeof spec, 0, 0), -14);
    spec.argv = (uint64_t)block;
    spec.argv_len = 0;
    spec.argc = 257;
    CHECK_RAW(stoat_syscall(STOAT_SYS_EXECVE, (long)&spec, sizeof spec, 0, 0), -7);
    spec.argv_len = 32769;
    spec.argc = 1;
    CHECK_RAW(stoat_syscall(STOAT_SYS_EXECVE, (long)&spec, sizeof spec, 0, 0), -7);

    memset(&spec, 0, sizeof spec);
    spec.path = 0xdead0000;
    spec.path_len = 8;
    CHECK_RAW(stoat_syscall(STOAT_SYS_EXECVE, (long)&spec, sizeof spec, 0, 0), -14);

    spec.path = (uint64_t)path;
    spec.path_len = strlen(path);
    spec.map = (uint64_t)pair;
    spec.map_count = 1;
    CHECK_RAW(stoat_syscall(STOAT_SYS_EXECVE, (long)&spec, sizeof spec, 0, 0), -22);

    errno = 0;
    char *arguments[] = {"directory", NULL};
    CHECK(execve("/tmp", arguments, NULL) == -1 && errno == EISDIR);

    /* The libc wrapper refuses oversized vectors before allocating. */
    static char long_string[40000];
    memset(long_string, 'a', sizeof long_string - 1);
    long_string[sizeof long_string - 1] = 0;
    char *long_arguments[] = {long_string, NULL};
    errno = 0;
    CHECK(execve(PROBE, long_arguments, NULL) == -1 && errno == E2BIG);
    static char *many[300];
    for (int i = 0; i < 299; i++) {
        many[i] = (char *)"x";
    }
    many[299] = NULL;
    errno = 0;
    CHECK(execve(PROBE, many, NULL) == -1 && errno == E2BIG);
    CHECK(canary == 0x5a5a);
    printf("exectest: raw requests refused EFAULT/EINVAL/E2BIG/EISDIR, caller intact\n");
}

/* Free page frames from /sys/meminfo. */
static long free_frames(void)
{
    int fd = open("/sys/meminfo", O_RDONLY);
    if (fd < 0) {
        return -1;
    }
    char text[1024];
    ssize_t n = read(fd, text, sizeof text - 1);
    close(fd);
    if (n <= 0) {
        return -1;
    }
    text[n] = 0;
    const char *line = strstr(text, "Frames free:");
    long frames = -1;
    if (!line || sscanf(line, "Frames free: %ld", &frames) != 1) {
        return -1;
    }
    return frames;
}

#define EXEC_ROUNDS 48

/* Repeated exec and repeated failed exec must give every frame back: the
 * address space an exec replaces is retired and freed by the kernel, and a
 * failed exec frees the image it loaded. */
static void test_exec_loops_reclaim_memory(void)
{
    long before = free_frames();
    CHECK(before > 0);
    for (int round = 0; round < EXEC_ROUNDS; round++) {
        pid_t child = fork();
        CHECK(child >= 0);
        if (child == 0) {
            char *arguments[] = {"exitcode", "7", NULL};
            char *environment[] = {NULL};
            execve(EXITCODE, arguments, environment);
            _exit(90);
        }
        CHECK(reap_expect(child, 7));
    }
    for (int round = 0; round < EXEC_ROUNDS; round++) {
        pid_t child = fork();
        CHECK(child >= 0);
        if (child == 0) {
            char *arguments[] = {"motd", NULL};
            char *environment[] = {NULL};
            if (execve("/etc/motd", arguments, environment) == -1 && errno == ENOEXEC) {
                _exit(5);
            }
            _exit(91);
        }
        CHECK(reap_expect(child, 5));
    }
    /* Reaping and retired-space release run from the kernel's idle loop. */
    long after = before;
    for (int wait_round = 0; wait_round < 40; wait_round++) {
        usleep(50000);
        after = free_frames();
        if (after >= before - 8) {
            break;
        }
    }
    fprintf(stderr, "exectest: exec loops rounds=%d frames before=%ld after=%ld\n", EXEC_ROUNDS * 2, before, after);
    CHECK(after >= before - 8);
}

static void test_multiple_children(void)
{
    enum { COUNT = 4 };
    pid_t children[COUNT];
    fflush(NULL);
    for (int i = 0; i < COUNT; i++) {
        pid_t child = fork();
        CHECK(child >= 0);
        if (child == 0) {
            char status[8];
            snprintf(status, sizeof status, "%d", 11 + i);
            char *arguments[] = {"exitcode", status, NULL};
            char *environment[] = {NULL};
            execve(EXITCODE, arguments, environment);
            _exit(94);
        }
        children[i] = child;
    }
    /* Reap in reverse order: waitpid(pid) must not depend on arrival order. */
    for (int i = COUNT - 1; i >= 0; i--) {
        CHECK(reap_expect(children[i], 11 + i));
    }
    printf("exectest: %d concurrent children reaped by PID\n", COUNT);
}

int main(void)
{
    test_successful_exec();
    test_failed_exec_keeps_running();
    test_descriptor_inheritance();
    test_pipeline_exec();
    test_empty_argument_list();
    test_exec_family();
    test_malformed_images();
    test_raw_requests();
    test_multiple_children();
    test_exec_loops_reclaim_memory();
    printf("exectest: PASS\n");
    fflush(stdout);
    return 0;
}
