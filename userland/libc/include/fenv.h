#ifndef _FENV_H
#define _FENV_H

/* Floating-point environment over the SSE control/status register (MXCSR),
 * which is what compiled x86-64 double and float code uses. The x87 unit is
 * not touched, so long double arithmetic is not covered. Exception and rounding
 * constants follow the x87 control-word layout used by other x86-64 libcs. */
#ifdef __cplusplus
extern "C" {
#endif

#define FE_INVALID 1
#define FE_DIVBYZERO 4
#define FE_OVERFLOW 8
#define FE_UNDERFLOW 16
#define FE_INEXACT 32
#define FE_ALL_EXCEPT 63

#define FE_TONEAREST 0
#define FE_DOWNWARD 0x400
#define FE_UPWARD 0x800
#define FE_TOWARDZERO 0xc00

typedef struct {
    unsigned int __mxcsr;
} fenv_t;
typedef unsigned short fexcept_t;

#define FE_DFL_ENV ((const fenv_t *)-1)

int feclearexcept(int);
int fegetexceptflag(fexcept_t *, int);
int feraiseexcept(int);
int fesetexceptflag(const fexcept_t *, int);
int fetestexcept(int);
int fegetround(void);
int fesetround(int);
int fegetenv(fenv_t *);
int feholdexcept(fenv_t *);
int fesetenv(const fenv_t *);
int feupdateenv(const fenv_t *);

#ifdef __cplusplus
}
#endif

#endif
