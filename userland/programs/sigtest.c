/* POSIX signal acceptance test, run inside TigerOS.
 *
 * Verified: handler installation and return, a blocked signal staying pending
 * until it is unblocked, self-signalling, SIG_IGN, refusing SIGKILL, a SIGSEGV
 * handler that repairs the fault and returns to retry the instruction, and a
 * parent observing a child's exit through SIGCHLD.
 *
 * `sigtest unhandled` raises SIGTERM with no handler; the runner checks the
 * process dies with status 143 and that the kernel keeps running.
 */
// tiger-stack: 96
#include <errno.h>
#include <signal.h>
#include <stdio.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/wait.h>
#include <tiger/tiger.h>
#include <unistd.h>
#include "check.h"

static volatile sig_atomic_t handled;
static volatile sig_atomic_t info_seen;
static unsigned char *repair_page;

static void record(int number)
{
    handled = number;
}

static void repair(int number)
{
    handled = number;
    if (repair_page) {
        mprotect(repair_page, 4096, PROT_READ | PROT_WRITE);
    }
}

static void info_handler(int number, siginfo_t *info, void *context)
{
    ucontext_t *uc = context;
    if (number == SIGUSR2 && info && info->si_signo == SIGUSR2 && info->si_code >= 0 && uc &&
        uc->uc_mcontext.gregs[REG_RIP] != 0 && uc->uc_mcontext.gregs[REG_RSP] != 0) {
        info_seen = 1;
    }
}

static void check_masking(void)
{
    sigset_t set, previous;
    sigemptyset(&set);
    sigaddset(&set, SIGUSR1);
    CHECK(sigprocmask(SIG_BLOCK, &set, &previous) == 0);
    CHECK(!sigismember(&previous, SIGUSR1));
    CHECK(sigismember(&set, SIGUSR1));

    CHECK(signal(SIGUSR1, record) == SIG_DFL);
    CHECK(kill(getpid(), SIGUSR1) == 0);
    CHECK(handled == 0); /* blocked: pending, not delivered */
    CHECK(sigprocmask(SIG_UNBLOCK, &set, NULL) == 0);
    CHECK(handled == SIGUSR1); /* delivered before the call returned */

    handled = 0;
    CHECK(raise(SIGUSR1) == 0);
    CHECK(handled == SIGUSR1);

    handled = 0;
    CHECK(signal(SIGUSR2, SIG_IGN) == SIG_DFL);
    CHECK(raise(SIGUSR2) == 0);
    CHECK(handled == 0);

    /* SA_SIGINFO delivers siginfo_t and a writable ucontext_t. */
    struct sigaction info = {0};
    info.sa_sigaction = info_handler;
    info.sa_flags = SA_SIGINFO | SA_NODEFER;
    CHECK(sigaction(SIGUSR2, &info, NULL) == 0);
    info_seen = 0;
    CHECK(raise(SIGUSR2) == 0);
    CHECK(info_seen == 1);

    struct sigaction action = {.sa_handler = record, .sa_mask = 0, .sa_flags = 0};
    CHECK(sigaction(SIGKILL, &action, NULL) == -1 && errno == EINVAL);
    CHECK(sigaction(SIGSTOP, &action, NULL) == -1 && errno == EINVAL);
}

static void check_fault_handler(void)
{
    repair_page = mmap(NULL, 4096, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
    CHECK(repair_page != MAP_FAILED);
    *repair_page = 5;
    CHECK(mprotect(repair_page, 4096, PROT_READ) == 0);

    struct sigaction action = {.sa_handler = repair, .sa_mask = 0, .sa_flags = 0};
    CHECK(sigaction(SIGSEGV, &action, NULL) == 0);
    handled = 0;
    *repair_page = 99; /* handler restores write access, then the store retries */
    CHECK(handled == SIGSEGV);
    CHECK(*repair_page == 99);
    CHECK(munmap(repair_page, 4096) == 0);
    repair_page = NULL;
}

static volatile sig_atomic_t spin_flag;
static void count_signal(int number)
{
    (void)number;
    spin_flag++;
}

/* A handler's return must restore every register, rax included (TOS-1.2-S1).
 * The child spins in user mode holding a magic value in rax while the parent
 * delivers two signals; it leaves the loop only when both handlers have run and
 * exits 0 if rax survived them. */
static void check_register_restore(void)
{
    signal(SIGUSR1, count_signal);
    spin_flag = 0;
    pid_t child = fork();
    CHECK(child >= 0);
    if (child == 0) {
        unsigned long intact = 0;
        asm volatile(
            "mov $0x5a5a1234, %%rax\n"
            "1:\n"
            "cmp $0x5a5a1234, %%rax\n"
            "jne 2f\n"
            "cmpl $2, (%[flag])\n"
            "jl 1b\n"
            "mov $1, %[ok]\n"
            "2:\n"
            : [ok] "+r"(intact)
            : [flag] "r"(&spin_flag)
            : "rax", "cc", "memory");
        _exit(intact == 1 ? 0 : 3);
    }
    for (int i = 0; i < 2; i++) {
        usleep(30000);
        CHECK(kill(child, SIGUSR1) == 0);
        usleep(30000);
    }
    int status = 0;
    CHECK(waitpid(child, &status, 0) == child);
    CHECK(WIFEXITED(status) && WEXITSTATUS(status) == 0);
    signal(SIGUSR1, SIG_DFL);
}

static void check_child_exit_signal(void)
{
    signal(SIGCHLD, record);
    handled = 0;
    char *arguments[] = {(char *)"/bin/c-exitcode.elf", (char *)"7", NULL};
    char *environment[] = {NULL};
    pid_t child = tiger_spawnv("/bin/c-exitcode.elf", arguments, environment, NULL, NULL, 0);
    CHECK(child > 0);
    for (int attempt = 0; attempt < 400 && handled != SIGCHLD; attempt++) {
        usleep(5000);
    }
    CHECK(handled == SIGCHLD);
    int status = -1;
    CHECK(waitpid(child, &status, 0) == child);
    CHECK(WIFEXITED(status) && WEXITSTATUS(status) == 7);
}

int main(int argc, char **argv)
{
    if (argc > 1 && strcmp(argv[1], "unhandled") == 0) {
        /* The default action terminates this process; nothing after it runs. */
        raise(SIGTERM);
        printf("sigtest: BUG raise(SIGTERM) returned\n");
        return 1;
    }
    check_masking();
    check_fault_handler();
    check_register_restore();
    check_child_exit_signal();
    printf("sigtest PASS handlers, masks, SA_SIGINFO, SIGSEGV repair, SIGCHLD\n");
    return 0;
}
