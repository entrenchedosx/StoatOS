#ifndef _SCHED_H
#define _SCHED_H

#include <tiger/cdefs.h>
__BEGIN_DECLS

/* Gives the CPU to another runnable thread or process. Always returns 0. */
int sched_yield(void);


__END_DECLS

#endif
