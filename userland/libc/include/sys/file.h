#ifndef _SYS_FILE_H
#define _SYS_FILE_H

#include <stoat/cdefs.h>
__BEGIN_DECLS

/* flock: advisory whole-file locks owned by the open file description
 * (ABI 1.14). LOCK_NB makes a conflict return -1 with EWOULDBLOCK; without it
 * the call retries until the lock is free. */
#define LOCK_SH 1
#define LOCK_EX 2
#define LOCK_NB 4
#define LOCK_UN 8

int flock(int fd, int operation);


__END_DECLS

#endif
