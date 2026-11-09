#ifndef _LOCALE_H
#define _LOCALE_H

#include <tiger/cdefs.h>
__BEGIN_DECLS

#define LC_CTYPE 0
#define LC_NUMERIC 1
#define LC_ALL 6

/* Only the "C" locale exists. */
char *setlocale(int category, const char *locale);


__END_DECLS

#endif
