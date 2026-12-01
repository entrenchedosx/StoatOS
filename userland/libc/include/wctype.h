#ifndef _WCTYPE_H
#define _WCTYPE_H

#include <stoat/cdefs.h>
#include <locale.h>
#include <wchar.h>

__BEGIN_DECLS

typedef unsigned long wctype_t;
typedef unsigned long wctrans_t;

#define _WCTYPE_ALNUM (1ul << 0)
#define _WCTYPE_ALPHA (1ul << 1)
#define _WCTYPE_BLANK (1ul << 2)
#define _WCTYPE_CNTRL (1ul << 3)
#define _WCTYPE_DIGIT (1ul << 4)
#define _WCTYPE_GRAPH (1ul << 5)
#define _WCTYPE_LOWER (1ul << 6)
#define _WCTYPE_PRINT (1ul << 7)
#define _WCTYPE_PUNCT (1ul << 8)
#define _WCTYPE_SPACE (1ul << 9)
#define _WCTYPE_UPPER (1ul << 10)
#define _WCTYPE_XDIGIT (1ul << 11)

wctype_t wctype(const char *name);
int iswctype(wint_t character, wctype_t type);
int iswspace(wint_t character);
int iswprint(wint_t character);
int iswcntrl(wint_t character);
int iswupper(wint_t character);
int iswlower(wint_t character);
int iswalpha(wint_t character);
int iswblank(wint_t character);
int iswdigit(wint_t character);
int iswpunct(wint_t character);
int iswxdigit(wint_t character);
wint_t towupper(wint_t character);
wint_t towlower(wint_t character);

/* C-locale variants: the locale argument is ignored. */
int iswctype_l(wint_t character, wctype_t type, locale_t locale);
int iswspace_l(wint_t character, locale_t locale);
int iswprint_l(wint_t character, locale_t locale);
int iswcntrl_l(wint_t character, locale_t locale);
int iswupper_l(wint_t character, locale_t locale);
int iswlower_l(wint_t character, locale_t locale);
int iswalpha_l(wint_t character, locale_t locale);
int iswblank_l(wint_t character, locale_t locale);
int iswdigit_l(wint_t character, locale_t locale);
int iswpunct_l(wint_t character, locale_t locale);
int iswxdigit_l(wint_t character, locale_t locale);
wint_t towupper_l(wint_t character, locale_t locale);
wint_t towlower_l(wint_t character, locale_t locale);
int wcscoll_l(const wchar_t *left, const wchar_t *right, locale_t locale);
size_t wcsxfrm_l(wchar_t *destination, const wchar_t *source, size_t size, locale_t locale);

__END_DECLS

#endif
