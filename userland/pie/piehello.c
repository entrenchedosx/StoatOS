/*
 * The static PIE acceptance program: linked as ET_DYN with no interpreter, so
 * the kernel chooses its load bias and applies every R_X86_64_RELATIVE entry
 * before entry. The pointer table forces real relative relocations; the printed
 * address shows the bias a run received.
 */
#include <stdint.h>
#include <stdio.h>

static const char *const names[] = {"alpha", "beta"};
static int counter = 11;

int main(int argc, char **argv)
{
    counter += argc;
    printf("pie: base=%p names=%s,%s counter=%d argc=%d argv0=%s\n", (void *)(uintptr_t)&names, names[0], names[1], counter, argc,
           argc > 0 ? argv[0] : "(none)");
    return 7;
}
