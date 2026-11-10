/* mmap, munmap and mprotect: real semantics, checked through the kernel's own
 * pointer validation (a system call given an inaccessible page fails with EFAULT)
 * and by running code from a page that was written first. Faults taken by the
 * program itself are tested separately (crash.c "guard", "readonly"). */
// tiger-stack: 96
#include <errno.h>
#include <fcntl.h>
#include <stdio.h>
#include <string.h>
#include <sys/mman.h>
#include <unistd.h>
#include "check.h"

#define PAGE 4096

static int pipe_fds[2];

/* Whether the kernel lets a system call read `length` bytes starting at `p`. */
static int kernel_can_read(const void *p, size_t length)
{
    return write(pipe_fds[1], p, length) == (ssize_t)length;
}

/* Whether the kernel lets a system call write into `p`. */
static int kernel_can_write(void *p, size_t length)
{
    char fill[PAGE];
    memset(fill, 'x', sizeof fill);
    if (write(pipe_fds[1], fill, length) != (ssize_t)length) {
        return 0;
    }
    return read(pipe_fds[0], p, length) == (ssize_t)length;
}

static void drain(void)
{
    char sink[PAGE];
    fcntl(pipe_fds[0], F_SETFL, O_NONBLOCK);
    while (read(pipe_fds[0], sink, sizeof sink) > 0) {
    }
}

int main(void)
{
    CHECK(pipe(pipe_fds) == 0);

    /* Anonymous memory comes back zero-filled, page aligned and usable. */
    unsigned char *region = mmap(NULL, 4 * PAGE, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
    CHECK(region != MAP_FAILED && ((unsigned long)region % PAGE) == 0);
    int zero = 1;
    for (int i = 0; i < 4 * PAGE; i++) {
        zero &= region[i] == 0;
    }
    CHECK(zero);
    memset(region, 0xAB, 4 * PAGE);

    /* PROT_NONE: the page stays owned but the kernel refuses to touch it, either way. */
    CHECK(mprotect(region + PAGE, PAGE, PROT_NONE) == 0);
    CHECK(kernel_can_read(region, PAGE));
    drain();
    CHECK(!kernel_can_read(region + PAGE, 16) && errno == EFAULT);
    CHECK(!kernel_can_write(region + PAGE, 16));
    /* A buffer that merely crosses into the guard page fails as a whole. */
    CHECK(!kernel_can_read(region + PAGE - 8, 16));
    drain();

    /* Read-only: the kernel may read it, never write it; contents survive. */
    CHECK(mprotect(region + 2 * PAGE, PAGE, PROT_READ) == 0);
    CHECK(kernel_can_read(region + 2 * PAGE, 64));
    drain();
    CHECK(!kernel_can_write(region + 2 * PAGE, 64));
    drain();
    CHECK(region[2 * PAGE] == 0xAB);

    /* Restoring access keeps the data that was there before PROT_NONE. */
    CHECK(mprotect(region + PAGE, PAGE, PROT_READ | PROT_WRITE) == 0);
    CHECK(region[PAGE] == 0xAB && region[2 * PAGE - 1] == 0xAB);

    /* Unmapping the middle of a mapping leaves both ends usable. */
    CHECK(munmap(region + PAGE, 2 * PAGE) == 0);
    CHECK(kernel_can_read(region, 16));
    drain();
    CHECK(!kernel_can_read(region + PAGE, 16));
    CHECK(kernel_can_read(region + 3 * PAGE, 16));
    drain();
    CHECK(mprotect(region + PAGE, PAGE, PROT_READ) == -1 && errno == EINVAL); /* no longer mapped */
    CHECK(munmap(region + PAGE, PAGE) == -1 && errno == EINVAL);
    CHECK(munmap(region, PAGE) == 0 && munmap(region + 3 * PAGE, PAGE) == 0);

    /* Policy: no page both writable and executable; program text is not re-protectable. */
    CHECK(mmap(NULL, PAGE, PROT_READ | PROT_WRITE | PROT_EXEC, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0) == MAP_FAILED && errno == EACCES);
    unsigned char *page = mmap(NULL, PAGE, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
    CHECK(page != MAP_FAILED);
    CHECK(mprotect(page, PAGE, PROT_READ | PROT_WRITE | PROT_EXEC) == -1 && errno == EACCES);
    CHECK(mprotect((void *)main, PAGE, PROT_READ | PROT_WRITE) == -1 && errno == EINVAL);
    CHECK(munmap((void *)main, PAGE) == -1 && errno == EINVAL);
    /* ABI 1.6 implements shared anonymous mappings as real shared objects. */
    unsigned char *shared = mmap(NULL, PAGE, PROT_READ | PROT_WRITE, MAP_SHARED | MAP_ANONYMOUS, -1, 0);
    CHECK(shared != MAP_FAILED);
    shared[0] = 0x5A;
    CHECK(shared[0] == 0x5A);
    CHECK(munmap(shared, PAGE) == 0);
    CHECK(mmap(NULL, PAGE, PROT_READ, MAP_PRIVATE, 99, 0) == MAP_FAILED && errno == EBADF);
    CHECK(mmap(NULL, PAGE, PROT_READ, MAP_PRIVATE, pipe_fds[0], 0) == MAP_FAILED && errno == EINVAL);
    CHECK(mmap(NULL, 0, PROT_READ, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0) == MAP_FAILED && errno == EINVAL);

    /* The pattern a JIT uses: write machine code, then make it executable and call it.
     * mov eax, 4242 ; ret */
    static const unsigned char code[] = {0xB8, 0x92, 0x10, 0x00, 0x00, 0xC3};
    memcpy(page, code, sizeof code);
    CHECK(mprotect(page, PAGE, PROT_READ | PROT_EXEC) == 0);
    int (*generated)(void) = (int (*)(void))page;
    CHECK(generated() == 4242);
    CHECK(munmap(page, PAGE) == 0);

    /* Releasing really returns memory: 100 cycles of 8 MiB would exhaust a 64 MiB
     * window several times over if munmap leaked. */
    int cycles_ok = 1;
    for (int i = 0; i < 100; i++) {
        unsigned char *big = mmap(NULL, 8 * 1024 * 1024, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
        if (big == MAP_FAILED) {
            cycles_ok = 0;
            break;
        }
        big[0] = 1;
        big[8 * 1024 * 1024 - 1] = 2;
        cycles_ok &= munmap(big, 8 * 1024 * 1024) == 0;
    }
    CHECK(cycles_ok);

    /* Partial unmap of a large mapping, then the rest in separate pieces. */
    unsigned char *wide = mmap(NULL, 16 * PAGE, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
    CHECK(wide != MAP_FAILED);
    CHECK(munmap(wide + 4 * PAGE, 4 * PAGE) == 0);
    CHECK(munmap(wide, 4 * PAGE) == 0);
    CHECK(munmap(wide + 8 * PAGE, 8 * PAGE) == 0);

    printf("mmaptest PASS mmap, munmap, mprotect, guard pages, W^X and generated code\n");
    return 0;
}
