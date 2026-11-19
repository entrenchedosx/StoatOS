/*
 * TigerOS native typography demo: real FreeType 2.7.1 + HarfBuzz 1.4.1.
 *
 * The program loads scalable fonts from /usr/share/fonts/tiger, shapes UTF-8
 * with HarfBuzz and the FreeType font bridge, rasterises the resulting glyphs
 * with FreeType's smooth renderer, and composites them into a window presented
 * through the kernel's GUI syscalls. It also runs its checks headlessly
 * (`--console`) so the same code path is exercised by the runtime suite.
 *
 * No font parser is implemented here: every font byte is parsed by the ported
 * libraries.
 */

#include <dirent.h>
#include <fcntl.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <time.h>
#include <unistd.h>

#include <ft2build.h>
#include FT_FREETYPE_H
#include <hb.h>
#include <hb-ft.h>
#include <hb-ot.h>

#include <tiger/syscall.h>

#define MAX_FACES 8
#define MAX_FONT_BYTES (16u * 1024u * 1024u)
#define CACHE_MAX_ENTRIES 512
#define CACHE_MAX_BYTES (2u * 1024u * 1024u)
#define FONT_DIR "/usr/share/fonts/tiger"

#define ARGB(a, r, g, b) ((uint32_t)(a) << 24 | (uint32_t)(r) << 16 | (uint32_t)(g) << 8 | (uint32_t)(b))
#define BG ARGB(255, 14, 21, 34)
#define PANEL ARGB(255, 20, 28, 44)
#define TEXT ARGB(255, 240, 244, 250)
#define DIM ARGB(255, 145, 158, 178)
#define ACCENT ARGB(255, 94, 200, 255)
#define WARM ARGB(255, 255, 184, 107)

typedef struct {
    unsigned char *data;
    size_t size;
    FT_Face face;
    hb_font_t *hb;
    int arabic;
    char name[96];
} FontFace;

typedef struct {
    uint32_t *pixels;
    int width;
    int height;
} Canvas;

typedef struct {
    int used;
    int face;
    int px;
    uint32_t glyph;
    int width;
    int height;
    int left;
    int top;
    int advance;
    unsigned char *bitmap;
    size_t bytes;
    unsigned long stamp;
} CacheEntry;

static FT_Library ft_library;
static FontFace faces[MAX_FACES];
static int face_count;
static CacheEntry cache[CACHE_MAX_ENTRIES];
static size_t cache_bytes;
static unsigned long cache_clock;
static unsigned long cache_hits;
static unsigned long cache_misses;
static unsigned long cache_evictions;

static int failures;
static int checks;

static void check(int ok, const char *name, const char *detail)
{
    checks++;
    if (ok) {
        printf("fontdemo: PASS %s\n", name);
    } else {
        failures++;
        printf("fontdemo: FAIL %s%s%s\n", name, detail && *detail ? ": " : "", detail ? detail : "");
    }
}

static unsigned char *read_file(const char *path, size_t *out_size)
{
    int fd = open(path, O_RDONLY);
    struct stat st;
    if (fd < 0) {
        return NULL;
    }
    if (fstat(fd, &st) != 0 || st.st_size <= 0 || (uint64_t)st.st_size > MAX_FONT_BYTES) {
        close(fd);
        return NULL;
    }
    size_t size = (size_t)st.st_size;
    unsigned char *data = malloc(size);
    if (!data) {
        close(fd);
        return NULL;
    }
    size_t got = 0;
    while (got < size) {
        ssize_t n = read(fd, data + got, size - got);
        if (n <= 0) {
            break;
        }
        got += (size_t)n;
    }
    close(fd);
    if (got != size) {
        free(data);
        return NULL;
    }
    *out_size = size;
    return data;
}

static int has_suffix(const char *name, const char *suffix)
{
    size_t n = strlen(name);
    size_t s = strlen(suffix);
    return n >= s && strcmp(name + n - s, suffix) == 0;
}

static void load_faces(void)
{
    DIR *dir = opendir(FONT_DIR);
    if (!dir) {
        printf("fontdemo: cannot open %s\n", FONT_DIR);
        return;
    }
    struct dirent *entry;
    while ((entry = readdir(dir)) != NULL && face_count < MAX_FACES) {
        if (!has_suffix(entry->d_name, ".ttf") && !has_suffix(entry->d_name, ".otf")) {
            continue;
        }
        char path[160];
        int n = snprintf(path, sizeof(path), "%s/%s", FONT_DIR, entry->d_name);
        if (n <= 0 || (size_t)n >= sizeof(path)) {
            continue;
        }
        size_t size = 0;
        unsigned char *data = read_file(path, &size);
        if (!data) {
            printf("fontdemo: cannot read %s\n", path);
            continue;
        }
        FT_Face face;
        FT_Error error = FT_New_Memory_Face(ft_library, data, (FT_Long)size, 0, &face);
        if (error != 0) {
            printf("fontdemo: FreeType rejected %s (error %d)\n", entry->d_name, error);
            free(data);
            continue;
        }
        FontFace *font = &faces[face_count];
        memset(font, 0, sizeof(*font));
        font->data = data;
        font->size = size;
        font->face = face;
        font->hb = hb_ft_font_create(face, NULL);
        font->arabic = FT_Get_Char_Index(face, 0x0645) != 0;
        snprintf(font->name, sizeof(font->name), "%s", entry->d_name);
        if (font->hb) {
            /* The FT funcs supply outlines; the OpenType funcs supply the
             * advance and extent metrics that GPOS mark attachment needs. */
            hb_ot_font_set_funcs(font->hb);
            hb_ft_font_set_load_flags(font->hb, FT_LOAD_DEFAULT);
        }
        face_count++;
    }
    closedir(dir);
}

static FontFace *pick_face(uint32_t cp)
{
    FontFace *latin = NULL;
    for (int i = 0; i < face_count; i++) {
        if (FT_Get_Char_Index(faces[i].face, cp) == 0) {
            continue;
        }
        if (cp >= 0x0590 && cp <= 0x08ff) {
            if (faces[i].arabic) {
                return &faces[i];
            }
        } else if (!faces[i].arabic && !latin) {
            latin = &faces[i];
        }
    }
    if (latin) {
        return latin;
    }
    for (int i = 0; i < face_count; i++) {
        if (FT_Get_Char_Index(faces[i].face, cp) != 0) {
            return &faces[i];
        }
    }
    return face_count ? &faces[0] : NULL;
}

static FontFace *pick_named(const char *needle)
{
    for (int i = 0; i < face_count; i++) {
        if (strstr(faces[i].name, needle)) {
            return &faces[i];
        }
    }
    return NULL;
}

/* Strict UTF-8 decoder: invalid or truncated sequences become U+FFFD and
 * consume exactly one byte, so the caller never reads past `size`. */
static size_t decode_utf8(const char *text, size_t size, uint32_t *cps, unsigned *clusters, size_t capacity)
{
    size_t i = 0;
    size_t out = 0;
    while (i < size && out < capacity) {
        unsigned char b = (unsigned char)text[i];
        uint32_t cp;
        size_t need;
        if (b < 0x80) {
            cp = b;
            need = 1;
        } else if ((b & 0xe0) == 0xc0) {
            cp = b & 0x1f;
            need = 2;
        } else if ((b & 0xf0) == 0xe0) {
            cp = b & 0x0f;
            need = 3;
        } else if ((b & 0xf8) == 0xf0) {
            cp = b & 0x07;
            need = 4;
        } else {
            cps[out] = 0xfffd;
            clusters[out++] = (unsigned)i++;
            continue;
        }
        if (i + need > size) {
            cps[out] = 0xfffd;
            clusters[out++] = (unsigned)i;
            break;
        }
        int ok = 1;
        for (size_t j = 1; j < need; j++) {
            unsigned char c = (unsigned char)text[i + j];
            if ((c & 0xc0) != 0x80) {
                ok = 0;
                break;
            }
            cp = (cp << 6) | (c & 0x3f);
        }
        if (!ok || (need == 2 && cp < 0x80) || (need == 3 && cp < 0x800) || (need == 4 && cp < 0x10000) ||
            cp > 0x10ffff || (cp >= 0xd800 && cp <= 0xdfff)) {
            cps[out] = 0xfffd;
            clusters[out++] = (unsigned)i++;
            continue;
        }
        cps[out] = cp;
        clusters[out++] = (unsigned)i;
        i += need;
    }
    return out;
}

static unsigned char *copy_bitmap(const FT_Bitmap *bitmap, int *out_width, int *out_height, size_t *out_bytes)
{
    int width = (int)bitmap->width;
    int height = (int)bitmap->rows;
    *out_width = width;
    *out_height = height;
    *out_bytes = 0;
    if (width <= 0 || height <= 0) {
        return NULL;
    }
    size_t bytes = (size_t)width * (size_t)height;
    unsigned char *copy = malloc(bytes);
    if (!copy) {
        return NULL;
    }
    int pitch = bitmap->pitch;
    for (int y = 0; y < height; y++) {
        const unsigned char *row = pitch >= 0 ? bitmap->buffer + (size_t)y * (size_t)pitch
                                               : bitmap->buffer + (size_t)(height - 1 - y) * (size_t)(-pitch);
        memcpy(copy + (size_t)y * (size_t)width, row, (size_t)width);
    }
    *out_bytes = bytes;
    return copy;
}

static CacheEntry *cache_lookup(int face, int px, uint32_t glyph)
{
    for (int i = 0; i < CACHE_MAX_ENTRIES; i++) {
        CacheEntry *entry = &cache[i];
        if (entry->used && entry->face == face && entry->px == px && entry->glyph == glyph) {
            entry->stamp = ++cache_clock;
            cache_hits++;
            return entry;
        }
    }
    cache_misses++;
    return NULL;
}

static CacheEntry *cache_evict(void)
{
    CacheEntry *oldest = NULL;
    for (int i = 0; i < CACHE_MAX_ENTRIES; i++) {
        CacheEntry *entry = &cache[i];
        if (!entry->used) {
            return entry;
        }
        if (!oldest || entry->stamp < oldest->stamp) {
            oldest = entry;
        }
    }
    if (oldest) {
        cache_bytes -= oldest->bytes;
        free(oldest->bitmap);
        memset(oldest, 0, sizeof(*oldest));
        cache_evictions++;
    }
    return oldest;
}

/* Returns a cache entry for a rasterised glyph, or NULL when FreeType rejects
 * it. The entry stays valid until it is evicted or the cache is destroyed. */
static CacheEntry *glyph_cache_get(FontFace *font, int face_index, int px, uint32_t glyph)
{
    if (!font || px <= 0 || px > 512) {
        return NULL;
    }
    CacheEntry *hit = cache_lookup(face_index, px, glyph);
    if (hit) {
        return hit;
    }
    FT_Error error = FT_Set_Pixel_Sizes(font->face, 0, (FT_UInt)px);
    if (error == 0) {
        error = FT_Load_Glyph(font->face, glyph, FT_LOAD_DEFAULT);
    }
    if (error == 0) {
        error = FT_Render_Glyph(font->face->glyph, FT_RENDER_MODE_NORMAL);
    }
    if (error != 0) {
        return NULL;
    }
    FT_GlyphSlot slot = font->face->glyph;
    int width = 0;
    int height = 0;
    size_t bytes = 0;
    unsigned char *bitmap = NULL;
    if (slot->bitmap.pixel_mode == FT_PIXEL_MODE_GRAY && slot->bitmap.width && slot->bitmap.rows) {
        bitmap = copy_bitmap(&slot->bitmap, &width, &height, &bytes);
        if (!bitmap) {
            return NULL;
        }
    }
    if (bytes > CACHE_MAX_BYTES) {
        free(bitmap);
        return NULL;
    }
    while (cache_bytes + bytes > CACHE_MAX_BYTES) {
        if (!cache_evict()) {
            free(bitmap);
            return NULL;
        }
    }
    CacheEntry *entry = cache_evict();
    if (!entry) {
        free(bitmap);
        return NULL;
    }
    entry->used = 1;
    entry->face = face_index;
    entry->px = px;
    entry->glyph = glyph;
    entry->width = width;
    entry->height = height;
    entry->left = slot->bitmap_left;
    entry->top = slot->bitmap_top;
    entry->advance = slot->advance.x;
    entry->bitmap = bitmap;
    entry->bytes = bytes;
    entry->stamp = ++cache_clock;
    cache_bytes += bytes;
    return entry;
}

static void blend_pixel(Canvas *canvas, int x, int y, uint32_t color, unsigned alpha)
{
    if (!canvas || x < 0 || y < 0 || x >= canvas->width || y >= canvas->height || alpha == 0) {
        return;
    }
    uint32_t *pixel = &canvas->pixels[(size_t)y * (size_t)canvas->width + (size_t)x];
    unsigned dst = *pixel;
    unsigned a = alpha > 255 ? 255 : alpha;
    unsigned r = (((color >> 16) & 0xff) * a + ((dst >> 16) & 0xff) * (255 - a)) / 255;
    unsigned g = (((color >> 8) & 0xff) * a + ((dst >> 8) & 0xff) * (255 - a)) / 255;
    unsigned b = ((color & 0xff) * a + (dst & 0xff) * (255 - a)) / 255;
    *pixel = ARGB(255, r, g, b);
}

static void fill_rect(Canvas *canvas, int x, int y, int width, int height, uint32_t color)
{
    if (!canvas) {
        return;
    }
    int x0 = x < 0 ? 0 : x;
    int y0 = y < 0 ? 0 : y;
    int x1 = x + width > canvas->width ? canvas->width : x + width;
    int y1 = y + height > canvas->height ? canvas->height : y + height;
    for (int row = y0; row < y1; row++) {
        for (int col = x0; col < x1; col++) {
            canvas->pixels[(size_t)row * (size_t)canvas->width + (size_t)col] = color;
        }
    }
}

static hb_buffer_t *shape(FontFace *font, int px, const char *text, size_t size, int rtl, hb_script_t script,
                          const char *language, const char *feature_string)
{
    if (!font || !font->hb) {
        return NULL;
    }
    uint32_t cps[512];
    unsigned clusters[512];
    size_t count = decode_utf8(text, size, cps, clusters, 512);
    if (count == 0) {
        return NULL;
    }
    hb_buffer_t *buffer = hb_buffer_create();
    if (!buffer) {
        return NULL;
    }
    (void)clusters; /* 1.4.1 derives clusters from item_offset/item_length */
    hb_buffer_add_codepoints(buffer, cps, (int)count, 0, (int)count);
    hb_buffer_set_direction(buffer, rtl ? HB_DIRECTION_RTL : HB_DIRECTION_LTR);
    hb_buffer_set_script(buffer, script);
    hb_buffer_set_language(buffer, hb_language_from_string(language, -1));
    hb_font_set_scale(font->hb, px * 64, px * 64);
    hb_feature_t feature;
    hb_feature_t *features = NULL;
    unsigned feature_count = 0;
    if (feature_string && hb_feature_from_string(feature_string, -1, &feature)) {
        features = &feature;
        feature_count = 1;
    }
    hb_shape(font->hb, buffer, features, feature_count);
    return buffer;
}

static long draw_shaped(Canvas *canvas, FontFace *font, int px, const char *text, size_t size, int x, int baseline,
                        uint32_t color, int rtl, hb_script_t script, const char *language, int dlig, int draw)
{
    hb_buffer_t *buffer = shape(font, px, text, size, rtl, script, language, dlig ? "dlig" : NULL);
    if (!buffer) {
        return 0;
    }
    unsigned count = hb_buffer_get_length(buffer);
    hb_glyph_info_t *info = hb_buffer_get_glyph_infos(buffer, NULL);
    hb_glyph_position_t *pos = hb_buffer_get_glyph_positions(buffer, NULL);
    int64_t pen = (int64_t)x << 6;
    int face_index = (int)(font - faces);
    for (unsigned i = 0; i < count; i++) {
        uint32_t glyph = info[i].codepoint;
        int64_t gx = pen + pos[i].x_offset;
        int gy = baseline - (pos[i].y_offset >> 6);
        if (draw) {
            CacheEntry *entry = glyph_cache_get(font, face_index, px, glyph);
            if (entry && entry->bitmap) {
                int left = (int)(gx >> 6) + entry->left;
                int top = gy - entry->top;
                for (int row = 0; row < entry->height; row++) {
                    for (int col = 0; col < entry->width; col++) {
                        unsigned char alpha = entry->bitmap[(size_t)row * (size_t)entry->width + (size_t)col];
                        blend_pixel(canvas, left + col, top + row, color, alpha);
                    }
                }
            }
        }
        pen += pos[i].x_advance;
    }
    long width = (long)((pen - ((int64_t)x << 6)) >> 6);
    hb_buffer_destroy(buffer);
    return width;
}

static long draw_line(Canvas *canvas, int px, const char *text, int x, int baseline, uint32_t color, int rtl,
                      hb_script_t script, const char *language, int draw)
{
    uint32_t first = 0;
    size_t size = strlen(text);
    uint32_t cps[1];
    unsigned clusters[1];
    if (decode_utf8(text, size, cps, clusters, 1) != 0) {
        first = cps[0];
    }
    FontFace *font = pick_face(first);
    if (!font) {
        return 0;
    }
    return draw_shaped(canvas, font, px, text, size, x, baseline, color, rtl, script, language, 0, draw);
}

static void draw_demo(Canvas *canvas)
{
    fill_rect(canvas, 0, 0, canvas->width, canvas->height, BG);
    fill_rect(canvas, 20, 18, canvas->width - 40, canvas->height - 36, PANEL);
    fill_rect(canvas, 20, 18, canvas->width - 40, 2, ACCENT);

    draw_line(canvas, 34, "TigerOS Typography", 44, 76, TEXT, 0, HB_SCRIPT_LATIN, "en", 1);
    draw_line(canvas, 15, "FreeType 2.7.1  ·  HarfBuzz 1.4.1  ·  UCDN Unicode data  ·  smooth rasteriser", 46, 106,
              DIM, 0, HB_SCRIPT_LATIN, "en", 1);
    fill_rect(canvas, 44, 122, canvas->width - 88, 1, ARGB(255, 48, 60, 82));

    draw_line(canvas, 13, "LATIN  ·  KERNING, LIGATURES, COMBINING MARKS", 44, 150, ACCENT, 0, HB_SCRIPT_LATIN, "en", 1);
    draw_line(canvas, 30, "AVATAR  Typography  WAVE", 44, 196, TEXT, 0, HB_SCRIPT_LATIN, "en", 1);
    draw_line(canvas, 20, "Kerning: AV, To, Wa    Ligature: office, fjord", 44, 228, WARM, 0, HB_SCRIPT_LATIN, "en", 1);
    draw_line(canvas, 20, "Combining: e + U+0301 → é     Mark positioning is GPOS", 44, 260, DIM, 0, HB_SCRIPT_LATIN,
              "en", 1);
    fill_rect(canvas, 44, 280, canvas->width - 88, 1, ARGB(255, 48, 60, 82));

    draw_line(canvas, 13, "ARABIC  ·  JOINING, R-LIGATURES, HARAKAT", 44, 308, ACCENT, 0,
              HB_SCRIPT_LATIN, "en", 1);
    long arabic_width = draw_line(canvas, 34, "السَّلَامُ عَلَيْكُمْ", 0, 366, TEXT, 1, HB_SCRIPT_ARABIC, "ar", 0);
    draw_line(canvas, 34, "السَّلَامُ عَلَيْكُمْ", canvas->width - 44 - (int)arabic_width, 366, TEXT, 1, HB_SCRIPT_ARABIC,
              "ar", 1);
    arabic_width = draw_line(canvas, 24, "العربية تُشكَّل هنا", 0, 408, WARM, 1, HB_SCRIPT_ARABIC, "ar", 0);
    draw_line(canvas, 24, "العربية تُشكَّل هنا", canvas->width - 44 - (int)arabic_width, 408, WARM, 1,
              HB_SCRIPT_ARABIC, "ar", 1);
    fill_rect(canvas, 44, 430, canvas->width - 88, 1, ARGB(255, 48, 60, 82));

    draw_line(canvas, 13, "SHAPED LIGATURE  ·  lam + alef rlig forms", 44, 458, ACCENT, 0, HB_SCRIPT_LATIN, "en",
              1);
    draw_line(canvas, 72, "لا", 80, 540, TEXT, 1, HB_SCRIPT_ARABIC, "ar", 1);
    draw_line(canvas, 14, "HarfBuzz: two rlig glyphs, not isolated forms", 180, 512, DIM, 0, HB_SCRIPT_LATIN, "en",
              1);

    draw_line(canvas, 16, "16 px  scalable outlines", 560, 480, TEXT, 0, HB_SCRIPT_LATIN, "en", 1);
    draw_line(canvas, 22, "22 px  hinted metrics", 560, 516, TEXT, 0, HB_SCRIPT_LATIN, "en", 1);
    draw_line(canvas, 34, "34 px  smooth greyscale", 560, 560, TEXT, 0, HB_SCRIPT_LATIN, "en", 1);

    char footer[160];
    snprintf(footer, sizeof(footer), "bounded glyph cache: %lu hits, %lu misses, %lu evictions, %lu bytes",
             cache_hits, cache_misses, cache_evictions, (unsigned long)cache_bytes);
    draw_line(canvas, 13, footer, 44, canvas->height - 30, DIM, 0, HB_SCRIPT_LATIN, "en", 1);
}

static int canvas_ink(const Canvas *canvas)
{
    int ink = 0;
    for (int i = 0; i < canvas->width * canvas->height; i++) {
        if (canvas->pixels[i] != BG) {
            ink++;
        }
    }
    return ink;
}

static void test_versions(void)
{
    FT_Int major = 0;
    FT_Int minor = 0;
    FT_Int patch = 0;
    FT_Library_Version(ft_library, &major, &minor, &patch);
    char detail[64];
    snprintf(detail, sizeof(detail), "FreeType %d.%d.%d", major, minor, patch);
    check(major == 2 && minor == 7 && patch == 1, "freetype-version", detail);
    snprintf(detail, sizeof(detail), "HarfBuzz %s", hb_version_string());
    check(strcmp(hb_version_string(), "1.4.1") == 0, "harfbuzz-version", detail);
}

static void test_fonts(void)
{
    FontFace *latin = pick_named("Inter-Regular");
    FontFace *arabic = pick_named("NotoNaskhArabic");
    char detail[128];
    snprintf(detail, sizeof(detail), "faces=%d latin=%s arabic=%s", face_count, latin ? latin->name : "none",
             arabic ? arabic->name : "none");
    check(face_count >= 2 && latin && arabic, "font-load", detail);
    if (!latin || !arabic) {
        return;
    }
    check(FT_Get_Char_Index(latin->face, 'A') != 0 && FT_Get_Char_Index(arabic->face, 0x0633) != 0, "glyph-map",
          "ASCII and Arabic cmap entries");
    FT_Error error = FT_Set_Pixel_Sizes(latin->face, 0, 32);
    check(error == 0 && latin->face->size->metrics.ascender > 0 && latin->face->size->metrics.height > 0,
          "font-metrics", "32 px ascender and line height");
}

static void test_raster(void)
{
    FontFace *latin = pick_named("Inter-Regular");
    if (!latin) {
        check(0, "glyph-raster", "no Latin face");
        return;
    }
    CacheEntry *entry = glyph_cache_get(latin, (int)(latin - faces), 32, FT_Get_Char_Index(latin->face, 'A'));
    int ink = 0;
    if (entry && entry->bitmap) {
        for (size_t i = 0; i < entry->bytes; i++) {
            ink += entry->bitmap[i];
        }
    }
    char detail[96];
    snprintf(detail, sizeof(detail), "w=%d h=%d ink=%d", entry ? entry->width : 0, entry ? entry->height : 0, ink);
    check(entry && entry->width > 0 && entry->height > 0 && ink > 500, "glyph-raster", detail);
}

static void test_arabic(void)
{
    FontFace *arabic = pick_named("NotoNaskhArabic");
    if (!arabic) {
        check(0, "arabic-joining", "no Arabic face");
        return;
    }
    hb_buffer_t *buffer = shape(arabic, 36, "سلم", strlen("سلم"), 1, HB_SCRIPT_ARABIC, "ar", NULL);
    unsigned count = buffer ? hb_buffer_get_length(buffer) : 0;
    hb_glyph_info_t *info = buffer ? hb_buffer_get_glyph_infos(buffer, NULL) : NULL;
    int isolated[3];
    isolated[0] = (int)FT_Get_Char_Index(arabic->face, 0x0633);
    isolated[1] = (int)FT_Get_Char_Index(arabic->face, 0x0644);
    isolated[2] = (int)FT_Get_Char_Index(arabic->face, 0x0645);
    int differing = 0;
    for (unsigned i = 0; i < count; i++) {
        int known = 0;
        for (int j = 0; j < 3; j++) {
            if ((int)info[i].codepoint == isolated[j]) {
                known = 1;
            }
        }
        differing += !known;
    }
    char detail[160];
    snprintf(detail, sizeof(detail), "glyphs=%u positional-forms=%d ids=%u,%u,%u", count, differing,
             count > 0 ? info[0].codepoint : 0, count > 1 ? info[1].codepoint : 0, count > 2 ? info[2].codepoint : 0);
    check(count == 3 && differing >= 2, "arabic-joining", detail);
    if (buffer) {
        hb_buffer_destroy(buffer);
    }

    /* Noto Naskh represents the required lam-alef ligature with two
     * contextual `.rlig` glyphs, not one glyph. `-rlig` must produce the
     * ordinary `.fina`/`.init` pair instead, which proves the OpenType
     * feature ran rather than merely mapping the two code points. */
    buffer = shape(arabic, 56, "لا", strlen("لا"), 1, HB_SCRIPT_ARABIC, "ar", NULL);
    count = buffer ? hb_buffer_get_length(buffer) : 0;
    info = buffer ? hb_buffer_get_glyph_infos(buffer, NULL) : NULL;
    uint32_t rlig_ids[2] = {count > 0 ? info[0].codepoint : 0, count > 1 ? info[1].codepoint : 0};
    if (buffer) {
        hb_buffer_destroy(buffer);
    }
    buffer = shape(arabic, 56, "لا", strlen("لا"), 1, HB_SCRIPT_ARABIC, "ar", "-rlig");
    unsigned plain_count = count;
    count = buffer ? hb_buffer_get_length(buffer) : 0;
    info = buffer ? hb_buffer_get_glyph_infos(buffer, NULL) : NULL;
    uint32_t plain_ids[2] = {count > 0 ? info[0].codepoint : 0, count > 1 ? info[1].codepoint : 0};
    int ligature = plain_count == 2 && count == 2 && rlig_ids[0] != plain_ids[0] && rlig_ids[1] != plain_ids[1];
    snprintf(detail, sizeof(detail), "rlig ids=%u,%u off=%u,%u", rlig_ids[0], rlig_ids[1], plain_ids[0], plain_ids[1]);
    check(ligature, "arabic-ligature", detail);
    if (buffer) {
        hb_buffer_destroy(buffer);
    }

    buffer = shape(arabic, 36, "مُ", strlen("مُ"), 1, HB_SCRIPT_ARABIC, "ar", NULL);
    count = buffer ? hb_buffer_get_length(buffer) : 0;
    hb_glyph_position_t *pos = buffer ? hb_buffer_get_glyph_positions(buffer, NULL) : NULL;
    int mark_index = -1;
    for (unsigned i = 0; i < count; i++) {
        if (pos[i].x_advance == 0 && (pos[i].x_offset != 0 || pos[i].y_offset != 0)) {
            mark_index = (int)i;
        }
    }
    snprintf(detail, sizeof(detail), "glyphs=%u mark=%d offset=%d,%d", count, mark_index, mark_index >= 0 ? pos[mark_index].x_offset : 0,
             mark_index >= 0 ? pos[mark_index].y_offset : 0);
    check(count == 2 && mark_index >= 0, "arabic-marks", detail);
    if (buffer) {
        hb_buffer_destroy(buffer);
    }
}

static long shaped_width(FontFace *font, int px, const char *text, int rtl, hb_script_t script, const char *lang)
{
    hb_buffer_t *buffer = shape(font, px, text, strlen(text), rtl, script, lang, NULL);
    if (!buffer) {
        return 0;
    }
    hb_glyph_position_t *pos = hb_buffer_get_glyph_positions(buffer, NULL);
    unsigned count = hb_buffer_get_length(buffer);
    long width = 0;
    for (unsigned i = 0; i < count; i++) {
        width += pos[i].x_advance;
    }
    hb_buffer_destroy(buffer);
    return width;
}

static void test_latin_shaping(void)
{
    FontFace *latin = pick_named("Inter-Regular");
    if (!latin) {
        check(0, "kerning", "no Latin face");
        return;
    }
    long av = shaped_width(latin, 28, "AV", 0, HB_SCRIPT_LATIN, "en");
    long a = shaped_width(latin, 28, "A", 0, HB_SCRIPT_LATIN, "en");
    long v = shaped_width(latin, 28, "V", 0, HB_SCRIPT_LATIN, "en");
    char detail[96];
    snprintf(detail, sizeof(detail), "AV=%ld A+V=%ld delta=%ld", av, a + v, a + v - av);
    check(a > 0 && v > 0 && av < a + v, "kerning", detail);

    /* `q + acute` is not composed by Inter's `ccmp`, so it exercises GPOS
     * mark-to-base attachment rather than just a precomposed glyph. */
    hb_buffer_t *buffer = shape(latin, 28, "q\xCC\x81", 3, 0, HB_SCRIPT_LATIN, "en", NULL);
    unsigned count = buffer ? hb_buffer_get_length(buffer) : 0;
    hb_glyph_position_t *pos = buffer ? hb_buffer_get_glyph_positions(buffer, NULL) : NULL;
    int mark_index = -1;
    for (unsigned i = 0; i < count; i++) {
        if (pos[i].x_advance == 0 && (pos[i].x_offset != 0 || pos[i].y_offset != 0)) {
            mark_index = (int)i;
        }
    }
    snprintf(detail, sizeof(detail), "glyphs=%u mark=%d offset=%d,%d", count, mark_index, mark_index >= 0 ? pos[mark_index].x_offset : 0,
             mark_index >= 0 ? pos[mark_index].y_offset : 0);
    check(count == 2 && mark_index >= 0, "combining-mark", detail);
    if (buffer) {
        hb_buffer_destroy(buffer);
    }

    /* Inter's `dlig` turns `!?` into the single interrobang glyph U+203D.
     * Selecting the feature through HarfBuzz must change both the glyph count
     * and the glyph identity, proving the feature string reaches the shaper. */
    buffer = shape(latin, 30, "!?", 2, 0, HB_SCRIPT_LATIN, "en", NULL);
    unsigned plain_glyphs = buffer ? hb_buffer_get_length(buffer) : 0;
    uint32_t plain_glyph = 0;
    if (buffer && plain_glyphs > 0) {
        plain_glyph = hb_buffer_get_glyph_infos(buffer, NULL)[0].codepoint;
    }
    if (buffer) {
        hb_buffer_destroy(buffer);
    }
    buffer = shape(latin, 30, "!?", 2, 0, HB_SCRIPT_LATIN, "en", "dlig");
    unsigned alternate_glyphs = buffer ? hb_buffer_get_length(buffer) : 0;
    uint32_t alternate_glyph = 0;
    if (buffer && alternate_glyphs > 0) {
        alternate_glyph = hb_buffer_get_glyph_infos(buffer, NULL)[0].codepoint;
    }
    if (buffer) {
        hb_buffer_destroy(buffer);
    }
    snprintf(detail, sizeof(detail), "plain=%u glyphs=%u dlig=%u glyphs=%u", plain_glyph, plain_glyphs, alternate_glyph,
             alternate_glyphs);
    check(plain_glyphs == 2 && alternate_glyphs == 1 && plain_glyph != 0 && alternate_glyph != 0 &&
              plain_glyph != alternate_glyph,
          "opentype-feature", detail);
}

static void test_utf8(void)
{
    const char input[] = "A\xF0\x28\x8C\x28" "B";
    uint32_t cps[16];
    unsigned clusters[16];
    size_t count = decode_utf8(input, sizeof(input) - 1, cps, clusters, 16);
    int ok = count == 6 && cps[0] == 'A' && cps[1] == 0xfffd && cps[2] == '(' && cps[3] == 0xfffd && cps[4] == '(' &&
             cps[5] == 'B';
    char detail[96];
    snprintf(detail, sizeof(detail), "codepoints=%zu first-invalid=%u", count, count > 1 ? cps[1] : 0);
    check(ok, "invalid-utf8", detail);
}

static void test_malformed(void)
{
    FontFace *arabic = pick_named("NotoNaskhArabic");
    if (!arabic) {
        check(0, "malformed-font", "no Arabic face");
        return;
    }
    FT_Face face = NULL;
    FT_Error truncated = FT_New_Memory_Face(ft_library, arabic->data, 100, 0, &face);
    if (truncated == 0) {
        FT_Done_Face(face);
    }
    unsigned char *copy = malloc(arabic->size);
    if (!copy) {
        check(0, "malformed-font", "allocation failed");
        return;
    }
    memcpy(copy, arabic->data, arabic->size);
    FT_Error zeroed = FT_New_Memory_Face(ft_library, copy, 64, 0, &face);
    if (zeroed == 0) {
        FT_Done_Face(face);
    }
    /* Deterministic table-directory and outline-byte mutations. Every call must
     * return; a crash fails the whole program. */
    unsigned attempts = 0;
    unsigned rejected = 0;
    for (unsigned i = 0; i < 48; i++) {
        memcpy(copy, arabic->data, arabic->size);
        size_t at = (size_t)(i * 7919u + 11u) % arabic->size;
        copy[at] ^= (unsigned char)(0x5a + i);
        face = NULL;
        attempts++;
        if (FT_New_Memory_Face(ft_library, copy, (FT_Long)arabic->size, 0, &face) != 0) {
            rejected++;
            continue;
        }
        FT_Set_Pixel_Sizes(face, 0, 24);
        if (FT_Load_Char(face, 'A', FT_LOAD_DEFAULT) == 0) {
            FT_Render_Glyph(face->glyph, FT_RENDER_MODE_NORMAL);
        }
        FT_Done_Face(face);
    }
    free(copy);
    char detail[128];
    snprintf(detail, sizeof(detail), "truncated=%d zeroed=%d mutations=%u rejected=%u", truncated, zeroed, attempts,
             rejected);
    check(truncated != 0 && zeroed != 0 && attempts == 48, "malformed-font", detail);
}

static void test_cache(void)
{
    FontFace *latin = pick_named("Inter-Regular");
    if (!latin) {
        check(0, "glyph-cache", "no Latin face");
        return;
    }
    unsigned long hits_before = cache_hits;
    uint32_t glyph = FT_Get_Char_Index(latin->face, 'g');
    CacheEntry *first = glyph_cache_get(latin, (int)(latin - faces), 40, glyph);
    CacheEntry *second = glyph_cache_get(latin, (int)(latin - faces), 40, glyph);
    int same = first && second && first == second && first->bytes > 0;
    char detail[128];
    snprintf(detail, sizeof(detail), "hits=%lu bytes=%lu cap=%u", cache_hits - hits_before, (unsigned long)cache_bytes,
             CACHE_MAX_BYTES);
    check(same && cache_hits > hits_before && cache_bytes <= CACHE_MAX_BYTES, "glyph-cache", detail);
}

static void test_pixels(void)
{
    Canvas canvas = { malloc((size_t)960 * 600 * sizeof(uint32_t)), 960, 600 };
    if (!canvas.pixels) {
        check(0, "pixel-output", "allocation failed");
        return;
    }
    draw_demo(&canvas);
    int ink = canvas_ink(&canvas);
    /* The heading and the Arabic block must both carry ink. */
    int heading = 0;
    int arabic = 0;
    for (int y = 40; y < 90; y++) {
        for (int x = 40; x < 600; x++) {
            heading += canvas.pixels[(size_t)y * 960 + (size_t)x] != PANEL;
        }
    }
    for (int y = 330; y < 420; y++) {
        for (int x = 300; x < 916; x++) {
            arabic += canvas.pixels[(size_t)y * 960 + (size_t)x] != PANEL;
        }
    }
    char detail[128];
    snprintf(detail, sizeof(detail), "ink=%d heading=%d arabic=%d", ink, heading, arabic);
    check(ink > 20000 && heading > 500 && arabic > 200, "pixel-output", detail);
    free(canvas.pixels);
}

static int create_window(const char *title)
{
    struct {
        uint32_t width;
        uint32_t height;
        uint32_t kind;
        uint32_t flags;
        unsigned char title[96];
    } spec;
    memset(&spec, 0, sizeof(spec));
    spec.width = 960;
            spec.height = 600;
    spec.kind = 2; /* Notes: a normal client window */
    snprintf((char *)spec.title, sizeof(spec.title), "%s", title);
    return (int)tiger_syscall(16, (long)&spec, (long)sizeof(spec), 0, 0);
}

static int present_window(int handle, Canvas *canvas)
{
    struct {
        uint32_t x;
        uint32_t y;
        uint32_t w;
        uint32_t h;
        uint32_t stride;
        uint32_t format;
        uint64_t pixels;
        uint64_t byte_len;
    } spec;
    const int tile_rows = 48; /* 48 * 960 * 4 = 184,320 bytes, below the 256 KiB cap */
    for (int y = 0; y < canvas->height; y += tile_rows) {
        int rows = canvas->height - y < tile_rows ? canvas->height - y : tile_rows;
        memset(&spec, 0, sizeof(spec));
        spec.x = 0;
        spec.y = (uint32_t)y;
        spec.w = (uint32_t)canvas->width;
        spec.h = (uint32_t)rows;
        spec.stride = (uint32_t)canvas->width;
        spec.format = 1; /* ARGB8888 */
        spec.pixels = (uint64_t)(uintptr_t)(canvas->pixels + (size_t)y * (size_t)canvas->width);
        spec.byte_len = (uint64_t)rows * (uint64_t)canvas->width * 4u;
        long result = tiger_syscall(18, handle, (long)&spec, (long)sizeof(spec), 0);
        if (result != 0) {
            return (int)result;
        }
    }
    return 0;
}

static void destroy_window(int handle)
{
    tiger_syscall(17, handle, 0, 0, 0);
}

int main(int argc, char **argv)
{
    int console = argc > 1 && strcmp(argv[1], "--console") == 0;

    FT_Error error = FT_Init_FreeType(&ft_library);
    if (error != 0) {
        printf("fontdemo: FAIL freetype-init: error %d\n", error);
        printf("fontdemo: SUMMARY fail=1\n");
        return 1;
    }
    test_versions();
    load_faces();
    test_fonts();
    if (face_count == 0) {
        printf("fontdemo: SUMMARY fail=%d\n", failures);
        FT_Done_FreeType(ft_library);
        return 1;
    }
    test_raster();
    test_arabic();
    test_latin_shaping();
    test_utf8();
    test_malformed();
    test_cache();
    test_pixels();

    int handle = -1;
    Canvas canvas = { NULL, 960, 600 };
    if (!console) {
        canvas.pixels = malloc((size_t)canvas.width * canvas.height * sizeof(uint32_t));
        if (!canvas.pixels) {
            printf("fontdemo: FAIL window-canvas: allocation failed\n");
            failures++;
        } else {
            draw_demo(&canvas);
            for (int attempt = 0; attempt < 50 && handle < 0; attempt++) {
                handle = create_window("Tiger Type — FreeType + HarfBuzz");
                if (handle < 0) {
                    struct timespec pause = { 0, 100 * 1000 * 1000 };
                    nanosleep(&pause, NULL);
                }
            }
            char detail[64];
            snprintf(detail, sizeof(detail), "handle=%d", handle);
            check(handle >= 0, "window-create", detail);
            if (handle >= 0) {
                int result = present_window(handle, &canvas);
                /* A startup app can present before the desktop has attached its
                 * window; repaint after attachment so the compositor's first
                 * frame carries the shaped text rather than an empty surface. */
                for (int pass = 0; pass < 4 && result == 0; pass++) {
                    struct timespec settle = { 0, 250 * 1000 * 1000 };
                    nanosleep(&settle, NULL);
                    result = present_window(handle, &canvas);
                }
                snprintf(detail, sizeof(detail), "present=%d", result);
                check(result == 0, "window-present", detail);
                printf("fontdemo: READY\n");
                fflush(stdout);
                sleep(25);
                destroy_window(handle);
            }
            free(canvas.pixels);
        }
    }

    printf("fontdemo: cache hits=%lu misses=%lu evictions=%lu bytes=%lu\n", cache_hits, cache_misses, cache_evictions,
           (unsigned long)cache_bytes);
    for (int i = 0; i < CACHE_MAX_ENTRIES; i++) {
        free(cache[i].bitmap);
        cache[i].bitmap = NULL;
    }
    for (int i = 0; i < face_count; i++) {
        if (faces[i].hb) {
            hb_font_destroy(faces[i].hb);
        }
        if (faces[i].face) {
            FT_Done_Face(faces[i].face);
        }
        free(faces[i].data);
    }
    FT_Done_FreeType(ft_library);
    printf("fontdemo: SUMMARY checks=%d fail=%d\n", checks, failures);
    fflush(stdout);
    return failures == 0 ? 0 : 1;
}
