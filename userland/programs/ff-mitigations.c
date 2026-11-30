/* Guest probe for the process exploit mitigations TIG-ADV-008 closed.
 *
 * Every check is an adversarial observation from Ring 3, not a claim the
 * kernel makes about itself:
 *   - the initial stack, mmap arena and TLS base must not be at the documented
 *     unrandomised addresses;
 *   - a deliberate stack smash must terminate only its own child through the
 *     stack-protector failure path;
 *   - a write to an object the linker placed in .data.rel.ro must fault after
 *     the kernel has applied full RELRO.
 */
// tiger-stack: 128
#include <signal.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/wait.h>
#include <unistd.h>

#define DEFAULT_STACK_TOP 0x7ffffffff000ull
#define STACK_RANGE 0x8000000ull
#define MMAP_BASE 0x100000000000ull
#define MMAP_LIMIT 0x700000000000ull
#define TLS_WINDOW 0x7e0000000000ull
#define TLS_STRIDE 0x10000ull
#define TLS_RANGE 0x40000000ull

/* The kernel's PT_GNU_RELRO covers this output section. Without full RELRO it
 * is ordinary writable data, so the child's write succeeds and the probe
 * reports a failure. */
__attribute__((used, section(".data.rel.ro"))) volatile unsigned long relro_probe = 0x5a5a5a5a;

static uintptr_t stack_pointer(void)
{
    uintptr_t value;
    __asm__ volatile("mov %%rsp, %0" : "=r"(value));
    return value;
}

static uintptr_t thread_pointer(void)
{
    uintptr_t value;
    __asm__ volatile("mov %%fs:0, %0" : "=r"(value));
    return value;
}

/* A runtime-dependent length keeps the compiler from proving the overflow at
 * compile time; the writes clobber the stack-protector canary in the frame. */
__attribute__((noinline)) static void smash_stack(volatile int count)
{
    volatile char buffer[16];
    for (int i = 0; i < count; i++) {
        buffer[i] = (char)(i + 1);
    }
}

static int aslr_probe(void)
{
    uintptr_t sp = stack_pointer();
    uintptr_t tls = thread_pointer();
    void *mapped = mmap(NULL, 4096, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
    uintptr_t arena = (uintptr_t)mapped;
    int stack_ok = sp < DEFAULT_STACK_TOP - 0x10000 && sp > DEFAULT_STACK_TOP - STACK_RANGE - 0x10000;
    int arena_ok = mapped != MAP_FAILED && arena >= MMAP_BASE + 0x200000 && arena < MMAP_LIMIT;
    /* No process-wide TLS template is larger than one page here, so the thread
     * pointer is within the first page of its block. The block base is the
     * page containing the pointer, and ASLR moves it by at least one 64 KiB
     * stride; the unrandomised first block starts exactly at TLS_WINDOW. */
    uintptr_t tls_base = tls & ~0xfffull;
    int tls_ok = tls_base >= TLS_WINDOW + TLS_STRIDE && tls_base < TLS_WINDOW + TLS_RANGE + TLS_STRIDE;
    printf("ff-mitigations: layout stack=%llx mmap=%llx tls=%llx stack_ok=%d arena_ok=%d tls_ok=%d\n",
           (unsigned long long)sp, (unsigned long long)arena, (unsigned long long)tls,
           stack_ok, arena_ok, tls_ok);
    return stack_ok && arena_ok && tls_ok;
}

static int canary_probe(void)
{
    pid_t pid = fork();
    if (pid == 0) {
        smash_stack(96);
        _exit(0);
    }
    if (pid < 0) {
        return 0;
    }
    int status = 0;
    if (waitpid(pid, &status, 0) != pid) {
        return 0;
    }
    int signaled = WIFSIGNALED(status) ? WTERMSIG(status) : -1;
    int exited = WIFEXITED(status) ? WEXITSTATUS(status) : -1;
    /* abort() raises SIGABRT; a kernel without a signal disposition reports the
     * signal, and TigerOS reports the documented 128+SIGABRT exit instead. */
    int ok = signaled == SIGABRT || exited == 128 + SIGABRT;
    printf("ff-mitigations: canary status_signal=%d status_exit=%d %s\n", signaled, exited, ok ? "PASS" : "FAIL");
    return ok;
}

static int relro_probe_test(void)
{
    pid_t pid = fork();
    if (pid == 0) {
        relro_probe = 0;
        _exit(0);
    }
    if (pid < 0) {
        return 0;
    }
    int status = 0;
    if (waitpid(pid, &status, 0) != pid) {
        return 0;
    }
    int signaled = WIFSIGNALED(status) ? WTERMSIG(status) : -1;
    int exited = WIFEXITED(status) ? WEXITSTATUS(status) : -1;
    int ok = signaled == SIGSEGV || exited == 128 + SIGSEGV;
    printf("ff-mitigations: relro write_attempt status_signal=%d status_exit=%d %s\n", signaled, exited,
           ok ? "PASS" : "FAIL");
    return ok;
}

int main(void)
{
    setvbuf(stdout, NULL, _IONBF, 0);
    int aslr = aslr_probe();
    int canary = canary_probe();
    int relro = relro_probe_test();
    printf("ff-mitigations: %s\n", aslr && canary && relro ? "PASS" : "FAIL");
    return aslr && canary && relro ? 0 : 1;
}
