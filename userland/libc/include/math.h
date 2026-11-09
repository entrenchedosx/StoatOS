#ifndef _MATH_H
#define _MATH_H

/*
 * TigerOS has no math library yet. This header gives:
 *  - the classification macros and constants (printf, scanf and strtod need them),
 *  - fabs, sqrt and copysign as inline functions over the compiler builtins, which
 *    the CPU implements with single instructions (they are real, not stubs),
 *  - declarations of the rest of the C99 functions, so that C++ headers such as
 *    <cmath> compile. These have NO definitions: a program that calls one fails to
 *    link instead of getting a wrong answer.
 */
#ifdef __cplusplus
extern "C" {
#endif

#define HUGE_VAL __builtin_huge_val()
#define HUGE_VALF __builtin_huge_valf()
#define HUGE_VALL __builtin_huge_vall()
#define INFINITY __builtin_inff()
#define NAN __builtin_nanf("")
#define M_PI 3.14159265358979323846
#define M_E 2.7182818284590452354

#define FP_NAN 0
#define FP_INFINITE 1
#define FP_ZERO 2
#define FP_SUBNORMAL 3
#define FP_NORMAL 4
#define FP_ILOGB0 (-2147483647 - 1)
#define FP_ILOGBNAN (-2147483647 - 1)
#define MATH_ERRNO 1
#define MATH_ERREXCEPT 2
#define math_errhandling 0

typedef float float_t;
typedef double double_t;

#define fpclassify(x) __builtin_fpclassify(FP_NAN, FP_INFINITE, FP_NORMAL, FP_SUBNORMAL, FP_ZERO, x)
#define isnan(x) __builtin_isnan(x)
#define isinf(x) __builtin_isinf(x)
#define isfinite(x) __builtin_isfinite(x)
#define isnormal(x) __builtin_isnormal(x)
#define signbit(x) __builtin_signbit(x)
#define isgreater(x, y) __builtin_isgreater(x, y)
#define isgreaterequal(x, y) __builtin_isgreaterequal(x, y)
#define isless(x, y) __builtin_isless(x, y)
#define islessequal(x, y) __builtin_islessequal(x, y)
#define islessgreater(x, y) __builtin_islessgreater(x, y)
#define isunordered(x, y) __builtin_isunordered(x, y)

static inline double fabs(double x) { return __builtin_fabs(x); }
static inline float fabsf(float x) { return __builtin_fabsf(x); }
static inline long double fabsl(long double x) { return __builtin_fabsl(x); }
static inline double sqrt(double x) { return __builtin_sqrt(x); }
static inline float sqrtf(float x) { return __builtin_sqrtf(x); }
static inline long double sqrtl(long double x) { return __builtin_sqrtl(x); }
static inline double copysign(double x, double y) { return __builtin_copysign(x, y); }
static inline float copysignf(float x, float y) { return __builtin_copysignf(x, y); }
static inline long double copysignl(long double x, long double y) { return __builtin_copysignl(x, y); }

#define __TIGER_MATH1(name) double name(double); float name##f(float); long double name##l(long double);
#define __TIGER_MATH2(name) double name(double, double); float name##f(float, float); long double name##l(long double, long double);
__TIGER_MATH1(acos) __TIGER_MATH1(asin) __TIGER_MATH1(atan) __TIGER_MATH2(atan2)
__TIGER_MATH1(cos) __TIGER_MATH1(sin) __TIGER_MATH1(tan)
__TIGER_MATH1(acosh) __TIGER_MATH1(asinh) __TIGER_MATH1(atanh)
__TIGER_MATH1(cosh) __TIGER_MATH1(sinh) __TIGER_MATH1(tanh)
__TIGER_MATH1(exp) __TIGER_MATH1(exp2) __TIGER_MATH1(expm1)
__TIGER_MATH1(log) __TIGER_MATH1(log10) __TIGER_MATH1(log1p) __TIGER_MATH1(log2) __TIGER_MATH1(logb)
__TIGER_MATH1(cbrt) __TIGER_MATH2(hypot) __TIGER_MATH2(pow)
__TIGER_MATH1(erf) __TIGER_MATH1(erfc) __TIGER_MATH1(lgamma) __TIGER_MATH1(tgamma)
__TIGER_MATH1(ceil) __TIGER_MATH1(floor) __TIGER_MATH1(nearbyint) __TIGER_MATH1(rint)
__TIGER_MATH1(round) __TIGER_MATH1(trunc)
__TIGER_MATH2(fmod) __TIGER_MATH2(remainder) __TIGER_MATH2(fdim) __TIGER_MATH2(fmax) __TIGER_MATH2(fmin)
__TIGER_MATH2(nextafter)
double frexp(double, int *); float frexpf(float, int *); long double frexpl(long double, int *);
double ldexp(double, int); float ldexpf(float, int); long double ldexpl(long double, int);
double modf(double, double *); float modff(float, float *); long double modfl(long double, long double *);
double scalbn(double, int); float scalbnf(float, int); long double scalbnl(long double, int);
double scalbln(double, long); float scalblnf(float, long); long double scalblnl(long double, long);
int ilogb(double); int ilogbf(float); int ilogbl(long double);
long lround(double); long lroundf(float); long lroundl(long double);
long long llround(double); long long llroundf(float); long long llroundl(long double);
long lrint(double); long lrintf(float); long lrintl(long double);
long long llrint(double); long long llrintf(float); long long llrintl(long double);
double remquo(double, double, int *); float remquof(float, float, int *); long double remquol(long double, long double, int *);
double fma(double, double, double); float fmaf(float, float, float); long double fmal(long double, long double, long double);
double nan(const char *); float nanf(const char *); long double nanl(const char *);
double nexttoward(double, long double); float nexttowardf(float, long double); long double nexttowardl(long double, long double);

#ifdef __cplusplus
}
#endif

#endif
