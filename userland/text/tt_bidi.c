/* ICU ubidi adapter: paragraph levels and L2 visual reordering. */

#include "tt_bidi.h"

#include <string.h>

#include <unicode/ubidi.h>
#include <unicode/utypes.h>

#define TT_BIDI_MAX_CODEPOINTS 4096

int tt_bidi_levels(const uint32_t *codepoints, int count, int base_level, uint8_t *levels, int *resolved_base,
                   int *max_level)
{
    if (!codepoints || !levels || count < 0 || count > TT_BIDI_MAX_CODEPOINTS) {
        return -1;
    }
    if (base_level < -1 || base_level > 1) {
        return -1;
    }
    if (count == 0) {
        if (resolved_base) {
            *resolved_base = base_level == 1 ? 1 : 0;
        }
        if (max_level) {
            *max_level = base_level == 1 ? 1 : 0;
        }
        return 0;
    }

    /* ubidi works on UTF-16. One mapping slot per UTF-16 unit records the code
     * point it came from, so the resolved level of a supplementary character
     * (two units) lands on one code point. */
    UChar text[TT_BIDI_MAX_CODEPOINTS * 2];
    int owner[TT_BIDI_MAX_CODEPOINTS * 2];
    int units = 0;
    for (int i = 0; i < count; i++) {
        uint32_t c = codepoints[i];
        if (c > 0x10ffff || (c >= 0xd800 && c <= 0xdfff)) {
            c = 0xfffd;
        }
        if (c >= 0x10000) {
            c -= 0x10000;
            text[units] = (UChar)(0xd800 + (c >> 10));
            owner[units++] = i;
            text[units] = (UChar)(0xdc00 + (c & 0x3ff));
            owner[units++] = i;
        } else {
            text[units] = (UChar)c;
            owner[units++] = i;
        }
    }

    UErrorCode error = U_ZERO_ERROR;
    UBiDi *bidi = ubidi_openSized(units, 0, &error);
    if (U_FAILURE(error) || !bidi) {
        return -2;
    }
    UBiDiLevel para = base_level < 0 ? UBIDI_DEFAULT_LTR : (UBiDiLevel)base_level;
    ubidi_setPara(bidi, text, units, para, NULL, &error);
    if (U_FAILURE(error)) {
        ubidi_close(bidi);
        return -3;
    }
    const UBiDiLevel *resolved = ubidi_getLevels(bidi, &error);
    if (U_FAILURE(error) || !resolved) {
        ubidi_close(bidi);
        return -4;
    }
    int highest = 0;
    for (int i = 0; i < count; i++) {
        levels[i] = 0;
    }
    for (int u = 0; u < units; u++) {
        int at = owner[u];
        levels[at] = (uint8_t)resolved[u];
        if (resolved[u] > highest) {
            highest = resolved[u];
        }
    }
    if (resolved_base) {
        *resolved_base = ubidi_getParaLevel(bidi) & 1;
    }
    if (max_level) {
        *max_level = highest;
    }
    ubidi_close(bidi);
    return 0;
}

int tt_bidi_reorder(const uint8_t *levels, int count, int *visual)
{
    if (!levels || !visual || count < 0 || count > TT_BIDI_MAX_CODEPOINTS) {
        return -1;
    }
    if (count == 0) {
        return 0;
    }
    UBiDiLevel copy[TT_BIDI_MAX_CODEPOINTS];
    int32_t map[TT_BIDI_MAX_CODEPOINTS];
    for (int i = 0; i < count; i++) {
        copy[i] = (UBiDiLevel)levels[i];
    }
    ubidi_reorderVisual(copy, count, map);
    for (int i = 0; i < count; i++) {
        visual[i] = (int)map[i];
    }
    return 0;
}
