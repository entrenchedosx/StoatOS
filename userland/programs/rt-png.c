/* libpng as vendored by the Firefox source tree, running as a StoatOS guest
 * process: encode a real PNG, decode it back and compare every pixel, then feed
 * libpng truncated and corrupted files and require its own setjmp error path to
 * refuse them without taking the process down. */
// stoat-stack: 512
#include <png.h>
#include <setjmp.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>
#include "../rt/rt.h"

#define WIDTH 64
#define HEIGHT 48
#define CHANNELS 3

static const char *const REAL_PATH = "/tmp/rt-png.png";
static const char *const TRUNCATED_PATH = "/tmp/rt-png-truncated.png";
static const char *const CORRUPT_PATH = "/tmp/rt-png-corrupt.png";
static const char *const GARBAGE_PATH = "/tmp/rt-png-garbage.png";

static void expected_pixels(unsigned char *pixels)
{
    for (int y = 0; y < HEIGHT; y++) {
        for (int x = 0; x < WIDTH; x++) {
            unsigned char *at = pixels + (y * WIDTH + x) * CHANNELS;
            at[0] = (unsigned char)(x * 4 + y);
            at[1] = (unsigned char)(y * 5 + 7);
            at[2] = (unsigned char)(x ^ y);
        }
    }
}

static int write_png(const char *path)
{
    unsigned char pixels[WIDTH * HEIGHT * CHANNELS];
    expected_pixels(pixels);
    FILE *file = fopen(path, "wb");
    if (!file) {
        return 0;
    }
    png_structp png = png_create_write_struct(PNG_LIBPNG_VER_STRING, NULL, NULL, NULL);
    png_infop info = png ? png_create_info_struct(png) : NULL;
    if (!png || !info) {
        png_destroy_write_struct(&png, &info);
        fclose(file);
        return 0;
    }
    if (setjmp(png_jmpbuf(png))) {
        png_destroy_write_struct(&png, &info);
        fclose(file);
        return 0;
    }
    png_init_io(png, file);
    png_set_IHDR(png, info, WIDTH, HEIGHT, 8, PNG_COLOR_TYPE_RGB, PNG_INTERLACE_NONE, PNG_COMPRESSION_TYPE_DEFAULT,
                 PNG_FILTER_TYPE_DEFAULT);
    png_write_info(png, info);
    for (int y = 0; y < HEIGHT; y++) {
        png_write_row(png, pixels + y * WIDTH * CHANNELS);
    }
    png_write_end(png, NULL);
    png_destroy_write_struct(&png, &info);
    return fclose(file) == 0;
}

/* Reads the file and requires the exact header and, when asked, the exact
 * pixels. A libpng error is reported through setjmp and turns into 0; nothing
 * here catches or hides it. */
static int read_png(const char *path, int compare_pixels, int *header_ok, int *pixels_ok)
{
    *header_ok = 0;
    *pixels_ok = 0;
    FILE *file = fopen(path, "rb");
    if (!file) {
        return 0;
    }
    png_structp png = png_create_read_struct(PNG_LIBPNG_VER_STRING, NULL, NULL, NULL);
    png_infop info = png ? png_create_info_struct(png) : NULL;
    if (!png || !info) {
        png_destroy_read_struct(&png, &info, NULL);
        fclose(file);
        return 0;
    }
    unsigned char *pixels = malloc(WIDTH * HEIGHT * CHANNELS);
    png_bytep rows[HEIGHT];
    if (!pixels) {
        png_destroy_read_struct(&png, &info, NULL);
        fclose(file);
        return 0;
    }
    for (int y = 0; y < HEIGHT; y++) {
        rows[y] = pixels + y * WIDTH * CHANNELS;
    }
    if (setjmp(png_jmpbuf(png))) {
        free(pixels);
        png_destroy_read_struct(&png, &info, NULL);
        fclose(file);
        return 0;
    }
    png_init_io(png, file);
    png_read_info(png, info);
    png_uint_32 width = 0, height = 0;
    int depth = 0, color = 0;
    png_get_IHDR(png, info, &width, &height, &depth, &color, NULL, NULL, NULL);
    *header_ok = width == WIDTH && height == HEIGHT && depth == 8 && color == PNG_COLOR_TYPE_RGB;
    png_read_image(png, rows);
    png_read_end(png, NULL);
    unsigned char expected[WIDTH * HEIGHT * CHANNELS];
    expected_pixels(expected);
    *pixels_ok = !compare_pixels || memcmp(pixels, expected, sizeof expected) == 0;
    free(pixels);
    png_destroy_read_struct(&png, &info, NULL);
    return fclose(file) == 0;
}

/* Copies at most `limit` bytes, so a half-written PNG is still a valid file of
 * the requested length. */
static int copy_prefix(const char *source_path, const char *target_path, size_t limit)
{
    FILE *source = fopen(source_path, "rb");
    if (!source) {
        return 0;
    }
    unsigned char buffer[8192];
    size_t total = 0;
    size_t read;
    FILE *target = fopen(target_path, "wb");
    if (!target) {
        fclose(source);
        return 0;
    }
    while (total < limit && (read = fread(buffer, 1, sizeof buffer, source)) > 0) {
        size_t keep = read < limit - total ? read : limit - total;
        if (fwrite(buffer, 1, keep, target) != keep) {
            break;
        }
        total += keep;
    }
    fclose(source);
    return fclose(target) == 0 && total == limit;
}

/* Flips one byte inside the first IDAT chunk, leaving the structure intact so
 * the failure must come from the chunk CRC or the decompressed data, not from a
 * missing chunk. */
static int corrupt_idat(const char *source_path, const char *target_path)
{
    FILE *source = fopen(source_path, "rb");
    if (!source) {
        return 0;
    }
    unsigned char *bytes = malloc(65536);
    if (!bytes) {
        fclose(source);
        return 0;
    }
    size_t length = fread(bytes, 1, 65536, source);
    fclose(source);
    size_t at = 0;
    for (size_t i = 0; i + 4 < length; i++) {
        if (memcmp(bytes + i, "IDAT", 4) == 0 && i + 16 < length) {
            at = i + 8; /* past the tag and the chunk length */
            break;
        }
    }
    if (at == 0) {
        free(bytes);
        return 0;
    }
    bytes[at] ^= 0x5a;
    FILE *target = fopen(target_path, "wb");
    if (!target) {
        free(bytes);
        return 0;
    }
    int ok = fwrite(bytes, 1, length, target) == length && fclose(target) == 0;
    free(bytes);
    return ok;
}

int main(void)
{
    int header = 0, pixels = 0;
    int wrote = write_png(REAL_PATH);
    rt_check("png-write-file", wrote);

    unsigned char signature[8] = {0};
    FILE *file = fopen(REAL_PATH, "rb");
    int have_signature = file && fread(signature, 1, sizeof signature, file) == sizeof signature;
    if (file) {
        fclose(file);
    }
    rt_check("png-signature", have_signature && png_sig_cmp(signature, 0, sizeof signature) == 0);

    int read_ok = read_png(REAL_PATH, 1, &header, &pixels);
    rt_check("png-read-header", read_ok && header);
    rt_check("png-pixels-exact", read_ok && pixels);

    /* A second, independent decode proves the file is self-contained. */
    header = pixels = 0;
    int reopen_ok = read_png(REAL_PATH, 1, &header, &pixels);
    rt_check("png-reopen-pixels", reopen_ok && pixels);

    /* Truncation and corruption must be refused by libpng's error path. */
    int truncated_ready = copy_prefix(REAL_PATH, TRUNCATED_PATH, 40);
    header = pixels = 0;
    int truncated_refused = truncated_ready && !read_png(TRUNCATED_PATH, 0, &header, &pixels);
    rt_check("png-truncated-refused", truncated_refused);

    int corrupt_ready = corrupt_idat(REAL_PATH, CORRUPT_PATH);
    header = pixels = 0;
    int corrupt_refused = corrupt_ready && !read_png(CORRUPT_PATH, 0, &header, &pixels);
    rt_check("png-corrupt-idat-refused", corrupt_refused);

    FILE *garbage = fopen(GARBAGE_PATH, "wb");
    int garbage_ready = garbage && fputs("this is not a PNG file\n", garbage) >= 0;
    if (garbage) {
        fclose(garbage);
    }
    header = pixels = 0;
    int garbage_refused = garbage_ready && !read_png(GARBAGE_PATH, 0, &header, &pixels);
    rt_check("png-invalid-signature-refused", garbage_refused);

    unlink(REAL_PATH);
    unlink(TRUNCATED_PATH);
    unlink(CORRUPT_PATH);
    unlink(GARBAGE_PATH);
    return rt_finish("rt-png");
}
