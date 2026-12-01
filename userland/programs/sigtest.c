/* POSIX signal acceptance test, run inside StoatOS.
 *
 * Verified: handler installation and return, a blocked signal staying pending
 * until it is unblocked, self-signalling, SIG_IGN, refusing SIGKILL, a SIGSEGV
 * handler that repairs the fault and returns to retry the instruction, and a
 * parent observing a child's exit through SIGCHLD.
 *
 * `sigtest unhandled` raises SIGTERM with no handler; the runner checks the
 * process dies with status 143 and that the kernel keeps running.
 */
// stoat-stack: 96
#include <errno.h>
#include <pthread.h>
#include <signal.h>
#include <stdio.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/wait.h>
#include <stoat/stoat.h>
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

static unsigned char *alt_stack_memory;
static volatile unsigned long alt_handler_sp;
static volatile int alt_handler_onstack;
static volatile int alt_handler_uc_stack;

static void altstack_handler(int number, siginfo_t *info, void *context)
{
    (void)number;
    (void)info;
    int local = 0;
    ucontext_t *uc = context;
    alt_handler_sp = (unsigned long)&local;
    alt_handler_onstack = alt_handler_sp >= (unsigned long)alt_stack_memory &&
                          alt_handler_sp < (unsigned long)alt_stack_memory + 65536;
    alt_handler_uc_stack = uc && uc->uc_stack.ss_sp == alt_stack_memory && uc->uc_stack.ss_flags == SS_ONSTACK;
}

static void check_altstack(void)
{
    alt_stack_memory = mmap(NULL, 65536, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
    CHECK(alt_stack_memory != MAP_FAILED);
    stack_t alternate = {.ss_sp = alt_stack_memory, .ss_flags = 0, .ss_size = 65536};
    CHECK(sigaltstack(&alternate, NULL) == 0);
    stack_t queried;
    CHECK(sigaltstack(NULL, &queried) == 0);
    CHECK(queried.ss_sp == alt_stack_memory && queried.ss_size == 65536 && queried.ss_flags == 0);

    struct sigaction action = {0};
    action.sa_sigaction = altstack_handler;
    action.sa_flags = SA_SIGINFO | SA_ONSTACK | SA_NODEFER;
    CHECK(sigaction(SIGUSR1, &action, NULL) == 0);
    alt_handler_onstack = 0;
    alt_handler_uc_stack = 0;
    CHECK(raise(SIGUSR1) == 0);
    CHECK(alt_handler_onstack == 1);
    CHECK(alt_handler_uc_stack == 1);

    stack_t invalid = {.ss_sp = (void *)0x1000, .ss_flags = 0, .ss_size = 8192};
    CHECK(sigaltstack(&invalid, NULL) == -1 && errno == EINVAL);
    stack_t disable = {.ss_flags = SS_DISABLE};
    CHECK(sigaltstack(&disable, NULL) == 0);
    CHECK(sigaltstack(NULL, &queried) == 0 && queried.ss_flags == SS_DISABLE);
    signal(SIGUSR1, SIG_DFL);
    CHECK(munmap(alt_stack_memory, 65536) == 0);
    alt_stack_memory = NULL;
}

static volatile unsigned long fault_address;
static volatile int fault_code;

/* The address and classification of a real page fault, not a kill() value. */
static void address_handler(int number, siginfo_t *info, void *context)
{
    (void)number;
    (void)context;
    fault_address = (unsigned long)info->si_addr;
    fault_code = info->si_code;
    if (repair_page) {
        mprotect(repair_page, 4096, PROT_READ | PROT_WRITE);
    }
}

static void check_fault_address(void)
{
    repair_page = mmap(NULL, 4096, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
    CHECK(repair_page != MAP_FAILED);
    *repair_page = 1;
    CHECK(mprotect(repair_page, 4096, PROT_READ) == 0);
    struct sigaction action = {0};
    action.sa_sigaction = address_handler;
    action.sa_flags = SA_SIGINFO;
    CHECK(sigaction(SIGSEGV, &action, NULL) == 0);
    fault_address = 0;
    fault_code = 0;
    repair_page[5] = 42; /* write to a read-only page */
    CHECK(fault_address == (unsigned long)(repair_page + 5));
    CHECK(fault_code == SEGV_ACCERR);
    CHECK(repair_page[5] == 42);
    CHECK(munmap(repair_page, 4096) == 0);
    repair_page = NULL;
    signal(SIGSEGV, SIG_DFL);
}

static unsigned char *nested_page;
static volatile unsigned long nested_first_address;
static volatile unsigned long nested_second_address;
static volatile int nested_depth;

/* The outer handler faults again at a different address. SA_NODEFER lets the
 * nested SIGSEGV be delivered, and both addresses must be the real CR2 values. */
static void nested_handler(int number, siginfo_t *info, void *context)
{
    (void)number;
    (void)context;
    if (nested_depth == 0) {
        nested_first_address = (unsigned long)info->si_addr;
        nested_depth = 1;
        nested_page[3] = 7;
    } else {
        nested_second_address = (unsigned long)info->si_addr;
        mprotect(nested_page, 4096, PROT_READ | PROT_WRITE);
    }
    mprotect(repair_page, 4096, PROT_READ | PROT_WRITE);
}

static void check_nested_fault_address(void)
{
    repair_page = mmap(NULL, 4096, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
    nested_page = mmap(NULL, 4096, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
    CHECK(repair_page != MAP_FAILED && nested_page != MAP_FAILED);
    *repair_page = 1;
    *nested_page = 2;
    CHECK(mprotect(repair_page, 4096, PROT_READ) == 0);
    CHECK(mprotect(nested_page, 4096, PROT_READ) == 0);
    struct sigaction action = {0};
    action.sa_sigaction = nested_handler;
    action.sa_flags = SA_SIGINFO | SA_NODEFER;
    CHECK(sigaction(SIGSEGV, &action, NULL) == 0);
    nested_first_address = 0;
    nested_second_address = 0;
    nested_depth = 0;
    repair_page[7] = 9;
    CHECK(nested_first_address == (unsigned long)(repair_page + 7));
    CHECK(nested_second_address == (unsigned long)(nested_page + 3));
    CHECK(repair_page[7] == 9 && nested_page[3] == 7);
    CHECK(munmap(repair_page, 4096) == 0);
    CHECK(munmap(nested_page, 4096) == 0);
    repair_page = NULL;
    nested_page = NULL;
    signal(SIGSEGV, SIG_DFL);
}

static __thread unsigned char *thread_fault_page;
static __thread int thread_fault_index = -1;
static volatile unsigned long thread_fault_addresses[2];
static unsigned long thread_fault_expected[2];

static void thread_fault_handler(int number, siginfo_t *info, void *context)
{
    (void)number;
    (void)context;
    int index = thread_fault_index;
    if (index >= 0 && index < 2) {
        thread_fault_addresses[index] = (unsigned long)info->si_addr;
        mprotect(thread_fault_page, 4096, PROT_READ | PROT_WRITE);
    }
}

static void *faulting_thread(void *argument)
{
    int index = (int)(long)argument;
    thread_fault_index = index;
    thread_fault_page = mmap(NULL, 4096, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
    CHECK(thread_fault_page != MAP_FAILED);
    *thread_fault_page = 1;
    thread_fault_expected[index] = (unsigned long)(thread_fault_page + 16 + index);
    CHECK(mprotect(thread_fault_page, 4096, PROT_READ) == 0);
    thread_fault_page[16 + index] = (unsigned char)(index + 3);
    CHECK(thread_fault_page[16 + index] == (unsigned char)(index + 3));
    CHECK(munmap(thread_fault_page, 4096) == 0);
    thread_fault_page = NULL;
    return NULL;
}

/* Two threads fault at different addresses; each handler must see its own
 * thread's CR2, not a global or a sibling's value. */
static void check_thread_fault_addresses(void)
{
    struct sigaction action = {0};
    action.sa_sigaction = thread_fault_handler;
    action.sa_flags = SA_SIGINFO | SA_NODEFER;
    CHECK(sigaction(SIGSEGV, &action, NULL) == 0);
    thread_fault_addresses[0] = 0;
    thread_fault_addresses[1] = 0;
    pthread_t first, second;
    CHECK(pthread_create(&first, NULL, faulting_thread, (void *)0) == 0);
    CHECK(pthread_create(&second, NULL, faulting_thread, (void *)1) == 0);
    void *first_result = (void *)1;
    void *second_result = (void *)1;
    CHECK(pthread_join(first, &first_result) == 0 && first_result == NULL);
    CHECK(pthread_join(second, &second_result) == 0 && second_result == NULL);
    CHECK(thread_fault_addresses[0] == thread_fault_expected[0]);
    CHECK(thread_fault_addresses[1] == thread_fault_expected[1]);
    signal(SIGSEGV, SIG_DFL);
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

/* A SA_SIGINFO handler may edit its ucontext_t. A kernel RSP cannot be
 * resumed at CPL3: the fixed kernel rejects it with EINVAL, so the child dies
 * at the kernel-supplied trampoline with SIGILL. The old kernel validated only
 * the pre-handler frame, accepted the forged stack, and iretq returned to Ring
 * 3 with a kernel stack pointer; the first stack access was a SIGSEGV. */
static void hostile_sigreturn_handler(int number, siginfo_t *info, void *context)
{
    (void)number;
    (void)info;
    /* Prevent a second delivery from creating another frame before the forged
     * context is returned; old kernels therefore reach the forged stack. */
    sigset_t block;
    sigemptyset(&block);
    sigaddset(&block, SIGUSR2);
    (void)sigprocmask(SIG_BLOCK, &block, NULL);
    (void)signal(SIGUSR2, SIG_IGN);
    ucontext_t *uc = context;
    uc->uc_mcontext.gregs[REG_RSP] = (long)0xfffffffffffff000ULL;
}

static void check_hostile_sigreturn(void)
{
    pid_t child = fork();
    CHECK(child >= 0);
    if (child == 0) {
        struct sigaction action = {0};
        action.sa_sigaction = hostile_sigreturn_handler;
        action.sa_flags = SA_SIGINFO | SA_NODEFER;
        if (sigaction(SIGUSR2, &action, NULL) != 0) {
            _exit(10);
        }
        raise(SIGUSR2);
        _exit(11); /* sigreturn must not resume this process with the forged context */
    }
    int status = 0;
    CHECK(waitpid(child, &status, 0) == child);
    CHECK(WIFSIGNALED(status) && WTERMSIG(status) == SIGILL);
}

static void check_child_exit_signal(void)
{
    signal(SIGCHLD, record);
    handled = 0;
    char *arguments[] = {(char *)"/bin/c-exitcode.elf", (char *)"7", NULL};
    char *environment[] = {NULL};
    pid_t child = stoat_spawnv("/bin/c-exitcode.elf", arguments, environment, NULL, NULL, 0);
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
    check_fault_address();
    check_nested_fault_address();
    check_thread_fault_addresses();
    check_altstack();
    check_fault_handler();
    check_register_restore();
    check_hostile_sigreturn();
    check_child_exit_signal();
    printf("sigtest PASS handlers, masks, SA_SIGINFO, SIGSEGV repair, SIGCHLD, fault addresses, altstack\n");
    return 0;
}
