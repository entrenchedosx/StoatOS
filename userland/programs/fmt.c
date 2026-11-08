/* printf, scanf and number parsing against exact expected text. */
#include "check.h"
#include <limits.h>
#include <math.h>
#include <stdint.h>

#define FORMAT(expected, ...)                                                                           \
    do {                                                                                                \
        char buffer_[256];                                                                              \
        int length_ = snprintf(buffer_, sizeof buffer_, __VA_ARGS__);                                   \
        if (strcmp(buffer_, expected) != 0 || length_ != (int)strlen(expected)) {                       \
            fprintf(stderr, "%s:%d: got [%s] (%d), wanted [%s]\n", __FILE__, __LINE__, buffer_, length_, expected); \
            exit(1);                                                                                    \
        }                                                                                               \
    } while (0)

static void integers(void)
{
    FORMAT("   42|42   |00042", "%5d|%-5d|%05d", 42, 42, 42);
    FORMAT("-2147483648 2147483647 4294967295", "%d %d %u", INT_MIN, INT_MAX, UINT_MAX);
    FORMAT("-9223372036854775808 18446744073709551615", "%lld %llu", LLONG_MIN, ULLONG_MAX);
    FORMAT("ff FF 377 0xff 0377 0", "%x %X %o %#x %#o %#x", 255, 255, 255, 255, 255, 0);
    FORMAT("44 4464 -1", "%hhd %hd %hhd", 300, 70000, 255);
    FORMAT("+5  5 -5", "%+d % d %d", 5, 5, -5);
    FORMAT("|007|    7|7    |", "|%.3d|%5d|%-5d|", 7, 7, 7);
    FORMAT("[][]", "[%.0d][%.0d]", 0, 0);
    FORMAT("123456 -7", "%zu %zd", (size_t)123456, (ssize_t)-7);
    FORMAT("   -42|-0042", "%6d|%05d", -42, -42);
    FORMAT("deadbeef", "%lx", 0xdeadbeefUL);
    FORMAT("12 34  |", "%*d %-*d|", 2, 12, 4, 34);
}

static void strings_and_chars(void)
{
    FORMAT("hello|     hello|hello     |hel", "%s|%10s|%-10s|%.3s", "hello", "hello", "hello", "hello");
    FORMAT("(null)", "%s", (char *)NULL);
    FORMAT("a|  b|c  |", "%c|%3c|%-3c|", 'a', 'b', 'c');
    FORMAT("100%", "%d%%", 100);
    FORMAT("(nil)", "%p", (void *)0);
    FORMAT("0x1000", "%p", (void *)0x1000);
    FORMAT("abc", "%.*s", 3, "abcdef");
}

static void floating_point(void)
{
    FORMAT("2.500000", "%f", 2.5);
    FORMAT("0.333333", "%f", 1.0 / 3.0);
    FORMAT("  3.1", "%5.1f", 3.14159);
    FORMAT("3.142", "%.3f", 3.14159);
    FORMAT("-003.142", "%08.3f", -3.14159);
    FORMAT("0.001", "%.3f", 0.0005);
    FORMAT("1.00", "%.2f", 1.005);
    FORMAT("0.1", "%.1f", 0.05);
    FORMAT("0 2 2", "%.0f %.0f %.0f", 0.5, 1.5, 2.5);
    FORMAT("10.00", "%.2f", 9.999);
    FORMAT("1e+10 1.000000e+10", "%.0e %e", 1e10, 1e10);
    FORMAT("1.234568e+04", "%e", 12345.678);
    FORMAT("1.5E-07", "%.1E", 1.5e-7);
    FORMAT("0.000000e+00", "%e", 0.0);
    FORMAT("0.0001 1e-05 123457 1.23457e+08", "%g %g %g %g", 0.0001, 0.00001, 123456.789, 123456789.0);
    FORMAT("0 100000 1e+06", "%g %g %g", 0.0, 100000.0, 1000000.0);
    FORMAT("0.1 0.10000000000000001", "%.15g %.17g", 0.1, 0.1);
    FORMAT("1.00", "%#.3g", 1.0);
    FORMAT("inf -inf nan INF", "%f %f %f %F", INFINITY, -INFINITY, NAN, INFINITY);
    FORMAT("1234567890123456", "%.0f", 1234567890123456.0);
    FORMAT("1e+100", "%g", 1e100);
    FORMAT("1.79769e+308", "%g", 1.7976931348623157e308);
    FORMAT("2.22507e-308", "%g", 2.2250738585072014e-308);
    FORMAT("-0.000000", "%f", -0.0);
    FORMAT("1.5 2.25", "%Lg %g", (long double)1.5L, 2.25);
}

static void truncation(void)
{
    char small[8];
    int n = snprintf(small, sizeof small, "%s", "0123456789");
    CHECK(n == 10 && strcmp(small, "0123456") == 0);
    CHECK(snprintf(NULL, 0, "%d items", 12345) == 11);
    CHECK(snprintf(small, 0, "x") == 1);
    char big[1200];
    memset(big, 'x', sizeof big - 1);
    big[sizeof big - 1] = 0;
    char *out = malloc(1300);
    CHECK(out && sprintf(out, "[%s]", big) == (int)sizeof big + 1);
    free(out);
    int count = 0;
    char counted[32];
    snprintf(counted, sizeof counted, "abc%n def", &count);
    CHECK(count == 3 && strcmp(counted, "abc def") == 0);
}

static void scanning(void)
{
    int a = 0, b = 0;
    char word[32], letters[32];
    double d = 0;
    float f = 0;
    CHECK(sscanf("12 abc 3.5", "%d %31s %lf", &a, word, &d) == 3);
    CHECK(a == 12 && strcmp(word, "abc") == 0 && d == 3.5);
    CHECK(sscanf("0x1f 017 10", "%i %i %i", &a, &b, &(int){0}) == 3 && a == 31 && b == 15);
    CHECK(sscanf("ff", "%x", &a) == 1 && a == 255);
    CHECK(sscanf("-42", "%d", &a) == 1 && a == -42);
    CHECK(sscanf("abcXYZ123", "%[a-z]%[A-Z]%d", letters, word, &a) == 3 && strcmp(letters, "abc") == 0 && strcmp(word, "XYZ") == 0 && a == 123);
    CHECK(sscanf("12345", "%2d%3d", &a, &b) == 2 && a == 12 && b == 345);
    CHECK(sscanf("7 8", "%*d %d", &a) == 1 && a == 8);
    CHECK(sscanf("x=5", "x=%d", &a) == 1 && a == 5);
    CHECK(sscanf("x=5", "y=%d", &a) == 0);
    CHECK(sscanf("", "%d", &a) == EOF);
    CHECK(sscanf("abc", "%d", &a) == 0);
    int consumed = 0;
    CHECK(sscanf("12 34", "%d %d%n", &a, &b, &consumed) == 2 && consumed == 5);
    char c[4] = {0};
    CHECK(sscanf("xyz", "%2c", c) == 1 && c[0] == 'x' && c[1] == 'y');
    CHECK(sscanf("1.5e2 -0.25", "%f %f", &f, &(float){0}) == 2 && f == 150.0f);
    long long big = 0;
    CHECK(sscanf("-9223372036854775807", "%lld", &big) == 1 && big == -9223372036854775807LL);
    unsigned short us = 0;
    CHECK(sscanf("65535", "%hu", &us) == 1 && us == 65535);
}

static void conversions(void)
{
    char *end;
    CHECK(strtol("  -123abc", &end, 10) == -123 && strcmp(end, "abc") == 0);
    CHECK(strtol("0x7fffffff", &end, 0) == 0x7fffffffL && *end == 0);
    CHECK(strtol("0755", NULL, 0) == 0755);
    CHECK(strtol("zz", &end, 36) == 35 * 36 + 35);
    CHECK(strtol("abc", &end, 10) == 0 && end != NULL && strcmp(end, "abc") == 0);
    errno = 0;
    CHECK(strtol("99999999999999999999", NULL, 10) == LONG_MAX && errno == ERANGE);
    errno = 0;
    CHECK(strtoul("-1", NULL, 10) == ULONG_MAX && errno == 0);
    CHECK(strtoll("-9223372036854775808", NULL, 10) == LLONG_MIN);
    CHECK(strtoull("18446744073709551615", NULL, 10) == ULLONG_MAX);
    CHECK(atoi("  42xyz") == 42 && atol("-7") == -7 && atoll("123456789012") == 123456789012LL);

    CHECK(strtod("2.5", &end) == 2.5 && *end == 0);
    CHECK(strtod("-0.5e-3", NULL) == -0.0005);
    CHECK(strtod(".5", NULL) == 0.5);
    CHECK(strtod("1e10", NULL) == 1e10);
    CHECK(strtod("  3.14159xyz", &end) == 3.14159 && strcmp(end, "xyz") == 0);
    CHECK(strtod("123456789.123456789", NULL) == 123456789.123456789);
    CHECK(strtod("0.1", NULL) == 0.1);
    CHECK(strtod("1.7976931348623157e308", NULL) == 1.7976931348623157e308);
    CHECK(isinf(strtod("inf", NULL)) && isnan(strtod("nan", NULL)));
    CHECK(strtod("x", &end) == 0.0 && strcmp(end, "x") == 0);
    CHECK(strtod("1e", &end) == 1.0 && strcmp(end, "e") == 0);
    errno = 0;
    CHECK(isinf(strtod("1e999", NULL)) && errno == ERANGE);
    CHECK(atof("6.25") == 6.25);
}

int main(void)
{
    integers();
    strings_and_chars();
    floating_point();
    truncation();
    scanning();
    conversions();
    PASS("fmt");
}
