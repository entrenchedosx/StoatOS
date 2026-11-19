/*
 * /lib/ld-tigeros.so: the TigerOS ELF interpreter (PT_INTERP).
 *
 * The kernel loads this image together with a dynamically linked executable
 * and enters it with the executable's original stack and auxiliary vector. This
 * program links the executable against its DT_NEEDED shared objects (using the
 * same loader engine as dlfcn.c), runs their constructors, then jumps to
 * AT_ENTRY with the original stack restored. On failure it writes the reason to
 * stderr and exits 127; the executable never runs.
 *
 * It is linked as a static ET_EXEC at a fixed address, with the C library
 * compiled without thread-local storage: the process has one static TLS block,
 * set up by the kernel from the executable's PT_TLS, and this image must not
 * compete with it for %fs. The loader therefore keeps its own state in plain
 * globals; it runs before the executable and is single-threaded.
 */
#include <elf.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <unistd.h>

extern int __tiger_dl_link_main(const unsigned long *auxv);
extern const char *__tiger_dl_last_error(void);
extern void __tiger_dl_run_fini(void);
extern void __tiger_interp_enter(void *entry, void *sp) __attribute__((noreturn));

long *__tiger_interp_initial_sp;

/* Library destructors, called by the executable's exit() through the address
 * this program publishes in AT_TIGER_LINKER. */
void __tiger_interp_fini(void)
{
    __tiger_dl_run_fini();
}

_Noreturn static void __tiger_interp_main(long *sp)
{
    int argc = (int)sp[0];
    char **argv = (char **)(sp + 1);
    char **envp = argv + argc + 1;
    environ = envp;
    while (*envp) {
        envp++;
    }
    unsigned long *auxv = (unsigned long *)(envp + 1);
    unsigned long entry = 0;
    for (unsigned long *entry_pair = auxv; entry_pair[0] != AT_NULL; entry_pair += 2) {
        if (entry_pair[0] == AT_ENTRY) {
            entry = entry_pair[1];
        } else if (entry_pair[0] == AT_TIGER_LINKER) {
            /* The kernel reserved the slot; only the interpreter can know the
             * address of its own finalization routine. */
            entry_pair[1] = (unsigned long)(uintptr_t)&__tiger_interp_fini;
        }
    }
    if (entry == 0) {
        dprintf(2, "ld-tigeros: the kernel passed no AT_ENTRY\n");
        _exit(127);
    }
    if (__tiger_dl_link_main(auxv) != 0) {
        dprintf(2, "ld-tigeros: %s\n", __tiger_dl_last_error());
        _exit(127);
    }
    __tiger_interp_enter((void *)entry, sp);
}

/* `_start` (ldstart.S) hands control here after saving the initial stack. This
 * is the reachable program entry; the C library's own `__tiger_start` is not
 * used because the interpreter is entered directly by the kernel. */
int main(int argc, char **argv, char **envp)
{
    (void)argc;
    (void)argv;
    (void)envp;
    __tiger_interp_main(__tiger_interp_initial_sp);
}
