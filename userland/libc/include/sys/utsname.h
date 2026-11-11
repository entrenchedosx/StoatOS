#ifndef _SYS_UTSNAME_H
#define _SYS_UTSNAME_H

#include <tiger/cdefs.h>
__BEGIN_DECLS

/* TigerOS has one fixed identity: it is not a multi-host or multi-user system.
 * The strings are the kernel's own description, not values probed from
 * hardware. */
#define _UTSNAME_LENGTH 65

struct utsname {
    char sysname[_UTSNAME_LENGTH];
    char nodename[_UTSNAME_LENGTH];
    char release[_UTSNAME_LENGTH];
    char version[_UTSNAME_LENGTH];
    char machine[_UTSNAME_LENGTH];
};

int uname(struct utsname *result);


__END_DECLS

#endif
