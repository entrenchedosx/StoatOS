/* Acceptance program for the genuine Mozilla XPCOM string layer built for
 * TigerOS from the pinned Gecko source tree (xpcom/string plus the mfbt,
 * mozalloc and mozglue units it references).
 *
 * Every check calls real Mozilla code: nsTSubstring's storage and encoding
 * conversions, nsTextFormatter's own printf implementation, and nsTArray from
 * xpcom/ds. Nothing here reimplements UTF-8/UTF-16 handling. Expected values
 * are the XPCOM API contracts, cross-checked against Gecko's own unit tests
 * where they exist.
 *
 * Output is parsed by `cargo xtask xpcom-string`: XPCOM-PASS/XPCOM-FAIL lines
 * and a final XPCOM-DONE with the totals.
 */
// tiger-stack: 256
#include <stdint.h>
#include <stdio.h>
#include <string.h>

#include "nsReadableUtils.h"
#include "nsString.h"
#include "nsTArray.h"
#include "nsTextFormatter.h"

static int g_pass = 0;
static int g_fail = 0;

static void check(const char *name, bool ok)
{
    if (ok) {
        printf("XPCOM-PASS %s\n", name);
        g_pass++;
    } else {
        printf("XPCOM-FAIL %s\n", name);
        g_fail++;
    }
}

static bool equals_ascii(const nsAString &value, const char *expected)
{
    NS_ConvertASCIItoUTF16 want(expected);
    return value.Equals(want);
}

int main(void)
{
    printf("xpcom-string-test: Mozilla XPCOM string layer\n");

    /* nsTSubstring storage, literals and appends. */
    {
        nsString value;
        value.AssignLiteral(u"TigerOS");
        value.Append(u' ');
        value.AppendLiteral(u"Gecko");
        check("literal-assign-and-append",
              value.Length() == 13 && value.CharAt(0) == u'T' && value.CharAt(12) == u'o' &&
                  equals_ascii(value, "TigerOS Gecko"));
        value.SetLength(7);
        check("truncate-and-set-length", value.Length() == 7 && equals_ascii(value, "TigerOS"));
    }

    /* AppendInt goes through nsTSubstring's integer formatting. */
    {
        nsAutoString value;
        value.AssignLiteral(u"n=");
        value.AppendInt(-42);
        value.AppendLiteral(u"|");
        value.AppendInt(255, 16);
        check("append-int-decimal-and-hex", equals_ascii(value, "n=-42|ff"));
    }

    /* UTF-8 to UTF-16: BMP text, a two-byte sequence and an astral character
     * that must become a surrogate pair. These constructors call the Rust
     * nsstring bridge, not a C++ fallback. */
    {
        NS_ConvertUTF8toUTF16 bmp("Gr\xC3\xBC\xC3\x9F" "e");
        check("utf8-to-utf16-bmp",
              bmp.Length() == 5 && bmp.CharAt(0) == u'G' && bmp.CharAt(2) == 0x00FC &&
                  bmp.CharAt(3) == 0x00DF && bmp.CharAt(4) == u'e');

        NS_ConvertUTF8toUTF16 tiger("\xF0\x9F\x90\xAF");
        check("utf8-to-utf16-surrogate-pair",
              tiger.Length() == 2 && tiger.CharAt(0) == 0xD83D && tiger.CharAt(1) == 0xDC2F);
    }

    /* UTF-16 to UTF-8, including an astral character and a round trip. */
    {
        NS_ConvertUTF16toUTF8 tiger(u"\U0001F42F");
        check("utf16-to-utf8-astral", tiger.Length() == 4 && memcmp(tiger.get(), "\xF0\x9F\x90\xAF", 4) == 0);

        nsString mixed;
        mixed.AssignLiteral(u"A\u00E9\U0001F42F");
        NS_ConvertUTF16toUTF8 encoded(mixed);
        const char expected[] = "A\xC3\xA9\xF0\x9F\x90\xAF";
        check("utf16-to-utf8-mixed", encoded.Length() == sizeof(expected) - 1 && memcmp(encoded.get(), expected, sizeof(expected) - 1) == 0);

        nsAutoString round;
        CopyUTF8toUTF16(encoded, round);
        check("utf8-roundtrip", round.Equals(mixed));
    }

    /* Malformed input is replaced with U+FFFD, as Gecko documents. */
    {
        const char bad[] = {'A', (char)0xFF, 'B'};
        NS_ConvertUTF8toUTF16 lossy(bad, sizeof(bad));
        check("invalid-utf8-becomes-replacement",
              lossy.Length() == 3 && lossy.CharAt(0) == u'A' && lossy.CharAt(1) == 0xFFFD && lossy.CharAt(2) == u'B');

        const char truncated[] = {(char)0xE2, (char)0x82};
        NS_ConvertUTF8toUTF16 cut(truncated, sizeof(truncated));
        check("truncated-utf8-becomes-replacement", cut.Length() == 1 && cut.CharAt(0) == 0xFFFD);
    }

    /* AppendUTF16toUTF8 writes the UTF-8 encoding into an nsACString. */
    {
        nsAutoCString bytes;
        AppendUTF16toUTF8(NS_ConvertASCIItoUTF16("x"), bytes);
        nsString tiger;
        tiger.AssignLiteral(u"\U0001F42F");
        AppendUTF16toUTF8(tiger, bytes);
        check("append-utf16-to-utf8", bytes.Length() == 5 && memcmp(bytes.get(), "x\xF0\x9F\x90\xAF", 5) == 0);
    }

    /* nsTextFormatter is Mozilla's own printf implementation, not libc's. */
    {
        nsString out;
        nsTextFormatter::ssprintf(out, u"%s=%d (%.2f)", "pi", 42, 3.14159);
        check("formatter-string-int-double", equals_ascii(out, "pi=42 (3.14)"));

        /* nsTextFormatter parses a leading digit before flags. `%04x`
         * therefore consumes the `0` as part of the width and space-pads,
         * while `%+04x` reaches the flag parser and zero-pads. Both are
         * Mozilla's behaviour and are asserted as such. */
        nsTextFormatter::ssprintf(out, u"%04x|%+04x|%8s|%-4d|", 255u, 255u, "ab", 7);
        check("formatter-width-flags-and-leading-zero", equals_ascii(out, "  ff|00ff|      ab|7   |"));

        nsTextFormatter::ssprintf(out, u"[%S]", u"\U0001F42F");
        check("formatter-utf16-string",
              out.Length() == 4 && out.CharAt(0) == u'[' && out.CharAt(1) == 0xD83D &&
                  out.CharAt(2) == 0xDC2F && out.CharAt(3) == u']');

        char16_t buffer[32];
        uint32_t written = nsTextFormatter::snprintf(buffer, 32, u"%llu", 18446744073709551615ULL);
        check("formatter-64-bit-integer", written == 20 && buffer[0] == u'1' && buffer[19] == u'5' && buffer[20] == 0);
    }

    /* Copy-on-write: a copy must not observe later writes to the original. */
    {
        nsString original;
        original.AssignLiteral(u"share");
        nsString copy(original);
        copy.AppendLiteral(u"!");
        check("copy-on-write-isolation", equals_ascii(original, "share") && equals_ascii(copy, "share!"));
    }

    /* Substrings, replacement and whitespace compression. */
    {
        nsString text;
        text.AssignLiteral(u"abcabc");
        text.ReplaceLiteral(1, 3, u"XY");
        check("replace-literal", equals_ascii(text, "aXYbc"));

        nsString spaced;
        spaced.AssignLiteral(u"  \t padded  \n");
        spaced.CompressWhitespace(true, true);
        check("compress-whitespace", equals_ascii(spaced, "padded"));
    }

    /* nsDependentCString and the case-insensitive comparator. */
    {
        nsDependentCString text("hello world");
        check("dependent-cstring-find", text.Find("world") == 6 && text.RFind("o") == 7);

        nsDependentCString upper("Tiger");
        nsDependentCString lower("tiger");
        nsDependentCString alpha("Alpha");
        nsDependentCString bravo("Bravo");
        bool equal = upper.Equals(lower, nsCaseInsensitiveCStringComparator);
        bool ordered = nsCaseInsensitiveCStringComparator(alpha.get(), bravo.get(), alpha.Length(), bravo.Length()) < 0;
        check("case-insensitive-compare", equal && ordered);
    }

    /* nsTArray from xpcom/ds, including its sort. */
    {
        nsTArray<int32_t> values;
        values.AppendElement(3);
        values.AppendElement(1);
        values.InsertElementAt(0, 1);
        values.AppendElement(2);
        bool stored = values.Length() == 4 && values[0] == 1 && values[1] == 3;
        values.Sort();
        bool sorted = values.Length() == 4 && values[0] == 1 && values[1] == 1 && values[2] == 2 && values[3] == 3;
        values.RemoveElementAt(0);
        check("tarray-storage-sort-remove",
              stored && sorted && values.Length() == 3 && values[0] == 1 && values[1] == 2 && values[2] == 3);
    }

    printf("XPCOM-DONE pass=%d fail=%d\n", g_pass, g_fail);
    return g_fail == 0 ? 0 : 1;
}
