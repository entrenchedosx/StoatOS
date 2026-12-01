/* fma.c needs only a count-leading-zeros helper from musl's atomic.h. */
#ifndef STOAT_LIBM_ATOMIC_H
#define STOAT_LIBM_ATOMIC_H
#include <stdint.h>
static inline int a_clz_64(uint64_t x)
{
    return __builtin_clzll(x);
}
#endif
