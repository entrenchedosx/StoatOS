/* Wide-character classification for the C locale. StoatOS has one locale, so
 * the classification is ASCII and the _l entry points ignore their locale. */
#include "internal.h"
#include <locale.h>
#include <string.h>
#include <wctype.h>

static int ascii_class(wint_t character)
{
    if (character > 0x7f) {
        return 0;
    }
    if (character >= '0' && character <= '9') {
        return _WCTYPE_DIGIT | _WCTYPE_ALNUM | _WCTYPE_GRAPH | _WCTYPE_PRINT | _WCTYPE_XDIGIT;
    }
    if ((character >= 'A' && character <= 'Z')) {
        int upper = _WCTYPE_UPPER | _WCTYPE_ALPHA | _WCTYPE_ALNUM | _WCTYPE_GRAPH | _WCTYPE_PRINT;
        return (character <= 'F') ? (upper | _WCTYPE_XDIGIT) : upper;
    }
    if (character >= 'a' && character <= 'z') {
        int lower = _WCTYPE_LOWER | _WCTYPE_ALPHA | _WCTYPE_ALNUM | _WCTYPE_GRAPH | _WCTYPE_PRINT;
        return (character <= 'f') ? (lower | _WCTYPE_XDIGIT) : lower;
    }
    switch (character) {
        case ' ':
            return _WCTYPE_SPACE | _WCTYPE_BLANK | _WCTYPE_PRINT;
        case '\t':
            return _WCTYPE_SPACE | _WCTYPE_BLANK | _WCTYPE_CNTRL;
        case '\n':
        case '\v':
        case '\f':
        case '\r':
            return _WCTYPE_SPACE | _WCTYPE_CNTRL;
        default:
            break;
    }
    if (character < 0x20 || character == 0x7f) {
        return _WCTYPE_CNTRL;
    }
    return _WCTYPE_PUNCT | _WCTYPE_GRAPH | _WCTYPE_PRINT;
}

static int has_class(wint_t character, unsigned long bit)
{
    return (ascii_class(character) & (int)bit) != 0;
}

int iswspace(wint_t character)
{
    return has_class(character, _WCTYPE_SPACE);
}

int iswprint(wint_t character)
{
    return has_class(character, _WCTYPE_PRINT);
}

int iswcntrl(wint_t character)
{
    return has_class(character, _WCTYPE_CNTRL);
}

int iswupper(wint_t character)
{
    return has_class(character, _WCTYPE_UPPER);
}

int iswlower(wint_t character)
{
    return has_class(character, _WCTYPE_LOWER);
}

int iswalpha(wint_t character)
{
    return has_class(character, _WCTYPE_ALPHA);
}

int iswblank(wint_t character)
{
    return has_class(character, _WCTYPE_BLANK);
}

int iswdigit(wint_t character)
{
    return has_class(character, _WCTYPE_DIGIT);
}

int iswpunct(wint_t character)
{
    return has_class(character, _WCTYPE_PUNCT);
}

int iswxdigit(wint_t character)
{
    return has_class(character, _WCTYPE_XDIGIT);
}

wint_t towupper(wint_t character)
{
    return (character >= 'a' && character <= 'z') ? character - ('a' - 'A') : character;
}

wint_t towlower(wint_t character)
{
    return (character >= 'A' && character <= 'Z') ? character + ('a' - 'A') : character;
}

wctype_t wctype(const char *name)
{
    if (!name) {
        return 0;
    }
    if (strcmp(name, "alnum") == 0) {
        return _WCTYPE_ALNUM;
    }
    if (strcmp(name, "alpha") == 0) {
        return _WCTYPE_ALPHA;
    }
    if (strcmp(name, "blank") == 0) {
        return _WCTYPE_BLANK;
    }
    if (strcmp(name, "cntrl") == 0) {
        return _WCTYPE_CNTRL;
    }
    if (strcmp(name, "digit") == 0) {
        return _WCTYPE_DIGIT;
    }
    if (strcmp(name, "graph") == 0) {
        return _WCTYPE_GRAPH;
    }
    if (strcmp(name, "lower") == 0) {
        return _WCTYPE_LOWER;
    }
    if (strcmp(name, "print") == 0) {
        return _WCTYPE_PRINT;
    }
    if (strcmp(name, "punct") == 0) {
        return _WCTYPE_PUNCT;
    }
    if (strcmp(name, "space") == 0) {
        return _WCTYPE_SPACE;
    }
    if (strcmp(name, "upper") == 0) {
        return _WCTYPE_UPPER;
    }
    if (strcmp(name, "xdigit") == 0) {
        return _WCTYPE_XDIGIT;
    }
    return 0;
}

int iswctype(wint_t character, wctype_t type)
{
    return type != 0 && has_class(character, type);
}

int iswctype_l(wint_t character, wctype_t type, locale_t locale)
{
    (void)locale;
    return iswctype(character, type);
}

int iswspace_l(wint_t character, locale_t locale)
{
    (void)locale;
    return iswspace(character);
}

int iswprint_l(wint_t character, locale_t locale)
{
    (void)locale;
    return iswprint(character);
}

int iswcntrl_l(wint_t character, locale_t locale)
{
    (void)locale;
    return iswcntrl(character);
}

int iswupper_l(wint_t character, locale_t locale)
{
    (void)locale;
    return iswupper(character);
}

int iswlower_l(wint_t character, locale_t locale)
{
    (void)locale;
    return iswlower(character);
}

int iswalpha_l(wint_t character, locale_t locale)
{
    (void)locale;
    return iswalpha(character);
}

int iswblank_l(wint_t character, locale_t locale)
{
    (void)locale;
    return iswblank(character);
}

int iswdigit_l(wint_t character, locale_t locale)
{
    (void)locale;
    return iswdigit(character);
}

int iswpunct_l(wint_t character, locale_t locale)
{
    (void)locale;
    return iswpunct(character);
}

int iswxdigit_l(wint_t character, locale_t locale)
{
    (void)locale;
    return iswxdigit(character);
}

wint_t towupper_l(wint_t character, locale_t locale)
{
    (void)locale;
    return towupper(character);
}

wint_t towlower_l(wint_t character, locale_t locale)
{
    (void)locale;
    return towlower(character);
}
