#ifndef _SYS_EPOLL_H
#define _SYS_EPOLL_H

#include <stoat/cdefs.h>
__BEGIN_DECLS

#include <stdint.h>

/* Readiness sets (ABI 1.11). The kernel keeps each registration by descriptor
 * *number*, so an epoll descriptor belongs to the process that created it and
 * epoll_ctl/epoll_wait from another process report EPERM. */
typedef union epoll_data {
    void *ptr;
    int fd;
    uint32_t u32;
    uint64_t u64;
} epoll_data_t;

struct epoll_event {
    uint32_t events;
    epoll_data_t data;
} __attribute__((packed));

#define EPOLLIN 0x001
#define EPOLLPRI 0x002
#define EPOLLOUT 0x004
#define EPOLLERR 0x008
#define EPOLLHUP 0x010
#define EPOLLRDHUP 0x2000
#define EPOLLET (1u << 31)
#define EPOLLONESHOT (1u << 30)
#define EPOLL_CTL_ADD 1
#define EPOLL_CTL_DEL 2
#define EPOLL_CTL_MOD 3
#define EPOLL_CLOEXEC 0x80000

/* A wait returns at most 64 records; a larger request is refused with EINVAL. */
int epoll_create1(int flags);
int epoll_ctl(int epoll_fd, int operation, int fd, struct epoll_event *event);
int epoll_wait(int epoll_fd, struct epoll_event *events, int max_events, int timeout_ms);

__END_DECLS

#endif
