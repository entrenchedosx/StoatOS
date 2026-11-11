#ifndef _SYS_IOCTL_H
#define _SYS_IOCTL_H

#include <tiger/cdefs.h>
__BEGIN_DECLS

/* The kernel exposes no generic ioctl operation. FIONREAD is defined because
 * NSPR's socket layer refers to it when reporting available bytes; an actual
 * ioctl call reports ENOTTY rather than inventing an answer. Socket readiness
 * is available through poll(). */
#define FIONREAD 0x541B
#define FIONBIO 0x5421

int ioctl(int fd, unsigned long request, ...);


__END_DECLS

#endif
