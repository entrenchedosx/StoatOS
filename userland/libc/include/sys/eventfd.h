#ifndef _SYS_EVENTFD_H
#define _SYS_EVENTFD_H

#include <stoat/cdefs.h>
__BEGIN_DECLS

#include <stdint.h>

/* An event counter is a descriptor: write() adds an unsigned 64-bit value,
 * read() returns the total and resets it to zero. A semaphore counter returns
 * one per read instead. */
typedef uint64_t eventfd_t;

#define EFD_SEMAPHORE 1
#define EFD_CLOEXEC 0x80000
#define EFD_NONBLOCK 0x800

int eventfd(unsigned int initial, int flags);
int eventfd_read(int fd, eventfd_t *value);
int eventfd_write(int fd, eventfd_t value);

__END_DECLS

#endif
