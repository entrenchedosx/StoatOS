# libm (StoatOS 3.0 phase 2)

The double and float math functions are **musl 1.2.5** (`src/math`, MIT licence, `userland/libm/COPYRIGHT.musl`),
vendored unmodified except where listed below. Release tarball SHA-256 (checked when vendoring):
`a9a118bbe84d8764da0ea0d28b3ab3fae8477fc7e4085d90102b8596fc7c75e4`.
These are the FreeBSD/ARM-optimized-routines implementations, not series substitutes.

## What is provided

`sin cos tan asin acos atan atan2 sinh cosh tanh asinh acosh atanh exp exp2 exp10 expm1 log log2 log10 log1p logb pow
cbrt hypot erf erfc lgamma tgamma fmod remainder remquo fma fdim fmin fmax ceil floor trunc round rint nearbyint lrint
llrint lround llround ldexp scalbn scalbln frexp modf ilogb nextafter nan sincos j0 j1 jn y0 y1 yn significand` and their
`f` (float) variants. `fabs`, `sqrt`, `copysign` stay inline over the compiler builtins (`sqrtsd`). `<fenv.h>` is
implemented over MXCSR (`userland/libc/src/fenv.c`): exception flags, the four rounding modes, `fegetenv`/`fesetenv`.

## Behaviour

* NaN, infinities, signed zeros, subnormals, overflow and underflow follow C99 Annex F.
* Domain and range errors raise the IEEE exception flags (`FE_INVALID`, `FE_DIVBYZERO`, `FE_OVERFLOW`); **`errno` is not
  set** (`math_errhandling == MATH_ERREXCEPT`).
* Thread safe: no shared mutable state apart from the per-thread MXCSR (`signgam` is a plain global, as in musl).
* Accuracy is musl's documented bound: below 1 ULP for most functions, a few ULP for `pow`, `tgamma`, the Bessel
  functions; the guest test checks known values within those bounds.

## Not provided (NOT IMPLEMENTED)

* All `long double` variants (`sinl`, `expl`, `fmal`, `nexttoward`, ...). They are declared in `<math.h>` so C++ headers
  compile, but have no definition: a program using one fails to link instead of getting a wrong answer. The x87 unit's
  environment is also not part of `<fenv.h>`.
* `cexp`/`<complex.h>`, `<tgmath.h>`, `fegetexceptflag` x87 state.

## StoatOS changes to the vendored sources

* `weak_alias` users (`exp10`, `exp10f`, `lgamma_r`, `lgammaf_r`, `remainder`, `remainderf`, `signgam`, `tgamma`) get a
  first line `#include "features.h"` (the shim in `userland/libm/compat/` that defines `weak`, `hidden`, `weak_alias`).
* `compat/atomic.h` supplies the one helper `fma.c` takes from musl's atomic header.
* `fabs`, `fabsf`, `copysign`, `copysignf`, `sqrt`, `sqrtf`, `fmal`, `nexttoward*` are not compiled; the x86-64 assembly
  `lrint`/`llrint` variants replace the generic ones.

## Test

`userland/programs/rt-libm.c`, run by `cargo xtask firefox-runtime`: known values with ULP bounds (including `sin(1e22)`
for large-argument reduction), atan2 quadrants, signed-zero, NaN and infinity rules, `pow` edge cases, subnormal and limit
values, exception flags, the four rounding modes, float variants, an 8001-point identity sweep and four-thread
reproducibility.
