#ifndef _DLFCN_H
#define _DLFCN_H

#include <tiger/cdefs.h>
__BEGIN_DECLS

/* TigerOS has no dynamic loader or shared-object support. These declarations
 * exist so portable software that merely includes <dlfcn.h> compiles; calls
 * fail with ENOSYS (dlopen/dlsym return NULL, dlclose returns -1) rather than
 * pretending a library was loaded. */
#define RTLD_LAZY 0x0001
#define RTLD_NOW 0x0002
#define RTLD_LOCAL 0
#define RTLD_GLOBAL 0x0100
#define RTLD_DEFAULT ((void *)0)
#define RTLD_NEXT ((void *)-1)

void *dlopen(const char *file, int mode);
void *dlsym(void *handle, const char *name);
int dlclose(void *handle);
char *dlerror(void);


__END_DECLS

#endif
