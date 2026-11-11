#ifndef _SYS_RANDOM_H
#define _SYS_RANDOM_H

#include <stddef.h>
#include <sys/types.h>
#include <tiger/cdefs.h>
__BEGIN_DECLS

/* Fills the buffer with cryptographically secure random bytes from the kernel
 * (ABI 1.12). Requests above 256 bytes are served in several calls. flags must
 * be zero. Returns the number of bytes written, or -1 with errno set. */
ssize_t getrandom(void *buffer, size_t length, unsigned int flags);

__END_DECLS

#endif
