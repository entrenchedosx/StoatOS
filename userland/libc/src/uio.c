/* Vector I/O. The kernel has no readv/writev call, so these are real loops over
 * the descriptor calls; a partial write stops the loop and reports the bytes
 * already transferred, as POSIX requires. */
#include "internal.h"
#include <sys/uio.h>
#include <unistd.h>

ssize_t writev(int fd, const struct iovec *iov, int count)
{
    if (!iov || count < 0) {
        errno = EINVAL;
        return -1;
    }
    ssize_t total = 0;
    for (int index = 0; index < count; index++) {
        const char *base = iov[index].iov_base;
        size_t done = 0;
        while (done < iov[index].iov_len) {
            ssize_t written = write(fd, base + done, iov[index].iov_len - done);
            if (written < 0) {
                return total > 0 ? total : -1;
            }
            if (written == 0) {
                return total;
            }
            done += (size_t)written;
            total += written;
        }
    }
    return total;
}

ssize_t readv(int fd, const struct iovec *iov, int count)
{
    if (!iov || count < 0) {
        errno = EINVAL;
        return -1;
    }
    ssize_t total = 0;
    for (int index = 0; index < count; index++) {
        char *base = iov[index].iov_base;
        size_t done = 0;
        while (done < iov[index].iov_len) {
            ssize_t got = read(fd, base + done, iov[index].iov_len - done);
            if (got < 0) {
                return total > 0 ? total : -1;
            }
            if (got == 0) {
                return total;
            }
            done += (size_t)got;
            total += got;
        }
    }
    return total;
}
