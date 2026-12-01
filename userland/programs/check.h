/* Assertions for the StoatOS test programs. A failed check names the file,
 * line and expression on standard error (the console) and exits with status 1,
 * which the runner reports as a failure of that program. */
#ifndef CHECK_H
#define CHECK_H

#include <errno.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#define CHECK(condition)                                                                           \
    do {                                                                                           \
        if (!(condition)) {                                                                        \
            fprintf(stderr, "%s:%d: check failed: %s (errno=%d)\n", __FILE__, __LINE__, #condition, errno); \
            exit(1);                                                                               \
        }                                                                                          \
    } while (0)

/* The call must fail with -1 and exactly this errno. */
#define CHECK_FAILS(call, code)                                                                    \
    do {                                                                                           \
        errno = 0;                                                                                 \
        long check_result_ = (long)(call);                                                         \
        if (check_result_ != -1 || errno != (code)) {                                              \
            fprintf(stderr, "%s:%d: %s returned %ld errno=%d, wanted -1 errno=%d\n", __FILE__, __LINE__, #call, \
                    check_result_, errno, (code));                                                 \
            exit(1);                                                                               \
        }                                                                                          \
    } while (0)

/* A pointer-returning call must return NULL with exactly this errno. */
#define CHECK_NULL(call, code)                                                                     \
    do {                                                                                           \
        errno = 0;                                                                                 \
        const void *check_pointer_ = (call);                                                       \
        if (check_pointer_ != NULL || errno != (code)) {                                           \
            fprintf(stderr, "%s:%d: %s returned %p errno=%d, wanted NULL errno=%d\n", __FILE__, __LINE__, #call, \
                    check_pointer_, errno, (code));                                                \
            exit(1);                                                                               \
        }                                                                                          \
    } while (0)

/* A raw kernel result must be exactly this negative errno. */
#define CHECK_RAW(call, negative_errno)                                                            \
    do {                                                                                           \
        long check_raw_ = (long)(call);                                                            \
        if (check_raw_ != (negative_errno)) {                                                      \
            fprintf(stderr, "%s:%d: %s returned %ld, wanted %ld\n", __FILE__, __LINE__, #call, check_raw_, \
                    (long)(negative_errno));                                                       \
            exit(1);                                                                               \
        }                                                                                          \
    } while (0)

#define PASS(name)                    \
    do {                              \
        printf("%s PASS\n", (name));  \
        fflush(stdout);               \
        return 0;                     \
    } while (0)

#endif
