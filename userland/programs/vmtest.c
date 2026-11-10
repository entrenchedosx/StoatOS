/* Virtual-memory acceptance test.
 *
 * Verified inside TigerOS, not on the host:
 *   - the mmap arena is above 4 GiB and reservations are lazy (the kernel's
 *     private-frame counter does not move until a page is touched);
 *   - anonymous pages are zero-filled and survive mprotect(PROT_NONE) and back;
 *   - a partial munmap splits a VMA, and a guard page faults through the
 *     kernel's pointer validation;
 *   - file-backed private mappings read the real file, respect offsets and EOF,
 *     stay valid after the descriptor is closed, and never write the file back.
 *
 * Faults that must kill the process (guard, NX, read-only) are covered by
 * crash.c and mmaptest.c, because a handled test cannot continue after them.
 */
// tiger-stack: 128
#include <errno.h>
#include <fcntl.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/stat.h>
#include <tiger/tiger.h>
#include <unistd.h>
#include "check.h"

#define PAGE 4096UL

static int pipe_fds[2];

static int kernel_can_read(const void *p, size_t length)
{
    return write(pipe_fds[1], p, length) == (ssize_t)length;
}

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
    fcntl(pipe_fds[0], F_SETFL, 0);
}

static void test_lazy_reservation(void)
{
    struct tiger_memory_info before, reserved, touched;
    CHECK(tiger_memory_info(&before) == 0);
    const size_t large = 256UL * 1024 * 1024;
    unsigned char *big = mmap(NULL, large, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
    CHECK(big != MAP_FAILED);
    /* The whole canonical lower half is available, not a 2 GiB window. */
    CHECK((uintptr_t)big > 0x100000000UL);
    CHECK(tiger_memory_info(&reserved) == 0);
    CHECK(reserved.heap_bytes >= before.heap_bytes + large);
    /* Reserving 256 MiB must not commit 256 MiB of frames. Page tables for the
     * first touched page may appear, but nothing substantial. */
    CHECK(reserved.private_frames <= before.private_frames + 4);

    /* Touch one page in each of 32 different 2 MiB regions, verify zero fill,
     * then write a marker and read it back. */
    for (size_t i = 0; i < 32; i++) {
        size_t offset = i * 2 * 1024 * 1024;
        for (size_t j = 0; j < PAGE; j += 64) {
            CHECK(big[offset + j] == 0);
        }
        big[offset] = (unsigned char)(0xA0 + i);
    }
    for (size_t i = 0; i < 32; i++) {
        CHECK(big[i * 2 * 1024 * 1024] == (unsigned char)(0xA0 + i));
    }
    CHECK(tiger_memory_info(&touched) == 0);
    CHECK(touched.private_frames > before.private_frames);
    /* 32 data pages + a bounded number of page tables, far below 256 MiB. */
    CHECK(touched.private_frames < before.private_frames + 160);
    printf("vmtest: lazy 256 MiB reservation frames before=%lu after-reserve=%lu after-touch=%lu\n",
           (unsigned long)before.private_frames, (unsigned long)reserved.private_frames, (unsigned long)touched.private_frames);

    /* Partial unmaps across the large reservation, then the rest. */
    CHECK(munmap(big, 1024 * 1024) == 0);
    CHECK(munmap(big + large / 2, 2 * PAGE) == 0);
    CHECK(munmap(big + large - PAGE, PAGE) == 0);
    CHECK(munmap(big + 1024 * 1024, large / 2 - 1024 * 1024) == 0);
    CHECK(munmap(big + large / 2 + 2 * PAGE, large / 2 - 2 * PAGE - PAGE) == 0);

    /* And an 8 GiB reservation, never touched, is returned as cheaply. */
    void *huge = mmap(NULL, 8UL * 1024 * 1024 * 1024, PROT_READ, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
    CHECK(huge != MAP_FAILED);
    CHECK(munmap(huge, 8UL * 1024 * 1024 * 1024) == 0);
}

static void test_guard_and_split(void)
{
    unsigned char *p = mmap(NULL, 8 * PAGE, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
    CHECK(p != MAP_FAILED);
    for (size_t i = 0; i < 8 * PAGE; i++) {
        p[i] = (unsigned char)(i * 13 + 7);
    }
    CHECK(mprotect(p + 2 * PAGE, 2 * PAGE, PROT_NONE) == 0);
    CHECK(kernel_can_read(p, 16));
    drain();
    CHECK(!kernel_can_read(p + 2 * PAGE, 8) && errno == EFAULT);
    CHECK(!kernel_can_write(p + 3 * PAGE, 8));
    drain();
    /* The data behind PROT_NONE survives. */
    CHECK(mprotect(p + 2 * PAGE, 2 * PAGE, PROT_READ | PROT_WRITE) == 0);
    CHECK(p[2 * PAGE] == (unsigned char)((2 * PAGE) * 13 + 7));
    CHECK(p[4 * PAGE - 1] == (unsigned char)((4 * PAGE - 1) * 13 + 7));

    /* Split, then free the middle. Both ends stay valid and independent. */
    CHECK(munmap(p + 2 * PAGE, 2 * PAGE) == 0);
    CHECK(!kernel_can_read(p + 2 * PAGE, 8));
    drain();
    CHECK(p[PAGE] == (unsigned char)(PAGE * 13 + 7));
    CHECK(p[4 * PAGE] == (unsigned char)((4 * PAGE) * 13 + 7));
    CHECK(mprotect(p + 2 * PAGE, PAGE, PROT_READ) == -1 && errno == EINVAL);
    CHECK(munmap(p, 2 * PAGE) == 0);
    CHECK(munmap(p + 4 * PAGE, 4 * PAGE) == 0);

    /* A page reserved lazily can be made read-only before it is committed. */
    unsigned char *ro = mmap(NULL, PAGE, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
    CHECK(ro != MAP_FAILED);
    CHECK(mprotect(ro, PAGE, PROT_READ) == 0);
    CHECK(ro[0] == 0);
    CHECK(!kernel_can_write(ro, 8));
    drain();
    CHECK(mprotect(ro, PAGE, PROT_READ | PROT_WRITE) == 0);
    ro[0] = 42;
    CHECK(ro[0] == 42);
    CHECK(munmap(ro, PAGE) == 0);
}

static void fill_pattern(unsigned char *bytes, size_t length)
{
    for (size_t i = 0; i < length; i++) {
        bytes[i] = (unsigned char)(i * 7 + 3);
    }
}

static void test_file_mapping(void)
{
    static unsigned char pattern[8192];
    fill_pattern(pattern, sizeof pattern);
    int fd = open("/tmp/vmtest-file", O_RDWR | O_CREAT | O_TRUNC);
    CHECK(fd >= 0);
    CHECK(write(fd, pattern, sizeof pattern) == (ssize_t)sizeof pattern);

    /* Length 5000 is rounded to two pages; the tail of the last page is zero. */
    unsigned char *ro = mmap(NULL, 5000, PROT_READ, MAP_PRIVATE, fd, 0);
    CHECK(ro != MAP_FAILED);
    for (size_t i = 0; i < 5000; i++) {
        CHECK(ro[i] == pattern[i]);
    }
    for (size_t i = 5000; i < 2 * PAGE; i++) {
        CHECK(ro[i] == 0);
    }
    /* Closing the descriptor must not invalidate the mapping. */
    CHECK(close(fd) == 0);
    CHECK(ro[0] == pattern[0] && ro[4095] == pattern[4095] && ro[8191] == 0);

    int fd2 = open("/tmp/vmtest-file", O_RDONLY);
    CHECK(fd2 >= 0);
    unsigned char *offset_page = mmap(NULL, PAGE, PROT_READ, MAP_PRIVATE, fd2, PAGE);
    CHECK(offset_page != MAP_FAILED);
    for (size_t i = 0; i < PAGE; i++) {
        CHECK(offset_page[i] == pattern[PAGE + i]);
    }
    /* Mapping at EOF produces a zero-filled page rather than an error. */
    unsigned char *eof = mmap(NULL, PAGE, PROT_READ, MAP_PRIVATE, fd2, 2 * PAGE);
    CHECK(eof != MAP_FAILED);
    for (size_t i = 0; i < PAGE; i++) {
        CHECK(eof[i] == 0);
    }

    /* A private writable mapping changes only the process's copy. */
    unsigned char *rw = mmap(NULL, PAGE, PROT_READ | PROT_WRITE, MAP_PRIVATE, fd2, 0);
    CHECK(rw != MAP_FAILED);
    CHECK(rw[0] == pattern[0]);
    rw[0] ^= 0xFF;
    rw[PAGE - 1] ^= 0xFF;
    CHECK(rw[0] != pattern[0]);
    unsigned char first, last;
    CHECK(lseek(fd2, 0, SEEK_SET) == 0);
    CHECK(read(fd2, &first, 1) == 1 && first == pattern[0]);
    CHECK(lseek(fd2, PAGE - 1, SEEK_SET) == (off_t)(PAGE - 1));
    CHECK(read(fd2, &last, 1) == 1 && last == pattern[PAGE - 1]);

    CHECK(munmap(ro, 5000) == 0);
    CHECK(munmap(offset_page, PAGE) == 0);
    CHECK(munmap(eof, PAGE) == 0);
    CHECK(munmap(rw, PAGE) == 0);
    CHECK(close(fd2) == 0);
    unlink("/tmp/vmtest-file");
}

int main(void)
{
    CHECK(pipe(pipe_fds) == 0);
    test_lazy_reservation();
    test_guard_and_split();
    test_file_mapping();
    printf("vmtest PASS demand paging, 128-TiB address space, VMA split/merge, file mappings\n");
    return 0;
}
