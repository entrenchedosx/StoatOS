/* The few <math.h> functions that exist. TigerOS has no libm: everything else in
 * <math.h> is declared but not defined, so a program that needs it fails to link.
 * These are exact (bit manipulation, no approximation), for double and float. */
#include <math.h>
#include <stdint.h>
#include <string.h>

double trunc(double x)
{
    uint64_t bits;
    memcpy(&bits, &x, sizeof bits);
    int exponent = (int)((bits >> 52) & 0x7ff) - 1023;
    if (exponent >= 52) {
        return x; /* already integral, infinite or NaN */
    }
    if (exponent < 0) {
        bits &= 0x8000000000000000ull; /* |x| < 1: a signed zero */
    } else {
        bits &= ~((1ull << (52 - exponent)) - 1);
    }
    memcpy(&x, &bits, sizeof x);
    return x;
}

float truncf(float x)
{
    uint32_t bits;
    memcpy(&bits, &x, sizeof bits);
    int exponent = (int)((bits >> 23) & 0xff) - 127;
    if (exponent >= 23) {
        return x;
    }
    if (exponent < 0) {
        bits &= 0x80000000u;
    } else {
        bits &= ~((1u << (23 - exponent)) - 1);
    }
    memcpy(&x, &bits, sizeof x);
    return x;
}

double floor(double x)
{
    double t = trunc(x);
    return (x < 0 && t != x) ? t - 1.0 : t;
}

double ceil(double x)
{
    double t = trunc(x);
    return (x > 0 && t != x) ? t + 1.0 : t;
}

float floorf(float x)
{
    float t = truncf(x);
    return (x < 0 && t != x) ? t - 1.0f : t;
}

float ceilf(float x)
{
    float t = truncf(x);
    return (x > 0 && t != x) ? t + 1.0f : t;
}

/* Halfway cases round away from zero, as C specifies. */
double round(double x)
{
    double t = trunc(x);
    double diff = x - t;
    if (diff >= 0.5) {
        return t + 1.0;
    }
    if (diff <= -0.5) {
        return t - 1.0;
    }
    return t;
}

float roundf(float x)
{
    float t = truncf(x);
    float diff = x - t;
    if (diff >= 0.5f) {
        return t + 1.0f;
    }
    if (diff <= -0.5f) {
        return t - 1.0f;
    }
    return t;
}
