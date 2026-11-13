/* W^X and memory-advice acceptance test for the Firefox foundation suite.
 *
 * A JavaScript engine generates machine code at run time. This checks that the
 * kernel supports the only safe shape of that: writable-but-not-executable
 * memory, an explicit transition to executable-but-not-writable, a call into the
 * code, and a refusal of any simultaneous write+execute request. It also checks
 * that a write to executable memory dies alone (the process is signalled) and
 * that MADV_DONTNEED returns committed pages while keeping the reservation.
 */
// tiger-stack: 128
#include <errno.h>
#include <fcntl.h>
#include <signal.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>
#include "check.h"

#define PAGE 4096
/* mov eax, imm32 ; ret */
static const unsigned char mov_eax_42[] = {0xb8, 42, 0x00, 0x00, 0x00, 0xc3};
static const unsigned char mov_eax_43[] = {0xb8, 43, 0x00, 0x00, 0x00, 0xc3};

static long free_frames(void)
{
    int fd = open("/sys/meminfo", O_RDONLY);
    CHECK(fd >= 0);
    char text[2048];
    ssize_t n = read(fd, text, sizeof text - 1);
    close(fd);
    CHECK(n > 0);
    text[n] = 0;
    char *at = strstr(text, "Frames free:");
    CHECK(at != NULL);
    return strtol(at + strlen("Frames free:"), NULL, 10);
}

int main(void)
{
    /* 1. Reserve, write code, then make it executable. */
    unsigned char *code = mmap(NULL, PAGE, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
    CHECK(code != MAP_FAILED);
    memcpy(code, mov_eax_42, sizeof mov_eax_42);
    CHECK(mprotect(code, PAGE, PROT_READ | PROT_EXEC) == 0);
    int (*entry)(void) = (int (*)(void))(void *)code;
    CHECK(entry() == 42);
    printf("ff-jit: assembled code executed after RW->RX transition\n");

    /* 2. A simultaneous write+execute request is refused, and the mapping keeps
     *    working: the refusal must not have half-applied the protection. */
    errno = 0;
    CHECK(mprotect(code, PAGE, PROT_READ | PROT_WRITE | PROT_EXEC) == -1 && errno == EACCES);
    CHECK(entry() == 42);

    /* 3. Dropping execute and re-acquiring write is allowed (W^X, not "exec
     *    forever"), so a JIT can patch its own code buffer. */
    CHECK(mprotect(code, PAGE, PROT_READ | PROT_WRITE) == 0);
    memcpy(code, mov_eax_43, sizeof mov_eax_43);
    CHECK(mprotect(code, PAGE, PROT_READ | PROT_EXEC) == 0);
    CHECK(entry() == 43);
    printf("ff-jit: patched code re-executed after RX->RW->RX\n");

    /* 4. Writing to executable memory must kill only the writing process. */
    pid_t writer = fork();
    CHECK(writer >= 0);
    if (writer == 0) {
        code[0] = 0x90; /* SIGSEGV: page is read-execute */
        _exit(0);
    }
    int status = 0;
    CHECK(waitpid(writer, &status, 0) == writer);
    CHECK(WIFSIGNALED(status) && WTERMSIG(status) == SIGSEGV);
    printf("ff-jit: write to RX signalled SIGSEGV, parent survived\n");

    /* 5. MADV_DONTNEED returns committed pages and re-zeroes on next touch. */
    size_t span = 64 * PAGE;
    volatile unsigned char *scratch = mmap(NULL, span, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
    CHECK(scratch != MAP_FAILED);
    /* Touch one byte per page through a volatile pointer: a plain memset of
     * memory that is only read after madvise can legally be elided. */
    for (size_t offset = 0; offset < span; offset += PAGE) {
        scratch[offset] = 0xa5;
    }
    CHECK(scratch[0] == 0xa5 && scratch[span - PAGE] == 0xa5);
    long before = free_frames();
    CHECK(madvise((void *)scratch, span, MADV_DONTNEED) == 0);
    long after = free_frames();
    /* Other boot applications allocate while this runs, so wait (bounded) for
     * the released frames to show up in the global counter rather than
     * comparing two samples taken milliseconds apart. */
    for (int attempt = 0; attempt < 200 && after < before + 56; attempt++) {
        struct timespec delay = {.tv_sec = 0, .tv_nsec = 5 * 1000 * 1000};
        nanosleep(&delay, NULL);
        after = free_frames();
    }
    printf("ff-jit: frames free %ld -> %ld after madvise of 64 pages\n", before, after);
    CHECK(after >= before + 56);
    CHECK(scratch[0] == 0 && scratch[span - PAGE] == 0);
    printf("ff-jit: madvise released %ld pages, next touch is zero-filled\n", after - before);

    errno = 0;
    CHECK(madvise((void *)(scratch + 1), span, MADV_DONTNEED) == -1 && errno == EINVAL);
    errno = 0;
    CHECK(madvise((void *)scratch, span, MADV_FREE) == -1 && errno == EOPNOTSUPP);
    errno = 0;
    CHECK(madvise((void *)scratch, 0, MADV_DONTNEED) == -1 && errno == EINVAL);

    /* 6. The program image is not re-protectable through this call. */
    errno = 0;
    CHECK(mprotect((void *)(uintptr_t)&main, PAGE, PROT_READ | PROT_WRITE) == -1 && errno == EINVAL);

    CHECK(munmap((void *)scratch, span) == 0);
    CHECK(munmap(code, PAGE) == 0);
    printf("ff-jit PASS w^x=enforced transitions=2 signal=SIGSEGV\n");
    return 0;
}
