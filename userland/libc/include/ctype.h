#ifndef _CTYPE_H
#define _CTYPE_H

#include <stoat/cdefs.h>
#include <locale.h>
__BEGIN_DECLS

/* The "C" locale only: ASCII classification. */
int isalnum(int c);
int isalpha(int c);
int isblank(int c);
int iscntrl(int c);
int isdigit(int c);
int isgraph(int c);
int islower(int c);
int isprint(int c);
int ispunct(int c);
int isspace(int c);
int isupper(int c);
int isxdigit(int c);
int tolower(int c);
int toupper(int c);
int isascii(int c);
int toupper_l(int c, locale_t locale);
int tolower_l(int c, locale_t locale);


__END_DECLS

#endif
