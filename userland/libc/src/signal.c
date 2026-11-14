/* Signals and process-directed signal sending (ABI 1.6).
 *
 * The kernel builds and validates the handler frame and installs a read-only
 * return trampoline in every address space, so the C library does not need a
 * restorer and a handler can simply return. */
#include "internal.h"
#include <signal.h>
#include <string.h>
#include <unistd.h>

sighandler_t signal(int number, sighandler_t handler)
{
    /* The six-argument form is required: SIGACTION reads r8 as the optional
     * "previous action" pointer, and the plain four-argument trap leaves r8
     * holding whatever the compiler last put there. */
    long previous = tiger_syscall6(TIGER_SYS_SIGACTION, number, (long)handler, 0, 0, 0, 0);
    if (previous < 0) {
        errno = (int)-previous;
        return SIG_ERR;
    }
    return (sighandler_t)previous;
}

int sigaction(int number, const struct sigaction *action, struct sigaction *previous)
{
    /* Query-only form: sigaction(sig, NULL, &old) changes nothing. */
    long handler = action ? (long)action->sa_handler : (long)-1;
    long mask = 0;
    long flags = 0;
    if (action) {
        mask = (long)action->sa_mask;
        flags = (long)action->sa_flags;
    }
    unsigned char old[24];
    long result = tiger_syscall6(TIGER_SYS_SIGACTION, number, handler, mask, flags, previous ? (long)old : 0, 0);
    if (result < 0) {
        errno = (int)-result;
        return -1;
    }
    if (previous) {
        memset(previous, 0, sizeof *previous);
        memcpy(&previous->sa_handler, old, 8);
        memcpy(&previous->sa_mask, old + 8, 8);
        unsigned int old_flags;
        memcpy(&old_flags, old + 16, 4);
        previous->sa_flags = old_flags;
    }
    return 0;
}

int sigprocmask(int how, const sigset_t *set, sigset_t *previous)
{
    long result = tiger_syscall(TIGER_SYS_SIGPROCMASK, how, (long)set, (long)previous, 0);
    if (result < 0) {
        errno = (int)-result;
        return -1;
    }
    return 0;
}

int sigemptyset(sigset_t *set)
{
    if (!set) {
        errno = EINVAL;
        return -1;
    }
    *set = 0;
    return 0;
}

int sigfillset(sigset_t *set)
{
    if (!set) {
        errno = EINVAL;
        return -1;
    }
    *set = ~0UL;
    return 0;
}

int sigaddset(sigset_t *set, int number)
{
    if (!set || number <= 0 || number > 31) {
        errno = EINVAL;
        return -1;
    }
    *set |= 1UL << number;
    return 0;
}

int sigdelset(sigset_t *set, int number)
{
    if (!set || number <= 0 || number > 31) {
        errno = EINVAL;
        return -1;
    }
    *set &= ~(1UL << number);
    return 0;
}

int sigismember(const sigset_t *set, int number)
{
    return set && number > 0 && number <= 31 && (*set & (1UL << number)) != 0;
}

int sigaltstack(const stack_t *stack, stack_t *previous)
{
    long result = tiger_syscall(TIGER_SYS_SIGALTSTACK, (long)stack, (long)previous, 0, 0);
    if (result < 0) {
        errno = (int)-result;
        return -1;
    }
    return 0;
}

int kill(pid_t pid, int number)
{
    long result = tiger_syscall(TIGER_SYS_KILL_28, pid, number, 0, 0);
    if (result < 0) {
        errno = (int)-result;
        return -1;
    }
    return 0;
}

int raise(int number)
{
    return kill(getpid(), number);
}

int pthread_kill(unsigned long thread, int number)
{
    (void)thread;
    (void)number;
    return ENOSYS;
}

int sigwait(const sigset_t *set, int *number)
{
    (void)set;
    (void)number;
    return ENOSYS;
}
