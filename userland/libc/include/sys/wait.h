#ifndef _SYS_WAIT_H
#define _SYS_WAIT_H

#include <tiger/cdefs.h>
__BEGIN_DECLS

#include <sys/types.h>

/*
 * WAIT4 semantics (ABI 1.13): pid > 0 waits for that child, pid <= 0 waits for
 * any child, and WNOHANG returns 0 when no child has finished. The status uses
 * the POSIX encoding, so a normal exit is WIFEXITED with a WEXITSTATUS code and
 * a process the kernel ended (SIGKILL, a fault mapped to SIGSEGV/SIGILL/SIGFPE,
 * SIGPIPE) is WIFSIGNALED with that signal. ECHILD means there is no such child.
 */
#define WNOHANG 1

#define WIFEXITED(status) (((status) & 0x7f) == 0)
#define WEXITSTATUS(status) (((status) >> 8) & 0xff)
#define WIFSIGNALED(status) ((((signed char)(((status) & 0x7f) + 1)) >> 1) > 0)
#define WTERMSIG(status) ((status) & 0x7f)
#define WIFSTOPPED(status) (((status) & 0xff) == 0x7f)
#define WSTOPSIG(status) WEXITSTATUS(status)

pid_t waitpid(pid_t pid, int *status, int options);
pid_t wait(int *status);

__END_DECLS

#endif
