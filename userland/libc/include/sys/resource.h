#ifndef _SYS_RESOURCE_H
#define _SYS_RESOURCE_H

#include <tiger/cdefs.h>
__BEGIN_DECLS

/* TigerOS has fixed, per-process resource limits rather than an adjustable
 * rlimit policy. getrlimit() reports the limits the kernel and C library
 * actually enforce; setrlimit() does not exist because nothing can change
 * them at run time. */

typedef unsigned long rlim_t;

#define RLIM_INFINITY (~(rlim_t)0)

#define RLIMIT_CPU 0
#define RLIMIT_FSIZE 1
#define RLIMIT_DATA 2
#define RLIMIT_STACK 3
#define RLIMIT_CORE 4
#define RLIMIT_RSS 5
#define RLIMIT_NPROC 6
#define RLIMIT_NOFILE 7
#define RLIMIT_MEMLOCK 8
#define RLIMIT_AS 9

struct rlimit {
    rlim_t rlim_cur;
    rlim_t rlim_max;
};

int getrlimit(int resource, struct rlimit *limits);
/* The limits are fixed by the kernel; setrlimit reports EPERM. */
int setrlimit(int resource, const struct rlimit *limits);


__END_DECLS

#endif
