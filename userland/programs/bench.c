/*
 * Measurements of the C runtime on the running system. Each result is one
 * line, "bench: <name> = <value> <unit>". Times come from the kernel's
 * monotonic clock (calibrated TSC). Under software emulation (QEMU TCG) the
 * absolute numbers say little about real hardware; they show where time goes
 * and let two kernel builds be compared on the same host.
 */
// tiger-stack: 128
#include <fcntl.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/wait.h>
#include <tiger/tiger.h>
#include <unistd.h>

static double now_us(void)
{
    return (double)tiger_monotonic_us();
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
        pid_t pid = tiger_spawnv("/bin/c-exitcode.elf", argv, env, NULL, NULL, 0);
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
    tiger_syscall(1, (long)big, (long)sizeof big, 0, 0);
    elapsed = now_us() - start;
    read_latency("/sys/latency", &irq_max, &syscall_max);
    result("console: one 16 KiB ABI 1.0 write (syscall 1)", elapsed / 1000.0, "ms");
    result("console: longest interrupt-off window during it", (double)irq_max, "us");
    result("console: longest system call during it", (double)syscall_max, "us");
}

int main(void)
{
    syscall_cost();
    pipe_throughput();
    file_throughput();
    allocator();
    spawn_latency();
    console_output();
    return 0;
}
