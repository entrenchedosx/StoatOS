/* Protocol database and host-lookup error state.
 *
 * The protocol entries are the ones StoatOS actually implements. Reverse DNS
 * (PTR) is not implemented, so gethostbyaddr fails with HOST_NOT_FOUND rather
 * than returning a fabricated host name. */
#include "internal.h"
#include <netdb.h>
#include <string.h>

__thread int h_errno;

static char *no_aliases[] = {NULL};

static struct protoent protocols[] = {
    {"ip", no_aliases, IPPROTO_IP},
    {"icmp", no_aliases, IPPROTO_ICMP},
    {"tcp", no_aliases, IPPROTO_TCP},
    {"udp", no_aliases, IPPROTO_UDP},
};

struct protoent *getprotobyname(const char *name)
{
    if (!name) {
        return NULL;
    }
    for (size_t index = 0; index < sizeof protocols / sizeof protocols[0]; index++) {
        if (strcmp(name, protocols[index].p_name) == 0) {
            return &protocols[index];
        }
    }
    return NULL;
}

struct protoent *getprotobynumber(int protocol)
{
    for (size_t index = 0; index < sizeof protocols / sizeof protocols[0]; index++) {
        if (protocols[index].p_proto == protocol) {
            return &protocols[index];
        }
    }
    return NULL;
}

struct hostent *gethostbyaddr(const void *address, socklen_t length, int family)
{
    (void)address;
    (void)length;
    (void)family;
    /* There is no PTR resolver; this is a real failure, not an empty answer. */
    h_errno = HOST_NOT_FOUND;
    return NULL;
}

const char *hstrerror(int error)
{
    switch (error) {
    case 0: return "Resolver error 0 (no error)";
    case HOST_NOT_FOUND: return "Unknown host";
    case TRY_AGAIN: return "Host name lookup failure";
    case NO_RECOVERY: return "Unknown server error";
    case NO_DATA: return "No address associated with name";
    default: return "Unknown resolver error";
    }
}
