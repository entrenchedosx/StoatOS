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
    if (!(written == 4 && wcscmp(formatted, L"ok 7") == 0)) {
        printf("wide: swprintf result=%d units=", written);
        for (int i = 0; i < 8 && formatted[i]; i++) {
            printf("%x,", (unsigned)formatted[i]);
        }
        printf("\n");
    }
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

    /* mbrtowc keeps a partial UTF-8 sequence across calls. Split the same
     * four-byte scalar at every possible boundary. */
    static const char emoji[] = "\xf0\x9f\x98\x80";
    for (int split = 1; split <= 3; split++) {
        mbstate_t partial_state = {0};
        wchar_t partial_char = 0;
        size_t result = mbrtowc(&partial_char, emoji, (size_t)split, &partial_state);
        check(result == (size_t)-2 && !mbsinit(&partial_state), "mbrtowc-partial-prefix");
        size_t supplied = sizeof emoji - 1 - (size_t)split;
        result = mbrtowc(&partial_char, emoji + split, supplied, &partial_state);
        check(result == supplied && partial_char == 0x1f600 && mbsinit(&partial_state), "mbrtowc-partial-finish");
    }

    mbstate_t byte_state = {0};
    wchar_t one_char = 0;
    check(mbrtowc(&one_char, emoji, 1, &byte_state) == (size_t)-2, "mbrtowc-byte-1");
    check(mbrtowc(&one_char, emoji + 1, 1, &byte_state) == (size_t)-2, "mbrtowc-byte-2");
    check(mbrtowc(&one_char, emoji + 2, 1, &byte_state) == (size_t)-2, "mbrtowc-byte-3");
    check(mbrtowc(&one_char, emoji + 3, 1, &byte_state) == 1 && one_char == 0x1f600, "mbrtowc-byte-4");
    check(mbsinit(&byte_state), "mbrtowc-byte-initial");

    mbstate_t invalid_state = {0};
    check(mbrtowc(&one_char, "\xf0", 1, &invalid_state) == (size_t)-2, "mbrtowc-invalid-prefix");
    errno = 0;
    check(mbrtowc(&one_char, "A", 1, &invalid_state) == (size_t)-1 && errno == EILSEQ, "mbrtowc-invalid-reset");
    check(mbsinit(&invalid_state), "mbrtowc-invalid-state-cleared");
    check(mbrtowc(NULL, NULL, 0, &invalid_state) == 0 && mbsinit(&invalid_state), "mbrtowc-reset");

    mbstate_t nul_state = {0};
    one_char = 1;
    check(mbrtowc(&one_char, "", 1, &nul_state) == 0 && one_char == 0, "mbrtowc-nul");

    check(btowc('A') == L'A' && btowc(0x7f) == 0x7f, "btowc-ascii");
    check(btowc(0x80) == WEOF && btowc(0xff) == WEOF, "btowc-incomplete-sequence");
    check(btowc(EOF) == WEOF, "btowc-eof");
    check(wctob(L'A') == 'A' && wctob(0xe9) == EOF && wctob(WEOF) == EOF, "wctob");

    mbstate_t length_state = {0};
    check(mbrlen("\xf0", 1, &length_state) == -2, "mbrlen-incomplete");
    mbstate_t complete_state = {0};
    check(mbrlen("\xc3\xa9", 2, &complete_state) == 2, "mbrlen-complete");

    const char *broken = "\xc3(";
    const char *broken_start = broken;
    wchar_t broken_out[4];
    errno = 0;
    check(mbsrtowcs(broken_out, &broken, 4, NULL) == (size_t)-1 && errno == EILSEQ && broken == broken_start,
          "mbsrtowcs-invalid-position");

    const char *cut = emoji;
    wchar_t cut_out[4];
    check(mbsnrtowcs(cut_out, &cut, 2, 4, NULL) == 0 && cut == emoji, "mbsnrtowcs-incomplete");

    /* A partially decoded character can be completed through mbsnrtowcs: the
     * state carries the first two bytes and the remaining two arrive here. */
    mbstate_t resume_state = {0};
    check(mbrtowc(&one_char, emoji, 2, &resume_state) == (size_t)-2, "mbrtowc-resume-prefix");
    const char *resume_tail = emoji + 2;
    wchar_t resume_out[2];
    check(mbsnrtowcs(resume_out, &resume_tail, 2, 2, &resume_state) == 1 && resume_out[0] == 0x1f600 &&
              resume_tail == emoji + 4,
          "mbsnrtowcs-resume-state");

    const char *exact = "AB";
    wchar_t exact_out[2];
    check(mbsrtowcs(exact_out, &exact, 2, NULL) == 2 && exact_out[0] == L'A' && exact_out[1] == L'B' &&
              exact != NULL && *exact == 0,
          "mbsrtowcs-exact-buffer");

    const char *size_src = "A";
    check(mbsrtowcs(NULL, &size_src, 0, NULL) == 1 && size_src != NULL, "mbsrtowcs-sizing-pointer");

    /* Wide formatting: conversions, width/precision, truncation, %n and
     * invalid input. The return value is the untruncated length. */
    wchar_t text[64];
    int count_arg = -1;
    int written_wide = swprintf(text, 64, L"%d %u %x %s %ls %lc", -42, 42u, 0xbeefu, "ok", L"wide", L'\u00e9');
    if (!(written_wide == (int)wcslen(L"-42 42 beef ok wide \u00e9") &&
          wcscmp(text, L"-42 42 beef ok wide \u00e9") == 0)) {
        printf("wide: conversions result=%d units=", written_wide);
        for (int i = 0; i < 32 && text[i]; i++) {
            printf("%x,", (unsigned)text[i]);
        }
        printf("\n");
    }
    check(written_wide == (int)wcslen(L"-42 42 beef ok wide \u00e9") &&
              wcscmp(text, L"-42 42 beef ok wide \u00e9") == 0,
          "swprintf-conversions");

    written_wide = swprintf(text, 64, L"[%8.3s][%-6ls]", "abcdef", L"xy");
    check(written_wide == 18 && wcscmp(text, L"[     abc][xy    ]") == 0, "swprintf-width-precision");

    wchar_t small[4];
    errno = 0;
    written_wide = swprintf(small, 4, L"%d", 12345);
    check(written_wide == -1 && errno == E2BIG && wcscmp(small, L"123") == 0,
          "swprintf-truncation");
    errno = 0;
    check(swprintf(NULL, 0, L"%ls", L"abc") == -1 && errno == E2BIG, "swprintf-zero-buffer");

    written_wide = swprintf(text, 64, L"abc%n", &count_arg);
    check(written_wide == 3 && count_arg == 3 && wcscmp(text, L"abc") == 0, "swprintf-count");

    static const wchar_t surrogate[] = {0xd800, 0};
    errno = 0;
    check(swprintf(text, 16, L"%ls", surrogate) == -1 && errno == EILSEQ, "swprintf-surrogate");
    errno = 0;
    check(swprintf(text, 16, L"%s", "\xff") == -1 && errno == EILSEQ, "swprintf-narrow-invalid");
    errno = 0;
    check(swprintf(text, 16, L"%c", 0xe9) == -1 && errno == EILSEQ, "swprintf-narrow-char");
    written_wide = swprintf(text, 16, L"%.1s", "\xc3\xa9");
    check(written_wide == 0 && wcscmp(text, L"") == 0, "swprintf-precision-split");

    /* Width tables come from Unicode 15.1.0 data, not a hand approximation. */
    check(wcwidth(L'A') == 1, "wcwidth-ascii");
    check(wcwidth(0x0301) == 0, "wcwidth-combining");
    check(wcwidth(0x4e00) == 2, "wcwidth-cjk");
    check(wcwidth(0x1f600) == 2, "wcwidth-emoji");
    check(wcwidth(0x7f) == -1, "wcwidth-control");
    check(wcwidth(0x00ad) == 0, "wcwidth-soft-hyphen");
    check(wcswidth(L"A\u0301B", 3) == 2, "wcswidth");
    static const wchar_t control_text[] = {L'A', 1, 0};
    check(wcswidth(control_text, 2) == -1, "wcswidth-control");

    /* ungetwc must push back every byte of the character, in reading order. */
    FILE *pushback = fopen("/tmp/wide-pushback.txt", "w+b");
    check(pushback != NULL, "open-pushback");
    if (pushback) {
        check(fputwc(L'\u00e9', pushback) != WEOF, "pushback-write");
        check(fflush(pushback) == 0 && fseek(pushback, 0, SEEK_SET) == 0, "pushback-seek");
        wint_t pushed = fgetwc(pushback);
        check(pushed == 0xe9, "pushback-read");
        check(ungetwc(pushed, pushback) == 0xe9, "ungetwc");
        check(fgetwc(pushback) == 0xe9, "ungetwc-reread");
        fclose(pushback);
        unlink("/tmp/wide-pushback.txt");
    }

    if (!failures) {
        printf("wide PASS\n");
    }
    return failures ? 1 : 0;
}
