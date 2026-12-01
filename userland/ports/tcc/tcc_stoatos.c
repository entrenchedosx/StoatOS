/* StoatOS target support for TinyCC.
 *
 * TinyCC's tccrun.c implements in-memory compilation and execution. StoatOS
 * gives an ordinary process no writable-then-executable mapping, and the unit
 * also depends on <sys/ucontext.h>, so it is not part of this build. The
 * library API keeps its shape: the calls exist and report that this operation
 * is unavailable instead of linking a half-working JIT.
 */
#include "tcc.h"

LIBTCCAPI int tcc_relocate(TCCState *s1, void *ptr)
{
    (void)s1;
    (void)ptr;
    tcc_error("in-memory execution is not supported on StoatOS");
    return -1;
}

LIBTCCAPI int tcc_run(TCCState *s1, int argc, char **argv)
{
    (void)s1;
    (void)argc;
    (void)argv;
    tcc_error("in-memory execution is not supported on StoatOS");
    return -1;
}

ST_FUNC void tcc_run_free(TCCState *s1)
{
    (void)s1;
}

#ifdef CONFIG_TCC_STATIC
ST_FUNC void *dlopen(const char *filename, int flag)
{
    (void)filename;
    (void)flag;
    return NULL;
}

ST_FUNC void dlclose(void *p)
{
    (void)p;
}

ST_FUNC const char *dlerror(void)
{
    return "dynamic loading is not supported on StoatOS";
}

ST_FUNC void *dlsym(void *handle, const char *symbol)
{
    (void)handle;
    (void)symbol;
    return NULL;
}
#endif
