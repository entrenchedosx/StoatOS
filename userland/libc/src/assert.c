/* Assertion diagnostics. Separate from abort.c: a reference to __assert_fail
 * must not pull a strong abort() into an executable that supplies its own. */
#include "internal.h"
#include <stdio.h>
#include <stdlib.h>

_Noreturn void __assert_fail(const char *expression, const char *file, int line, const char *function)
{
    dprintf(2, "%s:%d: %s: Assertion `%s' failed.\n", file, line, function, expression);
    abort();
}
