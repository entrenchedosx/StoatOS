/*
 * Runs the machine out of physical memory from user space.
 *
 * One process can map at most 64 MiB, which is less than the free memory of a
 * large virtual machine, so this program starts "hog" copies of itself until
 * the free frames are nearly gone. Then, with memory truly exhausted, it checks
 * that allocation fails with ENOMEM instead of taking the kernel down, that
 * other system calls keep working, that a new process cannot start (and fails
 * cleanly), and that killing the hogs gives everything back.
 */
#include "check.h"
#include <fcntl.h>
#include <stdint.h>
#include <sys/wait.h>
#include <tiger/tiger.h>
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

/* Single pages taken straight from the kernel to consume what is left. */
static long loose_pages[4096];
static int loose_count;

static void take_remaining_pages(void)
{
    while (loose_count < 4096) {
        long page = tiger_syscall(TIGER_SYS_ALLOC_10, 1, 0, 0, 0);
        if (page < 0) {
            break;
        }
        *(volatile char *)page = 1;
        loose_pages[loose_count++] = page;
    }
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
    long frames_before = free_frames();
    CHECK(frames_before > 0);

    pid_t hogs[MAX_HOGS];
    int pipes[MAX_HOGS];
    int hog_count = 0;
    char *hog_argv[] = {"c-lowmem", "hog", NULL};
    char *no_environment[] = {NULL};
    while (hog_count < MAX_HOGS && free_frames() > LOW_WATER) {
        int p[2];
        CHECK(pipe(p) == 0);
        struct tiger_fd_map map = {.child = 1, .parent = p[1]};
        pid_t pid = tiger_spawnv("/bin/c-lowmem.elf", hog_argv, no_environment, NULL, &map, 1);
        close(p[1]);
        if (pid < 0) {
            close(p[0]);
            CHECK(errno == ENOMEM); /* the only acceptable reason to stop early */
            break;
        }
        char line[64] = {0};
        CHECK(read(p[0], line, sizeof line - 1) > 0); /* it reports once it has taken what it could */
        hogs[hog_count] = pid;
        pipes[hog_count] = p[0];
        hog_count++;
    }

    long frames_low = free_frames();
    int held = take_everything();
    take_remaining_pages();
    long frames_exhausted = free_frames();
    printf("lowmem: %d hog processes, then %d MiB here; free frames %ld -> %ld -> %ld\n", hog_count, held, frames_before, frames_low,
           frames_exhausted);
    fflush(stdout);
    CHECK(frames_exhausted >= 0);
    CHECK(frames_exhausted <= 520); /* the machine really is out of memory: only the kernel's reserve is left */

    /* Memory is exhausted: every limit must be an error, not a crash. */
    CHECK_NULL(malloc(CHUNK), ENOMEM);
    void *small = malloc(64); /* may or may not fit; either way it must not fault */
    free(small);
    char *hello_argv[] = {"c-hello", NULL};
    CHECK_FAILS(tiger_spawnv("/bin/c-hello.elf", hello_argv, no_environment, NULL, NULL, 0), ENOMEM);
    int fd = open("/etc/motd", O_RDONLY); /* ordinary kernel services keep working */
    CHECK(fd >= 0);
    char text[8];
    CHECK(read(fd, text, sizeof text) > 0 && close(fd) == 0);
    int p[2];
    CHECK(pipe(p) == 0 && write(p[1], "ok", 2) == 2 && read(p[0], text, 2) == 2 && close(p[0]) == 0 && close(p[1]) == 0);
    for (int i = 0; i < held; i++) {
        CHECK(((unsigned char *)chunks[i])[0] == (unsigned char)(i + 1));
        CHECK(((unsigned char *)chunks[i])[CHUNK - 1] == (unsigned char)(i + 1));
    }

    /* Give it all back. */
    for (int i = 0; i < held; i++) {
        free(chunks[i]);
    }
    for (int i = 0; i < loose_count; i++) {
        CHECK(tiger_syscall(TIGER_SYS_FREE_15, loose_pages[i], 1, 0, 0) == 0);
    }
    for (int i = 0; i < hog_count; i++) {
        tiger_syscall(TIGER_SYS_KILL_28, hogs[i], 0, 0, 0);
    }
    for (int i = 0; i < hog_count; i++) {
        int status = 0;
        CHECK(waitpid(hogs[i], &status, 0) == hogs[i] && WEXITSTATUS(status) == 137);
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
    pid_t child = tiger_spawnv("/bin/c-exitcode.elf", exit_argv, no_environment, NULL, NULL, 0);
    CHECK(child > 0); /* a new process can start again */
    int status = -1;
    CHECK(waitpid(child, &status, 0) == child && WEXITSTATUS(status) == 0);
    PASS("lowmem");
}
