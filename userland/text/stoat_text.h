/*
 * Stoat Type: the shared StoatOS userspace text interface.
 *
 * This header is the stable C ABI used by native applications (and by the
 * `stoat-text` Rust crate). It is a library, not a service: one process owns
 * one engine, so there is no IPC, no shared-memory lifetime and no way for a
 * font failure in one application to take down another.
 *
 * Ownership rules:
 *   - Font bytes belong to the caller and must stay alive and unchanged for as
 *     long as the face using them exists. The engine never takes ownership and
 *     never copies the file.
 *   - An engine owns its FreeType library, its faces, its HarfBuzz fonts and
 *     its glyph cache. `tt_engine_destroy` releases all of them; the caller
 *     must not use a face after that.
 *   - Shaped glyphs are written into a caller-provided array. The library never
 *     returns a pointer into its own memory, so a Rust `Vec<tt_glyph>` is enough
 *     to own a layout.
 *   - All lengths are explicit; nothing is NUL-terminated input. Text is strict
 *     UTF-8; invalid bytes become U+FFFD and never read past `len`.
 *
 * No font parsing happens in the kernel. The engine runs entirely in Ring 3.
 */
#ifndef STOAT_TEXT_H
#define STOAT_TEXT_H

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

#define TT_MAX_FACES 8
#define TT_MAX_GLYPHS 4096
#define TT_MAX_PIXEL_SIZE 512
#define TT_MAX_FONT_BYTES (16u * 1024u * 1024u)

/* One shaped glyph in visual order. */
typedef struct tt_glyph {
    uint32_t glyph; /* face-local glyph id */
    uint16_t face;  /* index into the engine's face list */
    uint16_t flags; /* TT_GLYPH_MISSING when no installed face covers it */
    int32_t cluster; /* byte offset of the cluster in the input */
    int32_t advance; /* 26.6 */
    int32_t x_offset; /* 26.6, GPOS placement */
    int32_t y_offset; /* 26.6, positive is up */
    int32_t x; /* 26.6 visual pen position for proportional layout */
    int16_t visual; /* cluster index in visual order (0 = leftmost) */
    uint8_t level; /* resolved bidi embedding level */
    uint8_t reserved;
} tt_glyph;

#define TT_GLYPH_MISSING 0x0001u

/* Summary of one shaped paragraph. */
typedef struct tt_shape_info {
    int32_t glyph_count;
    int32_t cluster_count;
    int32_t advance; /* 26.6 total width of the paragraph */
    int32_t ascent; /* px, primary face */
    int32_t descent; /* px, primary face */
    int32_t line_height; /* px, primary face */
    int32_t missing; /* glyphs with no covering face */
    int32_t runs; /* shaping runs after bidi/script/fallback segmentation */
    int32_t base_level; /* resolved paragraph level: 0 LTR, 1 RTL */
    int32_t byte_length; /* bytes of valid input consumed */
    int32_t max_level; /* highest resolved level seen (0 when empty) */
} tt_shape_info;

/* Error codes returned by the API. */
enum {
    TT_OK = 0,
    TT_ERR_ARGUMENT = -1,
    TT_ERR_FONT = -2,
    TT_ERR_MEMORY = -3,
    TT_ERR_SHAPING = -4,
    TT_ERR_TOO_LONG = -5,
    TT_ERR_NO_FACE = -6,
    TT_ERR_BIDI = -7,
};

typedef struct tt_engine tt_engine;

/* Creates an engine at `px` with no faces. `px` must be 1..TT_MAX_PIXEL_SIZE. */
int tt_engine_create_empty(tt_engine **out, int px);

/*
 * Adds an in-memory TrueType/OpenType face. Returns its index (0..TT_MAX_FACES)
 * or a negative error. The primary face (index 0) supplies the editor metrics.
 * `name` is copied (at most 31 bytes) and may be NULL.
 */
int tt_engine_add_face(tt_engine *engine, const uint8_t *data, int size, const char *name);

/*
 * Single-face constructor. On failure returns NULL and writes the FreeType
 * error (or TT_ERR_*) to `error` when non-NULL.
 */
tt_engine *tt_engine_create(const uint8_t *data, int size, int px, int *error);

void tt_engine_destroy(tt_engine *engine);

int tt_engine_face_count(const tt_engine *engine);
const char *tt_engine_face_name(const tt_engine *engine, int face);
/* Non-zero when `face` has a glyph for `codepoint`. */
int tt_engine_face_covers(const tt_engine *engine, int face, uint32_t codepoint);
int tt_engine_face_for(const tt_engine *engine, uint32_t codepoint);

int tt_engine_ascent(const tt_engine *engine);
int tt_engine_descent(const tt_engine *engine);
int tt_engine_line_height(const tt_engine *engine);

/* Advance width of 'M' in the primary face, or half the pixel size. */
int tt_engine_cell_width(const tt_engine *engine);

/* Cap height of the primary face in pixels (0 when unavailable). */
int tt_engine_cap_height(const tt_engine *engine);

void tt_engine_ft_version(const tt_engine *engine, int *major, int *minor, int *patch);
const char *tt_engine_hb_version(void);
/* ICU whose bidi implementation is linked, e.g. "58.2". */
const char *tt_engine_icu_version(void);

/*
 * Shapes one paragraph.
 *
 * `base_level` is 0 (LTR), 1 (RTL) or -1 (derive from the first strong
 * character). Bidi levels, visual ordering, script segmentation and per-cluster
 * font fallback are handled here. Up to `capacity` glyphs are written; the
 * result is in visual order and `info->glyph_count` is its length. Returns the
 * glyph count, or a negative TT_ERR_* value. `info` may be NULL.
 *
 * Clusters are byte offsets into `text`. Combining marks share their base
 * character's cluster (HarfBuzz's monotone-grapheme clustering), and a cluster
 * that no installed face covers is reported with TT_GLYPH_MISSING rather than
 * silently dropped.
 */
int tt_engine_shape(tt_engine *engine, const char *text, int len, int base_level, tt_glyph *out, int capacity, tt_shape_info *info);

/*
 * Draws a shaped paragraph into an ARGB surface.
 *
 * `pen_x`/`pen_y` are the left edge and the baseline in canvas coordinates.
 * With `cell > 0` every glyph is placed in the visual character cell of its
 * cluster (a monospace editor grid); with `cell <= 0` the shaped advances are
 * used (proportional layout). The clip rectangle and the canvas origin are
 * honoured and never exceeded. Returns the number of glyphs drawn.
 */
int tt_engine_draw(tt_engine *engine, const tt_glyph *glyphs, int count, int pen_x, int pen_y, int cell, uint32_t *pixels,
                   int width, int height, int stride, int origin_x, int origin_y, int clip_x, int clip_y, int clip_w,
                   int clip_h, uint32_t color);

/* ------------------------------------------------------------ caret mapping */

/*
 * The x position (26.6) where a caret at logical byte offset `byte_index`
 * belongs. Positions inside a ligature or a combining sequence snap to that
 * cluster's boundary, which is what a shaped-text editor can represent without
 * splitting a glyph.
 */
int tt_engine_caret_x(const tt_glyph *glyphs, int count, int byte_length, int byte_index);

/* Nearest logical byte offset for a visual x position (26.6). */
int tt_engine_index_at_x(const tt_glyph *glyphs, int count, int byte_length, int x);

/* Visual character cell (cluster order) containing a logical byte offset. */
int tt_engine_visual_of_byte(const tt_glyph *glyphs, int count, int byte_length, int byte_index);

/* Logical byte offset at the start of a visual character cell. */
int tt_engine_byte_of_visual(const tt_glyph *glyphs, int count, int byte_length, int visual);

/* Logical byte offset at the end of the cluster containing `byte_index`. */
int tt_engine_cluster_end(const tt_glyph *glyphs, int count, int byte_length, int byte_index);

/* --------------------------------------------------------------- diagnostics */

void tt_engine_cache_stats(const tt_engine *engine, unsigned long *hits, unsigned long *misses, unsigned long *evictions,
                           unsigned long *bytes);

/*
 * Bounds the glyph cache for testing and for applications with a tight memory
 * budget. `entries` is clamped to 1..512 and `bytes` to 64 KiB..2 MiB; the
 * defaults are 512 entries and 2 MiB. Shrinking evicts immediately.
 */
void tt_engine_set_cache_budget(tt_engine *engine, int entries, int bytes);

/* --------------------------------------------------- monospace compatibility */

/*
 * Shapes `text` and draws it on a character grid. Kept for the existing Notes
 * build: `x` is the left edge of the first cell, `cell` its width and
 * `baseline` the baseline. Returns the shaped glyph count or -1.
 */
int tt_engine_draw_grid(tt_engine *engine, const char *text, int len, uint32_t *pixels, int width, int height, int stride,
                        int origin_x, int origin_y, int clip_x, int clip_y, int clip_w, int clip_h, int x, int cell,
                        int baseline, uint32_t color);

#ifdef __cplusplus
}
#endif

#endif /* STOAT_TEXT_H */
