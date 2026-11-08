/*
 * printf-family formatting and scanf-family parsing.
 *
 * Supported conversions: d i u o x X c s p n % and f F e E g G, with the flags
 * "-+ #0", width and precision (including *), and the length modifiers hh h l
 * ll z j t L. Not supported: %a, %m, positional arguments and wide characters.
 *
 * Floating-point values are rendered with long double arithmetic. The digits
 * are exact for the first 15 significant digits and normally correct to 17,
 * but the result is not guaranteed to be correctly rounded for every input the
 * way a big-number conversion would be. Ties round to even only when the
 * remainder is exactly representable.
 */
#include "internal.h"
#include <ctype.h>
#include <limits.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#define F_MINUS 1
#define F_PLUS 2
#define F_SPACE 4
#define F_ALT 8
#define F_ZERO 16
#define MAX_DIGITS 40

static const long double POW10[] = {1e1L,  1e2L,  1e4L,   1e8L,   1e16L,  1e32L, 1e64L,
                                    1e128L, 1e256L, 1e512L, 1e1024L, 1e2048L, 1e4096L};

/* Scales v (finite, > 0) into [1, 10) and reports the power of ten removed. */
static long double normalize(long double v, int *exponent)
{
    *exponent = 0;
    if (v >= 10.0L) {
        for (int k = 12; k >= 0; k--) {
            if (v >= POW10[k]) {
                v /= POW10[k];
                *exponent += 1 << k;
            }
        }
    } else if (v < 1.0L) {
        for (int k = 12; k >= 0; k--) {
            if (v * POW10[k] < 10.0L) {
                v *= POW10[k];
                *exponent -= 1 << k;
            }
        }
    }
    if (v >= 10.0L) {
        v /= 10.0L;
        (*exponent)++;
    }
    return v;
}

/*
 * Decomposes v (finite, > 0) into `count` decimal digits d[0..count) and an
 * exponent so that v ~= d[0].d[1]d[2]... * 10^exponent, rounding the last digit.
 * count may be zero, in which case only the rounding carry is produced.
 */
static int scaled_digits(long double v, int count, char *digits)
{
    int exponent;
    v = normalize(v, &exponent);
    int i = 0;
    for (; i < count; i++) {
        int d = (int)v;
        if (d > 9) {
            d = 9;
        }
        digits[i] = (char)('0' + d);
        v = (v - d) * 10.0L;
    }
    /* Exact ties round to even; with no digits generated the previous digit is zero. */
    int up = v > 5.0L || (v == 5.0L && count > 0 && ((digits[count - 1] - '0') & 1));
    if (up) {
        int j = count - 1;
        while (j >= 0 && digits[j] == '9') {
            digits[j--] = '0';
        }
        if (j >= 0) {
            digits[j]++;
        } else {
            /* Carried out of the leading digit: 9.99 -> 10.0. */
            if (count > 0) {
                digits[0] = '1';
                memset(digits + 1, '0', (size_t)count - 1);
            }
            exponent++;
            if (count == 0) {
                return exponent; /* caller sees "1" at the next place */
            }
        }
    }
    return exponent;
}

struct out {
    __put_fn put;
    void *context;
    int total;
};

static void emit(struct out *o, const char *text, size_t length)
{
    if (length) {
        o->put(o->context, text, length);
        o->total += (int)length;
    }
}

static void emit_repeat(struct out *o, char c, int count)
{
    char block[16];
    memset(block, c, sizeof block);
    while (count > 0) {
        int n = count < (int)sizeof block ? count : (int)sizeof block;
        emit(o, block, (size_t)n);
        count -= n;
    }
}

/* Pads `body` (with an optional sign/prefix kept in front of zero padding). */
static void emit_field(struct out *o, int flags, int width, const char *prefix, size_t prefix_length, const char *body, size_t body_length,
                       int zero_pad)
{
    int pad = width - (int)(prefix_length + body_length);
    if (pad < 0) {
        pad = 0;
    }
    if (!(flags & F_MINUS) && !zero_pad) {
        emit_repeat(o, ' ', pad);
    }
    emit(o, prefix, prefix_length);
    if (zero_pad && !(flags & F_MINUS)) {
        emit_repeat(o, '0', pad);
    }
    emit(o, body, body_length);
    if (flags & F_MINUS) {
        emit_repeat(o, ' ', pad);
    }
}

static void format_integer(struct out *o, int flags, int width, int precision, unsigned long long value, int negative, int base, int upper,
                           int is_signed)
{
    char digits[72];
    size_t n = 0;
    int nonzero = value != 0;
    const char *alphabet = upper ? "0123456789ABCDEF" : "0123456789abcdef";
    char prefix[3];
    size_t prefix_length = 0;
    if (value == 0 && precision == 0) {
        /* "%.0d" of zero prints no digits. */
    } else {
        do {
            digits[sizeof digits - 1 - n++] = alphabet[value % (unsigned)base];
            value /= (unsigned)base;
        } while (value);
    }
    size_t zeros = precision > (int)n ? (size_t)precision - n : 0;
    if (base == 8 && (flags & F_ALT) && zeros == 0 && (n == 0 || digits[sizeof digits - n] != '0')) {
        zeros = 1;
    }
    if (is_signed) {
        if (negative) {
            prefix[prefix_length++] = '-';
        } else if (flags & F_PLUS) {
            prefix[prefix_length++] = '+';
        } else if (flags & F_SPACE) {
            prefix[prefix_length++] = ' ';
        }
    } else if (base == 16 && (flags & F_ALT) && nonzero) {
        prefix[prefix_length++] = '0';
        prefix[prefix_length++] = upper ? 'X' : 'x';
    }
    char body[128];
    size_t length = 0;
    memset(body, '0', zeros);
    length = zeros;
    memcpy(body + length, digits + sizeof digits - n, n);
    length += n;
    int zero_pad = (flags & F_ZERO) && !(flags & F_MINUS) && precision < 0;
    emit_field(o, flags, width, prefix, prefix_length, body, length, zero_pad);
}

static void format_double(struct out *o, int flags, int width, int precision, long double v, int conversion)
{
    int upper = conversion == 'F' || conversion == 'E' || conversion == 'G';
    char lower_conversion = (char)(conversion | 0x20);
    char prefix[2];
    size_t prefix_length = 0;
    int negative = __builtin_signbit(v) != 0;
    if (negative) {
        v = -v;
        prefix[prefix_length++] = '-';
    } else if (flags & F_PLUS) {
        prefix[prefix_length++] = '+';
    } else if (flags & F_SPACE) {
        prefix[prefix_length++] = ' ';
    }
    if (v != v || v > 1e4932L) {
        const char *text = v != v ? (upper ? "NAN" : "nan") : (upper ? "INF" : "inf");
        emit_field(o, flags & ~F_ZERO, width, prefix, prefix_length, text, 3, 0);
        return;
    }
    if (precision < 0) {
        precision = 6;
    }
    char digits[MAX_DIGITS + 2];
    char body[1024];
    size_t length = 0;
    int is_zero = v == 0.0L;
    int exponent = 0;
    int use_exponent = lower_conversion == 'e';
    int significant = 0;

    if (lower_conversion == 'g') {
        int p = precision == 0 ? 1 : precision;
        significant = p < MAX_DIGITS ? p : MAX_DIGITS;
        if (is_zero) {
            memset(digits, '0', (size_t)significant);
        } else {
            exponent = scaled_digits(v, significant, digits);
        }
        use_exponent = !(exponent >= -4 && exponent < p);
        precision = use_exponent ? p - 1 : p - 1 - exponent;
    } else if (lower_conversion == 'e') {
        significant = precision + 1 < MAX_DIGITS ? precision + 1 : MAX_DIGITS;
        if (is_zero) {
            memset(digits, '0', (size_t)significant);
        } else {
            exponent = scaled_digits(v, significant, digits);
        }
    } else {
        if (is_zero) {
            memset(digits, '0', MAX_DIGITS);
            significant = 1;
        } else {
            /* Digits needed to reach `precision` places after the point. */
            int leading;
            normalize(v, &leading);
            significant = leading + 1 + precision;
            if (significant < 0) {
                significant = -1; /* the value rounds to zero at this precision */
            } else {
                if (significant > MAX_DIGITS) {
                    significant = MAX_DIGITS;
                }
                /* A rounding carry raises `exponent` above `leading`; the digits
                 * beyond the generated ones read as zeros either way. */
                exponent = scaled_digits(v, significant, digits);
                if (significant == 0 && exponent != leading) {
                    /* The value rounded up to a single 1 at the last printed place. */
                    digits[0] = '1';
                    significant = 1;
                }
            }
        }
    }

    if (use_exponent) {
        body[length++] = digits[0];
        int keep_point = precision > 0 || (flags & F_ALT);
        if (keep_point) {
            body[length++] = '.';
        }
        int fraction = precision;
        char fraction_text[MAX_DIGITS + 2];
        size_t fraction_length = 0;
        for (int i = 1; i <= fraction; i++) {
            fraction_text[fraction_length++] = i < significant ? digits[i] : '0';
        }
        if (lower_conversion == 'g' && !(flags & F_ALT)) {
            while (fraction_length > 0 && fraction_text[fraction_length - 1] == '0') {
                fraction_length--;
            }
            if (fraction_length == 0 && length > 0 && body[length - 1] == '.') {
                length--;
            }
        }
        for (size_t i = 0; i < fraction_length; i++) {
            body[length++] = fraction_text[i];
        }
        int e = is_zero ? 0 : exponent;
        body[length++] = upper ? 'E' : 'e';
        body[length++] = e < 0 ? '-' : '+';
        if (e < 0) {
            e = -e;
        }
        if (e >= 100) {
            body[length++] = (char)('0' + e / 100);
        }
        body[length++] = (char)('0' + e / 10 % 10);
        body[length++] = (char)('0' + e % 10);
    } else {
        /* Fixed notation from the digit string d[0..significant) at `exponent`. */
        int integral = is_zero || significant < 0 ? 1 : (exponent >= 0 ? exponent + 1 : 1);
        if (integral > 340) {
            integral = 340; /* beyond the range of a double */
        }
        if (significant < 0 || is_zero) {
            body[length++] = '0';
        } else if (exponent >= 0) {
            for (int i = 0; i < integral; i++) {
                body[length++] = i < significant ? digits[i] : '0';
            }
        } else {
            body[length++] = '0';
        }
        char fraction_text[400];
        size_t fraction_length = 0;
        for (int j = 0; j < precision && fraction_length < sizeof fraction_text; j++) {
            int index = exponent + j + 1;
            char c = '0';
            if (!is_zero && significant > 0 && index >= 0 && index < significant) {
                c = digits[index];
            }
            fraction_text[fraction_length++] = c;
        }
        if (lower_conversion == 'g' && !(flags & F_ALT)) {
            while (fraction_length > 0 && fraction_text[fraction_length - 1] == '0') {
                fraction_length--;
            }
        }
        if (fraction_length > 0 || (flags & F_ALT)) {
            body[length++] = '.';
        }
        memcpy(body + length, fraction_text, fraction_length);
        length += fraction_length;
    }
    emit_field(o, flags, width, prefix, prefix_length, body, length, (flags & F_ZERO) && !(flags & F_MINUS));
}

int __format(__put_fn put, void *context, const char *format, va_list arguments)
{
    struct out o = {put, context, 0};
    for (const char *p = format; *p;) {
        if (*p != '%') {
            const char *start = p;
            while (*p && *p != '%') {
                p++;
            }
            emit(&o, start, (size_t)(p - start));
            continue;
        }
        p++;
        int flags = 0, width = 0, precision = -1;
        for (;; p++) {
            if (*p == '-') flags |= F_MINUS;
            else if (*p == '+') flags |= F_PLUS;
            else if (*p == ' ') flags |= F_SPACE;
            else if (*p == '#') flags |= F_ALT;
            else if (*p == '0') flags |= F_ZERO;
            else break;
        }
        if (*p == '*') {
            width = va_arg(arguments, int);
            if (width < 0) {
                flags |= F_MINUS;
                width = -width;
            }
            p++;
        } else {
            while (isdigit((unsigned char)*p)) {
                width = width * 10 + (*p++ - '0');
            }
        }
        if (*p == '.') {
            p++;
            precision = 0;
            if (*p == '*') {
                precision = va_arg(arguments, int);
                p++;
            } else {
                while (isdigit((unsigned char)*p)) {
                    precision = precision * 10 + (*p++ - '0');
                }
            }
        }
        int length = 0; /* -2 hh, -1 h, 0 int, 1 l, 2 ll/j, 3 z/t, 4 L */
        for (;; p++) {
            if (*p == 'h') length = length == -1 ? -2 : -1;
            else if (*p == 'l') length = length == 1 ? 2 : 1;
            else if (*p == 'j') length = 2;
            else if (*p == 'z' || *p == 't') length = 3;
            else if (*p == 'L') length = 4;
            else break;
        }
        char conversion = *p;
        if (!conversion) {
            break;
        }
        p++;
        switch (conversion) {
        case 'd':
        case 'i': {
            long long v;
            switch (length) {
            case -2: v = (signed char)va_arg(arguments, int); break;
            case -1: v = (short)va_arg(arguments, int); break;
            case 0: v = va_arg(arguments, int); break;
            case 1: v = va_arg(arguments, long); break;
            case 3: v = va_arg(arguments, ssize_t); break;
            default: v = va_arg(arguments, long long); break;
            }
            int negative = v < 0;
            format_integer(&o, flags, width, precision, negative ? 0ULL - (unsigned long long)v : (unsigned long long)v, negative, 10, 0, 1);
            break;
        }
        case 'u':
        case 'o':
        case 'x':
        case 'X': {
            unsigned long long v;
            switch (length) {
            case -2: v = (unsigned char)va_arg(arguments, unsigned); break;
            case -1: v = (unsigned short)va_arg(arguments, unsigned); break;
            case 0: v = va_arg(arguments, unsigned); break;
            case 1: v = va_arg(arguments, unsigned long); break;
            case 3: v = va_arg(arguments, size_t); break;
            default: v = va_arg(arguments, unsigned long long); break;
            }
            format_integer(&o, flags, width, precision, v, 0, conversion == 'o' ? 8 : conversion == 'u' ? 10 : 16, conversion == 'X', 0);
            break;
        }
        case 'p': {
            void *pointer = va_arg(arguments, void *);
            if (!pointer) {
                emit_field(&o, flags & ~F_ZERO, width, "", 0, "(nil)", 5, 0);
            } else {
                format_integer(&o, flags | F_ALT, width, precision, (unsigned long long)(uintptr_t)pointer, 0, 16, 0, 0);
            }
            break;
        }
        case 'c': {
            char c = (char)va_arg(arguments, int);
            emit_field(&o, flags & ~F_ZERO, width, "", 0, &c, 1, 0);
            break;
        }
        case 's': {
            const char *text = va_arg(arguments, const char *);
            if (!text) {
                text = "(null)";
            }
            size_t n = precision >= 0 ? strnlen(text, (size_t)precision) : strlen(text);
            emit_field(&o, flags & ~F_ZERO, width, "", 0, text, n, 0);
            break;
        }
        case 'n': {
            int *count = va_arg(arguments, int *);
            if (count) {
                *count = o.total;
            }
            break;
        }
        case '%':
            emit(&o, "%", 1);
            break;
        case 'f':
        case 'F':
        case 'e':
        case 'E':
        case 'g':
        case 'G': {
            long double v = length == 4 ? va_arg(arguments, long double) : (long double)va_arg(arguments, double);
            format_double(&o, flags, width, precision, v, conversion);
            break;
        }
        default: {
            /* An unknown conversion is printed back unchanged. */
            char text[2] = {'%', conversion};
            emit(&o, text, 2);
            break;
        }
        }
    }
    return o.total;
}

/* ------------------------------------------------------------------ scanf */

#define SCAN_MAX_TEXT 512

static int scan_digit(int c, int base)
{
    int v;
    if (c >= '0' && c <= '9') {
        v = c - '0';
    } else if (c >= 'a' && c <= 'z') {
        v = c - 'a' + 10;
    } else if (c >= 'A' && c <= 'Z') {
        v = c - 'A' + 10;
    } else {
        return -1;
    }
    return v < base ? v : -1;
}

int __scan(const struct __scan_source *src, const char *format, va_list arguments)
{
    int assigned = 0, consumed = 0, failed_input = 0;
    int c;
#define GET() (c = src->get(src->context), c != EOF ? (consumed++, c) : c)
#define UNGET() (c != EOF ? (consumed--, src->unget(src->context, c), 0) : 0)
    for (const char *p = format; *p; p++) {
        if (isspace((unsigned char)*p)) {
            do {
                GET();
            } while (c != EOF && isspace(c));
            UNGET();
            continue;
        }
        if (*p != '%') {
            GET();
            if (c != (unsigned char)*p) {
                UNGET();
                failed_input = c == EOF;
                goto done;
            }
            continue;
        }
        p++;
        int suppress = 0, width = 0, length = 0;
        if (*p == '*') {
            suppress = 1;
            p++;
        }
        while (isdigit((unsigned char)*p)) {
            width = width * 10 + (*p++ - '0');
        }
        for (;; p++) {
            if (*p == 'h') length = length == -1 ? -2 : -1;
            else if (*p == 'l') length = length == 1 ? 2 : 1;
            else if (*p == 'j') length = 2;
            else if (*p == 'z' || *p == 't') length = 3;
            else if (*p == 'L') length = 4;
            else break;
        }
        char conversion = *p;
        if (!conversion) {
            break;
        }
        if (width == 0) {
            width = INT_MAX;
        }
        if (conversion != 'c' && conversion != '[' && conversion != 'n' && conversion != '%') {
            do {
                GET();
            } while (c != EOF && isspace(c));
            UNGET();
        }
        switch (conversion) {
        case 'n':
            if (!suppress) {
                *va_arg(arguments, int *) = consumed;
            }
            break;
        case '%':
            do {
                GET();
            } while (c != EOF && isspace(c));
            if (c != '%') {
                UNGET();
                failed_input = c == EOF;
                goto done;
            }
            break;
        case 'c': {
            int n = width == INT_MAX ? 1 : width;
            char *out = suppress ? NULL : va_arg(arguments, char *);
            for (int i = 0; i < n; i++) {
                GET();
                if (c == EOF) {
                    failed_input = 1;
                    goto done;
                }
                if (out) {
                    out[i] = (char)c;
                }
            }
            if (!suppress) {
                assigned++;
            }
            break;
        }
        case 's': {
            char *out = suppress ? NULL : va_arg(arguments, char *);
            int n = 0;
            for (; n < width; n++) {
                GET();
                if (c == EOF || isspace(c)) {
                    UNGET();
                    break;
                }
                if (out) {
                    out[n] = (char)c;
                }
            }
            if (n == 0) {
                failed_input = c == EOF;
                goto done;
            }
            if (out) {
                out[n] = 0;
                assigned++;
            }
            break;
        }
        case '[': {
            p++;
            int negate = 0;
            if (*p == '^') {
                negate = 1;
                p++;
            }
            const char *set = p;
            if (*p == ']') {
                p++; /* a leading ] is part of the set */
            }
            while (*p && *p != ']') {
                p++;
            }
            const char *set_end = p;
            char *out = suppress ? NULL : va_arg(arguments, char *);
            int n = 0;
            for (; n < width; n++) {
                GET();
                int in_set = 0;
                if (c != EOF) {
                    for (const char *q = set; q < set_end; q++) {
                        if (q + 2 < set_end && q[1] == '-') {
                            if (c >= (unsigned char)q[0] && c <= (unsigned char)q[2]) {
                                in_set = 1;
                            }
                            q += 2;
                        } else if (c == (unsigned char)*q) {
                            in_set = 1;
                        }
                    }
                }
                if (c == EOF || in_set == negate) {
                    UNGET();
                    break;
                }
                if (out) {
                    out[n] = (char)c;
                }
            }
            if (n == 0) {
                failed_input = c == EOF;
                goto done;
            }
            if (out) {
                out[n] = 0;
                assigned++;
            }
            break;
        }
        case 'd':
        case 'i':
        case 'u':
        case 'o':
        case 'x':
        case 'X':
        case 'p': {
            int base = conversion == 'd' || conversion == 'u' ? 10 : conversion == 'o' ? 8 : conversion == 'i' ? 0 : 16;
            char text[SCAN_MAX_TEXT];
            int n = 0, negative = 0, seen_digit = 0;
            GET();
            if (c == '+' || c == '-') {
                negative = c == '-';
                if (negative) {
                    text[n++] = '-';
                }
                GET();
                width--;
            }
            if (c == '0' && width > 1 && (base == 0 || base == 16)) {
                int zero = c;
                GET();
                if (c == 'x' || c == 'X') {
                    base = 16;
                    width -= 2;
                    GET();
                } else {
                    if (base == 0) {
                        base = 8;
                    }
                    UNGET();
                    c = zero;
                }
            } else if (base == 0) {
                base = c == '0' ? 8 : 10;
            }
            while (c != EOF && n < SCAN_MAX_TEXT - 1 && width-- > 0 && scan_digit(c, base) >= 0) {
                text[n++] = (char)c;
                seen_digit = 1;
                GET();
            }
            UNGET();
            if (!seen_digit) {
                failed_input = c == EOF;
                goto done;
            }
            text[n] = 0;
            if (!suppress) {
                if (conversion == 'd' || conversion == 'i') {
                    long long v = strtoll(text, NULL, base);
                    switch (length) {
                    case -2: *va_arg(arguments, signed char *) = (signed char)v; break;
                    case -1: *va_arg(arguments, short *) = (short)v; break;
                    case 0: *va_arg(arguments, int *) = (int)v; break;
                    case 1: *va_arg(arguments, long *) = (long)v; break;
                    default: *va_arg(arguments, long long *) = v; break;
                    }
                } else {
                    unsigned long long v = strtoull(text, NULL, base);
                    switch (conversion == 'p' ? 1 : length) {
                    case -2: *va_arg(arguments, unsigned char *) = (unsigned char)v; break;
                    case -1: *va_arg(arguments, unsigned short *) = (unsigned short)v; break;
                    case 0: *va_arg(arguments, unsigned *) = (unsigned)v; break;
                    case 1: *va_arg(arguments, unsigned long *) = (unsigned long)v; break;
                    default: *va_arg(arguments, unsigned long long *) = v; break;
                    }
                }
                assigned++;
            }
            break;
        }
        case 'f':
        case 'F':
        case 'e':
        case 'E':
        case 'g':
        case 'G': {
            char text[SCAN_MAX_TEXT];
            int n = 0, seen_digit = 0, seen_point = 0, seen_exponent = 0;
            GET();
            while (c != EOF && n < SCAN_MAX_TEXT - 1 && n < width) {
                int accept = 0;
                if (isdigit(c)) {
                    accept = seen_digit = 1;
                } else if ((c == '+' || c == '-') && (n == 0 || text[n - 1] == 'e' || text[n - 1] == 'E')) {
                    accept = 1;
                } else if (c == '.' && !seen_point && !seen_exponent) {
                    accept = seen_point = 1;
                } else if ((c == 'e' || c == 'E') && seen_digit && !seen_exponent) {
                    accept = seen_exponent = 1;
                } else if (!seen_digit && (tolower(c) == 'i' || tolower(c) == 'n' || tolower(c) == 'a' || tolower(c) == 'f' || tolower(c) == 't' || tolower(c) == 'y')) {
                    accept = seen_digit = 1; /* inf / nan / infinity spelled out */
                }
                if (!accept) {
                    break;
                }
                text[n++] = (char)c;
                GET();
            }
            UNGET();
            if (!seen_digit) {
                failed_input = c == EOF;
                goto done;
            }
            text[n] = 0;
            if (!suppress) {
                char *end;
                long double v = (long double)strtod(text, &end);
                if (end == text) {
                    goto done;
                }
                switch (length) {
                case 0: *va_arg(arguments, float *) = (float)v; break;
                case 4: *va_arg(arguments, long double *) = v; break;
                default: *va_arg(arguments, double *) = (double)v; break;
                }
                assigned++;
            }
            break;
        }
        default:
            goto done;
        }
    }
done:
    if (assigned == 0 && failed_input) {
        return EOF;
    }
    return assigned;
#undef GET
#undef UNGET
}
