/*
 * Tiger Type: the shared TigerOS userspace text engine.
 *
 * Real FreeType 2.7.1 outlines, real HarfBuzz 1.4.1 shaping, ICU's UAX #9
 * bidirectional paragraph resolution and per-cluster font fallback, behind the
 * C ABI in tiger_text.h. It is a library so an application pays only for its
 * own glyph cache and faces; there is no text service to fail or to serialize
 * requests through.
 *
 * The paragraph pipeline:
 *   1. strict UTF-8 -> code points (invalid bytes become U+FFFD);
 *   2. ICU resolves the paragraph level and one bidi level per code point;
 *   3. runs are split on level, script and font coverage, with combining marks
 *      and joiners inheriting their base character's face so a cluster is never
 *      broken across faces;
 *   4. HarfBuzz shapes each run in its direction (RTL runs get `rtlm`);
 *   5. ICU's L2 reordering puts the runs in visual order;
 *   6. glyphs are emitted left to right with accumulated advances.
 *
 * Nothing here reimplements Unicode algorithms: bidi is ICU, shaping is
 * HarfBuzz, rasterisation is FreeType. Character categories (for combining-mark
 * inheritance) are ICU's.
 */

#include "tiger_text.h"
#include "tt_bidi.h"

#include <stddef.h>
#include <stdint.h>
#include <string.h>

#include <tiger/syscall.h>

#include <ft2build.h>
#include FT_FREETYPE_H
#include <hb.h>
#include <hb-ft.h>
#include <hb-ot.h>
#include <unicode/uchar.h>
#include <unicode/uversion.h>

/* One header precedes every allocation. It records the mapped base (the same as
 * the header for ordinary allocations, earlier for over-aligned ones), the page
 * count used to unmap it and the requested size. */
#define TT_TAG ((size_t)0x5449474552545854ull)
#define TT_CACHE_DEFAULT_ENTRIES 512
#define TT_CACHE_DEFAULT_BYTES (2u * 1024u * 1024u)
#define TT_CACHE_MIN_BYTES (64u * 1024u)

typedef struct {
    void *base;
    size_t pages;
    size_t bytes;
    size_t tag;
} tt_header;

static size_t tt_page_size(void)
{
    return 4096;
}

static void *tt_pages_alloc(size_t bytes, size_t *pages_out)
{
    if (bytes > (size_t)1 << 30) {
        return NULL;
    }
    size_t pages = (bytes + tt_page_size() - 1) / tt_page_size();
    if (pages > (size_t)1 << 18) {
        return NULL;
    }
    long base = tiger_syscall(TIGER_SYS_ALLOC_10, (long)pages, 0, 0, 0);
    if (base < 0) {
        return NULL;
    }
    *pages_out = pages;
    return (void *)(uintptr_t)base;
}

static void tt_pages_free(void *base, size_t pages)
{
    tiger_syscall(TIGER_SYS_FREE_15, (long)(uintptr_t)base, (long)pages, 0, 0);
}

/* malloc/free for the ported libraries. TigerOS's user allocator ABI maps and
 * unmaps pages directly, so no C library heap and no errno TLS block is needed
 * in a process that otherwise uses its own allocator. */
void *malloc(size_t size)
{
    if (size == 0) {
        size = 1;
    }
    size_t pages = 0;
    void *base = tt_pages_alloc(size + sizeof(tt_header), &pages);
    if (!base) {
        return NULL;
    }
    tt_header *header = (tt_header *)base;
    header->base = base;
    header->pages = pages;
    header->bytes = size;
    header->tag = TT_TAG;
    return (void *)(header + 1);
}

void free(void *pointer)
{
    if (!pointer) {
        return;
    }
    tt_header *header = (tt_header *)pointer - 1;
    if (header->tag != TT_TAG) {
        return;
    }
    tt_pages_free(header->base, header->pages);
}

void *realloc(void *pointer, size_t size)
{
    if (!pointer) {
        return malloc(size);
    }
    tt_header *header = (tt_header *)pointer - 1;
    size_t old = header->bytes;
    if (size <= old) {
        header->bytes = size;
        return pointer;
    }
    void *replacement = malloc(size);
    if (!replacement) {
        return NULL;
    }
    memcpy(replacement, pointer, old);
    free(pointer);
    return replacement;
}

void *calloc(size_t count, size_t size)
{
    if (count != 0 && size > ((size_t)1 << 30) / count) {
        return NULL;
    }
    size_t total = count * size;
    unsigned char *memory = malloc(total);
    if (!memory) {
        return NULL;
    }
    memset(memory, 0, total);
    return memory;
}

size_t malloc_usable_size(void *pointer)
{
    if (!pointer) {
        return 0;
    }
    tt_header *header = (tt_header *)pointer - 1;
    return header->tag == TT_TAG ? header->bytes : 0;
}

void *aligned_alloc(size_t alignment, size_t size)
{
    if (alignment < sizeof(void *) || (alignment & (alignment - 1)) != 0) {
        return NULL;
    }
    if (alignment <= 16) {
        return malloc(size);
    }
    if (size == 0) {
        size = 1;
    }
    size_t pages = 0;
    void *base = tt_pages_alloc(size + alignment + sizeof(tt_header), &pages);
    if (!base) {
        return NULL;
    }
    uintptr_t start = (uintptr_t)base + sizeof(tt_header);
    uintptr_t aligned = (start + alignment - 1) & ~(uintptr_t)(alignment - 1);
    tt_header *header = (tt_header *)(aligned - sizeof(tt_header));
    header->base = base;
    header->pages = pages;
    header->bytes = size;
    header->tag = TT_TAG;
    return (void *)aligned;
}

int posix_memalign(void **result, size_t alignment, size_t size)
{
    if (!result) {
        return 22; /* EINVAL */
    }
    *result = NULL;
    void *memory = aligned_alloc(alignment, size);
    if (!memory) {
        return 12; /* ENOMEM */
    }
    *result = memory;
    return 0;
}

void *memalign(size_t alignment, size_t size)
{
    return aligned_alloc(alignment, size);
}

/* ------------------------------------------------------------------- faces */

typedef struct {
    FT_Face face;
    hb_font_t *font;
    char name[32];
    int ascent;
    int descent;
    int line_height;
    int cap_height;
    int cell_width;
} tt_face_entry;

typedef struct {
    int used;
    int face;
    uint32_t glyph;
    int width;
    int height;
    int left;
    int top;
    unsigned char *bitmap;
    size_t bytes;
    unsigned long stamp;
} tt_cache_entry;

typedef struct {
    uint32_t glyph;
    int32_t cluster;
    int32_t advance;
    int32_t x_offset;
    int32_t y_offset;
    uint16_t face;
    uint8_t level;
} tt_staged;

/* Per-engine paragraph scratch. It is reused between rows: a full paragraph of
 * 4096 code points needs about 500 KiB, which must not live on the application's
 * 512 KiB stack. The engine is single-threaded by contract, exactly like a
 * HarfBuzz buffer. */
typedef struct {
    int start;
    int end;
    int byte_start;
    int byte_end;
    int face;
    uint8_t level;
    hb_script_t script;
    int first_glyph;
    int glyph_count;
} tt_run;

typedef struct {
    uint32_t codepoints[TT_MAX_GLYPHS];
    int32_t bytes[TT_MAX_GLYPHS + 1];
    uint8_t levels[TT_MAX_GLYPHS];
    tt_run runs[TT_MAX_GLYPHS];
    uint8_t run_levels[TT_MAX_GLYPHS];
    int run_order[TT_MAX_GLYPHS];
    int32_t cluster_values[TT_MAX_GLYPHS];
    uint8_t cluster_levels[TT_MAX_GLYPHS];
    int32_t cluster_x0[TT_MAX_GLYPHS];
    int32_t cluster_x1[TT_MAX_GLYPHS];
    tt_staged staged[TT_MAX_GLYPHS * 2];
} tt_scratch;

struct tt_engine {
    FT_Library library;
    tt_face_entry faces[TT_MAX_FACES];
    int face_count;
    int px;
    int ascent;
    int descent;
    int line_height;
    int cap_height;
    int cell_width;
    int cache_capacity;
    size_t cache_budget;
    tt_scratch *scratch;
    tt_cache_entry cache[TT_CACHE_DEFAULT_ENTRIES];
    size_t cache_bytes;
    unsigned long cache_clock;
    unsigned long cache_hits;
    unsigned long cache_misses;
    unsigned long cache_evictions;
};

static unsigned div255(unsigned value)
{
    value += 128;
    return (value + (value >> 8)) >> 8;
}

/* The same straight-alpha "over" operator tiger-gfx uses, so shaped text
 * composites identically into an opaque or translucent editor surface. */
static uint32_t blend_over(uint32_t dst, uint32_t src)
{
    unsigned sa = src >> 24;
    if (sa == 255) {
        return src;
    }
    if (sa == 0) {
        return dst;
    }
    unsigned da = dst >> 24;
    if (da == 255) {
        unsigned ia = 255 - sa;
        unsigned r = div255(((src >> 16) & 0xff) * sa + ((dst >> 16) & 0xff) * ia);
        unsigned g = div255(((src >> 8) & 0xff) * sa + ((dst >> 8) & 0xff) * ia);
        unsigned b = div255((src & 0xff) * sa + (dst & 0xff) * ia);
        return 0xff000000u | r << 16 | g << 8 | b;
    }
    if (da == 0) {
        return src;
    }
    unsigned dst_weight = div255(da * (255 - sa));
    unsigned out_a = sa + dst_weight;
    unsigned mix_r = (((src >> 16) & 0xff) * sa + ((dst >> 16) & 0xff) * dst_weight + out_a / 2) / out_a;
    unsigned mix_g = (((src >> 8) & 0xff) * sa + ((dst >> 8) & 0xff) * dst_weight + out_a / 2) / out_a;
    unsigned mix_b = ((src & 0xff) * sa + (dst & 0xff) * dst_weight + out_a / 2) / out_a;
    return out_a << 24 | mix_r << 16 | mix_g << 8 | mix_b;
}

static unsigned char *copy_bitmap(const FT_Bitmap *bitmap, int *width, int *height, size_t *bytes)
{
    if (bitmap->pixel_mode != FT_PIXEL_MODE_GRAY || bitmap->width == 0 || bitmap->rows == 0) {
        *width = 0;
        *height = 0;
        *bytes = 0;
        return NULL;
    }
    *width = (int)bitmap->width;
    *height = (int)bitmap->rows;
    *bytes = (size_t)bitmap->width * (size_t)bitmap->rows;
    unsigned char *copy = malloc(*bytes);
    if (!copy) {
        return NULL;
    }
    for (int row = 0; row < *height; row++) {
        const unsigned char *from = bitmap->buffer + (size_t)row * (size_t)bitmap->pitch;
        unsigned char *to = copy + (size_t)row * (size_t)bitmap->width;
        memcpy(to, from, (size_t)*width);
    }
    return copy;
}

static tt_cache_entry *cache_evict(tt_engine *engine)
{
    tt_cache_entry *oldest = NULL;
    for (int i = 0; i < engine->cache_capacity; i++) {
        tt_cache_entry *entry = &engine->cache[i];
        if (!entry->used) {
            continue;
        }
        if (!oldest || entry->stamp < oldest->stamp) {
            oldest = entry;
        }
    }
    if (oldest) {
        engine->cache_bytes -= oldest->bytes;
        free(oldest->bitmap);
        oldest->used = 0;
        oldest->bitmap = NULL;
        oldest->bytes = 0;
        engine->cache_evictions++;
    }
    return oldest;
}

/* Rasterises one glyph of one face, or returns the cached bitmap. */
static tt_cache_entry *glyph_cache_get(tt_engine *engine, int face, uint32_t glyph)
{
    for (int i = 0; i < engine->cache_capacity; i++) {
        tt_cache_entry *entry = &engine->cache[i];
        if (entry->used && entry->face == face && entry->glyph == glyph) {
            entry->stamp = ++engine->cache_clock;
            engine->cache_hits++;
            return entry;
        }
    }
    engine->cache_misses++;
    if (face < 0 || face >= engine->face_count) {
        return NULL;
    }
    FT_Face ft = engine->faces[face].face;
    FT_Error error = FT_Load_Glyph(ft, glyph, FT_LOAD_DEFAULT);
    if (error == 0) {
        error = FT_Render_Glyph(ft->glyph, FT_RENDER_MODE_NORMAL);
    }
    if (error != 0) {
        return NULL;
    }
    FT_GlyphSlot slot = ft->glyph;
    int width = 0;
    int height = 0;
    size_t bytes = 0;
    unsigned char *bitmap = copy_bitmap(&slot->bitmap, &width, &height, &bytes);
    if (bytes > engine->cache_budget) {
        free(bitmap);
        return NULL;
    }
    while (engine->cache_bytes + bytes > engine->cache_budget) {
        if (!cache_evict(engine)) {
            free(bitmap);
            return NULL;
        }
    }
    tt_cache_entry *entry = NULL;
    for (int i = 0; i < engine->cache_capacity; i++) {
        if (!engine->cache[i].used) {
            entry = &engine->cache[i];
            break;
        }
    }
    if (!entry) {
        entry = cache_evict(engine);
    }
    if (!entry) {
        free(bitmap);
        return NULL;
    }
    entry->used = 1;
    entry->face = face;
    entry->glyph = glyph;
    entry->width = width;
    entry->height = height;
    entry->left = slot->bitmap_left;
    entry->top = slot->bitmap_top;
    entry->bitmap = bitmap;
    entry->bytes = bytes;
    entry->stamp = ++engine->cache_clock;
    engine->cache_bytes += bytes;
    return entry;
}

static void draw_mask(const tt_cache_entry *entry, int left, int top, uint32_t *pixels, int width, int height, int stride,
                      int origin_x, int origin_y, int clip_x, int clip_y, int clip_w, int clip_h, uint32_t color)
{
    if (!entry || !entry->bitmap) {
        return;
    }
    for (int row = 0; row < entry->height; row++) {
        int by = origin_y + top + row;
        if (by < clip_y || by >= clip_y + clip_h || by < 0 || by >= height) {
            continue;
        }
        for (int col = 0; col < entry->width; col++) {
            unsigned char coverage = entry->bitmap[(size_t)row * (size_t)entry->width + (size_t)col];
            if (!coverage) {
                continue;
            }
            int bx = origin_x + left + col;
            if (bx < clip_x || bx >= clip_x + clip_w || bx < 0 || bx >= width) {
                continue;
            }
            unsigned alpha = div255((color >> 24) * coverage);
            if (!alpha) {
                continue;
            }
            uint32_t *pixel = &pixels[(size_t)by * (size_t)stride + (size_t)bx];
            *pixel = blend_over(*pixel, (color & 0x00ffffffu) | alpha << 24);
        }
    }
}

/* --------------------------------------------------------------- UTF-8 input */

/* Strict UTF-8: returns the code point and advances `*at`; an invalid byte
 * becomes U+FFFD and consumes exactly one byte, so the decoder never skips or
 * overruns. Surrogates and values above U+10FFFF are invalid. */
static uint32_t utf8_next(const unsigned char *text, int len, int *at)
{
    int i = *at;
    unsigned char lead = text[i];
    if (lead < 0x80) {
        *at = i + 1;
        return lead;
    }
    int need;
    uint32_t value;
    uint32_t minimum;
    if ((lead & 0xe0) == 0xc0) {
        need = 1;
        value = lead & 0x1f;
        minimum = 0x80;
    } else if ((lead & 0xf0) == 0xe0) {
        need = 2;
        value = lead & 0x0f;
        minimum = 0x800;
    } else if ((lead & 0xf8) == 0xf0) {
        need = 3;
        value = lead & 0x07;
        minimum = 0x10000;
    } else {
        *at = i + 1;
        return 0xfffd;
    }
    if (i + need >= len) {
        *at = i + 1;
        return 0xfffd;
    }
    for (int k = 1; k <= need; k++) {
        unsigned char next = text[i + k];
        if ((next & 0xc0) != 0x80) {
            *at = i + 1;
            return 0xfffd;
        }
        value = (value << 6) | (uint32_t)(next & 0x3f);
    }
    if (value < minimum || value > 0x10ffff || (value >= 0xd800 && value <= 0xdfff)) {
        *at = i + 1;
        return 0xfffd;
    }
    *at = i + 1 + need;
    return value;
}

static unsigned utf8_length(unsigned char lead)
{
    if (lead < 0x80) {
        return 1;
    }
    if ((lead & 0xe0) == 0xc0) {
        return 2;
    }
    if ((lead & 0xf0) == 0xe0) {
        return 3;
    }
    if ((lead & 0xf8) == 0xf0) {
        return 4;
    }
    return 1;
}

/* ------------------------------------------------------------ engine creation */

int tt_engine_create_empty(tt_engine **out, int px)
{
    if (!out) {
        return TT_ERR_ARGUMENT;
    }
    *out = NULL;
    if (px <= 0 || px > TT_MAX_PIXEL_SIZE) {
        return TT_ERR_ARGUMENT;
    }
    tt_engine *engine = calloc(1, sizeof(*engine));
    if (!engine) {
        return TT_ERR_MEMORY;
    }
    engine->scratch = calloc(1, sizeof(tt_scratch));
    if (!engine->scratch) {
        free(engine);
        return TT_ERR_MEMORY;
    }
    engine->px = px;
    engine->cache_capacity = TT_CACHE_DEFAULT_ENTRIES;
    engine->cache_budget = TT_CACHE_DEFAULT_BYTES;
    if (FT_Init_FreeType(&engine->library) != 0) {
        free(engine->scratch);
        free(engine);
        return TT_ERR_FONT;
    }
    *out = engine;
    return TT_OK;
}

static void free_face(tt_face_entry *entry)
{
    if (entry->font) {
        hb_font_destroy(entry->font);
        entry->font = NULL;
    }
    if (entry->face) {
        FT_Done_Face(entry->face);
        entry->face = NULL;
    }
}

int tt_engine_add_face(tt_engine *engine, const uint8_t *data, int size, const char *name)
{
    if (!engine || !data || size <= 0 || size > (int)TT_MAX_FONT_BYTES) {
        return TT_ERR_ARGUMENT;
    }
    if (engine->face_count >= TT_MAX_FACES) {
        return TT_ERR_TOO_LONG;
    }
    tt_face_entry *entry = &engine->faces[engine->face_count];
    memset(entry, 0, sizeof(*entry));
    FT_Error error = FT_New_Memory_Face(engine->library, data, (FT_Long)size, 0, &entry->face);
    if (error == 0) {
        error = FT_Set_Pixel_Sizes(entry->face, 0, (FT_UInt)engine->px);
    }
    if (error == 0) {
        entry->font = hb_ft_font_create(entry->face, NULL);
        if (!entry->font) {
            error = -1;
        }
    }
    if (error != 0) {
        free_face(entry);
        return error;
    }
    /* The FT funcs supply outlines; the OpenType funcs supply the advance and
     * extent metrics that GPOS mark attachment needs. */
    hb_ot_font_set_funcs(entry->font);
    hb_ft_font_set_load_flags(entry->font, FT_LOAD_DEFAULT);
    hb_font_set_scale(entry->font, engine->px * 64, engine->px * 64);

    entry->ascent = (int)((entry->face->size->metrics.ascender + 32) >> 6);
    entry->descent = (int)((-entry->face->size->metrics.descender + 32) >> 6);
    entry->line_height = (int)((entry->face->size->metrics.height + 32) >> 6);
    entry->cell_width = 0;
    if (FT_Load_Char(entry->face, 'M', FT_LOAD_DEFAULT) == 0) {
        entry->cell_width = (int)((entry->face->glyph->advance.x + 32) >> 6);
    }
    if (entry->cell_width <= 0) {
        entry->cell_width = (engine->px + 1) / 2;
    }
    if (FT_Load_Char(entry->face, 'H', FT_LOAD_DEFAULT) == 0) {
        entry->cap_height = entry->face->glyph->bitmap_top;
    }
    /* A human-readable family name from the font itself; the caller's name is a
     * fallback for formats FreeType reports without a family. */
    const char *family = entry->face->family_name;
    if (family && family[0]) {
        size_t at = 0;
        while (family[at] && at + 1 < sizeof(entry->name)) {
            entry->name[at] = family[at];
            at++;
        }
        entry->name[at] = 0;
    } else if (name) {
        size_t at = 0;
        while (name[at] && at + 1 < sizeof(entry->name)) {
            entry->name[at] = name[at];
            at++;
        }
        entry->name[at] = 0;
    } else {
        entry->name[0] = 0;
    }

    int index = engine->face_count++;
    if (index == 0) {
        engine->ascent = entry->ascent;
        engine->descent = entry->descent;
        engine->line_height = entry->line_height;
        engine->cap_height = entry->cap_height;
        engine->cell_width = entry->cell_width;
    }
    return index;
}

tt_engine *tt_engine_create(const uint8_t *data, int size, int px, int *error)
{
    if (error) {
        *error = TT_ERR_ARGUMENT;
    }
    tt_engine *engine = NULL;
    int status = tt_engine_create_empty(&engine, px);
    if (status != TT_OK) {
        if (error) {
            *error = status;
        }
        return NULL;
    }
    int face = tt_engine_add_face(engine, data, size, NULL);
    if (face < 0) {
        if (error) {
            *error = face;
        }
        tt_engine_destroy(engine);
        return NULL;
    }
    if (error) {
        *error = 0;
    }
    return engine;
}

void tt_engine_destroy(tt_engine *engine)
{
    if (!engine) {
        return;
    }
    for (int i = 0; i < engine->cache_capacity; i++) {
        if (engine->cache[i].used) {
            free(engine->cache[i].bitmap);
        }
    }
    for (int i = 0; i < engine->face_count; i++) {
        free_face(&engine->faces[i]);
    }
    if (engine->library) {
        FT_Done_FreeType(engine->library);
    }
    free(engine->scratch);
    free(engine);
}

int tt_engine_face_count(const tt_engine *engine)
{
    return engine ? engine->face_count : 0;
}

const char *tt_engine_face_name(const tt_engine *engine, int face)
{
    if (!engine || face < 0 || face >= engine->face_count) {
        return "";
    }
    return engine->faces[face].name;
}

int tt_engine_face_covers(const tt_engine *engine, int face, uint32_t codepoint)
{
    if (!engine || face < 0 || face >= engine->face_count || codepoint > 0x10ffff) {
        return 0;
    }
    return FT_Get_Char_Index(engine->faces[face].face, codepoint) != 0;
}

int tt_engine_face_for(const tt_engine *engine, uint32_t codepoint)
{
    if (!engine || engine->face_count == 0) {
        return -1;
    }
    if (tt_engine_face_covers(engine, 0, codepoint)) {
        return 0;
    }
    for (int i = 1; i < engine->face_count; i++) {
        if (tt_engine_face_covers(engine, i, codepoint)) {
            return i;
        }
    }
    return 0;
}

int tt_engine_ascent(const tt_engine *engine)
{
    return engine ? engine->ascent : 0;
}

int tt_engine_descent(const tt_engine *engine)
{
    return engine ? engine->descent : 0;
}

int tt_engine_line_height(const tt_engine *engine)
{
    return engine ? engine->line_height : 0;
}

int tt_engine_cell_width(const tt_engine *engine)
{
    return engine ? engine->cell_width : 0;
}

int tt_engine_cap_height(const tt_engine *engine)
{
    return engine ? engine->cap_height : 0;
}

void tt_engine_ft_version(const tt_engine *engine, int *major, int *minor, int *patch)
{
    FT_Int a = 0;
    FT_Int b = 0;
    FT_Int c = 0;
    if (engine && engine->library) {
        FT_Library_Version(engine->library, &a, &b, &c);
    }
    if (major) {
        *major = (int)a;
    }
    if (minor) {
        *minor = (int)b;
    }
    if (patch) {
        *patch = (int)c;
    }
}

const char *tt_engine_hb_version(void)
{
    return hb_version_string();
}

const char *tt_engine_icu_version(void)
{
    return U_ICU_VERSION;
}

void tt_engine_cache_stats(const tt_engine *engine, unsigned long *hits, unsigned long *misses, unsigned long *evictions,
                           unsigned long *bytes)
{
    if (hits) {
        *hits = engine ? engine->cache_hits : 0;
    }
    if (misses) {
        *misses = engine ? engine->cache_misses : 0;
    }
    if (evictions) {
        *evictions = engine ? engine->cache_evictions : 0;
    }
    if (bytes) {
        *bytes = engine ? (unsigned long)engine->cache_bytes : 0;
    }
}

void tt_engine_set_cache_budget(tt_engine *engine, int entries, int bytes)
{
    if (!engine) {
        return;
    }
    if (entries < 1) {
        entries = 1;
    }
    if (entries > TT_CACHE_DEFAULT_ENTRIES) {
        entries = TT_CACHE_DEFAULT_ENTRIES;
    }
    if (bytes < (int)TT_CACHE_MIN_BYTES) {
        bytes = (int)TT_CACHE_MIN_BYTES;
    }
    if (bytes > (int)TT_CACHE_DEFAULT_BYTES) {
        bytes = (int)TT_CACHE_DEFAULT_BYTES;
    }
    /* Evict everything outside the new entry window, then shrink by bytes. */
    for (int i = entries; i < engine->cache_capacity; i++) {
        if (engine->cache[i].used) {
            engine->cache_bytes -= engine->cache[i].bytes;
            free(engine->cache[i].bitmap);
            engine->cache[i].used = 0;
            engine->cache[i].bitmap = NULL;
            engine->cache[i].bytes = 0;
            engine->cache_evictions++;
        }
    }
    engine->cache_capacity = entries;
    engine->cache_budget = (size_t)bytes;
    while (engine->cache_bytes > engine->cache_budget) {
        if (!cache_evict(engine)) {
            break;
        }
    }
}

/* ------------------------------------------------------------------ shaping */

static int is_mark(uint32_t cp)
{
    int type = u_charType((UChar32)cp);
    return type == U_NON_SPACING_MARK || type == U_COMBINING_SPACING_MARK || type == U_ENCLOSING_MARK;
}

static int is_joiner(uint32_t cp)
{
    return cp == 0x200c || cp == 0x200d; /* ZWNJ, ZWJ */
}

static hb_script_t script_of(uint32_t cp)
{
    hb_unicode_funcs_t *funcs = hb_unicode_funcs_get_default();
    return funcs ? hb_unicode_script(funcs, cp) : HB_SCRIPT_UNKNOWN;
}

static int script_is_neutral(hb_script_t script)
{
    return script == HB_SCRIPT_COMMON || script == HB_SCRIPT_INHERITED || script == HB_SCRIPT_UNKNOWN;
}

int tt_engine_shape(tt_engine *engine, const char *text, int len, int base_level, tt_glyph *out, int capacity,
                    tt_shape_info *info)
{
    if (info) {
        memset(info, 0, sizeof(*info));
    }
    if (!engine || !text || len < 0 || capacity < 0 || (capacity > 0 && !out)) {
        return TT_ERR_ARGUMENT;
    }
    if (len > TT_MAX_GLYPHS * 4) {
        return TT_ERR_TOO_LONG;
    }
    if (engine->face_count == 0) {
        return TT_ERR_NO_FACE;
    }

    tt_scratch *scratch = engine->scratch;
    if (!scratch) {
        return TT_ERR_MEMORY;
    }
    uint32_t *codepoints = scratch->codepoints;
    int32_t *bytes = scratch->bytes;
    uint8_t *levels = scratch->levels;
    int count = 0;
    int at = 0;
    while (at < len) {
        if (count >= TT_MAX_GLYPHS) {
            return TT_ERR_TOO_LONG;
        }
        bytes[count] = at;
        codepoints[count] = utf8_next((const unsigned char *)text, len, &at);
        count++;
    }
    bytes[count] = len;

    int resolved_base = base_level == 1 ? 1 : 0;
    int max_level = resolved_base;
    int bidi = tt_bidi_levels(codepoints, count, base_level, levels, &resolved_base, &max_level);
    if (bidi != 0) {
        return TT_ERR_BIDI;
    }

    tt_run *runs = scratch->runs;
    int run_count = 0;
    int previous_face = 0;
    hb_script_t previous_script = HB_SCRIPT_LATIN;
    for (int i = 0; i < count; i++) {
        hb_script_t script = script_of(codepoints[i]);
        if (script_is_neutral(script)) {
            script = previous_script;
        }
        int face;
        if ((is_mark(codepoints[i]) || is_joiner(codepoints[i])) && run_count > 0) {
            /* A mark or joiner belongs to the preceding cluster: keeping it in
             * the base character's face preserves mark positioning and Arabic
             * joining instead of splitting the cluster across fonts. */
            face = previous_face;
        } else {
            face = tt_engine_face_for(engine, codepoints[i]);
        }
        int start_new = run_count == 0 || runs[run_count - 1].level != levels[i] || runs[run_count - 1].script != script ||
                        runs[run_count - 1].face != face;
        if (start_new) {
            if (run_count >= TT_MAX_GLYPHS) {
                return TT_ERR_TOO_LONG;
            }
            tt_run *run = &runs[run_count++];
            run->start = i;
            run->byte_start = bytes[i];
            run->face = face;
            run->level = levels[i];
            run->script = script;
            run->first_glyph = 0;
            run->glyph_count = 0;
        }
        runs[run_count - 1].end = i + 1;
        runs[run_count - 1].byte_end = bytes[i + 1];
        previous_face = face;
        previous_script = script;
    }

    tt_staged *staged = scratch->staged;
    int staged_count = 0;
    int staged_capacity = TT_MAX_GLYPHS * 2;

    for (int r = 0; r < run_count; r++) {
        tt_run *run = &runs[r];
        tt_face_entry *entry = &engine->faces[run->face];
        hb_buffer_t *buffer = hb_buffer_create();
        if (!buffer) {
            return TT_ERR_MEMORY;
        }
        hb_buffer_set_cluster_level(buffer, HB_BUFFER_CLUSTER_LEVEL_MONOTONE_GRAPHEMES);
        hb_buffer_add_utf8(buffer, text, len, (unsigned)run->byte_start, run->byte_end - run->byte_start);
        hb_buffer_set_direction(buffer, (run->level & 1) ? HB_DIRECTION_RTL : HB_DIRECTION_LTR);
        hb_buffer_set_script(buffer, run->script);
        hb_buffer_set_language(buffer, hb_language_get_default());
        /* `rtlm` asks the font for mirrored forms (parentheses in RTL text). */
        hb_feature_t features[1];
        unsigned feature_count = 0;
        if (run->level & 1) {
            features[0].tag = HB_TAG('r', 't', 'l', 'm');
            features[0].value = 1;
            features[0].start = 0;
            features[0].end = (unsigned)-1;
            feature_count = 1;
        }
        hb_shape(entry->font, buffer, features, feature_count);
        unsigned glyph_count = hb_buffer_get_length(buffer);
        hb_glyph_info_t *glyph_info = hb_buffer_get_glyph_infos(buffer, NULL);
        hb_glyph_position_t *positions = hb_buffer_get_glyph_positions(buffer, NULL);
        if (!glyph_info || !positions || staged_count + (int)glyph_count > staged_capacity) {
            hb_buffer_destroy(buffer);
            return TT_ERR_TOO_LONG;
        }
        run->first_glyph = staged_count;
        run->glyph_count = (int)glyph_count;
        for (unsigned g = 0; g < glyph_count; g++) {
            tt_staged *item = &staged[staged_count++];
            item->glyph = glyph_info[g].codepoint;
            item->cluster = (int32_t)glyph_info[g].cluster;
            item->advance = positions[g].x_advance;
            item->x_offset = positions[g].x_offset;
            item->y_offset = positions[g].y_offset;
            item->face = (uint16_t)run->face;
            item->level = run->level;
        }
        hb_buffer_destroy(buffer);
    }

    /* ICU reorders the runs by their levels (UAX #9 rule L2). Runs have a
     * single level each, so run granularity is exactly right here; ordering of
     * glyphs inside a run was already decided by HarfBuzz. */
    uint8_t *run_levels = scratch->run_levels;
    int *run_order = scratch->run_order;
    for (int r = 0; r < run_count; r++) {
        run_levels[r] = runs[r].level;
    }
    if (tt_bidi_reorder(run_levels, run_count, run_order) != 0) {
        return TT_ERR_BIDI;
    }

    int written = 0;
    int32_t pen = 0;
    int missing = 0;
    int32_t *cluster_values = scratch->cluster_values;
    int cluster_count = 0;
    int32_t *cluster_x0 = scratch->cluster_x0;
    int32_t *cluster_x1 = scratch->cluster_x1;

    for (int order = 0; order < run_count; order++) {
        tt_run *run = &runs[run_order[order]];
        for (int g = 0; g < run->glyph_count; g++) {
            tt_staged *item = &staged[run->first_glyph + g];
            int32_t glyph_x = pen;
            pen += item->advance;
            int visual = -1;
            for (int c = 0; c < cluster_count; c++) {
                if (cluster_values[c] == item->cluster) {
                    visual = c;
                    break;
                }
            }
            if (visual < 0 && cluster_count < TT_MAX_GLYPHS) {
                visual = cluster_count;
                cluster_values[cluster_count] = item->cluster;
                cluster_x0[cluster_count] = glyph_x;
                cluster_x1[cluster_count] = glyph_x;
                cluster_count++;
            }
            if (visual >= 0) {
                if (glyph_x + item->advance < cluster_x0[visual] || glyph_x < cluster_x0[visual]) {
                    cluster_x0[visual] = glyph_x;
                }
                if (glyph_x + item->advance > cluster_x1[visual]) {
                    cluster_x1[visual] = glyph_x + item->advance;
                }
            }
            if (written < capacity) {
                tt_glyph *target = &out[written];
                target->glyph = item->glyph;
                target->face = item->face;
                target->flags = item->glyph == 0 ? TT_GLYPH_MISSING : 0;
                target->cluster = item->cluster;
                target->advance = item->advance;
                target->x_offset = item->x_offset;
                target->y_offset = item->y_offset;
                target->x = glyph_x;
                target->visual = (int16_t)(visual < 0 ? 0 : visual);
                target->level = item->level;
                target->reserved = 0;
            }
            if (item->glyph == 0) {
                missing++;
            }
            written++;
        }
    }

    if (written > capacity) {
        if (info) {
            info->glyph_count = written;
            info->byte_length = len;
            info->base_level = resolved_base;
            info->max_level = max_level;
            info->missing = missing;
            info->runs = run_count;
        }
        return TT_ERR_TOO_LONG;
    }

    if (info) {
        info->glyph_count = written;
        info->cluster_count = cluster_count;
        info->advance = pen;
        info->ascent = engine->ascent;
        info->descent = engine->descent;
        info->line_height = engine->line_height;
        info->missing = missing;
        info->runs = run_count;
        info->base_level = resolved_base;
        info->byte_length = len;
        info->max_level = max_level;
    }
    return written;
}

/* ----------------------------------------------------------- caret mapping */

/* Finds the cluster containing `byte_index`. Writes its byte range, visual
 * index and x extent. Returns 0 when found, -1 when there are no glyphs. */
static int cluster_at(const tt_glyph *glyphs, int count, int byte_length, int byte_index, int *start, int *end,
                      int *visual, int *x0, int *x1)
{
    if (!glyphs || count <= 0) {
        return -1;
    }
    /* Cluster starts in logical order. */
    int starts[TT_MAX_GLYPHS];
    int cluster_count = 0;
    for (int i = 0; i < count; i++) {
        int found = 0;
        for (int c = 0; c < cluster_count; c++) {
            if (starts[c] == glyphs[i].cluster) {
                found = 1;
                break;
            }
        }
        if (!found && cluster_count < TT_MAX_GLYPHS) {
            starts[cluster_count++] = glyphs[i].cluster;
        }
    }
    /* Insertion sort: a paragraph has at most a few thousand clusters and this
     * keeps the mapping allocation-free. */
    for (int i = 1; i < cluster_count; i++) {
        int value = starts[i];
        int j = i - 1;
        while (j >= 0 && starts[j] > value) {
            starts[j + 1] = starts[j];
            j--;
        }
        starts[j + 1] = value;
    }
    if (cluster_count == 0) {
        return -1;
    }
    int chosen = starts[0];
    int chosen_end = byte_length;
    for (int c = 0; c < cluster_count; c++) {
        if (starts[c] <= byte_index) {
            chosen = starts[c];
            chosen_end = c + 1 < cluster_count ? starts[c + 1] : byte_length;
        }
    }
    int low = 0x7fffffff;
    int high = -0x7fffffff;
    int vis = 0;
    int level = 0;
    for (int i = 0; i < count; i++) {
        if (glyphs[i].cluster != chosen) {
            continue;
        }
        if (glyphs[i].x < low) {
            low = glyphs[i].x;
        }
        if (glyphs[i].x + glyphs[i].advance > high) {
            high = glyphs[i].x + glyphs[i].advance;
        }
        vis = glyphs[i].visual;
        level = glyphs[i].level;
    }
    if (start) {
        *start = chosen;
    }
    if (end) {
        *end = chosen_end;
    }
    if (visual) {
        *visual = vis;
    }
    if (x0) {
        *x0 = low;
    }
    if (x1) {
        *x1 = high;
    }
    (void)level;
    return 0;
}

int tt_engine_caret_x(const tt_glyph *glyphs, int count, int byte_length, int byte_index)
{
    if (!glyphs || count <= 0) {
        return 0;
    }
    if (byte_index <= 0) {
        int x0 = 0x7fffffff;
        for (int i = 0; i < count; i++) {
            if (glyphs[i].x < x0) {
                x0 = glyphs[i].x;
            }
        }
        return x0 == 0x7fffffff ? 0 : x0;
    }
    if (byte_index >= byte_length) {
        int x1 = 0;
        for (int i = 0; i < count; i++) {
            if (glyphs[i].x + glyphs[i].advance > x1) {
                x1 = glyphs[i].x + glyphs[i].advance;
            }
        }
        return x1;
    }
    int start = 0;
    int end = 0;
    int x0 = 0;
    int x1 = 0;
    int level = 0;
    if (cluster_at(glyphs, count, byte_length, byte_index, &start, &end, NULL, &x0, &x1) != 0) {
        return 0;
    }
    for (int i = 0; i < count; i++) {
        if (glyphs[i].cluster == start) {
            level = glyphs[i].level;
            break;
        }
    }
    /* In an RTL cluster the logical start is its right edge. */
    return (level & 1) ? x1 : x0;
}

int tt_engine_index_at_x(const tt_glyph *glyphs, int count, int byte_length, int x)
{
    if (!glyphs || count <= 0) {
        return 0;
    }
    int best = 0;
    int best_distance = 0x7fffffff;
    for (int i = 0; i < count; i++) {
        int low = glyphs[i].x;
        int high = glyphs[i].x + glyphs[i].advance;
        if (x < low || x >= high) {
            int distance = x < low ? low - x : x - high + 1;
            if (distance < best_distance) {
                best_distance = distance;
                best = glyphs[i].cluster;
            }
            continue;
        }
        int start = 0;
        int end = 0;
        int x0 = 0;
        int x1 = 0;
        if (cluster_at(glyphs, count, byte_length, glyphs[i].cluster, &start, &end, NULL, &x0, &x1) != 0) {
            return glyphs[i].cluster;
        }
        int mid = x0 + (x1 - x0) / 2;
        if (glyphs[i].level & 1) {
            return x < mid ? end : start;
        }
        return x < mid ? start : end;
    }
    return best;
}

int tt_engine_visual_of_byte(const tt_glyph *glyphs, int count, int byte_length, int byte_index)
{
    if (!glyphs || count <= 0) {
        return 0;
    }
    if (byte_index >= byte_length) {
        int last = 0;
        for (int i = 0; i < count; i++) {
            if (glyphs[i].visual + 1 > last) {
                last = glyphs[i].visual + 1;
            }
        }
        return last;
    }
    int visual = 0;
    if (cluster_at(glyphs, count, byte_length, byte_index, NULL, NULL, &visual, NULL, NULL) != 0) {
        return 0;
    }
    return visual;
}

int tt_engine_byte_of_visual(const tt_glyph *glyphs, int count, int byte_length, int visual)
{
    if (!glyphs || count <= 0) {
        return 0;
    }
    int best = -1;
    for (int i = 0; i < count; i++) {
        if (glyphs[i].visual == visual) {
            if (best < 0 || glyphs[i].cluster < best) {
                best = glyphs[i].cluster;
            }
        }
    }
    return best < 0 ? byte_length : best;
}

int tt_engine_cluster_end(const tt_glyph *glyphs, int count, int byte_length, int byte_index)
{
    int end = byte_length;
    if (cluster_at(glyphs, count, byte_length, byte_index, NULL, &end, NULL, NULL, NULL) != 0) {
        return byte_length;
    }
    return end;
}

/* ----------------------------------------------------------------- drawing */

int tt_engine_draw(tt_engine *engine, const tt_glyph *glyphs, int count, int pen_x, int pen_y, int cell, uint32_t *pixels,
                   int width, int height, int stride, int origin_x, int origin_y, int clip_x, int clip_y, int clip_w,
                   int clip_h, uint32_t color)
{
    if (!engine || !glyphs || count < 0 || !pixels || width <= 0 || height <= 0 || stride < width || clip_w <= 0 ||
        clip_h <= 0) {
        return TT_ERR_ARGUMENT;
    }
    for (int i = 0; i < count; i++) {
        const tt_glyph *glyph = &glyphs[i];
        tt_cache_entry *entry = glyph_cache_get(engine, glyph->face, glyph->glyph);
        if (!entry) {
            continue;
        }
        int x = cell > 0 ? pen_x + (int)glyph->visual * cell + (glyph->x_offset >> 6) : pen_x + (glyph->x >> 6) + (glyph->x_offset >> 6);
        int y = pen_y - (glyph->y_offset >> 6);
        draw_mask(entry, x + entry->left, y - entry->top, pixels, width, height, stride, origin_x, origin_y, clip_x, clip_y,
                  clip_w, clip_h, color);
    }
    return count;
}

int tt_engine_draw_grid(tt_engine *engine, const char *text, int len, uint32_t *pixels, int width, int height, int stride,
                        int origin_x, int origin_y, int clip_x, int clip_y, int clip_w, int clip_h, int x, int cell,
                        int baseline, uint32_t color)
{
    if (!engine || !text || len <= 0) {
        return -1;
    }
    tt_glyph glyphs[TT_MAX_GLYPHS];
    tt_shape_info info;
    int count = tt_engine_shape(engine, text, len, -1, glyphs, TT_MAX_GLYPHS, &info);
    if (count < 0) {
        return -1;
    }
    /* The legacy editor grid keeps its character cells: each cluster is drawn
     * at its visual cell, so a mixed-direction row appears in visual order and
     * still occupies one cell per character. */
    if (cell <= 0) {
        cell = engine->cell_width;
    }
    tt_engine_draw(engine, glyphs, count, x, baseline, cell, pixels, width, height, stride, origin_x, origin_y, clip_x,
                   clip_y, clip_w, clip_h, color);
    return count;
}
