#ifndef _LIMITS_H
#define _LIMITS_H

#include <tiger/cdefs.h>
__BEGIN_DECLS

#define CHAR_BIT 8
#define SCHAR_MIN (-128)
#define SCHAR_MAX 127
#define UCHAR_MAX 255
#define CHAR_MIN SCHAR_MIN
#define CHAR_MAX SCHAR_MAX
#define SHRT_MIN (-SHRT_MAX - 1)
#define SHRT_MAX __SHRT_MAX__
#define USHRT_MAX 65535
#define INT_MAX __INT_MAX__
#define INT_MIN (-INT_MAX - 1)
#define UINT_MAX (INT_MAX * 2U + 1U)
#define LONG_MAX __LONG_MAX__
#define LONG_MIN (-LONG_MAX - 1L)
#define ULONG_MAX (LONG_MAX * 2UL + 1UL)
#define LLONG_MAX __LONG_LONG_MAX__
#define LLONG_MIN (-LLONG_MAX - 1LL)
#define ULLONG_MAX (LLONG_MAX * 2ULL + 1ULL)
#define MB_LEN_MAX 4

#define SSIZE_MAX LONG_MAX
#define PATH_MAX 256   /* the kernel accepts paths of at most 255 bytes */
#define NAME_MAX 255
#define PIPE_BUF 4096
#define OPEN_MAX 64
#define ARG_MAX 32768

/* Threads (see pthread.h): the kernel allows 16 threads per process. */
#define PTHREAD_THREADS_MAX 16
#define PTHREAD_KEYS_MAX 128
#define PTHREAD_DESTRUCTOR_ITERATIONS 4
#define PTHREAD_STACK_MIN 16384


__END_DECLS

#endif
