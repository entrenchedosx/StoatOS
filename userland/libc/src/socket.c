/* BSD-style sockets over the TigerOS ABI 1.2 calls. */
#include "internal.h"
#include <arpa/inet.h>
#include <errno.h>
#include <netdb.h>
#include <netinet/in.h>
#include <poll.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/time.h>
#include <tiger/syscall.h>
#include <unistd.h>

#define SYS(n, a, b, c, d) tiger_syscall((n), (long)(a), (long)(b), (long)(c), (long)(d))

int socket(int domain, int type, int protocol)
{
    return (int)__tiger_result(SYS(TIGER_SYS_SOCKET, domain, type, protocol, 0));
}

int socketpair(int domain, int type, int protocol, int sv[2])
{
    long result = tiger_syscall(TIGER_SYS_SOCKETPAIR, (long)domain, (long)type, (long)protocol, (long)sv);
    return (int)__tiger_result(result);
}

int bind(int fd, const struct sockaddr *address, socklen_t length)
{
    return (int)__tiger_result(SYS(TIGER_SYS_BIND, fd, address, length, 0));
}

int connect(int fd, const struct sockaddr *address, socklen_t length)
{
    return (int)__tiger_result(SYS(TIGER_SYS_CONNECT, fd, address, length, 0));
}

int listen(int fd, int backlog)
{
    return (int)__tiger_result(SYS(TIGER_SYS_LISTEN, fd, backlog, 0, 0));
}

int accept(int fd, struct sockaddr *address, socklen_t *length)
{
    return (int)__tiger_result(SYS(TIGER_SYS_ACCEPT, fd, address, length, 0));
}

ssize_t send(int fd, const void *buffer, size_t length, int flags)
{
    if (flags & ~(MSG_NOSIGNAL | MSG_DONTWAIT)) {
        errno = EOPNOTSUPP;
        return -1;
    }
    return __tiger_result(SYS(TIGER_SYS_SEND, fd, buffer, length, flags));
}

ssize_t recv(int fd, void *buffer, size_t length, int flags)
{
    if (flags & ~(MSG_DONTWAIT)) {
        errno = EOPNOTSUPP;
        return -1;
    }
    return __tiger_result(SYS(TIGER_SYS_RECV, fd, buffer, length, flags));
}

ssize_t sendto(int fd, const void *buffer, size_t length, int flags, const struct sockaddr *address, socklen_t address_length)
{
    (void)address_length;
    if (!address) {
        errno = EDESTADDRREQ;
        return -1;
    }
    if (flags & ~MSG_NOSIGNAL) {
        errno = EOPNOTSUPP;
        return -1;
    }
    return __tiger_result(SYS(TIGER_SYS_SENDTO, fd, buffer, length, address));
}

ssize_t recvfrom(int fd, void *buffer, size_t length, int flags, struct sockaddr *address, socklen_t *address_length)
{
    if (flags != 0) {
        errno = EOPNOTSUPP;
        return -1;
    }
    /* RECVFROM2 carries the caller's capacity in the record. The old RECVFROM
     * has no capacity argument and now rejects a non-null address instead of
     * writing a 16-byte sockaddr_in into an unknown-sized buffer. A caller that
     * supplies an address without an address_length still receives its data,
     * but no source address: there is no capacity to validate in that case. */
    struct tiger_recvfrom2 record;
    struct tiger_recvfrom2 *source = 0;
    socklen_t capacity = 0;
    if (address && address_length) {
        capacity = *address_length;
        record.capacity = capacity;
        record.length = 0;
        memset(record.address, 0, sizeof record.address);
        source = &record;
    }
    long result = __tiger_result(SYS(TIGER_SYS_RECVFROM2, fd, buffer, length, source));
    if (result >= 0 && address && address_length) {
        socklen_t actual = record.length;
        socklen_t copied = capacity < actual ? capacity : actual;
        if (copied > sizeof record.address) {
            copied = sizeof record.address;
        }
        memcpy(address, record.address, copied);
        *address_length = actual;
    }
    return result;
}

int shutdown(int fd, int how)
{
    return (int)__tiger_result(SYS(TIGER_SYS_SHUTDOWN, fd, how, 0, 0));
}

int getsockname(int fd, struct sockaddr *address, socklen_t *length)
{
    return (int)__tiger_result(SYS(TIGER_SYS_GETSOCKNAME, fd, address, length, 0));
}

int getpeername(int fd, struct sockaddr *address, socklen_t *length)
{
    return (int)__tiger_result(SYS(TIGER_SYS_GETPEERNAME, fd, address, length, 0));
}

/* The kernel stores timeouts as milliseconds. POSIX passes a timeval, so it is
 * converted here; SO_REUSEADDR is accepted because this stack never has to bind
 * around a lingering TIME_WAIT listener. */
int setsockopt(int fd, int level, int option, const void *value, socklen_t length)
{
    if (level != SOL_SOCKET) {
        errno = EOPNOTSUPP;
        return -1;
    }
    if (option == SO_REUSEADDR) {
        return 0;
    }
    if (option == SO_RCVTIMEO || option == SO_SNDTIMEO) {
        if (!value || length < sizeof(struct timeval)) {
            errno = EINVAL;
            return -1;
        }
        const struct timeval *timeout = value;
        if (timeout->tv_sec < 0 || timeout->tv_usec < 0 || timeout->tv_usec >= 1000000) {
            errno = EINVAL;
            return -1;
        }
        struct {
            int64_t seconds;
            int64_t nanos;
        } wire = {timeout->tv_sec, (int64_t)timeout->tv_usec * 1000};
        return (int)__tiger_result(SYS(TIGER_SYS_SETSOCKOPT, fd, level, option, &wire));
    }
    errno = ENOPROTOOPT;
    return -1;
}

int getsockopt(int fd, int level, int option, void *value, socklen_t *length)
{
    if (!value || !length) {
        errno = EFAULT;
        return -1;
    }
    if (*length < sizeof(int)) {
        errno = EINVAL;
        return -1;
    }
    /* ABI 1.19: the kernel reports SO_ERROR (and nothing else yet), so a
     * portable runtime can finish a nonblocking connect without inventing a
     * result. The trampoline carries four arguments; the caller's capacity is
     * checked and updated here. */
    long result = __tiger_result(SYS(TIGER_SYS_GETSOCKOPT, fd, level, option, value));
    if (result < 0) {
        return (int)result;
    }
    *length = sizeof(int);
    return (int)result;
}

int poll(struct pollfd *fds, nfds_t count, int timeout_ms)
{
    if (!fds && count) {
        errno = EFAULT;
        return -1;
    }
    return (int)__tiger_result(SYS(TIGER_SYS_POLL, fds, count, timeout_ms, 0));
}

/* ---- address conversion ---- */

static int parse_ipv4(const char *text, unsigned char out[4])
{
    int part = 0;
    const char *at = text;
    while (part < 4) {
        if (*at < '0' || *at > '9') {
            return 0;
        }
        unsigned value = 0;
        int digits = 0;
        while (*at >= '0' && *at <= '9') {
            value = value * 10 + (unsigned)(*at - '0');
            if (++digits > 3 || value > 255) {
                return 0;
            }
            at++;
        }
        out[part++] = (unsigned char)value;
        if (part == 4) {
            break;
        }
        if (*at++ != '.') {
            return 0;
        }
    }
    return *at == 0;
}

int inet_pton(int family, const char *text, void *address)
{
    if (family != AF_INET) {
        errno = EAFNOSUPPORT;
        return -1;
    }
    unsigned char bytes[4];
    if (!text || !address || !parse_ipv4(text, bytes)) {
        return 0;
    }
    memcpy(address, bytes, 4);
    return 1;
}

const char *inet_ntop(int family, const void *address, char *text, socklen_t length)
{
    if (family != AF_INET) {
        errno = EAFNOSUPPORT;
        return NULL;
    }
    const unsigned char *bytes = address;
    int needed = snprintf(NULL, 0, "%u.%u.%u.%u", bytes[0], bytes[1], bytes[2], bytes[3]) + 1;
    if (!text || length < (socklen_t)needed) {
        errno = ENOSPC;
        return NULL;
    }
    snprintf(text, length, "%u.%u.%u.%u", bytes[0], bytes[1], bytes[2], bytes[3]);
    return text;
}

int inet_aton(const char *text, struct in_addr *address)
{
    unsigned char bytes[4];
    if (!parse_ipv4(text, bytes)) {
        return 0;
    }
    memcpy(&address->s_addr, bytes, 4);
    return 1;
}

in_addr_t inet_addr(const char *text)
{
    struct in_addr address;
    return inet_aton(text, &address) ? address.s_addr : INADDR_BROADCAST;
}

char *inet_ntoa(struct in_addr address)
{
    static char text[INET_ADDRSTRLEN];
    inet_ntop(AF_INET, &address.s_addr, text, sizeof text);
    return text;
}

/* ---- resolver ---- */

struct hostent *gethostbyname(const char *name)
{
    static char hostname[256];
    static char *aliases[1];
    static char *addresses[2];
    static struct in_addr address;
    static struct hostent result;

    size_t length = strlen(name);
    if (length == 0 || length >= sizeof hostname) {
        errno = EINVAL;
        return NULL;
    }
    memcpy(hostname, name, length + 1);
    long raw = SYS(TIGER_SYS_RESOLVE, hostname, length, &address.s_addr, 0);
    if (raw < 0) {
        errno = (int)-raw;
        return NULL;
    }
    addresses[0] = (char *)&address;
    addresses[1] = NULL;
    aliases[0] = NULL;
    result.h_name = hostname;
    result.h_aliases = aliases;
    result.h_addrtype = AF_INET;
    result.h_length = 4;
    result.h_addr_list = addresses;
    return &result;
}

/* ---- messages with ancillary data ---- */

ssize_t sendmsg(int fd, const struct msghdr *message, int flags)
{
    if (!message) {
        errno = EFAULT;
        return -1;
    }
    if (flags & ~(MSG_NOSIGNAL | MSG_DONTWAIT)) {
        errno = EOPNOTSUPP;
        return -1;
    }
    return __tiger_result(SYS(TIGER_SYS_SENDMSG, fd, message, flags, 0));
}

ssize_t recvmsg(int fd, struct msghdr *message, int flags)
{
    if (!message) {
        errno = EFAULT;
        return -1;
    }
    /* MSG_CMSG_CLOEXEC is accepted by POSIX but this kernel installs received
     * descriptors without close-on-exec; reporting EOPNOTSUPP is honest. */
    if (flags & ~(MSG_DONTWAIT)) {
        errno = EOPNOTSUPP;
        return -1;
    }
    return __tiger_result(SYS(TIGER_SYS_RECVMSG, fd, message, flags, 0));
}
