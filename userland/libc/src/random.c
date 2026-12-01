/* Secure random bytes over the ABI 1.12 GETRANDOM call. */
#include "internal.h"
#include <errno.h>
#include <sys/random.h>
#include <stoat/syscall.h>

#define SYS(n, a, b, c, d) stoat_syscall((n), (long)(a), (long)(b), (long)(c), (long)(d))

ssize_t getrandom(void *buffer, size_t length, unsigned int flags)
{
    if (flags != 0) {
        errno = EINVAL;
        return -1;
    }
    unsigned char *out = buffer;
    size_t done = 0;
    while (done < length) {
        size_t chunk = length - done > 256 ? 256 : length - done;
        long n = __stoat_result(SYS(STOAT_SYS_GETRANDOM, out + done, chunk, 0, 0));
        if (n < 0) {
            return done ? (ssize_t)done : -1;
        }
        done += (size_t)n;
    }
    return (ssize_t)done;
}
