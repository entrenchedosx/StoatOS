#ifndef _SYS_IOCTL_H
#define _SYS_IOCTL_H

#include <tiger/cdefs.h>
__BEGIN_DECLS

/* The kernel exposes no generic ioctl operation. FIONBIO is implemented by
 * translating it to the descriptor's O_NONBLOCK flag; other requests report
 * ENOTTY rather than inventing an answer. Socket readiness is available
 * through poll(). */
#define FIONREAD 0x541B
#define FIONBIO 0x5421
#define FIOCLEX 0x5451
#define FIONCLEX 0x5450

int ioctl(int fd, unsigned long request, ...);


__END_DECLS

#endif
