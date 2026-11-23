/*
 * Runtime checks for the wide-character paths used by the C library.
 *
 * The XPCOM string layer is byte oriented, but the libc provides wide I/O for
 * C++ runtime users. These checks are deliberately in a separate process so an
 * assertion failure or crash is contained by the normal ctest runner.
 */
#include <errno.h>
#include <stdio.h>
#include <string.h>
#include <unistd.h>
#include <wchar.h>

static int failures;

static void check(int condition, const char *name)
{
    if (!condition) {
        printf("wide: FAIL %s\n", name);
        failures++;
    }
}

int main(void)
{
    const char *path = "/tmp/wide-test.txt";
    FILE *file = fopen(path, "w+b");
    check(file != NULL, "open");
    if (!file) {
        return 1;
    }

    check(fwide(file, 0) == 0, "fwide-initially-unset");
    check(fwide(file, 1) == 1, "fwide-set-wide");
    check(fwide(file, -1) == 1, "fwide-wide-is-sticky");

    FILE *reopened = fopen("/tmp/wide-reopen.txt", "w+b");
    check(reopened != NULL, "open-reopen");
    if (reopened) {
        check(fwide(reopened, 1) == 1, "reopen-initially-wide");
        check(freopen("/tmp/wide-reopen.txt", "w+b", reopened) == reopened, "freopen");
        check(fwide(reopened, 0) == 0, "freopen-resets-orientation");
        fclose(reopened);
        unlink("/tmp/wide-reopen.txt");
    }

    FILE *byte_file = fopen("/tmp/wide-byte.txt", "w+b");
    check(byte_file != NULL, "open-byte");
    if (byte_file) {
        check(fwide(byte_file, 0) == 0, "fwide-byte-initially-unset");
        check(fputc('x', byte_file) == 'x', "byte-write");
        check(fwide(byte_file, 0) == -1, "fwide-byte-is-sticky");
        fclose(byte_file);
        unlink("/tmp/wide-byte.txt");
    }

    check(fputws(L"wide\n", file) != WEOF, "fputws-ascii");
    check(fputwc(L'X', file) != WEOF, "fputwc-ascii");
    check(fputwc(L'\u00e9', file) != WEOF, "fputwc-utf8");
    check(fputws(L"\u00e9\n", file) != WEOF, "fputws-utf8");
    check(fputws(L"", file) != WEOF, "fputws-empty");
    check(fflush(file) == 0, "flush");
    check(fseek(file, 0, SEEK_SET) == 0, "seek");

    static const wchar_t expected_wide[] = L"wide\nX\u00e9\u00e9\n";
    for (size_t i = 0; expected_wide[i]; i++) {
        check(fgetwc(file) == (wint_t)expected_wide[i], "fgetwc");
    }
    check(fgetwc(file) == WEOF && feof(file), "fgetwc-eof");
    check(fseek(file, 0, SEEK_SET) == 0, "seek-after-wide-read");

    char bytes[32];
    size_t count = fread(bytes, 1, sizeof bytes, file);
    static const char expected[] = "wide\nX\xc3\xa9\xc3\xa9\n";
    check(count == sizeof expected - 1 && memcmp(bytes, expected, count) == 0, "output-bytes");
    fclose(file);
    unlink(path);

    wchar_t formatted[32];
    int written = swprintf(formatted, 32, L"%s %d", "ok", 7);
    check(written == 4 && wcscmp(formatted, L"ok 7") == 0, "swprintf");

    const wchar_t *source = L"A\u00e9";
    const wchar_t *next = source;
    char encoded[8] = {0};
    size_t encoded_count = wcsnrtombs(encoded, &next, 2, sizeof encoded, NULL);
    check(encoded_count == 3 && next == NULL && memcmp(encoded, "A\xc3\xa9", 3) == 0, "wcsnrtombs");

    const wchar_t *whole = source;
    char whole_bytes[8] = {0};
    size_t whole_count = wcsrtombs(whole_bytes, &whole, sizeof whole_bytes, NULL);
    check(whole_count == 3 && whole == NULL && memcmp(whole_bytes, "A\xc3\xa9", 3) == 0, "wcsrtombs");

    const wchar_t *limited = source;
    char limited_bytes[2] = {0};
    size_t limited_count = wcsnrtombs(limited_bytes, &limited, 2, sizeof limited_bytes, NULL);
    check(limited_count == 1 && limited_bytes[0] == 'A' && limited == source + 1, "wcsnrtombs-limit");

    const wchar_t invalid[] = {0xd800, 0};
    const wchar_t *bad = invalid;
    char discard[8];
    errno = 0;
    size_t bad_count = wcsnrtombs(discard, &bad, 1, sizeof discard, NULL);
    check(bad_count == (size_t)-1 && errno == EILSEQ, "wcsnrtombs-surrogate");

    static const char utf8[] = "A\xc3\xa9\xf0\x9f\x98\x80";
    const char *all = utf8;
    wchar_t decoded[8];
    size_t decoded_count = mbsrtowcs(decoded, &all, 8, NULL);
    check(decoded_count == 3 && all == NULL && decoded[0] == L'A' && decoded[1] == 0xe9 &&
              decoded[2] == 0x1f600,
          "mbsrtowcs");

    const char *partial = utf8;
    wchar_t partial_output[8];
    size_t partial_count = mbsnrtowcs(partial_output, &partial, 4, 8, NULL);
    check(partial_count == 2 && partial == utf8 + 3 && partial_output[0] == L'A' && partial_output[1] == 0xe9,
          "mbsnrtowcs-limit");

    mbstate_t state = {0};
    wchar_t one;
    size_t incomplete = mbrtowc(&one, "\xf0\x9f", 2, &state);
    check(incomplete == (size_t)-2, "mbrtowc-incomplete");
    errno = 0;
    size_t overlong = mbrtowc(&one, "\xc0\x80", 2, NULL);
    check(overlong == (size_t)-1 && errno == EILSEQ, "mbrtowc-overlong");

    if (!failures) {
        printf("wide PASS\n");
    }
    return failures ? 1 : 0;
}
