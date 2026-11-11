/* Dynamic loading is not implemented. Every entry point reports a real error;
 * none returns a fabricated handle or symbol address. */
#include "internal.h"
#include <dlfcn.h>
#include <errno.h>
#include <stdio.h>

static __thread char last_error[160];

void *dlopen(const char *file, int mode)
{
    (void)file;
    (void)mode;
    snprintf(last_error, sizeof last_error, "TigerOS has no dynamic loader");
    errno = ENOSYS;
    return NULL;
}

void *dlsym(void *handle, const char *name)
{
    (void)handle;
    (void)name;
    snprintf(last_error, sizeof last_error, "TigerOS has no dynamic symbol table");
    errno = ENOSYS;
    return NULL;
}

int dlclose(void *handle)
{
    (void)handle;
    snprintf(last_error, sizeof last_error, "TigerOS has no dynamic loader");
    errno = ENOSYS;
    return -1;
}

char *dlerror(void)
{
    return last_error[0] ? last_error : NULL;
}
