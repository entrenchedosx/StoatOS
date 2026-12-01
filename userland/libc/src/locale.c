/* The C locale object and the *_l entry points used by a localized libc++.
 * StoatOS has one locale; every handle denotes the same C locale and every
 * locale-sensitive operation delegates to the C-locale C function. */
#include "internal.h"
#include <ctype.h>
#include <langinfo.h>
#include <limits.h>
#include <locale.h>
#include <nl_types.h>
#include <stdarg.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include <wchar.h>

struct __stoat_locale {
    int reserved;
};

static struct __stoat_locale c_locale;
static __thread locale_t thread_locale = &c_locale;

static struct lconv c_lconv = {
    .decimal_point = (char *)".",
    .thousands_sep = (char *)"",
    .grouping = (char *)"",
    .int_curr_symbol = (char *)"",
    .currency_symbol = (char *)"",
    .mon_decimal_point = (char *)"",
    .mon_thousands_sep = (char *)"",
    .mon_grouping = (char *)"",
    .positive_sign = (char *)"",
    .negative_sign = (char *)"",
    .int_frac_digits = CHAR_MAX,
    .frac_digits = CHAR_MAX,
    .p_cs_precedes = CHAR_MAX,
    .p_sep_by_space = CHAR_MAX,
    .n_cs_precedes = CHAR_MAX,
    .n_sep_by_space = CHAR_MAX,
    .p_sign_posn = CHAR_MAX,
    .n_sign_posn = CHAR_MAX,
    .int_p_cs_precedes = CHAR_MAX,
    .int_p_sep_by_space = CHAR_MAX,
    .int_n_cs_precedes = CHAR_MAX,
    .int_n_sep_by_space = CHAR_MAX,
    .int_p_sign_posn = CHAR_MAX,
    .int_n_sign_posn = CHAR_MAX,
};

struct lconv *localeconv(void)
{
    return &c_lconv;
}

locale_t newlocale(int category_mask, const char *name, locale_t base)
{
    (void)category_mask;
    (void)base; /* The only locale is the shared C locale. */
    if (!name || !*name || strcmp(name, "C") == 0 || strcmp(name, "POSIX") == 0) {
        return &c_locale;
    }
    errno = ENOENT;
    return NULL;
}

locale_t duplocale(locale_t locale)
{
    if (!locale) {
        errno = EINVAL;
        return NULL;
    }
    return &c_locale;
}

void freelocale(locale_t locale)
{
    (void)locale;
}

locale_t uselocale(locale_t locale)
{
    if (!locale) {
        return thread_locale;
    }
    if (locale == LC_GLOBAL_LOCALE) {
        locale_t previous = thread_locale;
        thread_locale = &c_locale;
        return previous;
    }
    if (locale != &c_locale) {
        errno = EINVAL;
        return (locale_t)0;
    }
    locale_t previous = thread_locale;
    thread_locale = locale;
    return previous;
}

float strtof_l(const char *text, char **end, locale_t locale)
{
    (void)locale;
    return strtof(text, end);
}

double strtod_l(const char *text, char **end, locale_t locale)
{
    (void)locale;
    return strtod(text, end);
}

long double strtold_l(const char *text, char **end, locale_t locale)
{
    (void)locale;
    return strtold(text, end);
}

int strcoll_l(const char *left, const char *right, locale_t locale)
{
    (void)locale;
    return strcmp(left, right);
}

size_t strxfrm_l(char *destination, const char *source, size_t size, locale_t locale)
{
    (void)locale;
    size_t length = strlen(source);
    if (size != 0) {
        size_t copied = length < size - 1 ? length : size - 1;
        memcpy(destination, source, copied);
        destination[copied] = '\0';
    }
    return length;
}

int toupper_l(int character, locale_t locale)
{
    (void)locale;
    return (character >= 'a' && character <= 'z') ? character - ('a' - 'A') : character;
}

int tolower_l(int character, locale_t locale)
{
    (void)locale;
    return (character >= 'A' && character <= 'Z') ? character + ('a' - 'A') : character;
}

int wcscoll_l(const wchar_t *left, const wchar_t *right, locale_t locale)
{
    (void)locale;
    while (*left && *left == *right) {
        left++;
        right++;
    }
    return (int)*left - (int)*right;
}

size_t wcsxfrm_l(wchar_t *destination, const wchar_t *source, size_t size, locale_t locale)
{
    (void)locale;
    size_t length = 0;
    while (source[length]) {
        length++;
    }
    if (size != 0) {
        size_t copied = length < size - 1 ? length : size - 1;
        for (size_t i = 0; i < copied; i++) {
            destination[i] = source[i];
        }
        destination[copied] = 0;
    }
    return length;
}

size_t strftime_l(char *buffer, size_t size, const char *format, const struct tm *tm, locale_t locale)
{
    (void)locale;
    return strftime(buffer, size, format, tm);
}

/* The C locale has no message catalogs: every lookup falls back to the
 * caller's string. This is the standard behavior for the POSIX/C locale. */
nl_catd catopen(const char *name, int flag)
{
    (void)name;
    (void)flag;
    errno = ENOENT;
    return (nl_catd)-1;
}

char *catgets(nl_catd catalog, int set, int message, const char *fallback)
{
    (void)catalog;
    (void)set;
    (void)message;
    return (char *)fallback;
}

int catclose(nl_catd catalog)
{
    if (catalog == (nl_catd)-1) {
        errno = EBADF;
        return -1;
    }
    return 0;
}

static char c_locale_decimal_point[] = ".";
static char c_locale_empty[] = "";
static char c_locale_yes[] = "^[yY]";
static char c_locale_no[] = "^[nN]";
static char c_locale_codeset[] = "ANSI_X3.4-1968";
static char c_locale_day_full[][10] = {"Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"};
static char c_locale_day_abbr[][4] = {"Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"};
static char c_locale_month_full[][10] = {"January", "February", "March",     "April",   "May",      "June",
                                        "July",    "August",   "September", "October", "November", "December"};
static char c_locale_month_abbr[][4] = {"Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"};

char *nl_langinfo(nl_item item)
{
    if (item >= DAY_1 && item <= DAY_7) {
        return c_locale_day_full[item - DAY_1];
    }
    if (item >= ABDAY_1 && item <= ABDAY_7) {
        return c_locale_day_abbr[item - ABDAY_1];
    }
    if (item >= MON_1 && item <= MON_12) {
        return c_locale_month_full[item - MON_1];
    }
    if (item >= ABMON_1 && item <= ABMON_12) {
        return c_locale_month_abbr[item - ABMON_1];
    }
    switch (item) {
        case CODESET:
            return c_locale_codeset;
        case D_T_FMT:
            return "%a %b %e %H:%M:%S %Y";
        case D_FMT:
            return "%m/%d/%y";
        case T_FMT:
            return "%H:%M:%S";
        case T_FMT_AMPM:
            return "%I:%M:%S %p";
        case AM_STR:
            return "AM";
        case PM_STR:
            return "PM";
        case RADIXCHAR:
            return c_locale_decimal_point;
        case THOUSEP:
            return c_locale_empty;
        case YESEXPR:
            return c_locale_yes;
        case NOEXPR:
            return c_locale_no;
        case CRNCYSTR:
            return c_locale_empty;
        default:
            return c_locale_empty;
    }
}

int vasprintf(char **result, const char *format, va_list arguments)
{
    va_list copy;
    va_copy(copy, arguments);
    int needed = vsnprintf(NULL, 0, format, copy);
    va_end(copy);
    if (needed < 0) {
        return -1;
    }
    char *buffer = malloc((size_t)needed + 1);
    if (!buffer) {
        errno = ENOMEM;
        return -1;
    }
    int written = vsnprintf(buffer, (size_t)needed + 1, format, arguments);
    if (written < 0) {
        free(buffer);
        return -1;
    }
    *result = buffer;
    return written;
}

int asprintf(char **result, const char *format, ...)
{
    va_list arguments;
    va_start(arguments, format);
    int written = vasprintf(result, format, arguments);
    va_end(arguments);
    return written;
}
