/* Absolute-value entry points for compilers without a fabs builtin.
 *
 * math.h supplies inline `__builtin_fabs` wrappers for Clang and GCC, so the
 * runtime did not need linker symbols before the in-OS compiler existed.
 * TinyCC has no such builtin and calls these functions. The bit operations are
 * exact, including for negative zero and NaNs (the sign bit is cleared).
 */
/* math.h is deliberately not included: for Clang it defines static inline
 * fabs/fabsf/fabsl, which would collide with these external definitions. */

double fabs(double x)
{
    union {
        double value;
        unsigned long bits;
    } number = {x};
    number.bits &= 0x7fffffffffffffffUL;
    return number.value;
}

float fabsf(float x)
{
    union {
        float value;
        unsigned int bits;
    } number = {x};
    number.bits &= 0x7fffffffU;
    return number.value;
}

long double fabsl(long double x)
{
    /* The compiler builtin is inline for the 80-bit format and has no libcall. */
    return __builtin_fabsl(x);
}
