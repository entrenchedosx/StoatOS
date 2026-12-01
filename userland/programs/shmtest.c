/* POSIX shared-memory acceptance test, run inside StoatOS.
 *
 * The parent creates a named object, sizes it with ftruncate, maps it, fills
 * it, and spawns a second process that opens the same name, maps the same
 * object, verifies the parent's bytes, writes its own, and increments a
 * counter 10000 times with a CPU atomic. The parent waits, verifies the child's
 * writes and the exact counter, then unlinks the name and checks that the
 * mapping still works after close() until munmap(), after which the object is
 * gone. A MAP_SHARED anonymous mapping is also exercised.
 */
// stoat-stack: 96
#include <errno.h>
#include <fcntl.h>
#include <signal.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/stat.h>
#include <sys/wait.h>
#include <stoat/stoat.h>
#include <unistd.h>
#include "check.h"

#define PAGE 4096UL
#define SIZE (3 * PAGE)
#define COUNTER_OFFSET (2 * PAGE)
#define NAME "/stoat-shm-test"

static int child_main(void)
{
    int fd = shm_open(NAME, O_RDWR, 0);
    CHECK(fd >= 0);
    unsigned char *p = mmap(NULL, SIZE, PROT_READ | PROT_WRITE, MAP_SHARED, fd, 0);
    CHECK(p != MAP_FAILED);
    /* The mapping must outlive the descriptor used to create it. */
    CHECK(close(fd) == 0);
    CHECK(p[0] == 'A');
    CHECK(p[PAGE - 1] == 'B');

    uint64_t *counter = (uint64_t *)(void *)(p + COUNTER_OFFSET);
    for (int i = 0; i < 10000; i++) {
        __atomic_fetch_add(counter, 1, __ATOMIC_SEQ_CST);
    }
    p[PAGE] = 'C';
    CHECK(munmap(p, SIZE) == 0);
    printf("shmtest: child saw the parent's bytes and wrote back\n");
    return 0;
}

int main(int argc, char **argv)
{
    if (argc > 1 && strcmp(argv[1], "child") == 0) {
        return child_main();
    }

    CHECK(shm_open(NAME, O_RDWR, 0) == -1 && errno == ENOENT);
    int fd = shm_open(NAME, O_CREAT | O_EXCL | O_RDWR, 0600);
    CHECK(fd >= 0);
    CHECK(ftruncate(fd, SIZE) == 0);
    struct stat info;
    CHECK(fstat(fd, &info) == 0 && info.st_size == (off_t)SIZE);

    unsigned char *p = mmap(NULL, SIZE, PROT_READ | PROT_WRITE, MAP_SHARED, fd, 0);
    CHECK(p != MAP_FAILED);
    p[0] = 'A';
    p[PAGE - 1] = 'B';
    p[PAGE] = 0;
    *(uint64_t *)(void *)(p + COUNTER_OFFSET) = 0;

    /* A shared object cannot be mapped as a private copy, and a writable
     * mapping needs a writable descriptor. */
    CHECK(mmap(NULL, PAGE, PROT_READ, MAP_PRIVATE, fd, 0) == MAP_FAILED && errno == EINVAL);
    int read_only = shm_open(NAME, O_RDONLY, 0);
    CHECK(read_only >= 0);
    CHECK(mmap(NULL, PAGE, PROT_READ | PROT_WRITE, MAP_SHARED, read_only, 0) == MAP_FAILED && errno == EACCES);
    CHECK(close(read_only) == 0);

    /* O_WRONLY means write-only: read() and mmap() must not hand back the
     * object through an access mode the caller did not request. */
    int write_only = shm_open(NAME, O_WRONLY, 0);
    CHECK(write_only >= 0);
    char inaccessible = 0;
    CHECK(read(write_only, &inaccessible, 1) == -1 && errno == EBADF);
    CHECK(mmap(NULL, PAGE, PROT_READ, MAP_SHARED, write_only, 0) == MAP_FAILED && errno == EBADF);
    CHECK(close(write_only) == 0);

    /* The child receives the shm descriptor as its fd 3. */
    char *arguments[] = {(char *)"/bin/c-shmtest.elf", (char *)"child", NULL};
    char *environment[] = {NULL};
    struct stoat_fd_map map = {.child = 3, .parent = fd};
    pid_t child = stoat_spawnv("/bin/c-shmtest.elf", arguments, environment, NULL, &map, 1);
    CHECK(child > 0);
    int status = -1;
    CHECK(waitpid(child, &status, 0) == child);
    CHECK(WIFEXITED(status) && WEXITSTATUS(status) == 0);
    CHECK(p[PAGE] == 'C');
    CHECK(*(uint64_t *)(void *)(p + COUNTER_OFFSET) == 10000);
    printf("shmtest: parent observed child result and counter=%llu\n",
           (unsigned long long)*(uint64_t *)(void *)(p + COUNTER_OFFSET));

    /* The name disappears at unlink; mappings and descriptors keep the object
     * alive until the last one is gone. */
    CHECK(shm_unlink(NAME) == 0);
    CHECK(shm_open(NAME, O_RDWR, 0) == -1 && errno == ENOENT);
    CHECK(close(fd) == 0);
    CHECK(p[0] == 'A' && p[PAGE] == 'C');
    CHECK(shm_unlink(NAME) == -1 && errno == ENOENT);
    CHECK(munmap(p, SIZE) == 0);
    CHECK(shm_open(NAME, O_RDWR, 0) == -1 && errno == ENOENT);

    /* MAP_SHARED|MAP_ANONYMOUS is a real shared object, not a private copy. */
    unsigned char *anonymous = mmap(NULL, 2 * PAGE, PROT_READ | PROT_WRITE, MAP_SHARED | MAP_ANONYMOUS, -1, 0);
    CHECK(anonymous != MAP_FAILED);
    anonymous[0] = 7;
    anonymous[PAGE] = 9;
    CHECK(anonymous[0] == 7 && anonymous[PAGE] == 9);
    CHECK(munmap(anonymous, 2 * PAGE) == 0);

    printf("shmtest PASS named shared memory across processes, unlink lifetime, MAP_SHARED anonymous\n");
    return 0;
}
