#ifndef _SYS_SELECT_H
#define _SYS_SELECT_H

#include <tiger/cdefs.h>
__BEGIN_DECLS

#include <sys/time.h>
#include <sys/types.h>

/* The fd_set type is needed by portable source that includes <sys/select.h>.
 * TigerOS's readiness primitive is poll(); select() itself is not implemented
 * by the kernel or this library, so a program that needs readiness must use
 * poll()/epoll() rather than pretending select() works. */
#ifndef FD_SETSIZE
#define FD_SETSIZE 1024
#endif

#define _FD_SET_WORDS (FD_SETSIZE / (8 * sizeof(unsigned long)))
typedef struct {
    unsigned long __bits[_FD_SET_WORDS];
} fd_set;

#define FD_ZERO(set) __builtin_memset((set), 0, sizeof(fd_set))
#define FD_SET(fd, set)                                                                                                                                \
    do {                                                                                                                                               \
        int __fd = (fd);                                                                                                                               \
        if (__fd >= 0 && __fd < FD_SETSIZE) {                                                                                                          \
            (set)->__bits[__fd / (8 * sizeof(unsigned long))] |= 1UL << (__fd % (8 * sizeof(unsigned long)));                                          \
        }                                                                                                                                              \
    } while (0)
#define FD_CLR(fd, set)                                                                                                                                \
    do {                                                                                                                                               \
        int __fd = (fd);                                                                                                                               \
        if (__fd >= 0 && __fd < FD_SETSIZE) {                                                                                                          \
            (set)->__bits[__fd / (8 * sizeof(unsigned long))] &= ~(1UL << (__fd % (8 * sizeof(unsigned long))));                                       \
        }                                                                                                                                              \
    } while (0)
#define FD_ISSET(fd, set)                                                                                                                              \
    ((fd) >= 0 && (fd) < FD_SETSIZE &&                                                                                                                 \
     (((set)->__bits[(fd) / (8 * sizeof(unsigned long))] >> ((fd) % (8 * sizeof(unsigned long)))) & 1UL) != 0)

/* Implemented over poll() in src/select.c. */
int select(int nfds, fd_set *readfds, fd_set *writefds, fd_set *exceptfds, struct timeval *timeout);


__END_DECLS

#endif
