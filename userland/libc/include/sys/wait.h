#ifndef _SYS_WAIT_H
#define _SYS_WAIT_H

#include <tiger/cdefs.h>
__BEGIN_DECLS

#include <sys/types.h>

/*
 * Only waiting for one specific child is supported (waitpid with pid > 0 and
 * options 0). The kernel reports a status byte; a process that crashed reports
 * 128 plus the CPU exception vector (for example 142 for a page fault) and one
 * that was killed reports 137, so those arrive as ordinary exit codes.
 */
#define WNOHANG 1
#define WIFEXITED(status) (((status) & 0x7f) == 0)
#define WEXITSTATUS(status) (((status) >> 8) & 0xff)
#define WIFSIGNALED(status) (0)
#define WTERMSIG(status) (0)

pid_t waitpid(pid_t pid, int *status, int options);
pid_t wait(int *status);


__END_DECLS

#endif
