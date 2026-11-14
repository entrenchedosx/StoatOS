#ifndef _SIGNAL_H
#define _SIGNAL_H

#include <tiger/cdefs.h>
__BEGIN_DECLS

#include <sys/types.h>

/*
 * TigerOS supports a POSIX-compatible subset of signals: SIGINT, SIGILL,
 * SIGABRT, SIGFPE, SIGSEGV, SIGTERM, SIGUSR1, SIGUSR2, SIGCHLD and SIGPIPE.
 * SIGKILL cannot be caught, blocked or ignored. SIGSTOP is not implemented
 * (there is no job control) and sigaction() refuses it.
 *
 * A handler runs on the interrupted stack; returning from it resumes the
 * interrupted instruction or system call. A blocked system call that is
 * interrupted fails with EINTR. Handlers are process-wide and every thread of
 * the process shares one blocked mask.
 *
 * A signal with the default action terminates the process with status
 * 128 + signal. Hardware faults keep their ABI 1.x status of 128 + CPU vector
 * when no handler is installed; installing a handler for SIGSEGV, SIGILL or
 * SIGFPE delivers the fault instead, and returning retries the instruction.
 */
typedef int sig_atomic_t;
typedef unsigned long sigset_t;
typedef void (*sighandler_t)(int);

/* Register indices in mcontext_t, matching the kernel's signal frame. */
enum {
    REG_R8 = 0,
    REG_R9,
    REG_R10,
    REG_R11,
    REG_R12,
    REG_R13,
    REG_R14,
    REG_R15,
    REG_RDI,
    REG_RSI,
    REG_RBP,
    REG_RBX,
    REG_RDX,
    REG_RAX,
    REG_RCX,
    REG_RSP,
    REG_RIP,
    REG_EFL,
    REG_CSGSFS,
    REG_ERR,
    REG_TRAPNO,
    REG_OLDMASK,
    REG_CR2,
};

typedef struct {
    unsigned long gregs[23];
} mcontext_t;

typedef struct {
    void *ss_sp;
    int ss_flags;
    unsigned long ss_size;
} stack_t;

typedef struct ucontext_t {
    unsigned long uc_flags;
    struct ucontext_t *uc_link;
    stack_t uc_stack;
    mcontext_t uc_mcontext;
    sigset_t uc_sigmask;
} ucontext_t;

typedef struct siginfo {
    int si_signo;
    int si_errno;
    int si_code;
    int __pad0;
    union {
        int __pad[28];
        struct {
            void *si_addr;
        } _sigfault;
    } _sifields;
} siginfo_t;

#define si_addr _sifields._sigfault.si_addr

#define SI_USER 0
#define SEGV_MAPERR 1
#define SEGV_ACCERR 2
#define ILL_ILLOPC 2
#define FPE_INTDIV 1
#define BUS_ADRALN 1

typedef void (*siginfo_handler_t)(int, siginfo_t *, void *);

#define SIGHUP 1
#define SIGINT 2
#define SIGQUIT 3
#define SIGILL 4
#define SIGTRAP 5
#define SIGABRT 6
#define SIGBUS 7
#define SIGFPE 8
#define SIGKILL 9
#define SIGUSR1 10
#define SIGSEGV 11
#define SIGUSR2 12
#define SIGPIPE 13
#define SIGALRM 14
#define SIGTERM 15
#define SIGCHLD 17
#define SIGCONT 18
#define SIGSTOP 19

#define SIG_DFL ((sighandler_t)0)
#define SIG_IGN ((sighandler_t)1)
#define SIG_ERR ((sighandler_t)-1)

#define SIG_BLOCK 0
#define SIG_UNBLOCK 1
#define SIG_SETMASK 2

/* sa_flags accepted by sigaction(). SA_SIGINFO selects the three-argument
 * sa_sigaction form with siginfo_t and ucontext_t. sa_restorer is accepted for
 * source compatibility but the kernel supplies its own return trampoline. */
#define SA_SIGINFO 0x00000004
#define SA_NODEFER 0x40000000
#define SA_RESETHAND 0x80000000
#define SA_RESTART 0x10000000

struct sigaction {
    union {
        sighandler_t sa_handler;
        siginfo_handler_t sa_sigaction;
    };
    sigset_t sa_mask;
    unsigned long sa_flags;
    void (*sa_restorer)(void);
};

sighandler_t signal(int number, sighandler_t handler);
int sigaction(int number, const struct sigaction *action, struct sigaction *previous);
int sigprocmask(int how, const sigset_t *set, sigset_t *previous);
int raise(int number);
int kill(pid_t pid, int number);
/* TigerOS has process-wide signal disposition and no per-thread delivery:
 * pthread_kill reports ENOSYS rather than pretending to signal a thread. */
int pthread_kill(unsigned long thread, int number);
/* There is no queued per-thread signal state to wait on; sigwait reports
 * ENOSYS. NSPR's GC suspend path does not use this on TigerOS. */
int sigwait(const sigset_t *set, int *number);

static inline int sigemptyset(sigset_t *set)
{
    *set = 0;
    return 0;
}

static inline int sigfillset(sigset_t *set)
{
    *set = ~0UL;
    return 0;
}

static inline int sigaddset(sigset_t *set, int number)
{
    if (number <= 0 || number > 31) {
        return -1;
    }
    *set |= 1UL << number;
    return 0;
}

static inline int sigdelset(sigset_t *set, int number)
{
    if (number <= 0 || number > 31) {
        return -1;
    }
    *set &= ~(1UL << number);
    return 0;
}

static inline int sigismember(const sigset_t *set, int number)
{
    return number > 0 && number <= 31 && (*set & (1UL << number)) != 0;
}

__END_DECLS

#endif
