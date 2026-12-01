#ifndef _NETDB_H
#define _NETDB_H

#include <stoat/cdefs.h>
__BEGIN_DECLS

#include <netinet/in.h>
#include <sys/socket.h>

struct hostent {
    char *h_name;
    char **h_aliases;
    int h_addrtype;
    int h_length;
    char **h_addr_list;
};
#define h_addr h_addr_list[0]

/* StoatOS has one resolver: an A-record lookup over the interface's DNS
 * server. The result is static storage, so this is not thread-safe (allowed by
 * POSIX for gethostbyname). A PTR (reverse) lookup is not implemented: there
 * is no reverse resolver, so gethostbyaddr reports HOST_NOT_FOUND instead of
 * inventing a name. */
struct hostent *gethostbyname(const char *name);
struct hostent *gethostbyaddr(const void *address, socklen_t length, int family);

/* Host lookup error codes, kept in thread-local storage like errno. */
#define HOST_NOT_FOUND 1
#define TRY_AGAIN 2
#define NO_RECOVERY 3
#define NO_DATA 4
#define NO_ADDRESS NO_DATA

extern __thread int h_errno;
const char *hstrerror(int error);

/* The protocol database exists in the C library; the kernel implements these
 * four protocols. */
struct protoent {
    char *p_name;
    char **p_aliases;
    int p_proto;
};

struct protoent *getprotobyname(const char *name);
struct protoent *getprotobynumber(int protocol);


__END_DECLS

#endif
