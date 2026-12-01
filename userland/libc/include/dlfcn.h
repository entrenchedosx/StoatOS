#ifndef _DLFCN_H
#define _DLFCN_H

#include <stoat/cdefs.h>
__BEGIN_DECLS

/* StoatOS has an in-process ELF64 dynamic linker (docs/DYNAMIC_LINKING.md).
 * dlopen only works in executables linked for dynamic loading (cargo xtask
 * cbuild links those with --export-dynamic). Libraries are searched in /lib
 * and /usr/lib only; binding is always immediate (RTLD_NOW). dlsym does not
 * support RTLD_NEXT, TLS or IFUNC symbols. */
#define RTLD_LAZY 0x0001
#define RTLD_NOW 0x0002
#define RTLD_LOCAL 0
#define RTLD_GLOBAL 0x0100
#define RTLD_DEFAULT ((void *)0)
#define RTLD_NEXT ((void *)-1)

typedef struct {
    const char *dli_fname;
    void *dli_fbase;
    const char *dli_sname;
    void *dli_saddr;
} Dl_info;

void *dlopen(const char *file, int mode);
void *dlsym(void *handle, const char *name);
int dlclose(void *handle);
char *dlerror(void);
int dladdr(const void *address, Dl_info *info);


__END_DECLS

#endif
