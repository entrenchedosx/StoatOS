/*
 * Paragraph bidi levels and visual reordering, implemented by ICU's UAX #9
 * engine (ubidi) rather than by a home-grown approximation.
 *
 * ICU is asked for the paragraph embedding level and for one resolved level per
 * code point. Reordering runs is ICU's `ubidi_reorderVisual`, which applies rule
 * L2 to the levels. TigerOS therefore inherits a tested Unicode bidirectional
 * implementation; this file only adapts UTF-32 input and reports failures.
 */
#ifndef TT_BIDI_H
#define TT_BIDI_H

#include <stdint.h>

/*
 * Resolves paragraph direction and one level per code point.
 *
 * `base_level` is 0 (LTR), 1 (RTL) or -1 (first strong character, defaulting to
 * LTR). Returns 0 on success, negative on a bidi error (`resolved_base` and
 * `max_level` are then untouched).
 */
int tt_bidi_levels(const uint32_t *codepoints, int count, int base_level, uint8_t *levels, int *resolved_base,
                   int *max_level);

/*
 * Visual order of `count` items with the given levels (ICU rule L2).
 * `visual[i]` is the logical index drawn at position i, left to right.
 */
int tt_bidi_reorder(const uint8_t *levels, int count, int *visual);

#endif /* TT_BIDI_H */
