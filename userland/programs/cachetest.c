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

int main(int argc, char **argv)
{
    if (argc > 1 && strcmp(argv[1], "child") == 0) {
        return child_main();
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
    printf("cachetest PASS coherent MAP_SHARED, cross-process writes, msync/fsync, private isolation\n");
    return 0;
}
