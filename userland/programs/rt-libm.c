/* libm correctness in the guest (docs/LIBM.md): known values with ULP bounds,
 * signed zeros, NaN, infinities, subnormals, overflow and underflow, domain
 * errors reported through floating-point exceptions, rounding modes, float
 * variants, identities over a sweep, and concurrent use from several threads.
 * Reference constants are correctly rounded decimal values computed offline. */
// stoat-stack: 128
#include <fenv.h>
#include <math.h>
#include <pthread.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>
#include "rt.h"

static int64_t ulp_distance(double a, double b)
{
    if (a == b) {
        return 0;
    }
    if (isnan(a) || isnan(b) || isinf(a) != isinf(b)) {
        return INT64_MAX;
    }
    int64_t x, y;
    memcpy(&x, &a, 8);
    memcpy(&y, &b, 8);
    if (x < 0) x = INT64_MIN - x;
    if (y < 0) y = INT64_MIN - y;
    return x > y ? x - y : y - x;
}

static int64_t ulp_distancef(float a, float b)
{
    if (a == b) {
        return 0;
    }
    if (isnan(a) || isnan(b)) {
        return INT64_MAX;
    }
    int32_t x, y;
    memcpy(&x, &a, 4);
    memcpy(&y, &b, 4);
    if (x < 0) x = INT32_MIN - x;
    if (y < 0) y = INT32_MIN - y;
    return x > y ? (int64_t)x - y : (int64_t)y - x;
}

static int near(double got, double want, int64_t ulps)
{
    return ulp_distance(got, want) <= ulps;
}

static int nearf(float got, float want, int64_t ulps)
{
    return ulp_distancef(got, want) <= ulps;
}

static int is_neg_zero(double x)
{
    return x == 0.0 && signbit(x);
}

static volatile double sink;

#define OUT_OF_RANGE_THREADS 4
struct sweep {
    double sum;
};

static void *sweep_thread(void *arg)
{
    struct sweep *s = arg;
    double acc = 0;
    for (int i = 1; i <= 2000; i++) {
        double x = i * 0.01;
        acc += sin(x) * cos(x) + exp(-x) + log(x) + pow(x, 0.5) + atan2(x, 1.0);
    }
    s->sum = acc;
    return NULL;
}

int main(void)
{
    printf("rt: libm test entered\n");
    fflush(stdout);
    volatile double probe = sin(1.0);
    printf("rt: sin(1.0) computed %d\n", probe > 0.84 && probe < 0.85);
    fflush(stdout);
#define T(call) do { puts("rt: > " #call); fflush(stdout); sink = (call); } while (0)
    /* Trace each function before calling it: if one ever hangs, the last line shows which. */
    T(asin(0.5)); T(acos(0.5)); T(atan(1.0)); T(atan2(1.0, -1.0)); T(exp(1.0)); T(exp2(10.0)); T(log(10.0)); T(log2(8.0));
    T(log10(1000.0)); T(log1p(1e-10)); T(expm1(1e-10)); T(pow(2.0, 0.5)); T(fmod(5.5, 2.0)); T(remainder(5.5, 2.0));
    T(hypot(3.0, 4.0)); T(cbrt(27.0)); T(sinh(1.0)); T(cosh(1.0)); T(tanh(1.0)); T(erf(1.0)); T(tgamma(5.0)); T(lgamma(10.0));
    T(fma(2.0, 3.0, 4.0)); T(floor(-1.5)); T(rint(2.5)); T(sinf(1.0f)); T(expf(1.0f)); T(powf(2.0f, 0.5f));
    puts("rt: trace of every function done");
    fflush(stdout);
    /* Known values. */
    rt_check("libm-sin-cos-tan", near(sin(1.0), 0.8414709848078965, 1) && near(cos(1.0), 0.5403023058681398, 1) && near(tan(1.0), 1.5574077246549023, 2));
    rt_check("libm-sin-large-argument", near(sin(1e22), -0.8522008497671888, 1) && near(cos(1e22), 0.5232147853951389, 1));
    rt_check("libm-inverse-trig", near(asin(0.5), 0.5235987755982989, 1) && near(acos(0.5), 1.0471975511965979, 1) && near(atan(1.0), 0.7853981633974483, 1));
    rt_check("libm-atan2-quadrants", near(atan2(1.0, -1.0), 2.356194490192345, 1) && near(atan2(-1.0, -1.0), -2.356194490192345, 1) && near(atan2(0.0, -0.0), M_PI, 0) && is_neg_zero(atan2(-0.0, 1.0)));
    rt_check("libm-exp", near(exp(1.0), 2.718281828459045, 1) && exp(0.0) == 1.0 && near(exp(-1.0), 0.36787944117144233, 1) && near(exp(100.0), 2.6881171418161356e43, 1));
    rt_check("libm-exp2", exp2(10.0) == 1024.0 && near(exp2(0.5), 1.4142135623730951, 1) && exp2(-1074.0) == 4.9406564584124654e-324);
    rt_check("libm-log-family", near(log(10.0), 2.302585092994046, 1) && log2(8.0) == 3.0 && near(log10(1000.0), 3.0, 1) && near(log1p(1e-10), 9.9999999995e-11, 1) && near(expm1(1e-10), 1.00000000005e-10, 1));
    rt_check("libm-pow", pow(2.0, 10.0) == 1024.0 && near(pow(2.0, 0.5), 1.4142135623730951, 1) && pow(10.0, 2.0) == 100.0 && pow(-2.0, 3.0) == -8.0);
    rt_check("libm-fmod-remainder", fmod(5.5, 2.0) == 1.5 && fmod(-5.5, 2.0) == -1.5 && remainder(5.5, 2.0) == -0.5 && remainder(5.0, 2.0) == 1.0);
    rt_check("libm-hypot-cbrt", hypot(3.0, 4.0) == 5.0 && near(hypot(1e300, 1e300), 1.4142135623730951e300, 1) && cbrt(27.0) == 3.0);
    int e = 0;
    double m = frexp(24.0, &e);
    double ip = 0;
    double fp = modf(3.25, &ip);
    rt_check("libm-ldexp-frexp-modf", ldexp(1.5, 4) == 24.0 && m == 0.75 && e == 5 && fp == 0.25 && ip == 3.0 && ldexp(1.0, -1074) == 4.9406564584124654e-324);
    rt_check("libm-nextafter", nextafter(1.0, 2.0) == 1.0000000000000002 && nextafter(0.0, 1.0) == 4.9406564584124654e-324 && nextafter(1.0, 0.0) == 0.9999999999999999 && nextafter(1.0, 1.0) == 1.0);
    rt_check("libm-hyperbolic", near(sinh(1.0), 1.1752011936438014, 2) && near(cosh(1.0), 1.5430806348152437, 2) && near(tanh(1.0), 0.7615941559557649, 2) && near(asinh(1.0), 0.881373587019543, 2) && near(atanh(0.5), 0.5493061443340548, 2));
    rt_check("libm-special-functions", near(erf(1.0), 0.8427007929497149, 2) && near(tgamma(5.0), 24.0, 2) && near(lgamma(10.0), 12.801827480081469, 2));
    rt_check("libm-rounding-functions", floor(-1.5) == -2.0 && ceil(-1.5) == -1.0 && trunc(-1.5) == -1.0 && round(2.5) == 3.0 && round(-2.5) == -3.0 && rint(2.5) == 2.0 && rint(3.5) == 4.0 && lround(-2.5) == -3 && lrint(2.5) == 2 && nearbyint(1.5) == 2.0);
    rt_check("libm-fma-fmin-fmax", fma(2.0, 3.0, 4.0) == 10.0 && near(fma(0.1, 10.0, -1.0), 5.551115123125783e-17, 0) && fmin(NAN, 1.0) == 1.0 && fmax(1.0, NAN) == 1.0 && fmax(-0.0, 0.0) == 0.0);

    /* Zeros, NaN, infinities. */
    rt_check("libm-signed-zero", is_neg_zero(sin(-0.0)) && is_neg_zero(atan(-0.0)) && is_neg_zero(sqrt(-0.0)) && is_neg_zero(ceil(-0.5)) && is_neg_zero(trunc(-0.5)) && is_neg_zero(round(-0.25)) && is_neg_zero(fmod(-0.0, 3.0)) && is_neg_zero(copysign(0.0, -1.0)));
    rt_check("libm-nan-propagation", isnan(sin(NAN)) && isnan(exp(NAN)) && isnan(log(NAN)) && isnan(pow(NAN, 2.0)) && pow(NAN, 0.0) == 1.0 && pow(1.0, NAN) == 1.0 && isnan(fmod(NAN, 1.0)) && isnan(atan2(NAN, 1.0)));
    rt_check("libm-infinity", isinf(exp(INFINITY)) && exp(-INFINITY) == 0.0 && isinf(log(INFINITY)) && sin(INFINITY) != sin(INFINITY) && atan(INFINITY) == M_PI_2 && tanh(INFINITY) == 1.0 && pow(2.0, -INFINITY) == 0.0 && isinf(pow(2.0, INFINITY)) && hypot(INFINITY, NAN) == INFINITY);
    rt_check("libm-pow-edge-cases", isinf(pow(0.0, -1.0)) && signbit(pow(-0.0, -3.0)) && pow(-0.0, 3.0) == 0.0 && isnan(pow(-8.0, 1.0 / 3.0)) && pow(-1.0, INFINITY) == 1.0 && pow(0.5, INFINITY) == 0.0 && pow(2.0, 0.0) == 1.0);
    rt_check("libm-subnormal-and-limits", ldexp(1.0, -1075) == 0.0 && isinf(scalbn(1.0, 1024)) && scalbn(1.0, -1022) == 2.2250738585072014e-308 && isinf(exp(710.0)) && exp(-746.0) == 0.0 && fpclassify(5e-324) == FP_SUBNORMAL && fpclassify(1e308 * 10) == FP_INFINITE);

    /* Domain and range errors raise the IEEE exceptions. */
    feclearexcept(FE_ALL_EXCEPT);
    sink = log(-1.0);
    int invalid = fetestexcept(FE_INVALID) != 0;
    feclearexcept(FE_ALL_EXCEPT);
    sink = log(0.0);
    int divzero = fetestexcept(FE_DIVBYZERO) != 0;
    feclearexcept(FE_ALL_EXCEPT);
    sink = exp(1000.0);
    int overflow = fetestexcept(FE_OVERFLOW) != 0;
    feclearexcept(FE_ALL_EXCEPT);
    sink = sqrt(-1.0);
    int sqrt_invalid = fetestexcept(FE_INVALID) != 0;
    feclearexcept(FE_ALL_EXCEPT);
    sink = 1.0 + sin(1.0);
    int quiet = fetestexcept(FE_INVALID | FE_DIVBYZERO | FE_OVERFLOW) == 0;
    rt_check("libm-domain-errors-raise-exceptions", invalid && divzero && overflow && sqrt_invalid && quiet && isnan(log(-1.0)) && isinf(log(0.0)) && log(0.0) < 0);

    /* Rounding modes affect rint and arithmetic. */
    volatile double one = 1.0, three = 3.0, two_one = 2.1, two_nine = 2.9, neg_two_one = -2.1, neg_two_nine = -2.9;
    int start_ok = fegetround() == FE_TONEAREST && rint(2.5) == 2.0 && fesetround(FE_UPWARD) == 0 && fegetround() == FE_UPWARD;
    double up = one / three;
    double rint_up = rint(two_one);
    fesetround(FE_DOWNWARD);
    double down = one / three;
    double rint_down = rint(two_nine);
    double rint_down_neg = rint(neg_two_one);
    fesetround(FE_TOWARDZERO);
    double rint_zero = rint(neg_two_nine);
    fesetround(FE_TONEAREST);
    printf("rt: rounding probe: up=%.20g down=%.20g rint(2.1)up=%g rint(2.9)down=%g rint(-2.1)down=%g rint(-2.9)zero=%g\n", up, down, rint_up, rint_down, rint_down_neg, rint_zero);
    fflush(stdout);
    rt_check("libm-rounding-mode-get-set", start_ok && fegetround() == FE_TONEAREST && fesetround(0x123) != 0);
    rt_check("libm-rounding-division-follows-mode", up > down && nextafter(down, 1.0) == up);
    rt_check("libm-rounding-rint-follows-mode", rint_up == 3.0 && rint_down == 2.0 && rint_down_neg == -3.0 && rint_zero == -2.0);

    /* Float variants. */
    rt_check("libm-float-variants", nearf(sinf(1.0f), 0.84147096f, 1) && nearf(cosf(1.0f), 0.5403023f, 1) && nearf(expf(1.0f), 2.7182817f, 1) && nearf(logf(10.0f), 2.3025851f, 1) && nearf(powf(2.0f, 0.5f), 1.4142135f, 1) && nearf(atan2f(1.0f, 1.0f), 0.7853982f, 1) && nearf(tanf(1.0f), 1.5574077f, 2) && nearf(hypotf(3.0f, 4.0f), 5.0f, 0) && fmodf(5.5f, 2.0f) == 1.5f && exp2f(10.0f) == 1024.0f && floorf(-1.5f) == -2.0f && roundf(2.5f) == 3.0f && truncf(-1.5f) == -1.0f && nextafterf(1.0f, 2.0f) == 1.00000012f);
    rt_check("libm-float-edge-cases", isnan(sinf(INFINITY)) && isinf(expf(100.0f)) && expf(-104.0f) == 0.0f && isinf(logf(0.0f)) && isnan(logf(-1.0f)) && ldexpf(1.0f, -149) == 1.40129846e-45f && is_neg_zero(sinf(-0.0f)));

    /* Identities over a sweep (catches range-reduction and table errors). */
    int bad = 0;
    int worst = 0;
    for (int i = -4000; i <= 4000; i++) {
        double x = i * 0.0731;
        double s = sin(x), c = cos(x);
        if (fabs(s * s + c * c - 1.0) > 1e-15) {
            bad++;
        }
        if (fabs(x) > 1e-3 && fabs(x) < 600.0) {
            double back = log(exp(x));
            int d = (int)ulp_distance(back, x);
            if (d > worst) worst = d;
        }
        if (fabs(sin(2 * x) - 2 * s * c) > 1e-15) {
            bad++;
        }
    }
    printf("rt: libm sweep worst log(exp(x)) error %d ulp\n", worst);
    rt_check("libm-identity-sweep", bad == 0 && worst <= 600); /* exp error is amplified by |x| for log(exp(x)) */
    int pow_bad = 0;
    for (int i = 1; i <= 500; i++) {
        double x = 0.37 * i;
        if (ulp_distance(pow(x, 2.0), x * x) > 1 || ulp_distance(pow(x, 0.5), sqrt(x)) > 1) {
            pow_bad++;
        }
    }
    rt_check("libm-pow-matches-multiply-and-sqrt", pow_bad == 0);

    /* Thread safety: same results from concurrent callers as from one. */
    struct sweep reference;
    sweep_thread(&reference);
    pthread_t threads[OUT_OF_RANGE_THREADS];
    struct sweep results[OUT_OF_RANGE_THREADS];
    for (int i = 0; i < OUT_OF_RANGE_THREADS; i++) {
        pthread_create(&threads[i], NULL, sweep_thread, &results[i]);
    }
    int same = 1;
    for (int i = 0; i < OUT_OF_RANGE_THREADS; i++) {
        pthread_join(threads[i], NULL);
        same = same && results[i].sum == reference.sum;
    }
    rt_check("libm-thread-safety", same);
    return rt_finish("rt-libm");
}
