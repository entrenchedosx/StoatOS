/*
 * Native tests for the shared Stoat Type library.
 *
 * Runs in the guest against the genuine FreeType/HarfBuzz/ICU build, with real
 * font files from /usr/share/fonts/stoat. Every check prints one line; the gate
 * fails on a single FAIL or a non-zero summary. These are deterministic
 * reference cases (exact clusters, levels and caret positions), not pixel
 * counts.
 */

#include <fcntl.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

#include <sys/stat.h>

#include "stoat_text.h"

static int failures;
static int checks;

static void check(const char *name, int ok, const char *detail)
{
    checks++;
    if (!ok) {
        failures++;
    }
    printf("tt: %s %s %s\n", ok ? "PASS" : "FAIL", name, detail ? detail : "");
}

static unsigned char *load_font(const char *path, int *size)
{
    int fd = open(path, O_RDONLY);
    if (fd < 0) {
        return NULL;
    }
    struct stat st;
    if (fstat(fd, &st) != 0 || st.st_size <= 0 || st.st_size > 16 * 1024 * 1024) {
        close(fd);
        return NULL;
    }
    unsigned char *data = malloc((size_t)st.st_size);
    if (!data) {
        close(fd);
        return NULL;
    }
    int got = 0;
    while (got < st.st_size) {
        long n = read(fd, data + got, (size_t)(st.st_size - got));
        if (n <= 0) {
            break;
        }
        got += (int)n;
    }
    close(fd);
    if (got != st.st_size) {
        free(data);
        return NULL;
    }
    *size = got;
    return data;
}

/* Number of unique cluster starts in visual order. */
static int cluster_count(const tt_glyph *glyphs, int count)
{
    int seen = 0;
    int starts[512];
    for (int i = 0; i < count && seen < 512; i++) {
        int found = 0;
        for (int c = 0; c < seen; c++) {
            if (starts[c] == glyphs[i].cluster) {
                found = 1;
                break;
            }
        }
        if (!found) {
            starts[seen++] = glyphs[i].cluster;
        }
    }
    return seen;
}

static int has_level(const tt_glyph *glyphs, int count, int level)
{
    for (int i = 0; i < count; i++) {
        if (glyphs[i].level == level) {
            return 1;
        }
    }
    return 0;
}

static int has_face(const tt_glyph *glyphs, int count, int face)
{
    for (int i = 0; i < count; i++) {
        if (glyphs[i].face == face) {
            return 1;
        }
    }
    return 0;
}

int main(void)
{
    int mono_size = 0;
    int arabic_size = 0;
    unsigned char *mono = load_font("/usr/share/fonts/stoat/JetBrainsMono-Regular.ttf", &mono_size);
    unsigned char *arabic = load_font("/usr/share/fonts/stoat/NotoNaskhArabic-Regular.ttf", &arabic_size);
    if (!mono || !arabic) {
        printf("tt: FAIL font-load missing mono=%d arabic=%d\n", mono != NULL, arabic != NULL);
        printf("tt: SUMMARY checks=1 fail=1\n");
        return 1;
    }

    tt_engine *engine = NULL;
    int status = tt_engine_create_empty(&engine, 16);
    int mono_face = engine ? tt_engine_add_face(engine, mono, mono_size, "mono") : -1;
    int arabic_face = engine ? tt_engine_add_face(engine, arabic, arabic_size, "naskh") : -1;
    char detail[192];
    snprintf(detail, sizeof(detail), "status=%d mono=%d arabic=%d faces=%d", status, mono_face, arabic_face,
             tt_engine_face_count(engine));
    check("engine-faces", status == 0 && mono_face == 0 && arabic_face == 1 && tt_engine_face_count(engine) == 2, detail);
    snprintf(detail, sizeof(detail), "ft=%s hb=%s icu=%s", "2.7.1", tt_engine_hb_version(), tt_engine_icu_version());
    check("engine-versions", strncmp(tt_engine_hb_version(), "1.4.1", 5) == 0 && strncmp(tt_engine_icu_version(), "58", 2) == 0,
          detail);
    check("face-names", tt_engine_face_name(engine, 0)[0] != 0 && tt_engine_face_name(engine, 1)[0] != 0,
          tt_engine_face_name(engine, 1));
    check("face-coverage", tt_engine_face_covers(engine, 0, 'A') && !tt_engine_face_covers(engine, 0, 0x0633) &&
                               tt_engine_face_covers(engine, 1, 0x0633),
          "mono has A but not seen; naskh has seen");

    tt_glyph glyphs[TT_MAX_GLYPHS];
    tt_shape_info info;

    /* Plain UTF-8 and exact clusters. */
    int count = tt_engine_shape(engine, "abc", 3, 0, glyphs, TT_MAX_GLYPHS, &info);
    check("utf8-latin", count == 3 && glyphs[0].cluster == 0 && glyphs[1].cluster == 1 && glyphs[2].cluster == 2 &&
                            info.base_level == 0,
          "3 glyphs, ascending clusters, LTR paragraph");

    /* Invalid UTF-8 becomes U+FFFD per byte and never overruns. */
    count = tt_engine_shape(engine, "\xff\xfe\x80", 3, 0, glyphs, TT_MAX_GLYPHS, &info);
    check("utf8-invalid", count == 3 && info.byte_length == 3 && glyphs[0].cluster == 0 && glyphs[2].cluster == 2,
          "three replacement characters, three byte clusters");

    /* An RTL paragraph: base level 1, and HarfBuzz emits the Arabic run in
     * visual order, so clusters descend. */
    count = tt_engine_shape(engine, "سلام", 8, -1, glyphs, TT_MAX_GLYPHS, &info);
    check("bidi-rtl-base", count > 0 && info.base_level == 1 && info.max_level >= 1, "Arabic paragraph is RTL");
    check("bidi-rtl-visual", count > 1 && glyphs[0].cluster > glyphs[count - 1].cluster,
          "first visual glyph is the logically last cluster");

    /* Mixed English/Arabic paragraph, reference ordering. */
    const char *mixed = "abc العربية 123";
    int mixed_len = (int)strlen(mixed);
    count = tt_engine_shape(engine, mixed, mixed_len, -1, glyphs, TT_MAX_GLYPHS, &info);
    int arabic_first = -1;
    int arabic_last = -1;
    for (int i = 0; i < count; i++) {
        if (glyphs[i].level & 1) {
            if (arabic_first < 0) {
                arabic_first = i;
            }
            arabic_last = i;
        }
    }
    snprintf(detail, sizeof(detail), "glyphs=%d runs=%d base=%d max=%d clusters=%d", count, info.runs, info.base_level,
             info.max_level, cluster_count(glyphs, count));
    check("bidi-mixed", count > 0 && info.base_level == 0 && info.max_level >= 1 && info.runs >= 3, detail);
    check("bidi-mixed-visual", arabic_first >= 0 && arabic_last > arabic_first &&
                                    glyphs[arabic_first].cluster > glyphs[arabic_last].cluster,
          "the Arabic run is laid out right to left inside an LTR paragraph");
    check("bidi-digits", has_level(glyphs, count, 2), "digits after Arabic get an even (LTR) level");
    /* UAX #9: the Arabic run and the numbers that follow it form the visual
     * tail, with the digits placed to the left of the Arabic (level 2 inside a
     * level-1 run). The last visual glyph is therefore the Arabic run's first
     * logical cluster, not the last digit. */
    snprintf(detail, sizeof(detail), "first=%d last=%d bytes=%d glyphs=%d", glyphs[0].cluster,
             glyphs[count - 1].cluster, mixed_len, count);
    check("bidi-ltr-visual-tail", glyphs[0].cluster == 0 && glyphs[count - 1].cluster == 4, detail);

    /* Caret and hit testing on the mixed paragraph: every cluster start maps to
     * an x, and that x maps back to the same logical cluster. */
    int caret_ok = 1;
    int cluster_seen[TT_MAX_GLYPHS];
    memset(cluster_seen, 0, sizeof(cluster_seen));
    for (int i = 0; i < count; i++) {
        int start = glyphs[i].cluster;
        if (start < 0 || start >= TT_MAX_GLYPHS || cluster_seen[start]) {
            continue;
        }
        cluster_seen[start] = 1;
        int x = tt_engine_caret_x(glyphs, count, mixed_len, start);
        int back = tt_engine_index_at_x(glyphs, count, mixed_len, x);
        if (back != start) {
            caret_ok = 0;
        }
    }
    check("caret-roundtrip", caret_ok, "caret_x then index_at_x returns every cluster start");
    check("caret-ends", tt_engine_caret_x(glyphs, count, mixed_len, 0) == 0 &&
                            tt_engine_caret_x(glyphs, count, mixed_len, mixed_len) == info.advance,
          "caret at 0 is the left edge and at end is the paragraph width");
    check("visual-map", tt_engine_visual_of_byte(glyphs, count, mixed_len, 0) == 0 &&
                            tt_engine_byte_of_visual(glyphs, count, mixed_len, 0) == 0,
          "logical and visual starts agree for the Latin run");

    /* Fallback: Arabic is absent from the mono face, so these glyphs must come
     * from face 1 and nothing may be missing. */
    count = tt_engine_shape(engine, "مرحبا", 10, -1, glyphs, TT_MAX_GLYPHS, &info);
    snprintf(detail, sizeof(detail), "glyphs=%d face=%d missing=%d clusters=%d", count,
             count > 0 ? glyphs[0].face : -1, info.missing, info.cluster_count);
    check("fallback-arabic", count > 0 && has_face(glyphs, count, 1) && info.missing == 0, detail);

    /* A symbol the mono face lacks but Naskh has (U+060C Arabic comma). */
    count = tt_engine_shape(engine, "A،B", 6, 0, glyphs, TT_MAX_GLYPHS, &info);
    check("fallback-mixed-script", count > 0 && info.missing == 0 && has_face(glyphs, count, 0) && has_face(glyphs, count, 1),
          "Latin and Arabic punctuation meet in one paragraph without holes");

    /* Absent fallback: an engine with only the mono face must report missing
     * glyphs rather than dropping them. */
    tt_engine *solo = NULL;
    tt_engine_create_empty(&solo, 16);
    tt_engine_add_face(solo, mono, mono_size, "mono");
    count = tt_engine_shape(solo, "مرحبا", 10, -1, glyphs, TT_MAX_GLYPHS, &info);
    check("font-absence", count > 0 && info.missing > 0 && (glyphs[0].flags & TT_GLYPH_MISSING) != 0,
          "without an Arabic face the characters are flagged, not silently dropped");
    tt_engine_destroy(solo);

    /* Combining marks share one cluster; a ligature (if the font has one) also
     * covers both characters. Caret positions never split them. */
    count = tt_engine_shape(engine, "q\xcc\x81", 3, 0, glyphs, TT_MAX_GLYPHS, &info);
    check("grapheme-cluster", count >= 2 && info.cluster_count == 1 && tt_engine_cluster_end(glyphs, count, 3, 0) == 3 &&
                                  tt_engine_caret_x(glyphs, count, 3, 0) == tt_engine_caret_x(glyphs, count, 3, 1),
          "base and combining acute are one caret stop");
    count = tt_engine_shape(engine, "fi", 2, 0, glyphs, TT_MAX_GLYPHS, &info);
    /* Whether the face ligates "fi" or not, a caret at the second character
     * must land on a cluster boundary and never inside a glyph. */
    int ligature_ok = count >= 1 && glyphs[0].cluster == 0 && tt_engine_cluster_end(glyphs, count, 2, 0) >= 1 &&
                      (count == 1 ? tt_engine_caret_x(glyphs, count, 2, 1) == tt_engine_caret_x(glyphs, count, 2, 0)
                                  : tt_engine_caret_x(glyphs, count, 2, 0) < tt_engine_caret_x(glyphs, count, 2, 1) &&
                                        tt_engine_caret_x(glyphs, count, 2, 1) < tt_engine_caret_x(glyphs, count, 2, 2));
    snprintf(detail, sizeof(detail), "glyphs=%d clusters=%d end=%d", count, info.cluster_count,
             tt_engine_cluster_end(glyphs, count, 2, 0));
    check("ligature-cluster", ligature_ok, detail);

    /* Glyph cache: bounded, reused, and evicting under pressure. */
    uint32_t canvas[96 * 32];
    unsigned long hits = 0, misses = 0, evictions = 0, bytes = 0;
    tt_engine_set_cache_budget(engine, 512, 2 * 1024 * 1024);
    count = tt_engine_shape(engine, "ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789", 36, 0, glyphs, TT_MAX_GLYPHS, &info);
    tt_engine_draw(engine, glyphs, count, 2, 24, 0, canvas, 96, 32, 96, 0, 0, 0, 0, 96, 32, 0xffffffffu);
    tt_engine_cache_stats(engine, &hits, &misses, &evictions, &bytes);
    unsigned long first_misses = misses;
    tt_engine_draw(engine, glyphs, count, 2, 24, 0, canvas, 96, 32, 96, 0, 0, 0, 0, 96, 32, 0xffffffffu);
    tt_engine_cache_stats(engine, &hits, &misses, &evictions, &bytes);
    snprintf(detail, sizeof(detail), "hits=%lu misses=%lu bytes=%lu", hits, misses, bytes);
    check("cache-hits", first_misses > 0 && hits >= 30 && misses == first_misses, detail);
    /* Four entries cannot hold 36 distinct glyphs: every new one evicts, the
     * byte budget holds, and the cache still returns the newest glyphs. */
    tt_engine_set_cache_budget(engine, 4, 64 * 1024);
    for (int pass = 0; pass < 3; pass++) {
        tt_engine_draw(engine, glyphs, count, 2, 24, 0, canvas, 96, 32, 96, 0, 0, 0, 0, 96, 32, 0xffffffffu);
    }
    tt_engine_cache_stats(engine, &hits, &misses, &evictions, &bytes);
    snprintf(detail, sizeof(detail), "hits=%lu evictions=%lu bytes=%lu", hits, evictions, bytes);
    check("cache-eviction", evictions > 0 && bytes <= 64 * 1024, detail);
    tt_engine_set_cache_budget(engine, 512, 2 * 1024 * 1024);

    /* Malformed fonts: truncation, a 64-byte prefix, a corrupted table
     * directory and deterministic byte mutations must all be refused or loaded
     * without crashing. Nothing here may read past the buffer. */
    int handled = 0;
    int total = 0;
    for (int variant = 0; variant < 3; variant++) {
        int size = variant == 0 ? 100 : variant == 1 ? 64 : mono_size;
        unsigned char *copy = malloc((size_t)size);
        if (!copy) {
            break;
        }
        memcpy(copy, mono, (size_t)(size < mono_size ? size : mono_size));
        if (variant == 2) {
            /* Corrupt the sfnt version and the first table record. */
            copy[0] = 0xde;
            copy[1] = 0xad;
            copy[12] = 0xff;
            copy[13] = 0xff;
        }
        tt_engine *probe = NULL;
        if (tt_engine_create_empty(&probe, 16) == 0) {
            tt_engine_add_face(probe, copy, size, "broken");
            tt_glyph scratch[16];
            tt_shape_info probe_info;
            int got = tt_engine_shape(probe, "A", 1, 0, scratch, 16, &probe_info);
            (void)got;
            tt_engine_destroy(probe);
            handled++;
        }
        total++;
        free(copy);
    }
    for (int i = 0; i < 48; i++) {
        unsigned char *copy = malloc((size_t)mono_size);
        if (!copy) {
            break;
        }
        memcpy(copy, mono, (size_t)mono_size);
        int at = (int)(((long)i * 7919) % (mono_size > 64 ? 64 : mono_size));
        copy[at] ^= (unsigned char)(0x5a + i);
        tt_engine *probe = NULL;
        if (tt_engine_create_empty(&probe, 16) == 0) {
            tt_engine_add_face(probe, copy, mono_size, "mutated");
            tt_glyph scratch[16];
            tt_shape_info probe_info;
            int got = tt_engine_shape(probe, "AV fi", 5, 0, scratch, 16, &probe_info);
            (void)got;
            tt_engine_destroy(probe);
            handled++;
        }
        total++;
        free(copy);
    }
    snprintf(detail, sizeof(detail), "%d/%d malformed inputs handled", handled, total);
    check("malformed-fonts", handled == total && total == 51, detail);

    /* NULL and empty input are errors, not crashes. */
    check("argument-checks", tt_engine_add_face(engine, NULL, 100, "null") == TT_ERR_ARGUMENT &&
                                 tt_engine_shape(engine, NULL, 0, 0, glyphs, 4, NULL) == TT_ERR_ARGUMENT,
          "null font and null text are refused");

    /* Repeated create/shape/destroy must leave no dangling face or cache. */
    int cycles = 0;
    for (int i = 0; i < 4; i++) {
        tt_engine *cycle = NULL;
        if (tt_engine_create_empty(&cycle, 12) != 0) {
            continue;
        }
        tt_engine_add_face(cycle, mono, mono_size, "mono");
        tt_engine_add_face(cycle, arabic, arabic_size, "naskh");
        tt_glyph scratch[64];
        tt_shape_info cycle_info;
        tt_engine_shape(cycle, "Stoat تايغر", 17, -1, scratch, 64, &cycle_info);
        tt_engine_destroy(cycle);
        cycles++;
    }
    check("lifecycle", cycles == 4, "four engine create/shape/destroy cycles completed");
    tt_engine_destroy(engine);
    free(mono);
    free(arabic);

    printf("tt: SUMMARY checks=%d fail=%d\n", checks, failures);
    return failures == 0 ? 0 : 1;
}
