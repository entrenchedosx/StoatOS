#ifndef _ARPA_INET_H
#define _ARPA_INET_H

#include <tiger/cdefs.h>
__BEGIN_DECLS

#include <netinet/in.h>

#define INET_ADDRSTRLEN 16

in_addr_t inet_addr(const char *text);
int inet_aton(const char *text, struct in_addr *address);
char *inet_ntoa(struct in_addr address);
const char *inet_ntop(int family, const void *address, char *text, socklen_t length);
int inet_pton(int family, const char *text, void *address);


__END_DECLS

#endif
