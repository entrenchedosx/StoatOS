/* <stdlib.h>: number conversion, sorting, random numbers and the environment. */
#include "lock.h"
#include <ctype.h>
#include <limits.h>
#include <stdlib.h>
#include <string.h>
#include <strings.h>

int abs(int value)
{
    return value < 0 ? -value : value;
}
long labs(long value)
{
    return value < 0 ? -value : value;
}
long long llabs(long long value)
{
    return value < 0 ? -value : value;
}

div_t div(int numerator, int denominator)
{
    return (div_t){numerator / denominator, numerator % denominator};
}
ldiv_t ldiv(long numerator, long denominator)
{
    return (ldiv_t){numerator / denominator, numerator % denominator};
}
lldiv_t lldiv(long long numerator, long long denominator)
{
    return (lldiv_t){numerator / denominator, numerator % denominator};
}

/* Parses the digits of an integer. Reports overflow instead of wrapping. */
static unsigned long long parse_integer(const char *text, char **end, int base, int *negative, int *overflow)
{
    const char *p = text;
    while (isspace((unsigned char)*p)) {
        p++;
    }
    *negative = 0;
    *overflow = 0;
    if (*p == '+' || *p == '-') {
        *negative = *p == '-';
        p++;
    }
    if ((base == 0 || base == 16) && p[0] == '0' && (p[1] == 'x' || p[1] == 'X') && isxdigit((unsigned char)p[2])) {
        p += 2;
        base = 16;
    } else if (base == 0) {
        base = p[0] == '0' ? 8 : 10;
    }
    if (base < 2 || base > 36) {
        errno = EINVAL;
        if (end) {
            *end = (char *)text;
        }
        return 0;
    }
    unsigned long long value = 0;
    int any = 0;
    for (;; p++) {
        int c = (unsigned char)*p, digit;
        if (isdigit(c)) {
            digit = c - '0';
        } else if (isalpha(c)) {
            digit = tolower(c) - 'a' + 10;
        } else {
            break;
        }
        if (digit >= base) {
            break;
        }
        any = 1;
        if (value > (ULLONG_MAX - (unsigned)digit) / (unsigned)base) {
            *overflow = 1;
        } else {
            value = value * (unsigned)base + (unsigned)digit;
        }
    }
    if (end) {
        *end = (char *)(any ? p : text);
    }
    return any ? value : 0;
}

unsigned long long strtoull(const char *text, char **end, int base)
{
    int negative, overflow;
    unsigned long long value = parse_integer(text, end, base, &negative, &overflow);
    if (overflow) {
        errno = ERANGE;
        return ULLONG_MAX;
    }
    return negative ? 0ULL - value : value;
}

long long strtoll(const char *text, char **end, int base)
{
    int negative, overflow;
    unsigned long long value = parse_integer(text, end, base, &negative, &overflow);
    unsigned long long limit = negative ? (unsigned long long)LLONG_MAX + 1 : (unsigned long long)LLONG_MAX;
    if (overflow || value > limit) {
        errno = ERANGE;
        return negative ? LLONG_MIN : LLONG_MAX;
    }
    return negative ? (long long)(0ULL - value) : (long long)value;
}

long strtol(const char *text, char **end, int base)
{
    return (long)strtoll(text, end, base);
}

unsigned long strtoul(const char *text, char **end, int base)
{
    return (unsigned long)strtoull(text, end, base);
}

int atoi(const char *text)
{
    return (int)strtol(text, NULL, 10);
}
long atol(const char *text)
{
    return strtol(text, NULL, 10);
}
long long atoll(const char *text)
{
    return strtoll(text, NULL, 10);
}

static long double power_of_ten(int n)
{
    long double result = 1.0L, base = 10.0L;
    while (n > 0) {
        if (n & 1) {
            result *= base;
        }
        base *= base;
        n >>= 1;
    }
    return result;
}

/*
 * Decimal (and inf/nan) conversion computed in long double. The mantissa keeps
 * 19 significant digits, so results are correctly rounded for typical inputs
 * with up to 17 digits but are not guaranteed to be for every input. Hexadecimal
 * floating-point notation is not recognised.
 */
double strtod(const char *text, char **end)
{
    const char *p = text;
    while (isspace((unsigned char)*p)) {
        p++;
    }
    int negative = 0;
    if (*p == '+' || *p == '-') {
        negative = *p == '-';
        p++;
    }
    if (strncasecmp(p, "inf", 3) == 0) {
        p += strncasecmp(p, "infinity", 8) == 0 ? 8 : 3;
        if (end) {
            *end = (char *)p;
        }
        return negative ? -__builtin_inf() : __builtin_inf();
    }
    if (strncasecmp(p, "nan", 3) == 0) {
        if (end) {
            *end = (char *)p + 3;
        }
        return __builtin_nan("");
    }
    unsigned long long mantissa = 0;
    int digits = 0, exponent = 0, seen = 0;
    for (; isdigit((unsigned char)*p); p++) {
        seen = 1;
        if (digits < 19) {
            mantissa = mantissa * 10 + (unsigned)(*p - '0');
            digits += mantissa != 0;
        } else {
            exponent++;
        }
    }
    if (*p == '.') {
        p++;
        for (; isdigit((unsigned char)*p); p++) {
            seen = 1;
            if (digits < 19) {
                mantissa = mantissa * 10 + (unsigned)(*p - '0');
                digits += mantissa != 0;
                exponent--;
            }
        }
    }
    if (!seen) {
        if (end) {
            *end = (char *)text;
        }
        return 0.0;
    }
    if (*p == 'e' || *p == 'E') {
        const char *q = p + 1;
        int exponent_negative = 0;
        if (*q == '+' || *q == '-') {
            exponent_negative = *q == '-';
            q++;
        }
        if (isdigit((unsigned char)*q)) {
            int e = 0;
            for (; isdigit((unsigned char)*q); q++) {
                if (e < 100000) {
                    e = e * 10 + (*q - '0');
                }
            }
            exponent += exponent_negative ? -e : e;
            p = q;
        }
    }
    if (end) {
        *end = (char *)p;
    }
    long double value = (long double)mantissa;
    if (mantissa != 0) {
        if (exponent > 5000) {
            exponent = 5000;
        } else if (exponent < -5000) {
            exponent = -5000;
        }
        value = exponent >= 0 ? value * power_of_ten(exponent) : value / power_of_ten(-exponent);
    }
    double result = (double)value;
    if ((result == __builtin_inf() || (result == 0.0 && mantissa != 0))) {
        errno = ERANGE;
    }
    return negative ? -result : result;
}

float strtof(const char *text, char **end)
{
    return (float)strtod(text, end);
}

double atof(const char *text)
{
    return strtod(text, NULL);
}

/* ---- sorting and searching ---- */

static void swap_bytes(unsigned char *a, unsigned char *b, size_t size)
{
    while (size--) {
        unsigned char t = *a;
        *a++ = *b;
        *b++ = t;
    }
}

static void sift_down(unsigned char *base, size_t start, size_t count, size_t size, int (*compare)(const void *, const void *))
{
    for (size_t root = start;;) {
        size_t child = 2 * root + 1;
        if (child >= count) {
            return;
        }
        if (child + 1 < count && compare(base + child * size, base + (child + 1) * size) < 0) {
            child++;
        }
        if (compare(base + root * size, base + child * size) >= 0) {
            return;
        }
        swap_bytes(base + root * size, base + child * size, size);
        root = child;
    }
}

/* Heapsort: O(n log n) in the worst case, no recursion, no allocation. */
void qsort(void *base, size_t count, size_t size, int (*compare)(const void *, const void *))
{
    if (count < 2 || size == 0) {
        return;
    }
    unsigned char *items = base;
    for (size_t i = count / 2; i-- > 0;) {
        sift_down(items, i, count, size, compare);
    }
    for (size_t end = count - 1; end > 0; end--) {
        swap_bytes(items, items + end * size, size);
        sift_down(items, 0, end, size, compare);
    }
}

void *bsearch(const void *key, const void *base, size_t count, size_t size, int (*compare)(const void *, const void *))
{
    size_t low = 0, high = count;
    while (low < high) {
        size_t middle = low + (high - low) / 2;
        const void *item = (const unsigned char *)base + middle * size;
        int order = compare(key, item);
        if (order == 0) {
            return (void *)item;
        }
        if (order < 0) {
            high = middle;
        } else {
            low = middle + 1;
        }
    }
    return NULL;
}

static unsigned long long random_state = 1;

void srand(unsigned seed)
{
    __atomic_store_n(&random_state, seed, __ATOMIC_RELAXED);
}

/* One shared generator; the step is a compare-and-swap so that concurrent
 * callers each advance it exactly once. */
int rand(void)
{
    unsigned long long old = __atomic_load_n(&random_state, __ATOMIC_RELAXED), next;
    do {
        next = old * 6364136223846793005ULL + 1442695040888963407ULL;
    } while (!__atomic_compare_exchange_n(&random_state, &old, next, 0, __ATOMIC_RELAXED, __ATOMIC_RELAXED));
    return (int)((next >> 33) & 0x7fffffff);
}

/* The caller owns the state: a Weyl sequence passed through a 32-bit finaliser. */
int rand_r(unsigned *seed)
{
    unsigned z = (*seed += 0x9e3779b9u);
    z = (z ^ (z >> 16)) * 0x85ebca6bu;
    z = (z ^ (z >> 13)) * 0xc2b2ae35u;
    z ^= z >> 16;
    return (int)(z & 0x7fffffff);
}

/* ---- environment ---- */

/* One lock serialises changes to the table. getenv hands out a pointer into a
 * variable, so a thread that changes or removes that variable while another
 * still uses the pointer is the caller's race, as in every C library. */
extern char **environ;
static char **owned_environment;
static size_t owned_capacity;
static __lock_t environment_lock;

static size_t environment_length(void)
{
    size_t n = 0;
    while (environ && environ[n]) {
        n++;
    }
    return n;
}

static int own_environment(size_t extra)
{
    size_t n = environment_length();
    if (environ == owned_environment && owned_capacity >= n + extra + 1) {
        return 0;
    }
    size_t capacity = n + extra + 8;
    char **copy = malloc(capacity * sizeof *copy);
    if (!copy) {
        return -1;
    }
    for (size_t i = 0; i < n; i++) {
        copy[i] = environ[i];
    }
    copy[n] = NULL;
    if (environ == owned_environment) {
        free(owned_environment);
    }
    owned_environment = environ = copy;
    owned_capacity = capacity;
    return 0;
}

static ssize_t find_variable(const char *name, size_t length)
{
    for (size_t i = 0; environ && environ[i]; i++) {
        if (strncmp(environ[i], name, length) == 0 && environ[i][length] == '=') {
            return (ssize_t)i;
        }
    }
    return -1;
}

char *getenv(const char *name)
{
    size_t length = strlen(name);
    __lock(&environment_lock);
    ssize_t i = find_variable(name, length);
    char *value = i < 0 ? NULL : environ[i] + length + 1;
    __unlock(&environment_lock);
    return value;
}

static int setenv_locked(const char *name, const char *value, int overwrite)
{
    size_t length = strlen(name);
    if (length == 0 || strchr(name, '=')) {
        errno = EINVAL;
        return -1;
    }
    ssize_t existing = find_variable(name, length);
    if (existing >= 0 && !overwrite) {
        return 0;
    }
    char *entry = malloc(length + strlen(value) + 2);
    if (!entry || own_environment(1) < 0) {
        free(entry);
        errno = ENOMEM;
        return -1;
    }
    memcpy(entry, name, length);
    entry[length] = '=';
    strcpy(entry + length + 1, value);
    if (existing >= 0) {
        environ[existing] = entry;
    } else {
        size_t n = environment_length();
        environ[n] = entry;
        environ[n + 1] = NULL;
    }
    return 0;
}

int setenv(const char *name, const char *value, int overwrite)
{
    __lock(&environment_lock);
    int result = setenv_locked(name, value, overwrite);
    __unlock(&environment_lock);
    return result;
}

static int putenv_locked(char *entry)
{
    char *equals = strchr(entry, '=');
    if (!equals) {
        errno = EINVAL;
        return -1;
    }
    size_t length = (size_t)(equals - entry);
    ssize_t existing = find_variable(entry, length);
    if (own_environment(1) < 0) {
        errno = ENOMEM;
        return -1;
    }
    if (existing >= 0) {
        environ[existing] = entry;
    } else {
        size_t n = environment_length();
        environ[n] = entry;
        environ[n + 1] = NULL;
    }
    return 0;
}

int putenv(char *entry)
{
    __lock(&environment_lock);
    int result = putenv_locked(entry);
    __unlock(&environment_lock);
    return result;
}

static int unsetenv_locked(const char *name)
{
    size_t length = strlen(name);
    if (length == 0 || strchr(name, '=')) {
        errno = EINVAL;
        return -1;
    }
    ssize_t existing = find_variable(name, length);
    if (existing < 0) {
        return 0;
    }
    if (own_environment(0) < 0) {
        errno = ENOMEM;
        return -1;
    }
    for (size_t i = (size_t)existing; environ[i]; i++) {
        environ[i] = environ[i + 1];
    }
    return 0;
}

int unsetenv(const char *name)
{
    __lock(&environment_lock);
    int result = unsetenv_locked(name);
    __unlock(&environment_lock);
    return result;
}

/* long double is the x87 80-bit type, but there is no extended-precision parser:
 * the text is converted with strtod, so the result carries double precision. */
long double strtold(const char *text, char **end)
{
    return (long double)strtod(text, end);
}
