/* Process start-up and termination. */
#include "internal.h"
#include <stdlib.h>
#include <unistd.h>

__thread int errno;
char **environ;

extern int main(int argc, char **argv, char **envp);

/* Called by _start with the address of argc on the initial stack. */
_Noreturn void __tiger_start(long *sp)
{
    int argc = (int)sp[0];
    char **argv = (char **)(sp + 1);
    environ = argv + argc + 1;
    exit(main(argc, argv, environ));
}

#define ATEXIT_MAX 32
static void (*atexit_handlers[ATEXIT_MAX])(void);
static int atexit_count;

int atexit(void (*function)(void))
{
    if (atexit_count == ATEXIT_MAX) {
        return -1;
    }
    atexit_handlers[atexit_count++] = function;
    return 0;
}

void __run_atexit(void)
{
    while (atexit_count > 0) {
        atexit_handlers[--atexit_count]();
    }
}

_Noreturn void __tiger_exit(int status)
{
    tiger_syscall(TIGER_SYS_EXIT_2, status & 0xff, 0, 0, 0);
    for (;;) {
    }
}

_Noreturn void _exit(int status)
{
    __tiger_exit(status);
}

_Noreturn void _Exit(int status)
{
    __tiger_exit(status);
}

_Noreturn void exit(int status)
{
    __run_atexit();
    __stdio_flush_all();
    __tiger_exit(status);
}

_Noreturn void abort(void)
{
    static const char message[] = "abort() called\n";
    tiger_syscall(TIGER_SYS_WRITE, 2, (long)message, sizeof message - 1, 0);
    __tiger_exit(134);
}

_Noreturn void __assert_fail(const char *expression, const char *file, int line, const char *function)
{
    extern int dprintf(int, const char *, ...);
    dprintf(2, "%s:%d: %s: Assertion `%s' failed.\n", file, line, function, expression);
    abort();
}
