#ifndef _SYS_SOCKET_H
#define _SYS_SOCKET_H

#include <tiger/cdefs.h>
__BEGIN_DECLS

#include <stddef.h>
#include <sys/types.h>
#include <sys/uio.h>

typedef unsigned short sa_family_t;
typedef unsigned int socklen_t;

struct sockaddr {
    sa_family_t sa_family;
    char sa_data[14];
};

#define AF_UNSPEC 0
#define AF_INET 2

#define AF_UNIX 1
#define AF_INET 2

/* Protocol-family aliases; POSIX software uses both spellings. */
#define PF_UNSPEC AF_UNSPEC
#define PF_UNIX AF_UNIX
#define PF_INET AF_INET
#define PF_INET6 AF_INET6

/* Defined for source compatibility and for portable address-formatting code.
 * TigerOS has no IPv6 stack: socket(AF_INET6, ...) is refused by the kernel with
 * EAFNOSUPPORT and no IPv6 address can be resolved or connected. */
#define AF_INET6 10
#define SOCK_STREAM 1
#define SOCK_DGRAM 2
#define SOCK_RAW 3

#define IPPROTO_IP 0
#define IPPROTO_ICMP 1
#define IPPROTO_TCP 6
#define IPPROTO_UDP 17

#define SOL_SOCKET 1
#define SO_REUSEADDR 2
#define SO_ERROR 4
#define SO_SNDBUF 7
#define SO_RCVBUF 8
#define SO_KEEPALIVE 9
#define SO_LINGER 13
#define SO_RCVTIMEO 20
#define SO_SNDTIMEO 21

struct linger {
    int l_onoff;
    int l_linger;
};

#define SHUT_RD 0
#define SHUT_WR 1
#define SHUT_RDWR 2

#define MSG_OOB 0x1
#define MSG_PEEK 0x2
#define MSG_DONTROUTE 0x4
#define MSG_CTRUNC 0x08
#define MSG_TRUNC 0x20
#define MSG_DONTWAIT 0x40
#define MSG_NOSIGNAL 0x4000
#define MSG_CMSG_CLOEXEC 0x40000000

/* Ancillary data. TIOCPARM is not needed on x86-64 and 4-byte alignment is
 * enough for the descriptor array the kernel writes. */
#define SCM_RIGHTS 1
#define SCM_CREDENTIALS 2

/* The kernel transfers descriptors, not credential structures: a
 * SCM_CREDENTIALS message is refused with EOPNOTSUPP. */
struct msghdr {
    void *msg_name;
    socklen_t msg_namelen;
    struct iovec *msg_iov;
    size_t msg_iovlen;
    void *msg_control;
    size_t msg_controllen;
    int msg_flags;
};

struct cmsghdr {
    size_t cmsg_len;
    int cmsg_level;
    int cmsg_type;
};

#define CMSG_ALIGN(length) (((length) + sizeof(size_t) - 1) & ~(sizeof(size_t) - 1))
#define CMSG_DATA(header) ((unsigned char *)(header) + CMSG_ALIGN(sizeof(struct cmsghdr)))
#define CMSG_FIRSTHDR(message)                                                                                                 \
    ((size_t)(message)->msg_controllen >= sizeof(struct cmsghdr) ? (struct cmsghdr *)(void *)(message)->msg_control : (struct cmsghdr *)0)
#define CMSG_NXTHDR(message, header)                                                                                           \
    (((header) == (struct cmsghdr *)0 || (size_t)(header)->cmsg_len < sizeof(struct cmsghdr))                                  \
         ? (struct cmsghdr *)0                                                                                                 \
         : (((unsigned char *)(header) + CMSG_ALIGN((header)->cmsg_len) + CMSG_ALIGN(sizeof(struct cmsghdr))                   \
             > (unsigned char *)(message)->msg_control + (message)->msg_controllen)                                            \
                ? (struct cmsghdr *)0                                                                                          \
                : (struct cmsghdr *)(void *)((unsigned char *)(header) + CMSG_ALIGN((header)->cmsg_len))))
#define CMSG_SPACE(length) (CMSG_ALIGN(sizeof(struct cmsghdr)) + CMSG_ALIGN(length))
#define CMSG_LEN(length) (CMSG_ALIGN(sizeof(struct cmsghdr)) + (length))

int socket(int domain, int type, int protocol);
int socketpair(int domain, int type, int protocol, int sv[2]);
int bind(int fd, const struct sockaddr *address, socklen_t length);
int connect(int fd, const struct sockaddr *address, socklen_t length);
int listen(int fd, int backlog);
int accept(int fd, struct sockaddr *address, socklen_t *length);
int accept4(int fd, struct sockaddr *address, socklen_t *length, int flags);
#define SOCK_CLOEXEC 02000000
#define SOCK_NONBLOCK 04000
ssize_t send(int fd, const void *buffer, size_t length, int flags);
ssize_t recv(int fd, void *buffer, size_t length, int flags);
ssize_t sendto(int fd, const void *buffer, size_t length, int flags, const struct sockaddr *address, socklen_t address_length);
ssize_t recvfrom(int fd, void *buffer, size_t length, int flags, struct sockaddr *address, socklen_t *address_length);
/* sendmsg/recvmsg carry SCM_RIGHTS descriptors over AF_UNIX stream sockets;
 * the kernel installs them in the receiving process's descriptor table. */
ssize_t sendmsg(int fd, const struct msghdr *message, int flags);
ssize_t recvmsg(int fd, struct msghdr *message, int flags);
int shutdown(int fd, int how);
int getsockname(int fd, struct sockaddr *address, socklen_t *length);
int getpeername(int fd, struct sockaddr *address, socklen_t *length);
int setsockopt(int fd, int level, int option, const void *value, socklen_t length);
/* ABI 1.19: `SO_ERROR` reports and clears the socket's pending error, the
 * report a portable runtime reads to complete a nonblocking connect. Other
 * options report EOPNOTSUPP rather than an invented value. */
int getsockopt(int fd, int level, int option, void *value, socklen_t *length);


__END_DECLS

#endif
