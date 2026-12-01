#ifndef _SYS_UIO_H
#define _SYS_UIO_H

#include <stoat/cdefs.h>
__BEGIN_DECLS

#include <stddef.h>
#include <sys/types.h>

/* Scatter/gather element. The kernel accepts at most eight of them and at
 * most 64 KiB of total payload in one sendmsg/recvmsg call. */
struct iovec {
    void *iov_base;
    size_t iov_len;
};

ssize_t readv(int fd, const struct iovec *iov, int count);
ssize_t writev(int fd, const struct iovec *iov, int count);
ssize_t preadv(int fd, const struct iovec *iov, int count, off_t offset);

__END_DECLS

#endif
