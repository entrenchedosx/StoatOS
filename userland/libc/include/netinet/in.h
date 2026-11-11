#ifndef _NETINET_IN_H
#define _NETINET_IN_H

#include <tiger/cdefs.h>
__BEGIN_DECLS

#include <stdint.h>
#include <sys/socket.h>
#include <sys/time.h>

typedef uint16_t in_port_t;
typedef uint32_t in_addr_t;

struct in_addr {
    in_addr_t s_addr;
};

#define INADDR_ANY ((in_addr_t)0x00000000)
#define INADDR_LOOPBACK ((in_addr_t)0x7f000001)
#define INADDR_BROADCAST ((in_addr_t)0xffffffff)

struct sockaddr_in {
    sa_family_t sin_family;
    in_port_t sin_port;
    struct in_addr sin_addr;
    unsigned char sin_zero[8];
};

/* Multicast membership structure. TigerOS has no multicast routing, so the
 * socket-option calls that use it report ENOPROTOOPT. */
struct ip_mreq {
    struct in_addr imr_multiaddr;
    struct in_addr imr_interface;
};

#if defined(__BYTE_ORDER__) && __BYTE_ORDER__ == __ORDER_LITTLE_ENDIAN__
static inline uint16_t tiger_htons(uint16_t value)
{
    return (uint16_t)((value << 8) | (value >> 8));
}
static inline uint32_t tiger_htonl(uint32_t value)
{
    return __builtin_bswap32(value);
}
#else
#define tiger_htons(value) (value)
#define tiger_htonl(value) (value)
#endif
#define htons(value) tiger_htons((uint16_t)(value))
#define ntohs(value) tiger_htons((uint16_t)(value))
#define htonl(value) tiger_htonl((uint32_t)(value))
#define ntohl(value) tiger_htonl((uint32_t)(value))


__END_DECLS

#endif
