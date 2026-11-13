/* libplug.so: loaded at run time with dlopen. */
#include <stdio.h>
#include <stdlib.h>

/* Defined by the executable: proves the destructor ran at dlclose. */
extern int plug_dtor_count;
static __thread int plug_tls = 1000;
static int loaded;

__attribute__((constructor)) static void plug_ctor(void)
{
    loaded = 1;
    puts("libplug: constructor ran");
}

__attribute__((destructor)) static void plug_dtor(void)
{
    plug_dtor_count++;
}

int plug_multiply(int a, int b)
{
    return a * b;
}

int plug_loaded(void)
{
    return loaded;
}

int plug_tls_next(void)
{
    return ++plug_tls;
}

void *plug_alloc(size_t n)
{
    return malloc(n);
}
