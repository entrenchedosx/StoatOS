/*
 * Stoat Type bridge: real FreeType 2.7.1 + HarfBuzz 1.4.1 for a Rust
 * application.
 *
 * Stoat Notes reads the font bytes itself through the VFS and hands them to
 * this bridge. The bridge never opens a file or parses a font itself: every
 * font byte is parsed by the ported libraries. It shapes a UTF-8 line with
 * HarfBuzz, rasterises each glyph with FreeType's smooth renderer, caches the
 * grayscale coverage and composites it into an ARGB canvas supplied by Rust.
 *
 * Notes draws on a fixed character grid, so a glyph is placed at the cell of
 * the character cluster HarfBuzz reports rather than at the accumulated
 * shaping advance. That keeps the caret, selection and hit-testing model exact
 * while still using the font's real glyphs, contextual forms, ligatures and
 * FreeType's anti-aliased outlines. Bidirectional paragraph reordering is not
 * performed; a mixed-direction line is not claimed as supported.
 */

#include <stddef.h>
#include <stdint.h>

#include <stoat/syscall.h>

#include <ft2build.h>
#include FT_FREETYPE_H
#include <hb.h>
#include <hb-ft.h>
#include <hb-ot.h>

#define TT_CACHE_ENTRIES 512
#define TT_CACHE_BYTES (2u * 1024u * 1024u)
#define TT_MAX_PIXEL_SIZE 512
/* One header precedes every returned pointer. It records the mapped base (the
 * same as the header for ordinary allocations, earlier for over-aligned ones),
 * the page count used to unmap it and the requested size. */
#define TT_TAG ((size_t)0x53544F4154545854ull)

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
    long base = stoat_syscall(STOAT_SYS_ALLOC_10, (long)pages, 0, 0, 0);
    if (base < 0) {
        return NULL;
    }
    *pages_out = pages;
    return (void *)(uintptr_t)base;
}

static void tt_pages_free(void *base, size_t pages)
{
    stoat_syscall(STOAT_SYS_FREE_15, (long)(uintptr_t)base, (long)pages, 0, 0);
}

/* malloc/free for the ported libraries. StoatOS's user allocator ABI maps and
 * unmaps pages directly, so no C library heap and no errno TLS block is needed
 * in a Rust process that otherwise uses its own allocator. */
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
    const unsigned char *from = (const unsigned char *)pointer;
    unsigned char *to = (unsigned char *)replacement;
    for (size_t i = 0; i < old; i++) {
        to[i] = from[i];
    }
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
    for (size_t i = 0; i < total; i++) {
        memory[i] = 0;
    }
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

typedef struct {
    int used;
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
    FT_Library library;
    FT_Face face;
    hb_font_t *font;
    int px;
    int ascent;
    int descent;
    int line_height;
    int cell_width;
    tt_cache_entry cache[TT_CACHE_ENTRIES];
    size_t cache_bytes;
    unsigned long cache_clock;
    unsigned long cache_hits;
    unsigned long cache_misses;
    unsigned long cache_evictions;
} tt_engine;

static unsigned div255(unsigned value)
{
    value += 128;
    return (value + (value >> 8)) >> 8;
}

/* The same straight-alpha "over" operator stoat-gfx uses, so shaped text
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
        for (int col = 0; col < *width; col++) {
            to[col] = from[col];
        }
    }
    return copy;
}

static tt_cache_entry *cache_evict(tt_engine *engine)
{
    tt_cache_entry *oldest = NULL;
    for (int i = 0; i < TT_CACHE_ENTRIES; i++) {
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

static tt_cache_entry *glyph_cache_get(tt_engine *engine, uint32_t glyph)
{
    for (int i = 0; i < TT_CACHE_ENTRIES; i++) {
        tt_cache_entry *entry = &engine->cache[i];
        if (entry->used && entry->glyph == glyph) {
            entry->stamp = ++engine->cache_clock;
            engine->cache_hits++;
            return entry;
        }
    }
    engine->cache_misses++;
    FT_Error error = FT_Load_Glyph(engine->face, glyph, FT_LOAD_DEFAULT);
    if (error == 0) {
        error = FT_Render_Glyph(engine->face->glyph, FT_RENDER_MODE_NORMAL);
    }
    if (error != 0) {
        return NULL;
    }
    FT_GlyphSlot slot = engine->face->glyph;
    int width = 0;
    int height = 0;
    size_t bytes = 0;
    unsigned char *bitmap = copy_bitmap(&slot->bitmap, &width, &height, &bytes);
    if (bytes > TT_CACHE_BYTES) {
        free(bitmap);
        return NULL;
    }
    while (engine->cache_bytes + bytes > TT_CACHE_BYTES) {
        if (!cache_evict(engine)) {
            free(bitmap);
            return NULL;
        }
    }
    tt_cache_entry *entry = NULL;
    for (int i = 0; i < TT_CACHE_ENTRIES; i++) {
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

static void draw_mask(tt_engine *engine, const tt_cache_entry *entry, int left, int top, uint32_t *pixels, int width, int height,
                      int stride, int origin_x, int origin_y, int clip_x, int clip_y, int clip_w, int clip_h, uint32_t color)
{
    if (!entry->bitmap) {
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

tt_engine *tt_engine_create(const unsigned char *data, int size, int px, int *error)
{
    if (error) {
        *error = -1;
    }
    if (!data || size <= 0 || px <= 0 || px > TT_MAX_PIXEL_SIZE) {
        return NULL;
    }
    tt_engine *engine = calloc(1, sizeof(*engine));
    if (!engine) {
        return NULL;
    }
    engine->px = px;
    FT_Error ft_error = FT_Init_FreeType(&engine->library);
    if (ft_error == 0) {
        ft_error = FT_New_Memory_Face(engine->library, data, (FT_Long)size, 0, &engine->face);
    }
    if (ft_error == 0) {
        ft_error = FT_Set_Pixel_Sizes(engine->face, 0, (FT_UInt)px);
    }
    if (ft_error == 0) {
        engine->font = hb_ft_font_create(engine->face, NULL);
        if (!engine->font) {
            ft_error = -1;
        }
    }
    if (ft_error != 0) {
        if (error) {
            *error = ft_error;
        }
        if (engine->font) {
            hb_font_destroy(engine->font);
        }
        if (engine->face) {
            FT_Done_Face(engine->face);
        }
        if (engine->library) {
            FT_Done_FreeType(engine->library);
        }
        free(engine);
        return NULL;
    }
    /* The FT funcs supply outlines; the OpenType funcs supply the advance and
     * extent metrics that GPOS mark attachment needs. */
    hb_ot_font_set_funcs(engine->font);
    hb_ft_font_set_load_flags(engine->font, FT_LOAD_DEFAULT);
    hb_font_set_scale(engine->font, px * 64, px * 64);

    engine->ascent = (int)((engine->face->size->metrics.ascender + 32) >> 6);
    engine->descent = (int)((-engine->face->size->metrics.descender + 32) >> 6);
    engine->line_height = (int)((engine->face->size->metrics.height + 32) >> 6);
    engine->cell_width = 0;
    if (FT_Load_Char(engine->face, 'M', FT_LOAD_DEFAULT) == 0) {
        engine->cell_width = (int)((engine->face->glyph->advance.x + 32) >> 6);
    }
    if (engine->cell_width <= 0) {
        engine->cell_width = (px + 1) / 2;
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
    for (int i = 0; i < TT_CACHE_ENTRIES; i++) {
        if (engine->cache[i].used) {
            free(engine->cache[i].bitmap);
        }
    }
    if (engine->font) {
        hb_font_destroy(engine->font);
    }
    if (engine->face) {
        FT_Done_Face(engine->face);
    }
    if (engine->library) {
        FT_Done_FreeType(engine->library);
    }
    free(engine);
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

/* Shapes and draws one line on the editor grid. `x` is the left edge of the
 * first character cell and `cell` its width; a glyph is placed in the cell of
 * its cluster. Returns the number of shaped glyphs, or -1 when shaping failed.
 * Text must be valid UTF-8 (it comes from a Rust &str). */
int tt_engine_draw_grid(tt_engine *engine, const char *text, int len, uint32_t *pixels, int width, int height, int stride,
                        int origin_x, int origin_y, int clip_x, int clip_y, int clip_w, int clip_h, int x, int cell, int baseline,
                        uint32_t color)
{
    if (!engine || !text || len <= 0 || !pixels || width <= 0 || height <= 0 || stride < width || clip_w <= 0 || clip_h <= 0) {
        return -1;
    }
    if (cell <= 0) {
        cell = engine->cell_width;
    }
    hb_buffer_t *buffer = hb_buffer_create();
    if (!buffer) {
        return -1;
    }
    hb_buffer_add_utf8(buffer, text, len, 0, len);
    hb_buffer_set_direction(buffer, HB_DIRECTION_LTR);
    hb_buffer_guess_segment_properties(buffer);
    hb_shape(engine->font, buffer, NULL, 0);
    unsigned count = hb_buffer_get_length(buffer);
    hb_glyph_info_t *info = hb_buffer_get_glyph_infos(buffer, NULL);
    hb_glyph_position_t *positions = hb_buffer_get_glyph_positions(buffer, NULL);

    /* HarfBuzz clusters are byte offsets. Walk the UTF-8 text once to map each
     * monotonic cluster to its character column. */
    unsigned byte = 0;
    unsigned column = 0;
    for (unsigned i = 0; i < count; i++) {
        unsigned cluster = info[i].cluster;
        while (byte < cluster && byte < (unsigned)len) {
            byte += utf8_length((unsigned char)text[byte]);
            column++;
        }
        int pen_x = x + (int)column * cell + (positions[i].x_offset >> 6);
        int pen_y = baseline - (positions[i].y_offset >> 6);
        tt_cache_entry *entry = glyph_cache_get(engine, info[i].codepoint);
        if (entry) {
            draw_mask(engine, entry, pen_x, pen_y, pixels, width, height, stride, origin_x, origin_y, clip_x, clip_y, clip_w, clip_h, color);
        }
    }
    hb_buffer_destroy(buffer);
    return (int)count;
}

void tt_engine_cache_stats(const tt_engine *engine, unsigned long *hits, unsigned long *misses, unsigned long *evictions, unsigned long *bytes)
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
