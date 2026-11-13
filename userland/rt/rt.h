/* Shared reporting for the firefox-runtime guest tests. Each check prints
 * `rt: PASS <name>` or `rt: FAIL <name>` on standard output. The host harness
 * scans the sources for every rt_check("<name>" call and requires a PASS line
 * for each one, so a check that is skipped, renamed or never reached fails the
 * suite instead of silently vanishing. */
#ifndef TIGER_RT_H
#define TIGER_RT_H

#include <stdio.h>

static int rt_failures;

static inline void rt_check(const char *name, int ok)
{
    printf("rt: %s %s\n", ok ? "PASS" : "FAIL", name);
    fflush(stdout); /* a hang or crash later must not lose the lines already earned */
    if (!ok) {
        rt_failures++;
    }
}

static inline int rt_finish(const char *program)
{
    printf("rt: %s done failures=%d\n", program, rt_failures);
    return rt_failures == 0 ? 0 : 1;
}

#endif
