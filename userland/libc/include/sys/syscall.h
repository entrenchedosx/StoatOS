#ifndef _SYS_SYSCALL_H
#define _SYS_SYSCALL_H

#include <stoat/syscall.h>

/* Conventional names used by portable code, mapped to the StoatOS ABI. */
#define __NR_gettid STOAT_SYS_GETTID_49
#define SYS_gettid __NR_gettid
#define __NR_getrandom STOAT_SYS_GETRANDOM
#define SYS_getrandom __NR_getrandom
#define __NR_clock_gettime STOAT_SYS_CLOCK_GETTIME
#define SYS_clock_gettime __NR_clock_gettime

#endif
