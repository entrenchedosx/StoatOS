#ifndef _SYS_TIME_H
#define _SYS_TIME_H

#include <stoat/cdefs.h>
__BEGIN_DECLS

#include <sys/types.h>
#include <time.h>

struct timeval {
    time_t tv_sec;
    suseconds_t tv_usec;
};

struct timezone {
    int tz_minuteswest;
    int tz_dsttime;
};

int gettimeofday(struct timeval *restrict result, void *restrict timezone);
int utimes(const char *path, const struct timeval times[2]);


__END_DECLS

#endif
