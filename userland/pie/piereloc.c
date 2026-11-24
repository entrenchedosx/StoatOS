/*
 * A static PIE with no C library and no self-relocating startup: the kernel is
 * the only code that applies R_X86_64_RELATIVE before entry. Every pointer read
 * here comes from a relocated slot, so a loader that takes the addend from the
 * destination word (zero in a RELA image) points them at the image base instead
 * of at the string literals. Exit status 0 means both slots were relocated
 * correctly; 99 names a bad pointer.
 */
typedef unsigned long u64;

static const char *volatile names[] = {"alpha", "beta"};

static long syscall4(long number, long a, long b, long c, long d)
{
    long result;
    register long r10 __asm__("r10") = d;
    __asm__ volatile("int $0x80" : "=a"(result) : "0"(number), "D"(a), "S"(b), "d"(c), "r"(r10) : "memory", "cc");
    return result;
}

__attribute__((noreturn)) void _start(void)
{
    int bad = 0;
    for (int i = 0; i < 2; i++) {
        const char *text = names[i];
        const char *want = i == 0 ? "alpha" : "beta";
        for (int j = 0; want[j]; j++) {
            if (text[j] != want[j]) {
                bad = 1;
                break;
            }
        }
    }
    syscall4(2, bad ? 99 : 0, 0, 0, 0);
    for (;;) {
    }
}
