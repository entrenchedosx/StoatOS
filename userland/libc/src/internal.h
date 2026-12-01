/* Declarations shared between the C library's own source files. */
#ifndef STOAT_LIBC_INTERNAL_H
#define STOAT_LIBC_INTERNAL_H

#include <errno.h>
#include <stdarg.h>
#include <stddef.h>
#include <stdint.h>
#include <sys/types.h>
#include <stoat/syscall.h>

/* Converts a raw kernel result (negative errno on failure) to the C
 * convention: -1 with errno set, or the non-negative value. */
static inline long __stoat_result(long raw)
{
    if (raw < 0) {
        errno = (int)-raw;
        return -1;
    }
    return raw;
}

struct flock;
int __record_lock(int fd, int command, struct flock *lock);
void __stdio_flush_all(void);
void __run_atexit(void);
_Noreturn void __stoat_exit(int status);

/* printf and scanf engines (format.c) */
typedef void (*__put_fn)(void *context, const char *text, size_t length);
int __format(__put_fn put, void *context, const char *format, va_list arguments);

struct __scan_source {
    int (*get)(void *context);
    void (*unget)(void *context, int c);
    void *context;
};
int __scan(const struct __scan_source *source, const char *format, va_list arguments);


#endif
