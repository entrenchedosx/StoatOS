#ifndef _NETDB_H
#define _NETDB_H

#include <tiger/cdefs.h>
__BEGIN_DECLS

#include <netinet/in.h>

struct hostent {
    char *h_name;
    char **h_aliases;
    int h_addrtype;
    int h_length;
    char **h_addr_list;
};
#define h_addr h_addr_list[0]

/* TigerOS has one resolver: an A-record lookup over the interface's DNS
 * server. The result is static storage, so this is not thread-safe (allowed by
 * POSIX for gethostbyname). */
struct hostent *gethostbyname(const char *name);


__END_DECLS

#endif
