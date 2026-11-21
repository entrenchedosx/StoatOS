/* copysign entry points for compilers without a builtin.
 *
 * Clang and GCC inline `__builtin_copysign`; TinyCC does not, so the symbol
 * must exist for programs it compiles. The magnitude of x and the sign of y
 * are combined without arithmetic, which also handles zero and NaN correctly.
 */
/* math.h is deliberately not included: for Clang it defines static inline
 * copysign/copysignf/copysignl, which would collide with these definitions. */

double copysign(double x, double y)
{
    union {
        double value;
        unsigned long bits;
    } magnitude = {x}, sign = {y};
    magnitude.bits = (magnitude.bits & 0x7fffffffffffffffUL) | (sign.bits & 0x8000000000000000UL);
    return magnitude.value;
}

float copysignf(float x, float y)
{
    union {
        float value;
        unsigned int bits;
    } magnitude = {x}, sign = {y};
    magnitude.bits = (magnitude.bits & 0x7fffffffU) | (sign.bits & 0x80000000U);
    return magnitude.value;
}

long double copysignl(long double x, long double y)
{
    return __builtin_copysignl(x, y);
}
