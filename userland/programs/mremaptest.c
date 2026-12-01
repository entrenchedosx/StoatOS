/* mremap: growing in place, growing into a move, an explicit destination, a
 * shrink, and the refusals. The data checks matter more than the addresses: the
 * kernel promises to move the pages, not to copy the bytes in the library. */
// stoat-stack: 128
#include <errno.h>
#include <fcntl.h>
#include <signal.h>
#include <stdio.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/wait.h>
#include <unistd.h>
#include "check.h"

#define PAGE 4096UL
/* A free address inside the mmap arena, above anything this program maps. */
#define FIXED_DEST ((void *)0x0000300000000000UL)
#define FIXED_DEST2 ((void *)0x0000300100000000UL)

/* mremap reports failure as MAP_FAILED, not NULL. */
#define CHECK_MREMAP_FAILS(call, code)                                                             \
    do {                                                                                           \
        errno = 0;                                                                                 \
        void *mremap_result_ = (call);                                                             \
        if (mremap_result_ != MAP_FAILED || errno != (code)) {                                     \
            fprintf(stderr, "%s:%d: %s returned %p errno=%d, wanted MAP_FAILED errno=%d\n", __FILE__, \
                    __LINE__, #call, mremap_result_, errno, (code));                              \
            exit(1);                                                                               \
        }                                                                                          \
    } while (0)

static unsigned char *anonymous(size_t pages)
{
    void *p = mmap(NULL, pages * PAGE, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
    CHECK(p != MAP_FAILED);
    return p;
}

static void fill(unsigned char *p, size_t bytes, unsigned seed)
{
    for (size_t i = 0; i < bytes; i++) {
        p[i] = (unsigned char)(seed + i * 7u);
    }
}

static int intact(const unsigned char *p, size_t bytes, unsigned seed)
{
    for (size_t i = 0; i < bytes; i++) {
        if (p[i] != (unsigned char)(seed + i * 7u)) {
            return 0;
        }
    }
    return 1;
}

int main(void)
{
    /* 1. Growth without contention keeps the address, so live pointers stay
     * valid. It is the normal realloc-in-place path. */
    unsigned char *a = anonymous(2);
    fill(a, 2 * PAGE, 11);
    void *grown = mremap(a, 2 * PAGE, 4 * PAGE, MREMAP_MAYMOVE);
    CHECK(grown == (void *)a);
    CHECK(intact(a, 2 * PAGE, 11));
    a[3 * PAGE] = 0x5a;
    CHECK(a[3 * PAGE] == 0x5a);

    /* 2. A mapping placed immediately after it blocks growth in place; with
     * MREMAP_MAYMOVE the kernel must move the pages and keep their contents. */
    unsigned char *first = anonymous(4);
    unsigned char *second = (unsigned char *)mmap((char *)first + 4 * PAGE, 4 * PAGE, PROT_READ | PROT_WRITE,
                                                  MAP_PRIVATE | MAP_ANONYMOUS | MAP_FIXED, -1, 0);
    CHECK(second == first + 4 * PAGE);
    fill(first, 4 * PAGE, 23);
    fill(second, 4 * PAGE, 91);
    void *moved = mremap(first, 4 * PAGE, 16 * PAGE, MREMAP_MAYMOVE);
    CHECK(moved != MAP_FAILED);
    CHECK(moved != (void *)first);
    CHECK(intact((unsigned char *)moved, 4 * PAGE, 23));
    CHECK(intact(second, 4 * PAGE, 91));
    /* The old range is gone: releasing it must be refused. */
    CHECK_FAILS(munmap(first, 4 * PAGE), EINVAL);

    /* 3. A move without MREMAP_MAYMOVE must fail rather than silently pick an
     * address. A mapping placed immediately behind it removes the free tail, so
     * growing in place is impossible. */
    unsigned char *fixed_candidate = anonymous(4);
    unsigned char *blocker = (unsigned char *)mmap((char *)fixed_candidate + 4 * PAGE, PAGE, PROT_READ | PROT_WRITE,
                                                   MAP_PRIVATE | MAP_ANONYMOUS | MAP_FIXED, -1, 0);
    CHECK(blocker == fixed_candidate + 4 * PAGE);
    CHECK_MREMAP_FAILS(mremap(fixed_candidate, 4 * PAGE, 16 * PAGE, 0), ENOMEM);
    /* The same call with MAYMOVE succeeds and keeps the data. */
    fill(fixed_candidate, 4 * PAGE, 67);
    void *relocated = mremap(fixed_candidate, 4 * PAGE, 16 * PAGE, MREMAP_MAYMOVE);
    CHECK(relocated != MAP_FAILED && relocated != (void *)fixed_candidate);
    CHECK(intact((unsigned char *)relocated, 4 * PAGE, 67));

    /* 4. MREMAP_FIXED places the mapping exactly where it was asked. */
    unsigned char *c = anonymous(3);
    fill(c, 3 * PAGE, 37);
    void *placed = mremap(c, 3 * PAGE, 3 * PAGE, MREMAP_MAYMOVE | MREMAP_FIXED, FIXED_DEST);
    CHECK(placed == FIXED_DEST);
    CHECK(intact((unsigned char *)placed, 3 * PAGE, 37));
    CHECK_FAILS(munmap(c, 3 * PAGE), EINVAL);

    /* 5. Shrinking returns the tail while the head keeps its address and data.
     * The released pages can be mapped again. */
    unsigned char *s = anonymous(8);
    fill(s, 8 * PAGE, 53);
    void *smaller = mremap(s, 8 * PAGE, 2 * PAGE, MREMAP_MAYMOVE);
    CHECK(smaller == (void *)s);
    CHECK(intact(s, 2 * PAGE, 53));

    /* 6. A fixed move that shrinks must move only the retained pages and
     * unmap the tail. A stale tail PTE would stay accessible outside any VMA. */
    unsigned char *shrink = anonymous(4);
    fill(shrink, 4 * PAGE, 101);
    void *shrunk = mremap(shrink, 4 * PAGE, 2 * PAGE, MREMAP_MAYMOVE | MREMAP_FIXED, FIXED_DEST2);
    CHECK(shrunk == FIXED_DEST2);
    CHECK(intact((unsigned char *)shrunk, 2 * PAGE, 101));
    pid_t probe = fork();
    CHECK(probe >= 0);
    if (probe == 0) {
        volatile unsigned char value = *((volatile unsigned char *)shrunk + 2 * PAGE);
        (void)value;
        _exit(0); /* the tail page is still mapped: the kernel bug */
    }
    int status = 0;
    CHECK(waitpid(probe, &status, 0) == probe);
    CHECK(WIFSIGNALED(status) && WTERMSIG(status) == SIGSEGV);

    /* 7. Refusals: malformed arguments, shared memory, and memory the process
     * does not own through mmap. */
    unsigned char *bad = anonymous(2);
    CHECK_MREMAP_FAILS(mremap((char *)bad + 1, 2 * PAGE, 2 * PAGE, MREMAP_MAYMOVE), EINVAL);
    CHECK_MREMAP_FAILS(mremap(bad, 0, 2 * PAGE, MREMAP_MAYMOVE), EINVAL);
    CHECK_MREMAP_FAILS(mremap(bad, 2 * PAGE, 0, MREMAP_MAYMOVE), EINVAL);
    CHECK_MREMAP_FAILS(mremap(bad, 2 * PAGE, PAGE, MREMAP_FIXED, FIXED_DEST), EINVAL);
    CHECK_MREMAP_FAILS(mremap(bad, 3 * PAGE, 4 * PAGE, MREMAP_MAYMOVE), EINVAL);
    CHECK(munmap(bad + PAGE, PAGE) == 0);
    /* The first page is still mapped; a range crossing the hole is not one
     * mapping. */
    CHECK_MREMAP_FAILS(mremap(bad, 2 * PAGE, 3 * PAGE, MREMAP_MAYMOVE), EINVAL);
    /* The program image is not mmap memory and cannot be remapped. */
    CHECK_MREMAP_FAILS(mremap((void *)&main, PAGE, PAGE, MREMAP_MAYMOVE), EINVAL);

    int shm = shm_open("/mremaptest", O_CREAT | O_RDWR, 0600);
    CHECK(shm >= 0);
    CHECK(ftruncate(shm, (off_t)PAGE) == 0);
    unsigned char *shared = mmap(NULL, PAGE, PROT_READ | PROT_WRITE, MAP_SHARED, shm, 0);
    CHECK(shared != MAP_FAILED);
    CHECK_MREMAP_FAILS(mremap(shared, PAGE, 2 * PAGE, MREMAP_MAYMOVE), EINVAL);
    /* mmap refuses PROT_EXEC on a shared-memory object; mprotect must not
     * reopen that path after the mapping exists. */
    errno = 0;
    CHECK(mprotect(shared, PAGE, PROT_READ | PROT_EXEC) == -1 && errno == EACCES);
    CHECK(munmap(shared, PAGE) == 0);
    CHECK(close(shm) == 0);
    CHECK(shm_unlink("/mremaptest") == 0);

    PASS("mremaptest");
}
