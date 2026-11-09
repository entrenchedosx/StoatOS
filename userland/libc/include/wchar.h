#ifndef _WCHAR_H
#define _WCHAR_H

/*
 * Wide characters are NOT supported by this C library: there are no wide-character
 * functions and no locale. The header exists so that the C++ library can name
 * `mbstate_t` and `wint_t`; libc++ is configured without wide-character support.
 */
#include <stddef.h>
#include <stdint.h>

typedef struct {
    int __state;
} mbstate_t;
typedef unsigned int wint_t;

#ifndef WEOF
#define WEOF ((wint_t)-1)
#endif
#ifndef WCHAR_MIN
#define WCHAR_MIN 0
#define WCHAR_MAX 0x7fffffff
#endif

#endif
