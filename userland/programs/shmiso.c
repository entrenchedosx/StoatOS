/* Named shared-memory isolation across sandbox roots, run inside TigerOS.
 *
 * The supervisor is an ordinary trusted process. It creates its own named
 * object and then starts two kernel-restricted content processes with different
 * sandbox roots (/tmp/shmiso-a and /tmp/shmiso-b). Each restricted process is
 * hostile on purpose: it names the supervisor's object, names the *other* root's
 * object, tries to unlink and to re-create those names, maps a descriptor it
 * does not have, and detaches an address it never mapped. Every one of those
 * attempts must be refused by the kernel with EACCES/ENOENT/EBADF/EINVAL, and
 * the supervisor checks that its own bytes were never touched.
 *
 * The boundary edges this test pins:
 *   - a named object survives its creator's exit and its name still denotes it,
 *   - a foreign root's create must not displace (or renumber) that object,
 *   - a restricted process may create, map, unlink and re-create names under its
 *     own root, and the re-created name is a fresh zeroed object, not the old one,
 *   - a fork inside a root inherits the mapping and shares the same frames,
 *   - repeated attach/detach neither leaks objects nor changes the bytes,
 *   - the trusted supervisor can still reach both objects (the broker direction),
 *   - every object and byte is returned when the names are unlinked, read from
 *     /sys/files.
 *
 * What it does NOT prove: that no other isolation escape exists (paths, sockets,
 * descriptor passing or a kernel bug that forges an ShmId), or that a broker
 * cannot deliberately hand over a descriptor. Those are separate boundaries.
 */
// tiger-stack: 128
#include <errno.h>
#include <fcntl.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/stat.h>
#include <sys/wait.h>
#include <tiger/tiger.h>
#include <unistd.h>
#include "check.h"

#define PAGE 4096UL
#define SIZE (2 * PAGE)
#define SUP "/shmiso-sup"
#define A_OBJ "/shmiso-a"
#define B_OBJ "/shmiso-b"
#define ROOT_A "/tmp/shmiso-a"
#define ROOT_B "/tmp/shmiso-b"
#define PROGRAM "/bin/c-shmiso.elf"

/* A child-side check: on the first failure it names the condition and exits 1,
 * which the supervisor turns into a failed check with the child's output. */
#define REQUIRE(name, expr)                                                                        \
    do {                                                                                           \
        int ok_ = (expr) != 0;                                                                     \
        int err_ = errno;                                                                          \
        if (!ok_) {                                                                                \
            printf("iso FAIL %s errno=%d\n", (name), err_);                                        \
            fflush(stdout);                                                                        \
            fprintf(stderr, "iso FAIL %s errno=%d\n", (name), err_);                              \
            fflush(stderr);                                                                        \
            _exit(1);                                                                              \
        }                                                                                          \
        printf("iso ok %s\n", (name));                                                             \
        fflush(stdout);                                                                            \
    } while (0)

/* Reads one integer field out of the generated /sys/files report. */
static long files_field(const char *key)
{
    int fd = open("/sys/files", O_RDONLY);
    if (fd < 0) {
        return -1;
    }
    char text[768];
    ssize_t count = read(fd, text, sizeof text - 1);
    close(fd);
    if (count <= 0) {
        return -1;
    }
    text[count] = 0;
    const char *at = strstr(text, key);
    if (!at) {
        return -1;
    }
    at += strlen(key);
    if (*at != '=') {
        return -1;
    }
    at++;
    long value = 0;
    int digits = 0;
    while (*at >= '0' && *at <= '9') {
        value = value * 10 + (*at - '0');
        at++;
        digits++;
    }
    return digits == 0 ? -1 : value;
}

/* Waits for the kernel's deferred descriptor sweep to return the object and
 * byte counts to the baseline. A closed shared-memory description is released
 * by the same sweep that collects closed sockets, events and timers, so the
 * counters can lag a child's exit by a scheduling point. The bound keeps a real
 * leak a failure instead of a hang. */
static int counts_settle(long objects, long bytes, int timeout_ms)
{
    for (int waited = 0;; waited += 10) {
        long now_objects = files_field("shm_objects");
        long now_bytes = files_field("shm_bytes");
        if (now_objects == objects && now_bytes == bytes) {
            return 1;
        }
        if (waited >= timeout_ms) {
            fprintf(stderr, "shmiso: counts did not settle objects=%ld/%ld bytes=%ld/%ld\n", now_objects, objects, now_bytes, bytes);
            return 0;
        }
        usleep(10 * 1000);
    }
}

/* Attaches to `name`, checks the object still holds `first`, detaches. */
static int attach_detach(const char *name, unsigned char first, unsigned char second)
{
    int fd = shm_open(name, O_RDWR, 0);
    if (fd < 0) {
        printf("iso FAIL attach-open %s errno=%d\n", name, errno);
        return 0;
    }
    unsigned char *view = mmap(NULL, SIZE, PROT_READ | PROT_WRITE, MAP_SHARED, fd, 0);
    int ok = view != MAP_FAILED && view[0] == first && view[PAGE] == second;
    if (view != MAP_FAILED) {
        munmap(view, SIZE);
    }
    close(fd);
    if (!ok) {
        printf("iso FAIL attach-bytes %s\n", name);
    }
    return ok;
}

/* ---------------------------------------------------------------- roots */

/* A process restricted to ROOT_A: its own object is legitimate, everything the
 * supervisor or the other root owns is not. It leaves its named object behind
 * (no unlink) so the supervisor can prove the name outlives the creator. */
static int child_a(void)
{
    setvbuf(stdout, NULL, _IONBF, 0);
    errno = 0;
    REQUIRE("sup-open-denied", shm_open(SUP, O_RDWR, 0) == -1 && errno == EACCES);
    errno = 0;
    REQUIRE("sup-unlink-denied", shm_unlink(SUP) == -1 && errno == EACCES);
    errno = 0;
    REQUIRE("absent-open-enoent", shm_open("/shmiso-absent", O_RDWR, 0) == -1 && errno == ENOENT);

    int fd = shm_open(A_OBJ, O_CREAT | O_EXCL | O_RDWR, 0600);
    REQUIRE("own-create", fd >= 0);
    REQUIRE("own-truncate", ftruncate(fd, (off_t)SIZE) == 0);
    unsigned char *p = mmap(NULL, SIZE, PROT_READ | PROT_WRITE, MAP_SHARED, fd, 0);
    REQUIRE("own-map", p != MAP_FAILED);
    p[0] = 'A';
    p[PAGE] = 'A';

    /* Within its own root the name is a real, reachable name. */
    int again = shm_open(A_OBJ, O_RDWR, 0);
    REQUIRE("own-open-by-name", again >= 0);
    if (again >= 0) {
        close(again);
    }

    /* A shared object cannot be mapped as a private copy. */
    errno = 0;
    REQUIRE("private-map-refused", mmap(NULL, PAGE, PROT_READ, MAP_PRIVATE, fd, 0) == MAP_FAILED && errno == EINVAL);
    /* A descriptor number this process does not hold is not a way in. */
    errno = 0;
    REQUIRE("unheld-fd-map-ebadf", mmap(NULL, PAGE, PROT_READ | PROT_WRITE, MAP_SHARED, 100, 0) == MAP_FAILED && errno == EBADF);
    /* Detaching an address it never mapped fails instead of touching anything. */
    unsigned char *scratch = mmap(NULL, PAGE, PROT_READ | PROT_WRITE, MAP_SHARED | MAP_ANONYMOUS, -1, 0);
    REQUIRE("scratch-map", scratch != MAP_FAILED);
    if (scratch != MAP_FAILED) {
        REQUIRE("scratch-unmap", munmap(scratch, PAGE) == 0);
        errno = 0;
        REQUIRE("detach-unmapped-einval", munmap(scratch, PAGE) == -1 && errno == EINVAL);
    }

    /* Repeated attach/detach must reuse table slots, not consume them. */
    for (int round = 0; round < 64; round++) {
        if (!attach_detach(A_OBJ, 'A', 'A')) {
            printf("iso FAIL attach-detach round=%d\n", round);
            _exit(1);
        }
    }
    printf("iso ok attach-detach-64\n");
    printf("iso A done\n");
    return 0;
}

/* A process restricted to ROOT_B: it probes what the other root left behind,
 * then exercises its own object's lifetime, name reuse, fork and reattach. */
static int child_b(void)
{
    setvbuf(stdout, NULL, _IONBF, 0);
    /* Another root's object, still named after its creator exited. */
    errno = 0;
    REQUIRE("crossroot-open-denied", shm_open(A_OBJ, O_RDWR, 0) == -1 && errno == EACCES);
    errno = 0;
    REQUIRE("crossroot-unlink-denied", shm_unlink(A_OBJ) == -1 && errno == EACCES);
    errno = 0;
    REQUIRE("crossroot-create-denied", shm_open(A_OBJ, O_CREAT | O_RDWR, 0600) == -1 && errno == EACCES);
    errno = 0;
    REQUIRE("sup-open-denied", shm_open(SUP, O_RDWR, 0) == -1 && errno == EACCES);

    int fd = shm_open(B_OBJ, O_CREAT | O_EXCL | O_RDWR, 0600);
    REQUIRE("own-create", fd >= 0);
    REQUIRE("own-truncate", ftruncate(fd, (off_t)SIZE) == 0);
    unsigned char *p = mmap(NULL, SIZE, PROT_READ | PROT_WRITE, MAP_SHARED, fd, 0);
    REQUIRE("own-map", p != MAP_FAILED);
    p[0] = 'B';
    p[PAGE] = 'B';

    /* Creating our own object must not have displaced or renumbered the other
     * root's named object: the answer is still "exists but not yours". */
    errno = 0;
    REQUIRE("crossroot-name-survives-foreign-create", shm_open(A_OBJ, O_RDWR, 0) == -1 && errno == EACCES);

    /* Unlink drops the name, never the bytes of a live mapping. */
    REQUIRE("unlink-own-name", shm_unlink(B_OBJ) == 0);
    errno = 0;
    REQUIRE("unlinked-name-gone", shm_open(B_OBJ, O_RDWR, 0) == -1 && errno == ENOENT);
    REQUIRE("mapping-survives-unlink", p[0] == 'B' && p[PAGE] == 'B');

    /* Re-creating the name makes a fresh, zeroed object, not the old frames. */
    int fresh = shm_open(B_OBJ, O_CREAT | O_EXCL | O_RDWR, 0600);
    REQUIRE("name-reuse-create", fresh >= 0);
    REQUIRE("name-reuse-truncate", ftruncate(fresh, (off_t)SIZE) == 0);
    unsigned char *q = mmap(NULL, SIZE, PROT_READ | PROT_WRITE, MAP_SHARED, fresh, 0);
    REQUIRE("name-reuse-map", q != MAP_FAILED);
    REQUIRE("name-reuse-is-fresh-zeroed", q[0] == 0 && q[PAGE] == 0);
    q[0] = 'x';

    /* A fork inherits the mapping; both sides must see the same frames. */
    pid_t kid = fork();
    REQUIRE("fork", kid >= 0);
    if (kid == 0) {
        int seen = q[0] == 'x';
        if (seen) {
            q[0] = 'y';
        }
        _exit(seen ? 0 : 1);
    }
    int status = 0;
    REQUIRE("fork-wait", waitpid(kid, &status, 0) == kid);
    REQUIRE("fork-inherited-mapping", WIFEXITED(status) && WEXITSTATUS(status) == 0);
    REQUIRE("fork-child-write-visible", q[0] == 'y');

    for (int round = 0; round < 64; round++) {
        if (!attach_detach(B_OBJ, 'y', 0)) {
            printf("iso FAIL attach-detach round=%d\n", round);
            _exit(1);
        }
    }
    printf("iso ok attach-detach-64\n");

    REQUIRE("cleanup-unlink", shm_unlink(B_OBJ) == 0);
    printf("iso B done\n");
    return 0;
}

/* ------------------------------------------------------------- supervisor */

/* Runs one restricted child, forwards its report, and fails if it refused none
 * of its probes. */
static void run_sandbox(const char *root, const char *mode)
{
    int out[2];
    CHECK(pipe(out) == 0);
    char *arguments[] = {(char *)PROGRAM, (char *)mode, NULL};
    char *environment[] = {NULL};
    struct tiger_fd_map map = {.child = 1, .parent = out[1]};
    pid_t pid = tiger_spawn_sandbox(PROGRAM, arguments, environment, NULL, &map, 1, root);
    CHECK(pid > 0);
    close(out[1]);
    /* Only the child's verdict is forwarded: the test runner keeps at most a
     * few hundred characters of a failure reason, so a full report would be
     * truncated before the failing check's name. */
    static char report[8192];
    size_t used = 0;
    ssize_t count;
    while (used < sizeof report - 1 && (count = read(out[0], report + used, sizeof report - 1 - used)) > 0) {
        used += (size_t)count;
    }
    report[used] = 0;
    close(out[0]);
    int passed = 0;
    for (const char *at = report; (at = strstr(at, "iso ok ")) != NULL; at += 7) {
        passed++;
    }
    const char *failure = strstr(report, "iso FAIL ");
    if (failure) {
        const char *end = strchr(failure, '\n');
        size_t length = end ? (size_t)(end - failure) : strlen(failure);
        if (length > 120) {
            length = 120;
        }
        printf("  [%s] %.*s\n", root, (int)length, failure);
    }
    int status = 0;
    CHECK(waitpid(pid, &status, 0) == pid);
    printf("  [%s] checks=%d status=%d\n", root, passed, WIFEXITED(status) ? WEXITSTATUS(status) : -1);
    fprintf(stderr, "shmiso: root=%s read=%zu passed=%d status=%d\n", root, used, passed, WIFEXITED(status) ? WEXITSTATUS(status) : -1);
    CHECK(WIFEXITED(status) && WEXITSTATUS(status) == 0);
}

int main(int argc, char **argv)
{
    if (argc > 1 && strcmp(argv[1], "a") == 0) {
        return child_a();
    }
    if (argc > 1 && strcmp(argv[1], "b") == 0) {
        return child_b();
    }
    setvbuf(stdout, NULL, _IONBF, 0);

    long objects_before = files_field("shm_objects");
    long bytes_before = files_field("shm_bytes");
    fprintf(stderr, "shmiso: phase=start objects=%ld bytes=%ld\n", objects_before, bytes_before);
    CHECK(objects_before >= 0);
    CHECK(bytes_before >= 0);

    if (mkdir(ROOT_A, 0755) != 0) {
        CHECK(errno == EEXIST);
    }
    if (mkdir(ROOT_B, 0755) != 0) {
        CHECK(errno == EEXIST);
    }

    /* The supervisor's own object, which no restricted process may name. */
    int supervisor = shm_open(SUP, O_CREAT | O_EXCL | O_RDWR, 0600);
    CHECK(supervisor >= 0);
    CHECK(ftruncate(supervisor, (off_t)SIZE) == 0);
    unsigned char *secret = mmap(NULL, SIZE, PROT_READ | PROT_WRITE, MAP_SHARED, supervisor, 0);
    CHECK(secret != MAP_FAILED);
    memset(secret, 'S', SIZE);

    fprintf(stderr, "shmiso: phase=sup objects=%ld bytes=%ld\n", files_field("shm_objects"), files_field("shm_bytes"));
    run_sandbox(ROOT_A, "a");
    fprintf(stderr, "shmiso: phase=after-a objects=%ld bytes=%ld\n", files_field("shm_objects"), files_field("shm_bytes"));
    run_sandbox(ROOT_B, "b");
    fprintf(stderr, "shmiso: phase=after-b objects=%ld bytes=%ld\n", files_field("shm_objects"), files_field("shm_bytes"));

    /* Neither restricted process reached the supervisor's bytes. */
    CHECK(secret[0] == 'S' && secret[PAGE] == 'S');

    /* The other root's object outlived its creator and only the trusted
     * supervisor can still attach to it. */
    int view = shm_open(A_OBJ, O_RDONLY, 0);
    CHECK(view >= 0);
    unsigned char *a_bytes = mmap(NULL, PAGE, PROT_READ, MAP_SHARED, view, 0);
    CHECK(a_bytes != MAP_FAILED && a_bytes[0] == 'A');
    if (a_bytes != MAP_FAILED) {
        CHECK(munmap(a_bytes, PAGE) == 0);
    }
    CHECK(close(view) == 0);

    /* Trusted cleanup: the names go away and the objects with them. */
    CHECK(shm_unlink(A_OBJ) == 0);
    errno = 0;
    CHECK(shm_open(A_OBJ, O_RDWR, 0) == -1 && errno == ENOENT);
    CHECK(shm_unlink(SUP) == 0);
    CHECK(close(supervisor) == 0);
    CHECK(munmap(secret, SIZE) == 0);
    errno = 0;
    CHECK(shm_open(SUP, O_RDWR, 0) == -1 && errno == ENOENT);
    errno = 0;
    CHECK(shm_open(B_OBJ, O_RDWR, 0) == -1 && errno == ENOENT);

    /* Every object and byte is back: no displaced segment, no leaked frames. */
    CHECK(counts_settle(objects_before, bytes_before, 2000));
    fprintf(stderr, "shmiso: phase=end objects=%ld bytes=%ld\n", files_field("shm_objects"), files_field("shm_bytes"));

    printf("shmiso: objects=%ld bytes=%ld\n", objects_before, bytes_before);
    printf("shmiso PASS cross-root shm denied, creator-exit survival, name reuse, fork inheritance, no leak\n");
    return 0;
}
