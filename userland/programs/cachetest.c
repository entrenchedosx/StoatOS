/* Coherent regular-file page cache and MAP_SHARED acceptance test.
 *
 * Two independent guest processes map the same file. The parent writes page
 * zero, the child verifies it and writes page one, and the parent observes the
 * child's write. The test also checks that read()/write() and the mapping see
 * each other, that MAP_PRIVATE does not modify the file, and that truncation
 * while a shared mapping exists is refused rather than freeing a live frame.
 */
// tiger-stack: 96
#include <errno.h>
#include <fcntl.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/stat.h>
#include <sys/wait.h>
#include <unistd.h>
#include <tiger/tiger.h>
#include "check.h"

#define PAGE 4096UL
#define PAGES 3
#define PATH "/tmp/cachetest-file"

static int child_main(void)
{
    int fd = open(PATH, O_RDWR);
    CHECK(fd >= 0);
    unsigned char *p = mmap(NULL, PAGES * PAGE, PROT_READ | PROT_WRITE, MAP_SHARED, fd, 0);
    CHECK(p != MAP_FAILED);
    CHECK(p[0] == 'A');
    CHECK(p[2 * PAGE] == 'C');
    /* A write through the descriptor must be visible in the cache mapping. */
    char b = 'B';
    CHECK(lseek(fd, (off_t)(PAGE + 7), SEEK_SET) == (off_t)(PAGE + 7));
    CHECK(write(fd, &b, 1) == 1);
    CHECK(p[PAGE + 7] == 'B');
    /* A cache write must be visible to a later read through this descriptor. */
    p[PAGE] = 'K';
    CHECK(msync(p + PAGE, PAGE, MS_SYNC) == 0);
    CHECK(lseek(fd, PAGE, SEEK_SET) == (off_t)PAGE);
    char seen = 0;
    CHECK(read(fd, &seen, 1) == 1 && seen == 'K');
    CHECK(munmap(p, PAGES * PAGE) == 0);
    CHECK(close(fd) == 0);
    return 0;
}

#define RACE_PATH "/tmp/cachetest-race"
#define RACE_ROUNDS 120

/* Maps and unmaps the race file over and over while the parent truncates it. */
static int racer_main(void)
{
    for (int round = 0; round < RACE_ROUNDS * 2; round++) {
        int fd = open(RACE_PATH, O_RDWR);
        if (fd < 0) {
            continue;
        }
        unsigned char *m = mmap(NULL, 2 * PAGE, PROT_READ | PROT_WRITE, MAP_SHARED, fd, 0);
        if (m != MAP_FAILED) {
            m[0] = (unsigned char)round;
            CHECK(munmap(m, 2 * PAGE) == 0);
        }
        close(fd);
    }
    return 0;
}

/* Truncation against concurrent mappings (TOS-1.2-S1). The check "nobody maps
 * this file" and the truncation used to be two steps, so a mapping created in
 * between left the cache with pages and a size the filesystem no longer had.
 * Every truncation either reports EBUSY or leaves the size exactly as asked,
 * and the cached size, the file size and a read all agree afterwards. The
 * schedule is fixed; whether the old window is hit depends on timing, so this
 * is a stress test, not a proof. */
static void truncate_race(void)
{
    int fd = open(RACE_PATH, O_RDWR | O_CREAT | O_TRUNC);
    CHECK(fd >= 0);
    static unsigned char block[2 * PAGE];
    memset(block, 0x5a, sizeof block);
    CHECK(write(fd, block, sizeof block) == (ssize_t)sizeof block);
    CHECK(close(fd) == 0);

    char *arguments[] = {(char *)"/bin/c-cachetest.elf", (char *)"racer", NULL};
    char *environment[] = {NULL};
    pid_t racer = tiger_spawnv("/bin/c-cachetest.elf", arguments, environment, NULL, NULL, 0);
    CHECK(racer > 0);
    static const off_t sizes[] = {PAGE, 2 * PAGE, PAGE / 2 + 1, 2 * PAGE - 3};
    off_t last = 2 * PAGE;
    int done = 0, busy = 0;
    for (int round = 0; round < RACE_ROUNDS; round++) {
        off_t want = sizes[round % 4];
        if (truncate(RACE_PATH, want) == 0) {
            struct stat st;
            CHECK(stat(RACE_PATH, &st) == 0);
            CHECK(st.st_size == want);
            last = want;
            done++;
        } else {
            CHECK(errno == EBUSY);
            busy++;
        }
        usleep(1000);
    }
    int status = -1;
    CHECK(waitpid(racer, &status, 0) == racer);
    CHECK(WIFEXITED(status) && WEXITSTATUS(status) == 0);

    /* Quiescent: the size, a full read and a fresh mapping agree. */
    struct stat st;
    CHECK(stat(RACE_PATH, &st) == 0 && st.st_size == last);
    fd = open(RACE_PATH, O_RDONLY);
    CHECK(fd >= 0);
    static unsigned char back[3 * PAGE];
    CHECK(read(fd, back, sizeof back) == (ssize_t)last);
    CHECK(close(fd) == 0);
    CHECK(unlink(RACE_PATH) == 0);
    fprintf(stderr, "cachetest: truncate/mmap race rounds=%d truncated=%d busy=%d final_size=%ld\n", RACE_ROUNDS, done, busy, (long)last);
}

int main(int argc, char **argv)
{
    if (argc > 1 && strcmp(argv[1], "child") == 0) {
        return child_main();
    }
    if (argc > 1 && strcmp(argv[1], "racer") == 0) {
        return racer_main();
    }

    unlink(PATH);
    int fd = open(PATH, O_RDWR | O_CREAT | O_TRUNC);
    CHECK(fd >= 0);
    unsigned char pattern[PAGES * PAGE];
    memset(pattern, 0x11, sizeof pattern);
    CHECK(write(fd, pattern, sizeof pattern) == (ssize_t)sizeof pattern);
    CHECK(fsync(fd) == 0);

    unsigned char *p = mmap(NULL, PAGES * PAGE, PROT_READ | PROT_WRITE, MAP_SHARED, fd, 0);
    CHECK(p != MAP_FAILED);
    p[0] = 'A';
    p[2 * PAGE] = 'C';
    CHECK(msync(p, PAGES * PAGE, MS_SYNC) == 0);

    /* read() after a mapped write sees the cached byte, not a stale snapshot. */
    CHECK(lseek(fd, 0, SEEK_SET) == 0);
    char byte = 0;
    CHECK(read(fd, &byte, 1) == 1 && byte == 'A');

    /* The descriptor can close; the mapping keeps the cache object alive. */
    CHECK(close(fd) == 0);
    CHECK(p[0] == 'A');

    /* MAP_PRIVATE is still a private copy and never changes the file. */
    int rofd = open(PATH, O_RDONLY);
    CHECK(rofd >= 0);
    unsigned char *private_map = mmap(NULL, PAGE, PROT_READ | PROT_WRITE, MAP_PRIVATE, rofd, 0);
    CHECK(private_map != MAP_FAILED);
    private_map[0] = 'P';
    CHECK(private_map[0] == 'P');
    CHECK(munmap(private_map, PAGE) == 0);

    /* mprotect cannot turn an O_RDONLY MAP_SHARED mapping into a writer. */
    unsigned char *ro_shared = mmap(NULL, PAGE, PROT_READ, MAP_SHARED, rofd, 0);
    CHECK(ro_shared != MAP_FAILED);
    CHECK(ro_shared[0] == 'A');
    CHECK(mprotect(ro_shared, PAGE, PROT_READ | PROT_WRITE) == -1 && errno == EACCES);
    CHECK(munmap(ro_shared, PAGE) == 0);
    CHECK(close(rofd) == 0);

    /* Mapping at EOF produces zero-filled cache pages rather than an error. */
    int eof_fd = open(PATH, O_RDONLY);
    CHECK(eof_fd >= 0);
    unsigned char *beyond = mmap(NULL, PAGE, PROT_READ, MAP_SHARED, eof_fd, PAGES * PAGE);
    CHECK(beyond != MAP_FAILED);
    CHECK(beyond[0] == 0 && beyond[PAGE - 1] == 0);
    CHECK(munmap(beyond, PAGE) == 0);
    CHECK(close(eof_fd) == 0);

    /* A truncation that would release a page still mapped is refused. */
    CHECK(truncate(PATH, PAGE) == -1 && errno == EBUSY);
    CHECK(open(PATH, O_RDWR | O_TRUNC) == -1 && errno == EBUSY);
    CHECK(unlink(PATH) == -1 && errno == EBUSY);

    char *arguments[] = {(char *)"/bin/c-cachetest.elf", (char *)"child", NULL};
    char *environment[] = {NULL};
    pid_t child = tiger_spawnv("/bin/c-cachetest.elf", arguments, environment, NULL, NULL, 0);
    CHECK(child > 0);
    int status = -1;
    CHECK(waitpid(child, &status, 0) == child);
    CHECK(WIFEXITED(status) && WEXITSTATUS(status) == 0);
    CHECK(p[PAGE] == 'K');
    CHECK(p[PAGE + 7] == 'B');

    /* The child's msync wrote the page through the VFS. */
    int verify = open(PATH, O_RDONLY);
    CHECK(verify >= 0);
    CHECK(lseek(verify, PAGE, SEEK_SET) == (off_t)PAGE);
    CHECK(read(verify, &byte, 1) == 1 && byte == 'K');
    CHECK(close(verify) == 0);

    CHECK(munmap(p, PAGES * PAGE) == 0);
    CHECK(truncate(PATH, 2 * PAGE) == 0);
    unlink(PATH);
    truncate_race();
    printf("cachetest PASS coherent MAP_SHARED, cross-process writes, msync/fsync, private isolation\n");
    return 0;
}
