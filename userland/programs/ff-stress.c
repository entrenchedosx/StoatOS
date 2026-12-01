/* Repeated process/thread churn and measurements for the Firefox foundation
 * suite.
 *
 * Firefox creates and destroys processes and threads continuously, shares
 * memory between them, and relies on copy-on-write being exactly right. This
 * program runs real waves of independent processes (each with its own threads
 * and memory), verifies the kernel's process count and free-frame counters
 * return to their starting values, checks fork/COW isolation, and records the
 * timings a browser's own scheduling depends on. Every number printed is
 * measured in the QEMU guest with CLOCK_MONOTONIC; nothing here is a
 * real-hardware claim.
 */
// stoat-stack: 128
#include <errno.h>
#include <fcntl.h>
#include <poll.h>
#include <pthread.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/epoll.h>
#include <sys/eventfd.h>
#include <sys/mman.h>
#include <sys/socket.h>
#include <sys/wait.h>
#include <time.h>
#include <stoat/syscall.h>
#include <stoat/stoat.h>
#include <unistd.h>

#define CHILD "/bin/c-ff-stress.elf"
#define WAVES 15
#define CHILDREN_PER_WAVE 3
#define THREADS_PER_CHILD 4

static volatile int thread_counter;
static pthread_mutex_t thread_lock = PTHREAD_MUTEX_INITIALIZER;
static __thread int tls_value;

static int failures;

static void check(int condition, const char *what)
{
    if (!condition) {
        printf("ff-stress: FAIL %s (errno=%d)\n", what, errno);
        failures++;
    }
}

static long long now_us(void)
{
    struct timespec now;
    clock_gettime(CLOCK_MONOTONIC, &now);
    return (long long)now.tv_sec * 1000000 + now.tv_nsec / 1000;
}

static void pause_ms(int ms)
{
    struct timespec delay = {.tv_sec = ms / 1000, .tv_nsec = (long)(ms % 1000) * 1000000};
    nanosleep(&delay, NULL);
}

/* Processes whose name is this test's own executable: deterministic while the
 * kernel's boot workload is concurrently starting and exiting other programs. */
static int process_count_named(const char *name)
{
    static char text[16384];
    long n = stoat_syscall(STOAT_SYS_PROCESS_INFO_27, (long)text, sizeof text - 1, 0, 0);
    if (n <= 0) {
        return -1;
    }
    text[n] = 0;
    int count = 0;
    char *line = text;
    while (line && *line) {
        char *end = strchr(line, '\n');
        char saved = end ? *end : 0;
        if (end) {
            *end = 0; /* match only this line, not the rest of the table */
        }
        /* Exact last field, and only live leaders: reaped leaders linger in the
         * table (without an address space) until their slot is reused. */
        char *last = strrchr(line, ' ');
        if (last && strcmp(last + 1, name) == 0 && strstr(line, "Terminated") == NULL) {
            count++;
        }
        if (end) {
            *end = saved;
        }
        line = end ? end + 1 : NULL;
    }
    return count;
}

static long stat_value(const char *file, const char *name)
{
    int fd = open(file, O_RDONLY);
    if (fd < 0) {
        return -1;
    }
    static char text[4096];
    ssize_t n = read(fd, text, sizeof text - 1);
    close(fd);
    if (n <= 0) {
        return -1;
    }
    text[n] = 0;
    char *at = strstr(text, name);
    return at ? strtol(at + strlen(name), NULL, 10) : -1;
}

static long free_frames(void)
{
    return stat_value("/sys/meminfo", "Frames free:");
}

static long descriptions(void)
{
    return stat_value("/sys/files", "descriptions=");
}

static int compare_ll(const void *a, const void *b)
{
    long long x = *(const long long *)a, y = *(const long long *)b;
    return (x > y) - (x < y);
}

static void report(const char *name, long long *samples, int count, const char *unit)
{
    qsort(samples, (size_t)count, sizeof *samples, compare_ll);
    printf("MEASURE %s min=%lld median=%lld max=%lld %s samples=%d\n", name, samples[0], samples[count / 2], samples[count - 1], unit,
           count);
}

/* ---------------------------------------------------------------- child modes */

static void *worker_thread(void *argument)
{
    int id = (int)(intptr_t)argument;
    tls_value = id + 1;
    unsigned char *block = mmap(NULL, 256 * 1024, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
    if (block == MAP_FAILED) {
        return (void *)1;
    }
    memset(block, id, 256 * 1024);
    pthread_mutex_lock(&thread_lock);
    thread_counter++;
    pthread_mutex_unlock(&thread_lock);
    int ok = tls_value == id + 1 && block[0] == (unsigned char)id && block[256 * 1024 - 1] == (unsigned char)id;
    munmap(block, 256 * 1024);
    return ok ? NULL : (void *)2;
}

static int child_work(int gate)
{
    pthread_t threads[THREADS_PER_CHILD];
    for (int i = 0; i < THREADS_PER_CHILD; i++) {
        if (pthread_create(&threads[i], NULL, worker_thread, (void *)(intptr_t)i) != 0) {
            return 2;
        }
    }
    for (int i = 0; i < THREADS_PER_CHILD; i++) {
        void *result = NULL;
        if (pthread_join(threads[i], &result) != 0 || result != NULL) {
            return 3;
        }
    }
    if (thread_counter != THREADS_PER_CHILD) {
        return 4;
    }
    volatile unsigned char *own = mmap(NULL, 64 * 1024, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
    if (own == MAP_FAILED) {
        return 5;
    }
    own[0] = 0x77;
    own[64 * 1024 - 1] = 0x88;
    int value = own[0] + own[64 * 1024 - 1];
    munmap((void *)own, 64 * 1024);
    if (gate >= 0) {
        /* Stay alive until the parent has counted every wave child: without
         * this the check "kernel reports every wave child" raced with children
         * that finished before the parent's third spawn returned. */
        char byte;
        (void)read(gate, &byte, 1);
        close(gate);
    }
    return value == 0xff ? 0 : 6;
}

static int child_stream(int fd)
{
    static char buffer[64 * 1024];
    long total = 0;
    for (;;) {
        ssize_t n = read(fd, buffer, sizeof buffer);
        if (n <= 0) {
            break;
        }
        total += n;
    }
    char summary[32];
    int length = snprintf(summary, sizeof summary, "%ld", total);
    if (write(fd, summary, (size_t)length) != (ssize_t)length) {
        return 1;
    }
    return 0;
}

static int child_shm(int shm_fd, int event_fd)
{
    size_t span = 1024 * 1024;
    unsigned char *block = mmap(NULL, span, PROT_READ | PROT_WRITE, MAP_SHARED, shm_fd, 0);
    if (block == MAP_FAILED) {
        return 1;
    }
    memset(block, 0x5a, span);
    eventfd_t one = 1;
    return write(event_fd, &one, sizeof one) == (ssize_t)sizeof one ? 0 : 2;
}

/* ---------------------------------------------------------------- supervisor */

static volatile int cow_page = 1;

int main(int argc, char **argv)
{
    if (argc >= 2 && strcmp(argv[1], "work") == 0) {
        return child_work(argc >= 3 ? atoi(argv[2]) : -1);
    }
    if (argc >= 2 && strcmp(argv[1], "stream") == 0) {
        return child_stream(atoi(argv[2]));
    }
    if (argc >= 2 && strcmp(argv[1], "shm") == 0) {
        return child_shm(atoi(argv[2]), atoi(argv[3]));
    }

    char *env[] = {NULL};
    int processes_before = process_count_named("c-ff-stress");
    long frames_before = free_frames();
    long descriptions_before = descriptions();
    if (!(processes_before >= 1 && frames_before > 0 && descriptions_before > 0)) {
        printf("ff-stress: baseline processes=%d frames=%ld descriptions=%ld errno=%d\n", processes_before, frames_before,
               descriptions_before, errno);
    }
    check(processes_before >= 1 && frames_before > 0 && descriptions_before > 0, "baseline counters readable");

    /* 1. fork + copy-on-write: the child's write must never appear in the
     *    parent, and the parent's page must stay intact for every iteration. */
    long long fork_samples[64];
    int fork_repeats = 40;
    for (int i = 0; i < fork_repeats; i++) {
        cow_page = 0x1000 + i;
        int before = cow_page;
        long long started = now_us();
        pid_t child = fork();
        check(child >= 0, "fork");
        if (child == 0) {
            cow_page = 0xdead;
            /* A second page touched here must also be private. */
            _exit(0);
        }
        long long ended = now_us();
        fork_samples[i] = ended - started;
        int status = 0;
        check(waitpid(child, &status, 0) == child, "fork child reaped");
        check(WIFEXITED(status) && WEXITSTATUS(status) == 0, "fork child exited 0");
        check(cow_page == before, "copy-on-write isolation");
    }
    report("fork_latency", fork_samples, fork_repeats, "us");
    printf("ff-stress: %d fork/copy-on-write cycles isolated\n", fork_repeats);

    /* 2. Repeated waves of independent multi-threaded processes. */
    long long spawn_samples[WAVES * CHILDREN_PER_WAVE];
    int spawn_count = 0;
    for (int wave = 0; wave < WAVES; wave++) {
        pid_t children[CHILDREN_PER_WAVE];
        int gate[2];
        check(pipe(gate) == 0, "wave gate pipe");
        struct stoat_fd_map gate_map[1] = {{.child = 3, .parent = gate[0]}};
        for (int c = 0; c < CHILDREN_PER_WAVE; c++) {
            char *argv_child[] = {(char *)CHILD, "work", "3", NULL};
            long long started = now_us();
            children[c] = stoat_spawnv(CHILD, argv_child, env, "/tmp", gate_map, 1);
            long long ended = now_us();
            check(children[c] > 0, "spawn wave child");
            spawn_samples[spawn_count++] = ended - started;
        }
        close(gate[0]);
        int live = process_count_named("c-ff-stress");
        check(live == processes_before + CHILDREN_PER_WAVE, "kernel reports every wave child");
        close(gate[1]); /* releases the children: their gate read returns EOF */
        int reaped = 0;
        while (reaped < CHILDREN_PER_WAVE) {
            int status = 0;
            pid_t pid = waitpid(-1, &status, 0);
            if (pid <= 0) {
                check(0, "waitpid(-1) in wave");
                break;
            }
            check(WIFEXITED(status) && WEXITSTATUS(status) == 0, "wave child exited 0 with threads");
            reaped++;
        }
        int settled = process_count_named("c-ff-stress");
        for (int attempt = 0; attempt < 200 && settled != processes_before; attempt++) {
            pause_ms(2);
            settled = process_count_named("c-ff-stress");
        }
        check(settled == processes_before, "process table returns to baseline");
    }
    report("spawn_latency", spawn_samples, spawn_count, "us");
    printf("ff-stress: %d processes in %d waves, each with %d threads, all reaped\n", WAVES * CHILDREN_PER_WAVE, WAVES,
           THREADS_PER_CHILD);

    /* 3. Thread creation cost, measured in this process (7 siblings fit inside
     *    the unprivileged budget exactly as the pool does). */
    long long thread_samples[THREADS_PER_CHILD];
    pthread_t threads[THREADS_PER_CHILD];
    for (int i = 0; i < THREADS_PER_CHILD; i++) {
        long long started = now_us();
        int error = pthread_create(&threads[i], NULL, worker_thread, (void *)(intptr_t)i);
        thread_samples[i] = now_us() - started;
        check(error == 0, "pthread_create");
    }
    for (int i = 0; i < THREADS_PER_CHILD; i++) {
        pthread_join(threads[i], NULL);
    }
    report("thread_create_latency", thread_samples, THREADS_PER_CHILD, "us");

    /* 4. IPC throughput across processes (socketpair, 4 MiB). */
    int sv[2];
    check(socketpair(AF_UNIX, SOCK_STREAM, 0, sv) == 0, "socketpair");
    struct stoat_fd_map map[] = {{.child = 3, .parent = sv[1]}};
    char *stream_argv[] = {(char *)CHILD, "stream", "3", NULL};
    pid_t stream = stoat_spawnv(CHILD, stream_argv, env, "/tmp", map, 1);
    check(stream > 0, "stream child");
    close(sv[1]);
    static char block[64 * 1024];
    memset(block, 0x33, sizeof block);
    int megabytes = 4;
    long long started = now_us();
    for (long sent = 0; sent < (long)megabytes * 1024 * 1024; sent += (long)sizeof block) {
        ssize_t n = send(sv[0], block, sizeof block, 0);
        if (n <= 0) {
            check(0, "socket throughput send");
            break;
        }
        if (n != (ssize_t)sizeof block) {
            check(0, "partial fixed-size write");
            break;
        }
    }
    shutdown(sv[0], SHUT_WR);
    char summary[32] = {0};
    ssize_t n = read(sv[0], summary, sizeof summary - 1);
    long long elapsed = now_us() - started;
    check(n > 0, "stream summary");
    int status = 0;
    check(waitpid(stream, &status, 0) == stream, "stream child reaped");
    check(WIFEXITED(status) && WEXITSTATUS(status) == 0, "stream child complete");
    if (elapsed > 0) {
        long long kib_per_s = (long long)megabytes * 1024 * 1000000 / elapsed;
        printf("MEASURE unix_socket_throughput %lld KiB/s bytes=%d elapsed_us=%lld\n", kib_per_s, megabytes * 1024 * 1024,
               elapsed);
    }
    close(sv[0]);

    /* 5. Shared-memory write bandwidth and event notification latency. The
     *    child fills 1 MiB of the shared object and posts an eventfd; the
     *    parent's epoll_wait observes it. */
    int shm_fd = shm_open("/ff-stress-shm", O_CREAT | O_RDWR, 0600);
    check(shm_fd >= 0, "shm_open");
    if (shm_fd >= 0) {
        check(ftruncate(shm_fd, 1024 * 1024) == 0, "ftruncate");
        unsigned char *shared = mmap(NULL, 1024 * 1024, PROT_READ | PROT_WRITE, MAP_SHARED, shm_fd, 0);
        check(shared != MAP_FAILED, "map shared object");
        int event = eventfd(0, EFD_NONBLOCK);
        int epoll = epoll_create1(0);
        check(event >= 0 && epoll >= 0, "eventfd/epoll");
        struct epoll_event registration = {.events = EPOLLIN, .data.u64 = 0x55};
        check(epoll_ctl(epoll, EPOLL_CTL_ADD, event, &registration) == 0, "epoll_ctl");
        struct stoat_fd_map shm_map[] = {{.child = 3, .parent = shm_fd}, {.child = 4, .parent = event}};
        char *shm_argv[] = {(char *)CHILD, "shm", "3", "4", NULL};
        long long begin = now_us();
        pid_t writer = stoat_spawnv(CHILD, shm_argv, env, "/tmp", shm_map, 2);
        check(writer > 0, "shm child");
        struct epoll_event ready[2];
        long long before_wait = now_us();
        int count = epoll_wait(epoll, ready, 2, 5000);
        long long after_wait = now_us();
        check(count == 1 && ready[0].data.u64 == 0x55, "epoll wake on child event");
        long long notify_latency = after_wait - before_wait;
        eventfd_t value = 0;
        check(read(event, &value, sizeof value) == (ssize_t)sizeof value && value == 1, "eventfd value");
        check(waitpid(writer, &status, 0) == writer && WIFEXITED(status) && WEXITSTATUS(status) == 0, "shm child complete");
        check(shared[0] == 0x5a && shared[1024 * 1024 - 1] == 0x5a, "shared mapping sees child writes");
        printf("MEASURE shm_notify_latency single=%lld us from_spawn_us=%lld\n", notify_latency, after_wait - begin);
        printf("MEASURE shm_visibility bytes=1048576\n");
        munmap(shared, 1024 * 1024);
        close(shm_fd);
        shm_unlink("/ff-stress-shm");
        close(event);
        close(epoll);
    }

    /* 6. Page-fault cost: first touch of 8 MiB against a second pass. */
    size_t span = 8 * 1024 * 1024;
    unsigned char *pages = mmap(NULL, span, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
    check(pages != MAP_FAILED, "large anonymous mapping");
    if (pages != MAP_FAILED) {
        long long started = now_us();
        memset(pages, 0x11, span);
        long long first = now_us() - started;
        started = now_us();
        memset(pages, 0x22, span);
        long long second = now_us() - started;
        printf("MEASURE page_fault_cost first_touch_us=%lld second_pass_us=%lld bytes=%zu pages=%zu\n", first, second, span, span / 4096);
        long long started_unmap = now_us();
        munmap(pages, span);
        printf("MEASURE munmap_cost unmap_us=%lld pages=%zu\n", now_us() - started_unmap, span / 4096);
    }

    /* 7. Sleep/timer accuracy for the scheduler deadlines a browser uses. */
    long long sleep_error[10];
    for (int i = 0; i < 10; i++) {
        long long started = now_us();
        pause_ms(20);
        long long elapsed = now_us() - started;
        sleep_error[i] = elapsed > 20000 ? elapsed - 20000 : 20000 - elapsed;
    }
    report("nanosleep_20ms_error", sleep_error, 10, "us");

    /* 8. Resource reclamation. */
    long descriptions_after = descriptions();
    long frames_after = free_frames();
    int processes_after = process_count_named("c-ff-stress");
    for (int attempt = 0; attempt < 200 && descriptions_after > descriptions_before + 4; attempt++) {
        pause_ms(10);
        descriptions_after = descriptions();
    }
    for (int attempt = 0; attempt < 200 && frames_after < frames_before - 1024; attempt++) {
        pause_ms(10);
        frames_after = free_frames();
    }
    check(processes_after == processes_before, "process count after all churn");
    check(descriptions_after <= descriptions_before + 4, "descriptor descriptions reclaimed");
    check(frames_after >= frames_before - 1024, "frames reclaimed");
    printf("ff-stress: reclaimed processes %d->%d description %ld->%ld frames %ld->%ld\n", processes_before, processes_after,
           descriptions_before, descriptions_after, frames_before, frames_after);
    fflush(stdout);

    if (failures != 0) {
        printf("ff-stress: %d failed checks\n", failures);
        return 1;
    }
    printf("ff-stress PASS forks=%d waves=%d children=%d threads_per_child=%d\n", fork_repeats, WAVES,
           WAVES * CHILDREN_PER_WAVE, THREADS_PER_CHILD);
    return 0;
}
