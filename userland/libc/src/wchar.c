#include <errno.h>
#include <stdarg.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <wchar.h>

size_t wcslen(const wchar_t *s)
{
    const wchar_t *p = s;
    while (*p) {
        p++;
    }
    return (size_t)(p - s);
}

size_t wcsnlen(const wchar_t *s, size_t maxlen)
{
    size_t n = 0;
    while (n < maxlen && s[n]) {
        n++;
    }
    return n;
}

int wcscmp(const wchar_t *a, const wchar_t *b)
{
    while (*a && *a == *b) {
        a++;
        b++;
    }
    return (int)*a - (int)*b;
}

int wcsncmp(const wchar_t *a, const wchar_t *b, size_t n)
{
    while (n && *a && *a == *b) {
        a++;
        b++;
        n--;
    }
    if (!n) {
        return 0;
    }
    return (int)*a - (int)*b;
}

wchar_t *wcscpy(wchar_t *dst, const wchar_t *src)
{
    wchar_t *p = dst;
    while ((*p++ = *src++)) {
    }
    return dst;
}

wchar_t *wcsncpy(wchar_t *dst, const wchar_t *src, size_t n)
{
    size_t i = 0;
    for (; i < n && src[i]; i++) {
        dst[i] = src[i];
    }
    for (; i < n; i++) {
        dst[i] = 0;
    }
    return dst;
}

wchar_t *wcscat(wchar_t *dst, const wchar_t *src)
{
    wcscpy(dst + wcslen(dst), src);
    return dst;
}

wchar_t *wcsncat(wchar_t *dst, const wchar_t *src, size_t n)
{
    size_t i = wcslen(dst);
    size_t j = 0;
    while (j < n && src[j]) {
        dst[i++] = src[j++];
    }
    dst[i] = 0;
    return dst;
}

wchar_t *wcschr(const wchar_t *s, wchar_t c)
{
    do {
        if (*s == c) {
            return (wchar_t *)s;
        }
    } while (*s++);
    return NULL;
}

wchar_t *wcsrchr(const wchar_t *s, wchar_t c)
{
    const wchar_t *last = NULL;
    do {
        if (*s == c) {
            last = s;
        }
    } while (*s++);
    return (wchar_t *)last;
}

wchar_t *wcsstr(const wchar_t *haystack, const wchar_t *needle)
{
    if (!*needle) {
        return (wchar_t *)haystack;
    }
    for (; *haystack; haystack++) {
        const wchar_t *h = haystack;
        const wchar_t *n = needle;
        while (*h && *n && *h == *n) {
            h++;
            n++;
        }
        if (!*n) {
            return (wchar_t *)haystack;
        }
    }
    return NULL;
}

wchar_t *wcspbrk(const wchar_t *s, const wchar_t *accept)
{
    for (; *s; s++) {
        for (const wchar_t *a = accept; *a; a++) {
            if (*s == *a) {
                return (wchar_t *)s;
            }
        }
    }
    return NULL;
}

size_t wcsspn(const wchar_t *s, const wchar_t *accept)
{
    size_t n = 0;
    while (s[n]) {
        const wchar_t *a = accept;
        while (*a && *a != s[n]) {
            a++;
        }
        if (!*a) {
            break;
        }
        n++;
    }
    return n;
}

size_t wcscspn(const wchar_t *s, const wchar_t *reject)
{
    size_t n = 0;
    while (s[n]) {
        for (const wchar_t *r = reject; *r; r++) {
            if (*r == s[n]) {
                return n;
            }
        }
        n++;
    }
    return n;
}

int wcwidth(wchar_t c)
{
    if (c == 0) {
        return 0;
    }
    if (c < 0x20 || (c >= 0x7f && c < 0xa0)) {
        return -1;
    }
    return 1;
}

wint_t btowc(int c)
{
    return c == EOF ? WEOF : (wint_t)(unsigned char)c;
}

int wctob(wint_t c)
{
    return c < 0x80 ? (int)c : EOF;
}

int mbsinit(const mbstate_t *ps)
{
    return !ps || ps->__state == 0;
}

/* Decode one complete UTF-8 sequence from at most n bytes. Returns the number
 * of bytes used, (size_t)-2 when the sequence is incomplete, or (size_t)-1
 * with errno=EILSEQ for an invalid or overlong sequence. */
static size_t decode_utf8_char(const char *s, size_t n, wchar_t *out)
{
    if (!n) {
        return (size_t)-2;
    }
    unsigned char first = (unsigned char)s[0];
    if (first < 0x80) {
        if (out) {
            *out = (wchar_t)first;
        }
        return 1;
    }
    int continuation;
    unsigned long value;
    if ((first & 0xe0) == 0xc0) {
        value = (unsigned long)(first & 0x1f);
        continuation = 1;
    } else if ((first & 0xf0) == 0xe0) {
        value = (unsigned long)(first & 0x0f);
        continuation = 2;
    } else if ((first & 0xf8) == 0xf0) {
        value = (unsigned long)(first & 0x07);
        continuation = 3;
    } else {
        errno = EILSEQ;
        return (size_t)-1;
    }
    if (n < (size_t)continuation + 1) {
        return (size_t)-2;
    }
    for (int i = 0; i < continuation; i++) {
        unsigned char next = (unsigned char)s[1 + i];
        if ((next & 0xc0) != 0x80) {
            errno = EILSEQ;
            return (size_t)-1;
        }
        value = (value << 6) | (unsigned long)(next & 0x3f);
    }
    if ((continuation == 1 && value < 0x80) || (continuation == 2 && value < 0x800) ||
        (continuation == 3 && value < 0x10000) || value > 0x10ffff || (value >= 0xd800 && value <= 0xdfff)) {
        errno = EILSEQ;
        return (size_t)-1;
    }
    if (out) {
        *out = (wchar_t)value;
    }
    return (size_t)continuation + 1;
}

size_t mbrtowc(wchar_t *pwc, const char *s, size_t n, mbstate_t *ps)
{
    if (!s) {
        if (ps) {
            ps->__state = 0;
        }
        return 0;
    }
    if (ps) {
        ps->__state = 0;
    }
    wchar_t value = 0;
    size_t used = decode_utf8_char(s, n, &value);
    if (used == (size_t)-1) {
        return used;
    }
    if (used == (size_t)-2) {
        return used;
    }
    if (value == 0) {
        if (pwc) {
            *pwc = 0;
        }
        return 0;
    }
    if (pwc) {
        *pwc = value;
    }
    return used;
}

/* Encode one wide character as UTF-8. TigerOS uses a Unicode-wide wchar_t,
 * so surrogate code points are invalid rather than something to combine. */
static size_t encode_utf8(wchar_t wc, char encoded[4])
{
    if (wc < 0) {
        errno = EILSEQ;
        return (size_t)-1;
    }
    if (wc <= 0x7f) {
        encoded[0] = (char)wc;
        return 1;
    }
    if (wc <= 0x7ff) {
        encoded[0] = (char)(0xc0 | ((unsigned long)wc >> 6));
        encoded[1] = (char)(0x80 | ((unsigned long)wc & 0x3f));
        return 2;
    }
    if (wc >= 0xd800 && wc <= 0xdfff) {
        errno = EILSEQ;
        return (size_t)-1;
    }
    if ((unsigned long)wc <= 0xffff) {
        encoded[0] = (char)(0xe0 | ((unsigned long)wc >> 12));
        encoded[1] = (char)(0x80 | (((unsigned long)wc >> 6) & 0x3f));
        encoded[2] = (char)(0x80 | ((unsigned long)wc & 0x3f));
        return 3;
    }
    if ((unsigned long)wc <= 0x10ffff) {
        encoded[0] = (char)(0xf0 | ((unsigned long)wc >> 18));
        encoded[1] = (char)(0x80 | (((unsigned long)wc >> 12) & 0x3f));
        encoded[2] = (char)(0x80 | (((unsigned long)wc >> 6) & 0x3f));
        encoded[3] = (char)(0x80 | ((unsigned long)wc & 0x3f));
        return 4;
    }
    errno = EILSEQ;
    return (size_t)-1;
}

size_t wcrtomb(char *s, wchar_t wc, mbstate_t *ps)
{
    (void)ps;
    char encoded[4];
    size_t width = encode_utf8(wc, encoded);
    if (width == (size_t)-1) {
        return width;
    }
    if (s) {
        memcpy(s, encoded, width);
    }
    return width;
}

size_t mbsrtowcs(wchar_t *dst, const char **src, size_t len, mbstate_t *ps)
{
    (void)ps;
    const char *s = *src;
    size_t n = 0;
    while (*s) {
        if (dst && n == len) {
            break;
        }
        wchar_t value = 0;
        size_t used = decode_utf8_char(s, strlen(s), &value);
        if (used == (size_t)-1 || used == (size_t)-2) {
            if (used == (size_t)-2) {
                errno = EILSEQ;
            }
            return (size_t)-1;
        }
        if (dst) {
            dst[n] = value;
        }
        s += used;
        n++;
    }
    if (dst && n < len) {
        dst[n] = 0;
        *src = NULL;
    } else {
        *src = s;
    }
    return n;
}

static wint_t decode_utf8(FILE *stream)
{
    int first = getc(stream);
    if (first == EOF) {
        return WEOF;
    }
    if (first < 0x80) {
        return (wint_t)first;
    }
    unsigned long value;
    int continuation;
    if ((first & 0xe0) == 0xc0) {
        value = (unsigned long)(first & 0x1f);
        continuation = 1;
    } else if ((first & 0xf0) == 0xe0) {
        value = (unsigned long)(first & 0x0f);
        continuation = 2;
    } else if ((first & 0xf8) == 0xf0) {
        value = (unsigned long)(first & 0x07);
        continuation = 3;
    } else {
        ungetc(first, stream);
        errno = EILSEQ;
        return WEOF;
    }
    for (int i = 0; i < continuation; i++) {
        int next = getc(stream);
        if (next == EOF) {
            errno = EILSEQ;
            return WEOF;
        }
        if ((next & 0xc0) != 0x80) {
            ungetc(next, stream);
            errno = EILSEQ;
            return WEOF;
        }
        value = (value << 6) | (unsigned long)(next & 0x3f);
    }
    if ((continuation == 1 && value < 0x80) || (continuation == 2 && value < 0x800) ||
        (continuation == 3 && value < 0x10000) || value > 0x10ffff || (value >= 0xd800 && value <= 0xdfff)) {
        errno = EILSEQ;
        return WEOF;
    }
    return (wint_t)value;
}

wint_t fgetwc(FILE *stream)
{
    return decode_utf8(stream);
}

wint_t getwc(FILE *stream)
{
    return fgetwc(stream);
}

wint_t ungetwc(wint_t character, FILE *stream)
{
    if (character == WEOF) {
        return WEOF;
    }
    return ungetc((int)character, stream) == EOF ? WEOF : character;
}

wint_t fputwc(wchar_t character, FILE *stream)
{
    char encoded[4];
    size_t width = wcrtomb(encoded, character, NULL);
    if (width == (size_t)-1 || fwrite(encoded, 1, width, stream) != width) {
        return WEOF;
    }
    return (wint_t)character;
}

wint_t putwc(wchar_t character, FILE *stream)
{
    return fputwc(character, stream);
}

wint_t fputws(const wchar_t *s, FILE *stream)
{
    if (!s) {
        return WEOF;
    }
    while (*s) {
        if (fputwc(*s++, stream) == WEOF) {
            return WEOF;
        }
    }
    return 0;
}

int fwide(FILE *stream, int mode)
{
    (void)stream;
    (void)mode;
    return 0;
}

int mbtowc(wchar_t *character, const char *s, size_t n)
{
    if (!s) {
        return 0;
    }
    if (n == 0) {
        return -1;
    }
    if ((unsigned char)*s >= 0x80) {
        errno = EILSEQ;
        return -1;
    }
    if (character) {
        *character = (wchar_t)(unsigned char)*s;
    }
    return *s ? 1 : 0;
}

int mbrlen(const char *s, size_t n, mbstate_t *ps)
{
    return (int)mbrtowc(NULL, s, n, ps);
}

size_t mbsnrtowcs(wchar_t *dst, const char **src, size_t nms, size_t len, mbstate_t *ps)
{
    (void)ps;
    const char *s = *src;
    size_t n = 0;
    while (nms != 0 && *s != 0 && (!dst || n < len)) {
        wchar_t value = 0;
        size_t used = decode_utf8_char(s, nms, &value);
        if (used == (size_t)-1) {
            return used;
        }
        if (used == (size_t)-2) {
            break;
        }
        if (dst) {
            dst[n] = value;
        }
        s += used;
        nms -= used;
        n++;
    }
    if (dst) {
        if (*s == 0) {
            if (n < len) {
                dst[n] = 0;
            }
            *src = NULL;
        } else {
            *src = s;
        }
    }
    return n;
}

static size_t wide_to_ascii(const wchar_t *s, char *buf, size_t cap);

int swprintf(wchar_t *s, size_t n, const wchar_t *format, ...)
{
    char fmt[128];
    char out[512];
    va_list ap;
    wide_to_ascii(format, fmt, sizeof(fmt));
    va_start(ap, format);
    int len = vsnprintf(out, sizeof(out), fmt, ap);
    va_end(ap);
    if (len < 0) {
        return -1;
    }
    size_t produced = (size_t)len < sizeof(out) ? (size_t)len : sizeof(out) - 1;
    size_t i = 0;
    for (; i < produced && i + 1 < n; i++) {
        s[i] = (unsigned char)out[i];
    }
    if (n) {
        s[i] = 0;
    }
    return (int)i;
}

/* The numeric conversions below accept ASCII digits only (the C locale). */
static size_t wide_to_ascii(const wchar_t *s, char *buf, size_t cap)
{
    size_t n = 0;
    while (s[n] && n + 1 < cap) {
        buf[n] = s[n] < 0x80 ? (char)s[n] : '?';
        n++;
    }
    buf[n] = 0;
    return n;
}

long wcstol(const wchar_t *s, wchar_t **end, int base)
{
    char buf[128];
    char *e;
    wide_to_ascii(s, buf, sizeof(buf));
    long v = strtol(buf, &e, base);
    if (end) {
        *end = (wchar_t *)s + (e - buf);
    }
    return v;
}

unsigned long wcstoul(const wchar_t *s, wchar_t **end, int base)
{
    char buf[128];
    char *e;
    wide_to_ascii(s, buf, sizeof(buf));
    unsigned long v = strtoul(buf, &e, base);
    if (end) {
        *end = (wchar_t *)s + (e - buf);
    }
    return v;
}

long long wcstoll(const wchar_t *s, wchar_t **end, int base)
{
    char buf[128];
    char *e;
    wide_to_ascii(s, buf, sizeof(buf));
    long long v = strtoll(buf, &e, base);
    if (end) {
        *end = (wchar_t *)s + (e - buf);
    }
    return v;
}

unsigned long long wcstoull(const wchar_t *s, wchar_t **end, int base)
{
    char buf[128];
    char *e;
    wide_to_ascii(s, buf, sizeof(buf));
    unsigned long long v = strtoull(buf, &e, base);
    if (end) {
        *end = (wchar_t *)s + (e - buf);
    }
    return v;
}

double wcstod(const wchar_t *s, wchar_t **end)
{
    char buf[128];
    char *e;
    wide_to_ascii(s, buf, sizeof(buf));
    double v = strtod(buf, &e);
    if (end) {
        *end = (wchar_t *)s + (e - buf);
    }
    return v;
}

float wcstof(const wchar_t *s, wchar_t **end)
{
    char buf[128];
    char *e;
    wide_to_ascii(s, buf, sizeof(buf));
    float v = strtof(buf, &e);
    if (end) {
        *end = (wchar_t *)s + (e - buf);
    }
    return v;
}

long double wcstold(const wchar_t *s, wchar_t **end)
{
    char buf[128];
    char *e;
    wide_to_ascii(s, buf, sizeof(buf));
    long double v = strtold(buf, &e);
    if (end) {
        *end = (wchar_t *)s + (e - buf);
    }
    return v;
}

size_t wcsrtombs(char *dst, const wchar_t **src, size_t len, mbstate_t *ps)
{
    (void)ps;
    const wchar_t *s = *src;
    size_t n = 0;
    while (*s) {
        char encoded[4];
        size_t width = encode_utf8(*s, encoded);
        if (width == (size_t)-1) {
            return width;
        }
        if (dst && n + width > len) {
            break;
        }
        if (dst) {
            memcpy(dst + n, encoded, width);
        }
        s++;
        n += width;
    }
    if (dst && *s == 0) {
        if (n < len) {
            dst[n] = 0;
            *src = NULL;
        }
    } else if (dst) {
        *src = s;
    }
    /* With dst == NULL this is the sizing call: leave *src untouched so the
     * caller can pass the same wide string to the writing call. */
    return n;
}

size_t wcsnrtombs(char *dst, const wchar_t **src, size_t nwc, size_t len, mbstate_t *ps)
{
    (void)ps;
    const wchar_t *s = *src;
    size_t n = 0;
    while (nwc != 0 && *s != 0) {
        char encoded[4];
        size_t width = encode_utf8(*s, encoded);
        if (width == (size_t)-1) {
            return width;
        }
        if (dst && n + width > len) {
            break;
        }
        if (dst) {
            memcpy(dst + n, encoded, width);
        }
        s++;
        nwc--;
        n += width;
    }
    if (dst) {
        if (*s == 0) {
            if (n < len) {
                dst[n] = 0;
            }
            *src = NULL;
        } else {
            *src = s;
        }
    }
    return n;
}

wchar_t *wmemcpy(wchar_t *dst, const wchar_t *src, size_t n)
{
    for (size_t i = 0; i < n; i++) {
        dst[i] = src[i];
    }
    return dst;
}

wchar_t *wmemmove(wchar_t *dst, const wchar_t *src, size_t n)
{
    if (dst < src) {
        for (size_t i = 0; i < n; i++) {
            dst[i] = src[i];
        }
    } else if (dst > src) {
        for (size_t i = n; i > 0; i--) {
            dst[i - 1] = src[i - 1];
        }
    }
    return dst;
}

wchar_t *wmemset(wchar_t *dst, wchar_t c, size_t n)
{
    for (size_t i = 0; i < n; i++) {
        dst[i] = c;
    }
    return dst;
}

int wmemcmp(const wchar_t *a, const wchar_t *b, size_t n)
{
    for (size_t i = 0; i < n; i++) {
        if (a[i] != b[i]) {
            return a[i] < b[i] ? -1 : 1;
        }
    }
    return 0;
}

wchar_t *wmemchr(const wchar_t *s, wchar_t c, size_t n)
{
    for (size_t i = 0; i < n; i++) {
        if (s[i] == c) {
            return (wchar_t *)(s + i);
        }
    }
    return NULL;
}
