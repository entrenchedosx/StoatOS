/*
 * Measurements of the C runtime on the running system. Each result is one
 * line, "bench: <name> = <value> <unit>". Times come from the kernel's
 * monotonic clock (calibrated TSC). Under software emulation (QEMU TCG) the
 * absolute numbers say little about real hardware; they show where time goes
 * and let two kernel builds be compared on the same host.
 */
// stoat-stack: 128
#include <fcntl.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/epoll.h>
#include <sys/eventfd.h>
#include <sys/socket.h>
#include <sys/uio.h>
#include <sys/wait.h>
#include <stoat/stoat.h>
#include <unistd.h>

static double now_us(void)
{
    return (double)stoat_monotonic_us();
}

static void result(const char *name, double value, const char *unit)
{
    printf("bench: %s = %.2f %s\n", name, value, unit);
}

static void syscall_cost(void)
{
    enum { N = 20000 };
    double start = now_us();
    for (int i = 0; i < N; i++) {
        (void)getpid();
    }
    result("syscall getpid", (now_us() - start) / N, "us/call");
}

static void pipe_throughput(void)
{
    int p[2];
    if (pipe(p) != 0) {
        return;
    }
    static char block[4096];
    memset(block, 'p', sizeof block);
    enum { ROUNDS = 1024 }; /* 4 MiB through one process's own pipe */
    double start = now_us();
    for (int i = 0; i < ROUNDS; i++) {
        if (write(p[1], block, sizeof block) != (ssize_t)sizeof block || read(p[0], block, sizeof block) != (ssize_t)sizeof block) {
            break;
        }
    }
    double elapsed = now_us() - start;
    result("pipe write+read 4 KiB, same process", (double)ROUNDS * sizeof block / elapsed, "MB/s");
    close(p[0]);
    close(p[1]);
}

static void file_throughput_with(size_t chunk)
{
    static char block[65536];
    memset(block, 'f', sizeof block);
    const size_t total = 2 * 1024 * 1024;
    const size_t rounds = total / chunk;
    char label[96];
    int fd = open("/tmp/bench.dat", O_RDWR | O_CREAT | O_TRUNC);
    if (fd < 0) {
        return;
    }
    double start = now_us();
    size_t done = 0;
    for (size_t i = 0; i < rounds; i++) {
        if (write(fd, block, chunk) != (ssize_t)chunk) {
            break;
        }
        done++;
    }
    double written = now_us() - start;
    lseek(fd, 0, SEEK_SET);
    start = now_us();
    size_t read_done = 0;
    for (size_t i = 0; i < rounds; i++) {
        if (read(fd, block, chunk) != (ssize_t)chunk) {
            break;
        }
        read_done++;
    }
    double read_time = now_us() - start;
    if (done == rounds && read_done == rounds) {
        snprintf(label, sizeof label, "file write, %zu-byte calls (RAM file system)", chunk);
        result(label, (double)total / written, "MB/s");
        snprintf(label, sizeof label, "file read, %zu-byte calls (RAM file system)", chunk);
        result(label, (double)total / read_time, "MB/s");
        snprintf(label, sizeof label, "file call latency at %zu bytes", chunk);
        result(label, (written + read_time) / (double)(2 * rounds), "us/call");
    }
    close(fd);
    unlink("/tmp/bench.dat");
}

static void file_throughput(void)
{
    file_throughput_with(4096);
    file_throughput_with(65536);
}

static void allocator(void)
{
    enum { PAIRS = 100000, LIVE = 4000 };
    double start = now_us();
    for (int i = 0; i < PAIRS; i++) {
        void *p = malloc(64);
        free(p);
    }
    result("malloc+free 64 bytes", (now_us() - start) * 1000.0 / PAIRS, "ns/pair");
    static void *live[LIVE];
    start = now_us();
    for (int i = 0; i < LIVE; i++) {
        live[i] = malloc(16 + (size_t)(i % 50) * 16);
    }
    for (int i = 0; i < LIVE; i += 2) {
        free(live[i]);
    }
    for (int i = 0; i < LIVE; i += 2) {
        live[i] = malloc(100);
    }
    for (int i = 0; i < LIVE; i++) {
        free(live[i]);
    }
    result("malloc/free 4000 mixed blocks, fragmented", (now_us() - start) * 1000.0 / (LIVE * 2.0), "ns/op");
}

static void spawn_latency(void)
{
    enum { N = 30 };
    char *argv[] = {"c-exitcode", "0", NULL};
    char *env[] = {NULL};
    double start = now_us();
    int done = 0;
    for (int i = 0; i < N; i++) {
        pid_t pid = stoat_spawnv("/bin/c-exitcode.elf", argv, env, NULL, NULL, 0);
        int status;
        if (pid > 0 && waitpid(pid, &status, 0) == pid) {
            done++;
        }
    }
    if (done == N) {
        result("spawn + run + wait of a minimal C program", (now_us() - start) / N / 1000.0, "ms");
    }
}

static int read_latency(const char *path, long *irq_off_max, long *syscall_max)
{
    int fd = open(path, O_RDONLY);
    if (fd < 0) {
        return -1;
    }
    char text[2048];
    ssize_t n = read(fd, text, sizeof text - 1);
    close(fd);
    if (n <= 0) {
        return -1;
    }
    text[n] = 0;
    const char *a = strstr(text, "irq_off_max_us="), *b = strstr(text, "irq_off_syscall_max_us=");
    *irq_off_max = a ? atol(a + 15) : -1;
    *syscall_max = b ? atol(b + 23) : -1;
    return 0;
}

/* Lines to the console go to the serial port. A short write is logged inside
 * the system call (interrupts off); a long one is handed to the kernel's worker
 * thread. The longest interrupt-off window seen during each burst is reported. */
static void console_output(void)
{
    long ignore_a, ignore_b, irq_max, syscall_max;
    char line[100];
    memset(line, 'x', sizeof line - 1);
    line[sizeof line - 1] = 0;

    read_latency("/sys/latency-reset", &ignore_a, &ignore_b);
    double start = now_us();
    for (int i = 0; i < 100; i++) {
        dprintf(2, "bench console line %d %s\n", i, line);
    }
    double elapsed = now_us() - start;
    read_latency("/sys/latency", &irq_max, &syscall_max);
    result("console: 100 short lines (130 bytes each)", elapsed / 100.0, "us/line");
    result("console: longest interrupt-off window during that burst", (double)irq_max, "us");
    result("console: longest system call during that burst", (double)syscall_max, "us");

    static char big[16384];
    for (size_t i = 0; i < sizeof big; i++) {
        big[i] = i % 128 == 127 ? '\n' : 'y';
    }
    read_latency("/sys/latency-reset", &ignore_a, &ignore_b);
    start = now_us();
    for (int i = 0; i < 4; i++) {
        write(2, big, sizeof big);
    }
    elapsed = now_us() - start;
    read_latency("/sys/latency", &irq_max, &syscall_max);
    result("console: four 16 KiB writes", elapsed / 4.0 / 1000.0, "ms/write");
    result("console: longest interrupt-off window during those writes", (double)irq_max, "us");
    result("console: longest system call during those writes", (double)syscall_max, "us");

    /* The same 16 KiB through the ABI 1.0 console write (syscall 1), which logs the
     * whole buffer as one record inside the system call with interrupts off. */
    read_latency("/sys/latency-reset", &ignore_a, &ignore_b);
    start = now_us();
    stoat_syscall(1, (long)big, (long)sizeof big, 0, 0);
    elapsed = now_us() - start;
    read_latency("/sys/latency", &irq_max, &syscall_max);
    result("console: one 16 KiB ABI 1.0 write (syscall 1)", elapsed / 1000.0, "ms");
    result("console: longest interrupt-off window during it", (double)irq_max, "us");
    result("console: longest system call during it", (double)syscall_max, "us");
}

/* fork() and execve() cost, measured as the wall time from call to reap. */
static void process_creation_latency(void)
{
    enum { N = 30 };
    double start = now_us();
    int done = 0;
    for (int i = 0; i < N; i++) {
        pid_t pid = fork();
        if (pid == 0) {
            _exit(0);
        }
        int status;
        if (pid > 0 && waitpid(pid, &status, 0) == pid) {
            done++;
        }
    }
    if (done == N) {
        result("fork + exit + wait", (now_us() - start) / N, "us");
    }

    char *argv[] = {"c-exitcode", "0", NULL};
    char *env[] = {NULL};
    start = now_us();
    done = 0;
    for (int i = 0; i < N; i++) {
        pid_t pid = fork();
        if (pid == 0) {
            execve("/bin/c-exitcode.elf", argv, env);
            _exit(1);
        }
        int status;
        if (pid > 0 && waitpid(pid, &status, 0) == pid) {
            done++;
        }
    }
    if (done == N) {
        result("fork + execve + wait", (now_us() - start) / N, "us");
    }
}

/* SCM_RIGHTS round trip: send a byte and one descriptor, receive both, close. */
static void descriptor_pass_latency(void)
{
    int sv[2];
    if (socketpair(AF_UNIX, SOCK_STREAM, 0, sv) != 0) {
        return;
    }
    int held = open("/etc/motd", O_RDONLY);
    if (held < 0) {
        close(sv[0]);
        close(sv[1]);
        return;
    }
    enum { N = 200 };
    size_t failures = 0;
    double start = now_us();
    for (int i = 0; i < N; i++) {
        char byte = 'd';
        struct iovec iov = {.iov_base = &byte, .iov_len = 1};
        union {
            char bytes[CMSG_SPACE(sizeof(int))];
            struct cmsghdr align;
        } control;
        memset(&control, 0, sizeof control);
        struct msghdr outgoing;
        memset(&outgoing, 0, sizeof outgoing);
        outgoing.msg_iov = &iov;
        outgoing.msg_iovlen = 1;
        outgoing.msg_control = control.bytes;
        outgoing.msg_controllen = sizeof control.bytes;
        struct cmsghdr *header = CMSG_FIRSTHDR(&outgoing);
        header->cmsg_len = CMSG_LEN(sizeof(int));
        header->cmsg_level = SOL_SOCKET;
        header->cmsg_type = SCM_RIGHTS;
        int sent = held;
        memcpy(CMSG_DATA(header), &sent, sizeof sent);
        if (sendmsg(sv[0], &outgoing, 0) != 1) {
            failures++;
            break;
        }
        char received_byte = 0;
        struct iovec incoming_iov = {.iov_base = &received_byte, .iov_len = 1};
        union {
            char bytes[CMSG_SPACE(sizeof(int))];
            struct cmsghdr align;
        } incoming_control;
        memset(&incoming_control, 0, sizeof incoming_control);
        struct msghdr incoming;
        memset(&incoming, 0, sizeof incoming);
        incoming.msg_iov = &incoming_iov;
        incoming.msg_iovlen = 1;
        incoming.msg_control = incoming_control.bytes;
        incoming.msg_controllen = sizeof incoming_control.bytes;
        if (recvmsg(sv[1], &incoming, 0) != 1) {
            failures++;
            break;
        }
        struct cmsghdr *received = CMSG_FIRSTHDR(&incoming);
        int passed = -1;
        if (!received) {
            failures++;
            break;
        }
        memcpy(&passed, CMSG_DATA(received), sizeof passed);
        if (close(passed) != 0) {
            failures++;
            break;
        }
    }
    if (failures == 0) {
        result("sendmsg+recvmsg with SCM_RIGHTS", (now_us() - start) / N, "us/round trip");
    }
    close(held);
    close(sv[0]);
    close(sv[1]);
}

/* Event counter and readiness-set cost: one write + read, and one epoll_wait
 * on an already-ready pipe. */
static void event_io_latency(void)
{
    int counter = eventfd(0, 0);
    if (counter >= 0) {
        enum { N = 2000 };
        eventfd_t value = 0;
        int complete = 1;
        double start = now_us();
        for (int i = 0; i < N; i++) {
            if (eventfd_write(counter, 1) != 0 || eventfd_read(counter, &value) != 0 || value != 1) {
                complete = 0;
                break;
            }
        }
        if (complete) {
            result("eventfd write+read", (now_us() - start) / N, "us/round trip");
        }
        close(counter);
    }

    int set = epoll_create1(0);
    int p[2];
    if (set < 0 || pipe(p) != 0) {
        return;
    }
    struct epoll_event registration;
    memset(&registration, 0, sizeof registration);
    registration.events = EPOLLIN;
    if (epoll_ctl(set, EPOLL_CTL_ADD, p[0], &registration) == 0) {
        enum { N = 1000 };
        struct epoll_event events[2];
        char byte;
        int complete = 1;
        double start = now_us();
        for (int i = 0; i < N; i++) {
            if (write(p[1], "e", 1) != 1) {
                complete = 0;
                break;
            }
            if (epoll_wait(set, events, 2, 1000) != 1 || read(p[0], &byte, 1) != 1) {
                complete = 0;
                break;
            }
        }
        if (complete) {
            result("epoll_wait wake + collect", (now_us() - start) / N, "us/round trip");
        }
    }
    close(p[0]);
    close(p[1]);
    close(set);
}

int main(void)
{
    syscall_cost();
    pipe_throughput();
    file_throughput();
    allocator();
    spawn_latency();
    process_creation_latency();
    descriptor_pass_latency();
    event_io_latency();
    console_output();
    return 0;
}
