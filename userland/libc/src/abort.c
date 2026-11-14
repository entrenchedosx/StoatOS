/* Abnormal termination. Kept in its own object: Mozilla's mozalloc supplies a
 * strong abort() in the js shell, and pulling start.o must not also pull a
 * second definition from libc. */
#include "internal.h"
#include <signal.h>

_Noreturn void abort(void)
{
    static const char message[] = "abort() called\n";
    tiger_syscall(TIGER_SYS_WRITE, 2, (long)message, sizeof message - 1, 0);
    /* A handler may run; if it returns, abort still terminates. */
    raise(SIGABRT);
    __tiger_exit(134);
}
