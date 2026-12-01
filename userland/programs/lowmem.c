/*
 * Runs the machine out of physical memory from user space.
 *
 * ABI 1.5 anononymous reservations are lazy, so the failure at exhaustion is
 * the kernel terminating the process that faults while committing a page
 * (status 137), not an ENOMEM return from mmap. This program starts hogs that
 * reserve and touch 1 MiB chunks, waits for one to be killed at the low-water
 * mark, checks that the kernel, its services and process creation still behave
 * (a refusal is clean ENOMEM), then kills and reaps the rest and verifies that
 * every frame comes back.
 */
#include "check.h"
#include <fcntl.h>
#include <signal.h>
#include <stdint.h>
#include <sys/wait.h>
#include <stoat/stoat.h>
#include <unistd.h>

#define CHUNK (1024 * 1024)
#define MAX_CHUNKS 80
#define MAX_HOGS 24
/* Stop recruiting hogs once this few frames (12 MiB) remain; the last hog and
 * this process then eat into the kernel's reserve. */
#define LOW_WATER 3000

static void *chunks[MAX_CHUNKS];

/* Free page frames from /sys/meminfo. It uses no heap: it must keep working
 * while the heap cannot grow. */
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

/* The kernel's lowest free-frame count since boot, from /sys/memory. The
 * address space of the killed hog may be reclaimed before this process reads
 * the pipe, so "free frames now" can already have recovered; the low-water
 * mark records that the reserve really was reached. */
static long low_water_frames(void)
{
    int fd = open("/sys/memory", O_RDONLY);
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
    const char *line = strstr(text, "frames_min_free=");
    long frames = -1;
    if (!line || sscanf(line, "frames_min_free=%ld", &frames) != 1) {
        return -1;
    }
    return frames;
}

/* Allocates until the allocator refuses; returns the megabytes held. */
static int take_everything(void)
{
    int held = 0;
    for (; held < MAX_CHUNKS; held++) {
        chunks[held] = malloc(CHUNK);
        if (!chunks[held]) {
            break;
        }
        memset(chunks[held], held + 1, CHUNK); /* the pages are real, not just promised */
    }
    return held;
}

static int hog(void)
{
    int held = take_everything();
    printf("hog: held %d MiB errno=%d\n", held, errno);
    fflush(stdout);
    for (;;) {
        sleep(1); /* until killed */
    }
}

int main(int argc, char **argv)
{
    if (argc > 1 && strcmp(argv[1], "hog") == 0) {
        return hog();
    }
    if (argc > 1 && strcmp(argv[1], "sleeper") == 0) {
        printf("ready\n");
        fflush(stdout);
        for (;;) {
            sleep(1); /* until killed */
        }
    }
    long frames_before = free_frames();
    CHECK(frames_before > 0);

    pid_t hogs[MAX_HOGS];
    int pipes[MAX_HOGS];
    int hog_count = 0;
    int oom = 0;
    pid_t oom_pid = -1;
    long frames_low = frames_before;
    char *hog_argv[] = {"c-lowmem", "hog", NULL};
    char *no_environment[] = {NULL};
    while (hog_count < MAX_HOGS && free_frames() > LOW_WATER) {
        int p[2];
        CHECK(pipe(p) == 0);
        struct stoat_fd_map map = {.child = 1, .parent = p[1]};
        pid_t pid = stoat_spawnv("/bin/c-lowmem.elf", hog_argv, no_environment, NULL, &map, 1);
        close(p[1]);
        if (pid < 0) {
            close(p[0]);
            CHECK(errno == ENOMEM); /* the only acceptable reason to stop early */
            break;
        }
        char line[64] = {0};
        ssize_t n = read(p[0], line, sizeof line - 1);
        if (n > 0) {
            /* It took what it could and is now sleeping. */
            hogs[hog_count] = pid;
            pipes[hog_count] = p[0];
            hog_count++;
            continue;
        }
        CHECK(n == 0); /* end of file: the hog died before it could report */
        frames_low = low_water_frames();
        close(p[0]);
        oom = 1;
        oom_pid = pid;
        break;
    }

    if (oom) {
        printf("lowmem: %d hog processes, one OOM-killed; free frames %ld -> low-water %ld\n", hog_count, frames_before, frames_low);
    } else {
        frames_low = free_frames();
        printf("lowmem: %d hog processes; free frames %ld -> %ld (no OOM at this size)\n", hog_count, frames_before, frames_low);
    }
    fflush(stdout);
    CHECK(frames_low > 0);
    CHECK(!oom || frames_low <= 1024); /* the machine really was at the kernel's reserve */


    /* Ordinary kernel services keep working with no frames to spare. */
    int fd = open("/etc/motd", O_RDONLY);
    CHECK(fd >= 0);
    char text[8];
    CHECK(read(fd, text, sizeof text) > 0 && close(fd) == 0);
    int p[2];
    CHECK(pipe(p) == 0 && write(p[1], "ok", 2) == 2 && read(p[0], text, 2) == 2 && close(p[0]) == 0 && close(p[1]) == 0);

    /* A refusal at the process limit must be ENOMEM, not a crash; at this
     * memory pressure the kernel's reserve may still allow one small process,
     * which is equally safe and is cleaned up here. */
    /* Two distinct cases, never satisfied by one another:
     * 1. natural exit: a short-lived child must finish by itself with status 0
     *    (no kill is sent, so 137 would be a failure);
     * 2. forced termination: a child that is proven alive by a ready handshake
     *    and then sleeps forever must end with exactly 137 after one kill. */
    char *hello_argv[] = {"c-hello", NULL};
    pid_t extra = stoat_spawnv("/bin/c-hello.elf", hello_argv, no_environment, NULL, NULL, 0);
    if (extra < 0) {
        CHECK(errno == ENOMEM);
    } else {
        int status = 0;
        CHECK(waitpid(extra, &status, 0) == extra && WEXITSTATUS(status) == 0);
    }
    char *sleeper_argv[] = {"c-lowmem", "sleeper", NULL};
    int sp[2];
    CHECK(pipe(sp) == 0);
    struct stoat_fd_map smap = {.child = 1, .parent = sp[1]};
    pid_t sleeper = stoat_spawnv("/bin/c-lowmem.elf", sleeper_argv, no_environment, NULL, &smap, 1);
    close(sp[1]);
    if (sleeper < 0) {
        CHECK(errno == ENOMEM);
    } else {
        char ready[8] = {0};
        CHECK(read(sp[0], ready, sizeof ready - 1) > 0 && strncmp(ready, "ready", 5) == 0); /* it is running */
        CHECK(kill(sleeper, 9) == 0);
        int status = 0;
        CHECK(waitpid(sleeper, &status, 0) == sleeper && WIFSIGNALED(status) && WTERMSIG(status) == SIGKILL);
    }
    close(sp[0]);

    /* A reservation larger than the arena limit fails cleanly even while the
     * machine is out of frames (no touch, so no OOM kill). */
    CHECK_NULL(malloc((size_t)1 << 40), ENOMEM);

    /* Give it all back. */
    if (oom) {
        int status = 0;
        CHECK(waitpid(oom_pid, &status, 0) == oom_pid && WIFSIGNALED(status) && WTERMSIG(status) == SIGKILL);
    }
    for (int i = 0; i < hog_count; i++) {
        stoat_syscall(STOAT_SYS_KILL_28, hogs[i], 0, 0, 0);
    }
    for (int i = 0; i < hog_count; i++) {
        int status = 0;
        CHECK(waitpid(hogs[i], &status, 0) == hogs[i] && WIFSIGNALED(status) && WTERMSIG(status) == SIGKILL);
        close(pipes[i]);
    }
    usleep(300000); /* the desktop reclaims the address spaces shortly after */
    long frames_after = free_frames();
    printf("lowmem: after release %ld frames free\n", frames_after);
    CHECK(frames_after >= frames_before - 64); /* everything but a few page tables came back */
    void *again = malloc(CHUNK);
    CHECK(again != NULL);
    free(again);
    char *exit_argv[] = {"c-exitcode", "0", NULL};
    pid_t child = stoat_spawnv("/bin/c-exitcode.elf", exit_argv, no_environment, NULL, NULL, 0);
    CHECK(child > 0); /* a new process can start again */
    int status = -1;
    CHECK(waitpid(child, &status, 0) == child && WEXITSTATUS(status) == 0);
    PASS("lowmem");
}
