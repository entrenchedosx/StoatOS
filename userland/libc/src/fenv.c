/* <fenv.h> over MXCSR. Exception flags are bits 0-5 of MXCSR, the rounding
 * mode is bits 13-14; the public constants use the x87 layout (bits 10-11). */
#include <fenv.h>

static unsigned int read_mxcsr(void)
{
    unsigned int value;
    __asm__ __volatile__("stmxcsr %0" : "=m"(value));
    return value;
}

static void write_mxcsr(unsigned int value)
{
    __asm__ __volatile__("ldmxcsr %0" : : "m"(value));
}

int feclearexcept(int mask)
{
    write_mxcsr(read_mxcsr() & ~(unsigned int)(mask & FE_ALL_EXCEPT));
    return 0;
}

int fetestexcept(int mask)
{
    return (int)(read_mxcsr() & (unsigned int)(mask & FE_ALL_EXCEPT));
}

int feraiseexcept(int mask)
{
    /* Setting the sticky flag is observable through fetestexcept; unmasked
     * traps are never enabled by this C library, so no signal results. */
    write_mxcsr(read_mxcsr() | (unsigned int)(mask & FE_ALL_EXCEPT));
    return 0;
}

int fegetexceptflag(fexcept_t *flagp, int mask)
{
    *flagp = (fexcept_t)(read_mxcsr() & (unsigned int)(mask & FE_ALL_EXCEPT));
    return 0;
}

int fesetexceptflag(const fexcept_t *flagp, int mask)
{
    unsigned int m = (unsigned int)(mask & FE_ALL_EXCEPT);
    write_mxcsr((read_mxcsr() & ~m) | (*flagp & m));
    return 0;
}

int fegetround(void)
{
    return (int)((read_mxcsr() >> 3) & 0xc00);
}

int fesetround(int mode)
{
    if (mode != FE_TONEAREST && mode != FE_DOWNWARD && mode != FE_UPWARD && mode != FE_TOWARDZERO) {
        return -1;
    }
    write_mxcsr((read_mxcsr() & ~0x6000u) | ((unsigned int)mode << 3));
    return 0;
}

int fegetenv(fenv_t *env)
{
    env->__mxcsr = read_mxcsr();
    return 0;
}

int fesetenv(const fenv_t *env)
{
    write_mxcsr(env == FE_DFL_ENV ? 0x1f80u : env->__mxcsr);
    return 0;
}

int feholdexcept(fenv_t *env)
{
    env->__mxcsr = read_mxcsr();
    write_mxcsr(env->__mxcsr & ~(unsigned int)FE_ALL_EXCEPT);
    return 0;
}

int feupdateenv(const fenv_t *env)
{
    unsigned int pending = read_mxcsr() & (unsigned int)FE_ALL_EXCEPT;
    fesetenv(env);
    feraiseexcept((int)pending);
    return 0;
}
