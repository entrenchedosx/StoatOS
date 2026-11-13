/* Process start-up and termination. */
#include "lock.h"
#include <signal.h>
#include <stdlib.h>
#include <unistd.h>

__thread int errno;
__thread char __tiger_thread_marker; /* only its address matters: lock.h */
char **environ;

extern int main(int argc, char **argv, char **envp);

/* Bounds of the constructor and destructor arrays, defined by the linker script. */
extern void (*__init_array_start[])(void);
extern void (*__init_array_end[])(void);
extern void (*__fini_array_start[])(void);
extern void (*__fini_array_end[])(void);

/* Present only in programs that link the dynamic loader (dlfcn.c). */
extern void __tiger_dl_init_main(void) __attribute__((weak));
extern void __tiger_dl_fini(void) __attribute__((weak));

static void run_init_array(void)
{
    for (void (**entry)(void) = __init_array_start; entry < __init_array_end; entry++) {
        (*entry)();
    }
}

/* Present only in programs linked with the C++ runtime (userland/cxx/cxxrt.cpp). */
extern void __cxa_finalize(void *) __attribute__((weak));

/* Destructors run newest first, after the atexit handlers. */
static void run_fini_array(void)
{
    for (void (**entry)(void) = __fini_array_end; entry > __fini_array_start;) {
        (*--entry)();
    }
}

/* Called by _start with the address of argc on the initial stack. */
_Noreturn void __tiger_start(long *sp)
{
    int argc = (int)sp[0];
    char **argv = (char **)(sp + 1);
    environ = argv + argc + 1;
    if (__tiger_dl_init_main) {
        __tiger_dl_init_main(); /* load and bind DT_NEEDED libraries before any constructor */
    }
    run_init_array();
    exit(main(argc, argv, environ));
}

#define ATEXIT_MAX 32
static void (*atexit_handlers[ATEXIT_MAX])(void);
static int atexit_count;
static __lock_t atexit_lock;

int atexit(void (*function)(void))
{
    int result = -1;
    __lock(&atexit_lock);
    if (atexit_count < ATEXIT_MAX) {
        atexit_handlers[atexit_count++] = function;
        result = 0;
    }
    __unlock(&atexit_lock);
    return result;
}

/* Handlers run without the lock so that one may register another; if two
 * threads call exit() together each handler is taken by exactly one of them. */
void __run_atexit(void)
{
    for (;;) {
        __lock(&atexit_lock);
        void (*handler)(void) = atexit_count > 0 ? atexit_handlers[--atexit_count] : NULL;
        __unlock(&atexit_lock);
        if (!handler) {
            return;
        }
        handler();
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
    if (__cxa_finalize) {
        __cxa_finalize(NULL); /* destructors of C++ statics */
    }
    run_fini_array();
    if (__tiger_dl_fini) {
        __tiger_dl_fini();
    }
    __stdio_flush_all();
    __tiger_exit(status);
}

_Noreturn void abort(void)
{
    static const char message[] = "abort() called\n";
    tiger_syscall(TIGER_SYS_WRITE, 2, (long)message, sizeof message - 1, 0);
    /* A handler may run; if it returns, abort still terminates. */
    raise(SIGABRT);
    __tiger_exit(134);
}

_Noreturn void __assert_fail(const char *expression, const char *file, int line, const char *function)
{
    extern int dprintf(int, const char *, ...);
    dprintf(2, "%s:%d: %s: Assertion `%s' failed.\n", file, line, function, expression);
    abort();
}
