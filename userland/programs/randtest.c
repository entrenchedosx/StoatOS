/* GETRANDOM acceptance test: size limits, bad pointers, distinct outputs and a
 * plausible bit balance, and the report in /sys/random. */
// tiger-stack: 64
#include <errno.h>
#include <fcntl.h>
#include <stdio.h>
#include <string.h>
#include <sys/random.h>
#include <tiger/syscall.h>
#include <unistd.h>
#include "check.h"

int main(void)
{
    unsigned char a[64], b[64];
    memset(a, 0, sizeof a);
    memset(b, 0, sizeof b);
    CHECK(getrandom(a, sizeof a, 0) == (ssize_t)sizeof a);
    CHECK(getrandom(b, sizeof b, 0) == (ssize_t)sizeof b);
    CHECK(memcmp(a, b, sizeof a) != 0); /* two requests never repeat */
    int zero = 1;
    for (size_t i = 0; i < sizeof a; i++) {
        zero &= a[i] == 0;
    }
    CHECK(!zero);

    /* Large requests are served in pieces and stay balanced. */
    static unsigned char big[4096];
    CHECK(getrandom(big, sizeof big, 0) == (ssize_t)sizeof big);
    unsigned long ones = 0;
    for (size_t i = 0; i < sizeof big; i++) {
        ones += (unsigned long)__builtin_popcount(big[i]);
    }
    CHECK(ones > 4096 * 8 * 45 / 100 && ones < 4096 * 8 * 55 / 100);

    /* The raw call enforces its limits. */
    errno = 0;
    CHECK(tiger_syscall(TIGER_SYS_GETRANDOM, (long)a, 257, 0, 0) == -22);
    CHECK(tiger_syscall(TIGER_SYS_GETRANDOM, (long)a, 0, 0, 0) == -22);
    CHECK(tiger_syscall(TIGER_SYS_GETRANDOM, (long)a, 16, 1, 0) == -22);
    CHECK(tiger_syscall(TIGER_SYS_GETRANDOM, 0x10, 16, 0, 0) == -14);
    errno = 0;
    CHECK(getrandom(a, 8, 5) == -1 && errno == EINVAL);

    /* The generator reports what seeded it. */
    int fd = open("/sys/random", O_RDONLY);
    CHECK(fd >= 0);
    char text[512];
    ssize_t n = read(fd, text, sizeof text - 1);
    close(fd);
    CHECK(n > 0);
    text[n] = 0;
    CHECK(strstr(text, "Ready: yes") != NULL);
    CHECK(strstr(text, "Source:") != NULL);
    printf("randtest PASS getrandom=ok limits=enforced balance=%lu/%d\n", ones, 4096 * 8);
    printf("%s", text);
    return 0;
}
