/* libdemo.so: a real shared library with exported functions and data, a
 * constructor and destructor, thread-local storage (general-dynamic model),
 * and calls back into libc through the executable. */
#include <stdio.h>
#include <string.h>

int demo_counter = 100; /* exported data; the executable gets a COPY relocation */
static int ctor_ran;
static __thread int demo_tls = 7; /* needs __tls_get_addr, DTPMOD64/DTPOFF64 */
static int (*callback)(int);

__attribute__((constructor)) static void demo_ctor(void)
{
    ctor_ran = 41;
    demo_counter++;
}

__attribute__((destructor)) static void demo_dtor(void)
{
    puts("libdemo: destructor ran");
}

int demo_add(int a, int b)
{
    return a + b;
}

int demo_ctor_state(void)
{
    return ctor_ran;
}

size_t demo_strlen_via_libc(const char *text)
{
    return strlen(text); /* resolved against the executable's libc */
}

int demo_tls_bump(int by)
{
    demo_tls += by;
    return demo_tls;
}

void demo_set_callback(int (*function)(int))
{
    callback = function;
}

int demo_call_back(int value)
{
    return callback ? callback(value) : -1;
}
