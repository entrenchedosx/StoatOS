/* Process start-up and termination. */
#include "lock.h"
#include <signal.h>
#include <stdlib.h>
#include <unistd.h>

__thread int errno;
__thread char __stoat_thread_marker; /* only its address matters: lock.h */
char **environ;

extern int main(int argc, char **argv, char **envp);

/* Bounds of the constructor and destructor arrays, defined by the linker script. */
extern void (*__init_array_start[])(void);
extern void (*__init_array_end[])(void);
extern void (*__fini_array_start[])(void);
extern void (*__fini_array_end[])(void);

/* Present only in programs that link the dynamic loader (dlfcn.c). The
 * auxiliary vector is the only description of the executable's own load bias:
 * a PIE is not linked at a fixed address, so the loader cannot assume one. */
extern void __stoat_dl_init_main(const unsigned long *auxv) __attribute__((weak));
extern void __stoat_dl_fini(void) __attribute__((weak));
/* Defined with the stack-protector runtime in compat.c. It must run before any
 * instrumented function can return, including a constructor. */
extern void __stoat_init_stack_guard(void);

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
_Noreturn void __stoat_start(long *sp)
{
    __stoat_init_stack_guard();
    int argc = (int)sp[0];
    char **argv = (char **)(sp + 1);
    environ = argv + argc + 1;
    char **envp = environ;
    while (*envp) {
        envp++;
    }
    unsigned long *auxv = (unsigned long *)(envp + 1);
    if (__stoat_dl_init_main) {
        /* Load and bind DT_NEEDED libraries before any constructor. In a
         * PT_INTERP process the interpreter has already done it and the hook
         * only records the program headers for the unwinder. */
        __stoat_dl_init_main(auxv);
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

_Noreturn void __stoat_exit(int status)
{
    stoat_syscall(STOAT_SYS_EXIT_2, status & 0xff, 0, 0, 0);
    for (;;) {
    }
}

_Noreturn void _exit(int status)
{
    __stoat_exit(status);
}

_Noreturn void _Exit(int status)
{
    __stoat_exit(status);
}

_Noreturn void exit(int status)
{
    __run_atexit();
    if (__cxa_finalize) {
        __cxa_finalize(NULL); /* destructors of C++ statics */
    }
    run_fini_array();
    if (__stoat_dl_fini) {
        __stoat_dl_fini();
    }
    __stdio_flush_all();
    __stoat_exit(status);
}

