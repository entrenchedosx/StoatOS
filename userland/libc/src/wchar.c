#include <errno.h>
#include <limits.h>
#include <stdarg.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/types.h>
#include <wchar.h>

#include "wcwidth_table.h"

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

/* Display width for the C locale, derived from Unicode 15.1.0 data by
 * scripts/gen_wcwidth.py. Ambiguous-width characters are one column (the
 * generator includes only East_Asian_Width W and F in the wide table). */
static int interval_contains(const struct __wcwidth_interval *table, size_t count, unsigned int value)
{
    size_t low = 0;
    size_t high = count;
    while (low < high) {
        size_t middle = low + (high - low) / 2;
        if (value < table[middle].first) {
            high = middle;
        } else if (value > table[middle].last) {
            low = middle + 1;
        } else {
            return 1;
        }
    }
    return 0;
}

int wcwidth(wchar_t c)
{
    unsigned int value = (unsigned int)c;
    if (value > 0x10ffff || (value >= 0xd800 && value <= 0xdfff)) {
        return -1;
    }
    if (value == 0) {
        return 0;
    }
    if (value < 0x20 || (value >= 0x7f && value < 0xa0)) {
        return -1;
    }
    if (interval_contains(__wcwidth_zero, sizeof __wcwidth_zero / sizeof __wcwidth_zero[0], value)) {
        return 0;
    }
    if (interval_contains(__wcwidth_wide, sizeof __wcwidth_wide / sizeof __wcwidth_wide[0], value)) {
        return 2;
    }
    return 1;
}

int wcswidth(const wchar_t *s, size_t n)
{
    if (!s) {
        return 0;
    }
    int total = 0;
    for (size_t i = 0; i < n && s[i]; i++) {
        int width = wcwidth(s[i]);
        if (width < 0 || total > INT_MAX - width) {
            return -1;
        }
        total += width;
    }
    return total;
}

wint_t btowc(int c)
{
    /* In UTF-8 only the ASCII range is a complete single-byte character.
     * A lone continuation or lead byte is an incomplete sequence, not
     * U+0080..U+00FF. */
    return c == EOF || c < 0 || c > 0x7f ? WEOF : (wint_t)c;
}

int wctob(wint_t c)
{
    return c == WEOF || c > 0x7f ? EOF : (int)c;
}

int mbsinit(const mbstate_t *ps)
{
    return !ps || ps->__state == 0;
}

/* UTF-8 decoding with the partial-sequence state required by mbrtowc and the
 * restartable conversion functions. TigerOS supports exactly one encoding:
 * Unicode UTF-8 with a Unicode-wide wchar_t. `__state` packs the pending
 * continuation count (two bits), the total sequence length minus one (two
 * bits) and the partially accumulated scalar (the remaining bits). Zero is the
 * initial state, so callers may still zero-initialise an mbstate_t. */
#define MB_PENDING_MASK 3u
#define MB_TOTAL_MASK 3u
#define MB_ENCODE(value, total, pending) ((int)(((value) << 6) | (((total) - 1u) << 2) | (pending)))

static __thread mbstate_t internal_mbstate;

static mbstate_t *mb_state(mbstate_t *ps)
{
    return ps ? ps : &internal_mbstate;
}

static size_t mb_decode(mbstate_t *state, const char *s, size_t n, wchar_t *out)
{
    unsigned int packed = (unsigned int)state->__state;
    unsigned int pending = packed & MB_PENDING_MASK;
    unsigned int total = ((packed >> 2) & MB_TOTAL_MASK) + 1u;
    unsigned long value = (unsigned long)packed >> 6;
    size_t used = 0;

    if (pending == 0) {
        if (n == 0) {
            return (size_t)-2;
        }
        unsigned char first = (unsigned char)s[0];
        if (first < 0x80) {
            state->__state = 0;
            if (out) {
                *out = (wchar_t)first;
            }
            /* The null wide character is reported as zero bytes consumed,
             * not as an ordinary one-byte character. */
            return first == 0 ? 0 : 1;
        }
        unsigned int extra;
        if ((first & 0xe0) == 0xc0) {
            extra = 1;
            value = first & 0x1f;
            if (value < 2) { /* C0 and C1 only encode overlong values */
                goto invalid;
            }
        } else if ((first & 0xf0) == 0xe0) {
            extra = 2;
            value = first & 0x0f;
        } else if ((first & 0xf8) == 0xf0) {
            extra = 3;
            value = first & 0x07;
            if (value > 4) { /* F5..F7 start above U+10FFFF */
                goto invalid;
            }
        } else {
            goto invalid;
        }
        total = extra + 1;
        pending = extra;
        used = 1;
    }

    while (pending != 0) {
        if (used == n) {
            state->__state = MB_ENCODE(value, total, pending);
            return (size_t)-2;
        }
        unsigned char next = (unsigned char)s[used];
        if ((next & 0xc0) != 0x80) {
            goto invalid;
        }
        value = (value << 6) | (unsigned long)(next & 0x3f);
        used++;
        pending--;
    }

    state->__state = 0;
    if ((total == 2 && value < 0x80) || (total == 3 && value < 0x800) || (total == 4 && value < 0x10000) ||
        value > 0x10ffff || (value >= 0xd800 && value <= 0xdfff)) {
        goto invalid;
    }
    if (out) {
        *out = (wchar_t)value;
    }
    return value == 0 ? 0 : used;

invalid:
    state->__state = 0;
    errno = EILSEQ;
    return (size_t)-1;
}

size_t mbrtowc(wchar_t *pwc, const char *s, size_t n, mbstate_t *ps)
{
    mbstate_t *state = mb_state(ps);
    if (!s) {
        state->__state = 0;
        return 0;
    }
    return mb_decode(state, s, n, pwc);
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
    mb_state(ps)->__state = 0;
    if (!s) {
        /* The standard defines a null destination as a request to convert
         * L'\0' into the initial shift state, not as a request to encode wc. */
        return 1;
    }
    char encoded[4];
    size_t width = encode_utf8(wc, encoded);
    if (width == (size_t)-1) {
        return width;
    }
    memcpy(s, encoded, width);
    return width;
}

size_t mbsrtowcs(wchar_t *dst, const char **src, size_t len, mbstate_t *ps)
{
    if (!src || !*src) {
        errno = EINVAL;
        return (size_t)-1;
    }
    mbstate_t *state = mb_state(ps);
    const char *s = *src;
    size_t remaining = strlen(s);
    size_t count = 0;

    for (;;) {
        if (*s == 0) {
            if (state->__state != 0) {
                state->__state = 0;
                errno = EILSEQ;
                if (dst) {
                    *src = s;
                }
                return (size_t)-1;
            }
            if (dst) {
                if (count < len) {
                    dst[count] = 0;
                    *src = NULL;
                } else {
                    *src = s;
                }
            }
            return count;
        }
        if (dst && count == len) {
            *src = s;
            return count;
        }
        wchar_t value = 0;
        size_t used = mbrtowc(&value, s, remaining, state);
        if (used == (size_t)-1) {
            if (dst) {
                *src = s;
            }
            return used;
        }
        if (used == (size_t)-2) {
            state->__state = 0;
            errno = EILSEQ;
            if (dst) {
                *src = s;
            }
            return (size_t)-1;
        }
        if (dst) {
            dst[count] = value;
        }
        count++;
        s += used;
        remaining -= used;
    }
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
    if (!stream) {
        return WEOF;
    }
    /* Hold the stream across the whole multibyte sequence so two threads
     * cannot interleave bytes from different characters. The lock is
     * recursive: the byte reads below take it again. */
    flockfile(stream);
    wint_t result = fwide(stream, 1) > 0 ? decode_utf8(stream) : WEOF;
    funlockfile(stream);
    return result;
}

wint_t getwc(FILE *stream)
{
    return fgetwc(stream);
}

wint_t fputwc(wchar_t character, FILE *stream)
{
    if (!stream) {
        return WEOF;
    }
    flockfile(stream);
    wint_t result = WEOF;
    if (fwide(stream, 1) > 0) {
        char encoded[4];
        size_t width = wcrtomb(encoded, character, NULL);
        if (width != (size_t)-1 && fwrite(encoded, 1, width, stream) == width) {
            result = (wint_t)character;
        }
    }
    funlockfile(stream);
    return result;
}

wint_t putwc(wchar_t character, FILE *stream)
{
    return fputwc(character, stream);
}

wint_t fputws(const wchar_t *s, FILE *stream)
{
    if (!s || !stream) {
        return WEOF;
    }
    flockfile(stream);
    if (fwide(stream, 1) < 0) {
        funlockfile(stream);
        return WEOF;
    }
    while (*s) {
        if (fputwc(*s++, stream) == WEOF) {
            funlockfile(stream);
            return WEOF;
        }
    }
    funlockfile(stream);
    return 0;
}

int mbtowc(wchar_t *character, const char *s, size_t n)
{
    static __thread mbstate_t state;
    if (!s) {
        state.__state = 0;
        return 0;
    }
    if (n == 0) {
        return -1;
    }
    state.__state = 0;
    wchar_t value = 0;
    size_t used = mb_decode(&state, s, n, &value);
    if (used == (size_t)-1 || used == (size_t)-2) {
        if (used == (size_t)-2) {
            errno = EILSEQ;
        }
        return -1;
    }
    if (character) {
        *character = value;
    }
    return (int)used;
}

int mbrlen(const char *s, size_t n, mbstate_t *ps)
{
    return (int)mbrtowc(NULL, s, n, ps);
}

size_t mbsnrtowcs(wchar_t *dst, const char **src, size_t nms, size_t len, mbstate_t *ps)
{
    if (!src || !*src) {
        errno = EINVAL;
        return (size_t)-1;
    }
    mbstate_t *state = mb_state(ps);
    const char *s = *src;
    size_t count = 0;

    for (;;) {
        if (nms == 0) {
            if (dst) {
                *src = s;
            }
            return count;
        }
        if (*s == 0) {
            if (state->__state != 0) {
                state->__state = 0;
                errno = EILSEQ;
                if (dst) {
                    *src = s;
                }
                return (size_t)-1;
            }
            if (dst) {
                if (count < len) {
                    dst[count] = 0;
                    *src = NULL;
                } else {
                    *src = s;
                }
            }
            return count;
        }
        if (dst && count == len) {
            *src = s;
            return count;
        }
        /* Convert on a copy of the state. A character that does not fit in
         * nms must not leave its partial bytes in the real state: *src still
         * points at them, so committing them would consume the same bytes
         * twice on the next call. Only a complete character is committed. */
        mbstate_t scratch = *state;
        wchar_t value = 0;
        size_t used = mbrtowc(&value, s, nms, &scratch);
        if (used == (size_t)-1) {
            state->__state = 0;
            if (dst) {
                *src = s;
            }
            return used;
        }
        if (used == (size_t)-2) {
            if (dst) {
                *src = s;
            }
            return count;
        }
        *state = scratch;
        if (dst) {
            dst[count] = value;
        }
        count++;
        s += used;
        nms -= used;
    }
}

/* Wide formatting. Numeric conversions are delegated to the narrow
 * formatter with an explicit `ll`/`L` length so the argument type is fixed by
 * this parser rather than by the caller's format string. %ls, %lc, %s and %c
 * are handled here because they convert between character widths. The return
 * value is the number of wide characters the complete output needs, matching
 * snprintf's truncation contract. %a/%A are not implemented and fail with
 * EINVAL instead of printing an incorrect value. */
#define SW_MINUS 1
#define SW_PLUS 2
#define SW_SPACE 4
#define SW_ALT 8
#define SW_ZERO 16

struct wide_buffer {
    wchar_t *data;
    size_t capacity;
    size_t length;
};

static void wide_put(struct wide_buffer *out, wchar_t character)
{
    if (out->capacity != 0 && out->length + 1 < out->capacity) {
        out->data[out->length] = character;
    }
    out->length++;
}

static void wide_write(struct wide_buffer *out, const wchar_t *text, size_t count)
{
    for (size_t i = 0; i < count; i++) {
        wide_put(out, text[i]);
    }
}

static void wide_write_narrow(struct wide_buffer *out, const char *text, size_t count)
{
    for (size_t i = 0; i < count; i++) {
        wide_put(out, (wchar_t)(unsigned char)text[i]);
    }
}

static void wide_pad(struct wide_buffer *out, size_t padding)
{
    /* Only the part that fits in the destination is written. Counting the rest
     * directly keeps a hostile "%*s" width from turning into a multi-billion
     * iteration loop just to compute the required length. */
    if (out->capacity != 0 && out->length + 1 < out->capacity) {
        size_t room = out->capacity - 1 - out->length;
        size_t count = padding < room ? padding : room;
        for (size_t i = 0; i < count; i++) {
            out->data[out->length + i] = L' ';
        }
    }
    out->length += padding;
}

static void wide_append_number(char *buffer, size_t *at, int value)
{
    char digits[16];
    int count = 0;
    unsigned int remaining = (unsigned int)value;
    do {
        digits[count++] = (char)('0' + remaining % 10);
        remaining /= 10;
    } while (remaining != 0);
    while (count != 0) {
        buffer[(*at)++] = digits[--count];
    }
}

static int wide_build_spec(char *buffer, size_t capacity, int flags, int width, int precision, const char *length, char conversion)
{
    if (capacity < 32) {
        return -1;
    }
    size_t at = 0;
    buffer[at++] = '%';
    if (flags & SW_MINUS) {
        buffer[at++] = '-';
    }
    if (flags & SW_PLUS) {
        buffer[at++] = '+';
    }
    if (flags & SW_SPACE) {
        buffer[at++] = ' ';
    }
    if (flags & SW_ALT) {
        buffer[at++] = '#';
    }
    if (flags & SW_ZERO) {
        buffer[at++] = '0';
    }
    if (width > 0) {
        wide_append_number(buffer, &at, width);
    }
    if (precision >= 0) {
        buffer[at++] = '.';
        wide_append_number(buffer, &at, precision);
    }
    while (*length) {
        buffer[at++] = *length++;
    }
    buffer[at++] = conversion;
    buffer[at] = 0;
    return (int)at;
}

static int wide_emit_integer(struct wide_buffer *out, const char *spec, long long value, unsigned long long unsigned_value, int is_signed)
{
    char stack[256];
    int needed = is_signed ? snprintf(stack, sizeof stack, spec, value) : snprintf(stack, sizeof stack, spec, unsigned_value);
    if (needed < 0) {
        return -1;
    }
    if ((size_t)needed < sizeof stack) {
        wide_write_narrow(out, stack, (size_t)needed);
        return 0;
    }
    char *heap = malloc((size_t)needed + 1);
    if (!heap) {
        errno = ENOMEM;
        return -1;
    }
    int written = is_signed ? snprintf(heap, (size_t)needed + 1, spec, value)
                            : snprintf(heap, (size_t)needed + 1, spec, unsigned_value);
    if (written != needed) {
        free(heap);
        errno = EINVAL;
        return -1;
    }
    wide_write_narrow(out, heap, (size_t)needed);
    free(heap);
    return 0;
}

static int wide_emit_pointer(struct wide_buffer *out, const char *spec, void *pointer)
{
    char stack[256];
    int needed = snprintf(stack, sizeof stack, spec, pointer);
    if (needed < 0) {
        return -1;
    }
    if ((size_t)needed < sizeof stack) {
        wide_write_narrow(out, stack, (size_t)needed);
        return 0;
    }
    char *heap = malloc((size_t)needed + 1);
    if (!heap) {
        errno = ENOMEM;
        return -1;
    }
    int written = snprintf(heap, (size_t)needed + 1, spec, pointer);
    if (written != needed) {
        free(heap);
        errno = EINVAL;
        return -1;
    }
    wide_write_narrow(out, heap, (size_t)needed);
    free(heap);
    return 0;
}

static int wide_emit_float(struct wide_buffer *out, const char *spec, long double value, int is_long_double)
{
    char stack[256];
    int needed = is_long_double ? snprintf(stack, sizeof stack, spec, value) : snprintf(stack, sizeof stack, spec, (double)value);
    if (needed < 0) {
        return -1;
    }
    if ((size_t)needed < sizeof stack) {
        wide_write_narrow(out, stack, (size_t)needed);
        return 0;
    }
    char *heap = malloc((size_t)needed + 1);
    if (!heap) {
        errno = ENOMEM;
        return -1;
    }
    int written = is_long_double ? snprintf(heap, (size_t)needed + 1, spec, value)
                                 : snprintf(heap, (size_t)needed + 1, spec, (double)value);
    if (written != needed) {
        free(heap);
        errno = EINVAL;
        return -1;
    }
    wide_write_narrow(out, heap, (size_t)needed);
    free(heap);
    return 0;
}

static void wide_emit_text(struct wide_buffer *out, const wchar_t *text, size_t count, int width, int left)
{
    size_t padding = width > 0 && (size_t)width > count ? (size_t)width - count : 0;
    if (!left) {
        wide_pad(out, padding);
    }
    wide_write(out, text, count);
    if (left) {
        wide_pad(out, padding);
    }
}

static int wide_vformat(wchar_t *s, size_t n, const wchar_t *format, va_list ap)
{
    if (!format || (n != 0 && !s)) {
        errno = EINVAL;
        return -1;
    }
    struct wide_buffer out = {s, n, 0};
    const wchar_t *p = format;

    while (*p) {
        if (*p != L'%') {
            wide_put(&out, *p++);
            continue;
        }
        p++;
        if (*p == L'%') {
            wide_put(&out, L'%');
            p++;
            continue;
        }

        int flags = 0;
        for (;;) {
            if (*p == L'-') {
                flags |= SW_MINUS;
            } else if (*p == L'+') {
                flags |= SW_PLUS;
            } else if (*p == L' ') {
                flags |= SW_SPACE;
            } else if (*p == L'#') {
                flags |= SW_ALT;
            } else if (*p == L'0') {
                flags |= SW_ZERO;
            } else {
                break;
            }
            p++;
        }

        int width = 0;
        if (*p == L'*') {
            width = va_arg(ap, int);
            p++;
            if (width < 0) {
                if (width == INT_MIN) {
                    errno = EOVERFLOW;
                    return -1;
                }
                flags |= SW_MINUS;
                width = -width;
            }
        } else {
            while (*p >= L'0' && *p <= L'9') {
                int digit = (int)(*p - L'0');
                if (width > (INT_MAX - digit) / 10) {
                    errno = EOVERFLOW;
                    return -1;
                }
                width = width * 10 + digit;
                p++;
            }
        }

        int precision = -1;
        if (*p == L'.') {
            p++;
            precision = 0;
            if (*p == L'*') {
                precision = va_arg(ap, int);
                p++;
                if (precision < 0) {
                    precision = -1;
                }
            } else {
                while (*p >= L'0' && *p <= L'9') {
                    int digit = (int)(*p - L'0');
                    if (precision > (INT_MAX - digit) / 10) {
                        errno = EOVERFLOW;
                        return -1;
                    }
                    precision = precision * 10 + digit;
                    p++;
                }
            }
        }

        int length = 0;
        if (*p == L'h') {
            p++;
            if (*p == L'h') {
                p++;
                length = -2;
            } else {
                length = -1;
            }
        } else if (*p == L'l') {
            p++;
            if (*p == L'l') {
                p++;
                length = 2;
            } else {
                length = 1;
            }
        } else if (*p == L'z') {
            p++;
            length = 3;
        } else if (*p == L'j') {
            p++;
            length = 5;
        } else if (*p == L't') {
            p++;
            length = 6;
        } else if (*p == L'L') {
            p++;
            length = 4;
        }

        wchar_t conversion = *p;
        if (conversion == 0) {
            errno = EINVAL;
            return -1;
        }
        p++;
        char spec[64];

        switch (conversion) {
        case L'd':
        case L'i': {
            long long value;
            switch (length) {
            case -2:
                value = (signed char)va_arg(ap, int);
                break;
            case -1:
                value = (short)va_arg(ap, int);
                break;
            case 0:
                value = va_arg(ap, int);
                break;
            case 1:
                value = va_arg(ap, long);
                break;
            case 2:
                value = va_arg(ap, long long);
                break;
            case 3:
                value = va_arg(ap, ssize_t);
                break;
            case 5:
                value = va_arg(ap, intmax_t);
                break;
            case 6:
                value = va_arg(ap, ptrdiff_t);
                break;
            default:
                errno = EINVAL;
                return -1;
            }
            if (wide_build_spec(spec, sizeof spec, flags, width, precision, "ll", 'd') < 0 ||
                wide_emit_integer(&out, spec, value, 0, 1) < 0) {
                return -1;
            }
            break;
        }
        case L'u':
        case L'o':
        case L'x':
        case L'X': {
            unsigned long long value;
            switch (length) {
            case -2:
                value = (unsigned char)va_arg(ap, unsigned int);
                break;
            case -1:
                value = (unsigned short)va_arg(ap, unsigned int);
                break;
            case 0:
                value = va_arg(ap, unsigned int);
                break;
            case 1:
                value = va_arg(ap, unsigned long);
                break;
            case 2:
                value = va_arg(ap, unsigned long long);
                break;
            case 3:
                value = va_arg(ap, size_t);
                break;
            case 5:
                value = va_arg(ap, uintmax_t);
                break;
            case 6:
                value = va_arg(ap, size_t);
                break;
            default:
                errno = EINVAL;
                return -1;
            }
            if (wide_build_spec(spec, sizeof spec, flags, width, precision, "ll", (char)conversion) < 0 ||
                wide_emit_integer(&out, spec, 0, value, 0) < 0) {
                return -1;
            }
            break;
        }
        case L'p': {
            void *pointer = va_arg(ap, void *);
            if (wide_build_spec(spec, sizeof spec, flags, width, precision, "", 'p') < 0 ||
                wide_emit_pointer(&out, spec, pointer) < 0) {
                return -1;
            }
            break;
        }
        case L'c': {
            wchar_t character;
            if (length == 1) {
                character = (wchar_t)va_arg(ap, wint_t);
            } else if (length == 0) {
                int value = va_arg(ap, int);
                if ((unsigned int)value > 0x7f) {
                    errno = EILSEQ;
                    return -1;
                }
                character = (wchar_t)(unsigned char)value;
            } else {
                errno = EINVAL;
                return -1;
            }
            char encoded[4];
            if (wcrtomb(encoded, character, NULL) == (size_t)-1) {
                return -1;
            }
            wide_emit_text(&out, &character, 1, width, flags & SW_MINUS);
            break;
        }
        case L's': {
            if (length == 1) {
                const wchar_t *wide_text = va_arg(ap, const wchar_t *);
                if (!wide_text) {
                    wide_text = L"(null)";
                }
                size_t count = precision >= 0 ? wcsnlen(wide_text, (size_t)precision) : wcslen(wide_text);
                for (size_t i = 0; i < count; i++) {
                    char encoded[4];
                    if (wcrtomb(encoded, wide_text[i], NULL) == (size_t)-1) {
                        return -1;
                    }
                }
                wide_emit_text(&out, wide_text, count, width, flags & SW_MINUS);
                break;
            }
            if (length != 0) {
                errno = EINVAL;
                return -1;
            }
            const char *text = va_arg(ap, const char *);
            if (!text) {
                text = "(null)";
            }
            /* A precision makes the array need not be null-terminated. Using
             * strlen here would read past the caller's precision limit. */
            size_t limit = precision >= 0 ? strnlen(text, (size_t)precision) : strlen(text);
            if (limit > SIZE_MAX / sizeof(wchar_t) - 1) {
                errno = EOVERFLOW;
                return -1;
            }
            wchar_t *converted = malloc((limit + 1) * sizeof(wchar_t));
            if (!converted) {
                errno = ENOMEM;
                return -1;
            }
            mbstate_t state = {0};
            size_t offset = 0;
            size_t count = 0;
            while (offset < limit) {
                wchar_t character = 0;
                size_t used = mbrtowc(&character, text + offset, limit - offset, &state);
                if (used == (size_t)-1) {
                    free(converted);
                    errno = EILSEQ;
                    return -1;
                }
                if (used == (size_t)-2) {
                    if (precision < 0) {
                        free(converted);
                        errno = EILSEQ;
                        return -1;
                    }
                    break; /* the precision ended in the middle of a character */
                }
                converted[count++] = character;
                offset += used;
            }
            wide_emit_text(&out, converted, count, width, flags & SW_MINUS);
            free(converted);
            break;
        }
        case L'S':
            /* Legacy %S is not part of the wide printf contract. */
            errno = EINVAL;
            return -1;
        case L'n': {
            switch (length) {
            case -2:
                *va_arg(ap, signed char *) = (signed char)out.length;
                break;
            case -1:
                *va_arg(ap, short *) = (short)out.length;
                break;
            case 1:
                *va_arg(ap, long *) = (long)out.length;
                break;
            case 2:
                *va_arg(ap, long long *) = (long long)out.length;
                break;
            case 3:
                *va_arg(ap, ssize_t *) = (ssize_t)out.length;
                break;
            case 6:
                *va_arg(ap, ptrdiff_t *) = (ptrdiff_t)out.length;
                break;
            case 5:
                *va_arg(ap, intmax_t *) = (intmax_t)out.length;
                break;
            case 0:
                *va_arg(ap, int *) = (int)out.length;
                break;
            default:
                errno = EINVAL;
                return -1;
            }
            break;
        }
        case L'f':
        case L'F':
        case L'e':
        case L'E':
        case L'g':
        case L'G': {
            if (length == 4) {
                long double value = va_arg(ap, long double);
                if (wide_build_spec(spec, sizeof spec, flags, width, precision, "L", (char)conversion) < 0 ||
                    wide_emit_float(&out, spec, value, 1) < 0) {
                    return -1;
                }
            } else if (length == 0) {
                double value = va_arg(ap, double);
                if (wide_build_spec(spec, sizeof spec, flags, width, precision, "", (char)conversion) < 0 ||
                    wide_emit_float(&out, spec, (long double)value, 0) < 0) {
                    return -1;
                }
            } else {
                errno = EINVAL;
                return -1;
            }
            break;
        }
        default:
            errno = EINVAL;
            return -1;
        }
    }

    if (out.length > (size_t)INT_MAX) {
        errno = EOVERFLOW;
        return -1;
    }
    if (n == 0) {
        /* C requires a negative result when the output does not fit; n == 0
         * can never fit even an empty string. */
        errno = E2BIG;
        return -2;
    }
    s[out.length < n ? out.length : n - 1] = 0;
    if (out.length >= n) {
        errno = E2BIG;
        return -2;
    }
    return (int)out.length;
}

int vswprintf(wchar_t *s, size_t n, const wchar_t *format, va_list ap)
{
    int result = wide_vformat(s, n, format, ap);
    /* -2 is truncation: the buffer is still null-terminated and must keep its
     * truncated contents, unlike a format or encoding error. */
    if (result == -2) {
        errno = E2BIG;
        return -1;
    }
    if (result < 0 && s && n != 0) {
        s[0] = 0;
    }
    return result;
}

int swprintf(wchar_t *s, size_t n, const wchar_t *format, ...)
{
    va_list ap;
    va_start(ap, format);
    int result = vswprintf(s, n, format, ap);
    va_end(ap);
    return result;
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
    if (!src || !*src) {
        errno = EINVAL;
        return (size_t)-1;
    }
    const wchar_t *s = *src;
    size_t n = 0;
    while (*s) {
        char encoded[4];
        size_t width = encode_utf8(*s, encoded);
        if (width == (size_t)-1) {
            if (dst) {
                *src = s;
            }
            return width;
        }
        if (dst && width > len - n) {
            break;
        }
        if (dst) {
            memcpy(dst + n, encoded, width);
        }
        s++;
        n += width;
    }
    if (dst) {
        if (*s == 0) {
            if (n < len) {
                dst[n] = 0;
                *src = NULL;
            } else {
                *src = s;
            }
        } else {
            *src = s;
        }
    }
    /* With dst == NULL this is the sizing call: leave *src untouched so the
     * caller can pass the same wide string to the writing call. */
    return n;
}

size_t wcsnrtombs(char *dst, const wchar_t **src, size_t nwc, size_t len, mbstate_t *ps)
{
    (void)ps;
    if (!src || !*src) {
        errno = EINVAL;
        return (size_t)-1;
    }
    const wchar_t *s = *src;
    size_t n = 0;
    size_t remaining = nwc;
    while (remaining != 0 && *s != 0) {
        char encoded[4];
        size_t width = encode_utf8(*s, encoded);
        if (width == (size_t)-1) {
            if (dst) {
                *src = s;
            }
            return width;
        }
        if (dst && width > len - n) {
            break;
        }
        if (dst) {
            memcpy(dst + n, encoded, width);
        }
        s++;
        remaining--;
        n += width;
    }
    if (dst) {
        /* The terminating NUL is consumed only when it was actually reached
         * inside the nwc limit. Stopping because nwc reached zero leaves src
         * at the NUL and must not add a byte the caller did not ask for. */
        if (*s == 0 && remaining != 0) {
            if (n < len) {
                dst[n] = 0;
                *src = NULL;
            } else {
                *src = s;
            }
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
