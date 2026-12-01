/* Square root entry points for compilers without a sqrt builtin.
 *
 * Clang and GCC inline `__builtin_sqrt` (math.h exposes the inline wrappers),
 * so the StoatOS runtime never needed linker symbols for these functions. A
 * compiler without the builtin (TinyCC) calls them instead, and the same is
 * true for code built with -fno-builtin. The instruction is part of the SSE2
 * baseline this ABI requires; negative inputs produce the IEEE NaN and raise
 * the invalid-operation exception, matching this library's documented policy
 * of reporting math errors through floating-point exceptions rather than
 * errno (see docs/LIBM.md).
 */
/* math.h is deliberately not included: for Clang it defines static inline
 * sqrt/sqrtf/sqrtl, which would collide with these external definitions. */

double sqrt(double x)
{
    double result;
    __asm__("sqrtsd %1, %0" : "=x"(result) : "x"(x));
    return result;
}

float sqrtf(float x)
{
    float result;
    __asm__("sqrtss %1, %0" : "=x"(result) : "x"(x));
    return result;
}

long double sqrtl(long double x)
{
    /* x86-64 long double is the x87 80-bit format. */
    long double result;
    __asm__("fsqrt" : "=t"(result) : "0"(x));
    return result;
}
