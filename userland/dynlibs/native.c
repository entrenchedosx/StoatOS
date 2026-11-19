/*
 * A genuine shared object with the features the interpreter must handle:
 * exported functions, initialized global data, BSS, a constructor and a
 * destructor, and a call into the executable's C library (resolved through the
 * executable's dynamic symbol table, since there is no separate libc.so).
 */
#include <stdio.h>
#include <string.h>

int native_global = 7;
int native_counter = 3;
static int constructor_ran;
static char native_bss[64];

__attribute__((constructor)) static void native_start(void)
{
    constructor_ran = 1;
    memset(native_bss, 0, sizeof native_bss);
    native_bss[0] = 'B';
    printf("native: ctor ran global=%d\n", native_global);
    fflush(stdout);
}

__attribute__((destructor)) static void native_stop(void)
{
    printf("native: fini ran bss=%c\n", native_bss[0] ? native_bss[0] : '?');
    fflush(stdout);
}

int native_add(int left, int right)
{
    native_counter++;
    return left + right + (native_bss[0] == 'B' ? 0 : 1000);
}

int native_ctor_ran(void)
{
    return constructor_ran;
}

/* Data objects are reached through functions on purpose: importing the object
 * itself would ask the loader for a copy relocation, which this ABI does not
 * use. */
int native_counter_value(void)
{
    return native_counter;
}

const char *native_name(void)
{
    static char text[32];
    /* snprintf resolves to the executable's C library. */
    snprintf(text, sizeof text, "libnative-%d", native_global);
    return text;
}
