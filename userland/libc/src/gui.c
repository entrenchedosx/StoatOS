/*
 * TigerOS C graphical application SDK: private ARGB surfaces, bounded
 * presents and decoded input over the GUI v1 window protocol.
 *
 * The code runs in an ordinary Ring 3 process and uses only the public system
 * call interface.  It deliberately keeps no global window table: a handle is
 * valid only in the process that created it, exactly as the kernel enforces.
 */
#include "internal.h"

#include <stdlib.h>
#include <string.h>
#include <tiger/gui.h>

#define TG_MAX_TRANSFER 262144u
#define TG_TITLE_BYTES 96

struct tg_window {
    long handle;
    int width;
    int height;
    uint32_t *pixels;
    int close_requested;
};

static int tg_error;

/* The wire create record: four u32 fields followed by a 96-byte title. */
struct tg_create {
    uint32_t width;
    uint32_t height;
    uint32_t kind;
    uint32_t flags;
    char title[TG_TITLE_BYTES];
};

/* The wire present record; pointers are 64-bit addresses. */
struct tg_present {
    uint32_t x;
    uint32_t y;
    uint32_t w;
    uint32_t h;
    uint32_t stride;
    uint32_t format;
    uint64_t pixels;
    uint64_t byte_len;
};

int tg_last_error(void)
{
    return tg_error;
}

static int tg_fail(long raw)
{
    tg_error = raw < 0 ? (int)-raw : 0;
    return -1;
}

tg_window *tg_open(const char *title, int width, int height)
{
    struct tg_create spec;
    tg_window *window;
    const char *text = title ? title : "TigerOS";
    size_t length;
    long handle;

    tg_error = 0;
    if (width < 64 || width > 1920 || height < 64 || height > 1080) {
        tg_error = 22; /* EINVAL */
        return NULL;
    }
    memset(&spec, 0, sizeof spec);
    spec.width = (uint32_t)width;
    spec.height = (uint32_t)height;
    spec.kind = TG_KIND_ABOUT;
    length = strlen(text);
    if (length >= TG_TITLE_BYTES) {
        length = TG_TITLE_BYTES - 1;
    }
    memcpy(spec.title, text, length);
    spec.title[length] = 0;

    handle = tiger_syscall(TG_SYS_WINDOW_CREATE, (long)(uintptr_t)&spec, (long)sizeof spec, 0, 0);
    if (handle < 0) {
        tg_fail(handle);
        return NULL;
    }
    window = calloc(1, sizeof *window);
    if (!window) {
        tiger_syscall(TG_SYS_WINDOW_DESTROY, handle, 0, 0, 0);
        tg_error = 12; /* ENOMEM */
        return NULL;
    }
    window->pixels = calloc((size_t)width * (size_t)height, sizeof(uint32_t));
    if (!window->pixels) {
        free(window);
        tiger_syscall(TG_SYS_WINDOW_DESTROY, handle, 0, 0, 0);
        tg_error = 12;
        return NULL;
    }
    window->handle = handle;
    window->width = width;
    window->height = height;
    return window;
}

void tg_close(tg_window *window)
{
    if (!window) {
        return;
    }
    tiger_syscall(TG_SYS_WINDOW_DESTROY, window->handle, 0, 0, 0);
    free(window->pixels);
    free(window);
}

int tg_cancel_close(tg_window *window)
{
    long result;
    if (!window) {
        return -1;
    }
    window->close_requested = 0;
    result = tiger_syscall(TG_SYS_WINDOW_CANCEL_CLOSE, window->handle, 0, 0, 0);
    return result < 0 ? tg_fail(result) : 0;
}

int tg_width(const tg_window *window)
{
    return window ? window->width : 0;
}

int tg_height(const tg_window *window)
{
    return window ? window->height : 0;
}

void tg_pixel(tg_window *window, int x, int y, uint32_t color)
{
    if (!window || x < 0 || y < 0 || x >= window->width || y >= window->height) {
        return;
    }
    /* The compositor owns display alpha; opaque pixels are the contract. */
    window->pixels[(size_t)y * (size_t)window->width + (size_t)x] = color | 0xFF000000u;
}

void tg_clear(tg_window *window, uint32_t color)
{
    size_t count;
    size_t index;
    if (!window) {
        return;
    }
    color |= 0xFF000000u;
    count = (size_t)window->width * (size_t)window->height;
    for (index = 0; index < count; index++) {
        window->pixels[index] = color;
    }
}

void tg_fill_rect(tg_window *window, int x, int y, int width, int height, uint32_t color)
{
    int row;
    int column;
    if (!window || width <= 0 || height <= 0) {
        return;
    }
    for (row = 0; row < height; row++) {
        for (column = 0; column < width; column++) {
            tg_pixel(window, x + column, y + row, color);
        }
    }
}

void tg_frame(tg_window *window, int x, int y, int width, int height, uint32_t color)
{
    if (!window || width <= 0 || height <= 0) {
        return;
    }
    tg_fill_rect(window, x, y, width, 1, color);
    tg_fill_rect(window, x, y + height - 1, width, 1, color);
    tg_fill_rect(window, x, y, 1, height, color);
    tg_fill_rect(window, x + width - 1, y, 1, height, color);
}

void tg_line(tg_window *window, int x0, int y0, int x1, int y1, uint32_t color)
{
    int dx = x1 - x0;
    int dy = y1 - y0;
    int sx = dx < 0 ? -1 : 1;
    int sy = dy < 0 ? -1 : 1;
    int error;
    if (dx < 0) {
        dx = -dx;
    }
    if (dy < 0) {
        dy = -dy;
    }
    error = dx - dy;
    for (;;) {
        tg_pixel(window, x0, y0, color);
        if (x0 == x1 && y0 == y1) {
            break;
        }
        if (2 * error > -dy) {
            error -= dy;
            x0 += sx;
        }
        if (2 * error < dx) {
            error += dx;
            y0 += sy;
        }
    }
}

/* A 5x7 bitmap face, one byte per column, bit 0 at the top row.  Uppercase,
 * digits and the punctuation a command-line-style interface needs; lowercase
 * is folded to uppercase and anything else becomes '?'. */
static const unsigned char tg_font[95][5] = {
    [' ' - 32] = {0x00, 0x00, 0x00, 0x00, 0x00},
    ['!' - 32] = {0x00, 0x00, 0x5F, 0x00, 0x00},
    ['"' - 32] = {0x03, 0x00, 0x03, 0x00, 0x00},
    ['#' - 32] = {0x14, 0x7F, 0x14, 0x7F, 0x14},
    ['%' - 32] = {0x23, 0x13, 0x08, 0x64, 0x62},
    ['\'' - 32] = {0x00, 0x07, 0x00, 0x00, 0x00},
    ['(' - 32] = {0x00, 0x1C, 0x22, 0x41, 0x00},
    [')' - 32] = {0x00, 0x41, 0x22, 0x1C, 0x00},
    ['*' - 32] = {0x14, 0x08, 0x3E, 0x08, 0x14},
    ['+' - 32] = {0x08, 0x08, 0x3E, 0x08, 0x08},
    [',' - 32] = {0x00, 0x50, 0x30, 0x00, 0x00},
    ['-' - 32] = {0x08, 0x08, 0x08, 0x08, 0x08},
    ['.' - 32] = {0x00, 0x60, 0x60, 0x00, 0x00},
    ['/' - 32] = {0x20, 0x10, 0x08, 0x04, 0x02},
    ['0' - 32] = {0x3E, 0x51, 0x49, 0x45, 0x3E},
    ['1' - 32] = {0x00, 0x42, 0x7F, 0x40, 0x00},
    ['2' - 32] = {0x42, 0x61, 0x51, 0x49, 0x46},
    ['3' - 32] = {0x21, 0x41, 0x45, 0x4B, 0x31},
    ['4' - 32] = {0x18, 0x14, 0x12, 0x7F, 0x10},
    ['5' - 32] = {0x27, 0x45, 0x45, 0x45, 0x39},
    ['6' - 32] = {0x3C, 0x4A, 0x49, 0x49, 0x30},
    ['7' - 32] = {0x01, 0x71, 0x09, 0x05, 0x03},
    ['8' - 32] = {0x36, 0x49, 0x49, 0x49, 0x36},
    ['9' - 32] = {0x06, 0x49, 0x49, 0x29, 0x1E},
    [':' - 32] = {0x00, 0x36, 0x36, 0x00, 0x00},
    [';' - 32] = {0x00, 0x56, 0x36, 0x00, 0x00},
    ['<' - 32] = {0x08, 0x14, 0x22, 0x41, 0x00},
    ['=' - 32] = {0x14, 0x14, 0x14, 0x14, 0x14},
    ['>' - 32] = {0x00, 0x41, 0x22, 0x14, 0x08},
    ['?' - 32] = {0x02, 0x01, 0x51, 0x09, 0x06},
    ['A' - 32] = {0x7E, 0x11, 0x11, 0x11, 0x7E},
    ['B' - 32] = {0x7F, 0x49, 0x49, 0x49, 0x36},
    ['C' - 32] = {0x3E, 0x41, 0x41, 0x41, 0x22},
    ['D' - 32] = {0x7F, 0x41, 0x41, 0x22, 0x1C},
    ['E' - 32] = {0x7F, 0x49, 0x49, 0x49, 0x41},
    ['F' - 32] = {0x7F, 0x09, 0x09, 0x09, 0x01},
    ['G' - 32] = {0x3E, 0x41, 0x49, 0x49, 0x7A},
    ['H' - 32] = {0x7F, 0x08, 0x08, 0x08, 0x7F},
    ['I' - 32] = {0x00, 0x41, 0x7F, 0x41, 0x00},
    ['J' - 32] = {0x20, 0x40, 0x41, 0x3F, 0x01},
    ['K' - 32] = {0x7F, 0x08, 0x14, 0x22, 0x41},
    ['L' - 32] = {0x7F, 0x40, 0x40, 0x40, 0x40},
    ['M' - 32] = {0x7F, 0x02, 0x0C, 0x02, 0x7F},
    ['N' - 32] = {0x7F, 0x04, 0x08, 0x10, 0x7F},
    ['O' - 32] = {0x3E, 0x41, 0x41, 0x41, 0x3E},
    ['P' - 32] = {0x7F, 0x09, 0x09, 0x09, 0x06},
    ['Q' - 32] = {0x3E, 0x41, 0x51, 0x21, 0x5E},
    ['R' - 32] = {0x7F, 0x09, 0x19, 0x29, 0x46},
    ['S' - 32] = {0x46, 0x49, 0x49, 0x49, 0x31},
    ['T' - 32] = {0x01, 0x01, 0x7F, 0x01, 0x01},
    ['U' - 32] = {0x3F, 0x40, 0x40, 0x40, 0x3F},
    ['V' - 32] = {0x1F, 0x20, 0x40, 0x20, 0x1F},
    ['W' - 32] = {0x3F, 0x40, 0x38, 0x40, 0x3F},
    ['X' - 32] = {0x63, 0x14, 0x08, 0x14, 0x63},
    ['Y' - 32] = {0x07, 0x08, 0x70, 0x08, 0x07},
    ['Z' - 32] = {0x61, 0x51, 0x49, 0x45, 0x43},
    ['[' - 32] = {0x00, 0x7F, 0x41, 0x41, 0x00},
    [']' - 32] = {0x00, 0x41, 0x41, 0x7F, 0x00},
    ['_' - 32] = {0x40, 0x40, 0x40, 0x40, 0x40},
};

static const unsigned char *tg_glyph(char character)
{
    unsigned char code = (unsigned char)character;
    if (code >= 'a' && code <= 'z') {
        code = (unsigned char)(code - 'a' + 'A');
    }
    if (code < 32 || code > 90 || code == '\\' || code == '^' || code == '`' ||
        code == '{' || code == '|' || code == '}' || code == '~') {
        code = '?';
    }
    return tg_font[code - 32];
}

void tg_text(tg_window *window, int x, int y, const char *text, uint32_t color, int scale)
{
    int pen = x;
    const char *cursor = text;
    if (!window || !text) {
        return;
    }
    if (scale < 1) {
        scale = 1;
    }
    if (scale > 8) {
        scale = 8;
    }
    while (*cursor) {
        const unsigned char *glyph = tg_glyph(*cursor++);
        int column;
        for (column = 0; column < 5; column++) {
            int row;
            unsigned char bits = glyph[column];
            for (row = 0; row < 7; row++) {
                if (bits & (1u << row)) {
                    tg_fill_rect(window, pen + column * scale, y + row * scale, scale, scale, color);
                }
            }
        }
        pen += 6 * scale;
    }
}

int tg_text_width(const char *text, int scale)
{
    size_t length;
    if (!text) {
        return 0;
    }
    if (scale < 1) {
        scale = 1;
    }
    if (scale > 8) {
        scale = 8;
    }
    length = strlen(text);
    return (int)(length * (size_t)(6 * scale));
}

/* Present a rectangle of rows; the protocol limits one copy to 256 KiB. */
static int tg_present_rect(tg_window *window, int y, int rows)
{
    struct tg_present spec;
    size_t bytes = (size_t)window->width * (size_t)rows * sizeof(uint32_t);
    long result;

    memset(&spec, 0, sizeof spec);
    spec.x = 0;
    spec.y = (uint32_t)y;
    spec.w = (uint32_t)window->width;
    spec.h = (uint32_t)rows;
    spec.stride = (uint32_t)window->width;
    spec.format = 1; /* ARGB8888 */
    spec.pixels = (uint64_t)(uintptr_t)(window->pixels + (size_t)y * (size_t)window->width);
    spec.byte_len = (uint64_t)bytes;
    result = tiger_syscall(TG_SYS_WINDOW_PRESENT, window->handle, (long)(uintptr_t)&spec, (long)sizeof spec, 0);
    if (result < 0) {
        tg_fail(result);
        return -1;
    }
    return 0;
}

int tg_present(tg_window *window)
{
    int max_rows;
    int y = 0;
    if (!window) {
        return -1;
    }
    max_rows = (int)(TG_MAX_TRANSFER / ((unsigned)window->width * 4u));
    if (max_rows < 1) {
        max_rows = 1;
    }
    while (y < window->height) {
        int rows = window->height - y;
        if (rows > max_rows) {
            rows = max_rows;
        }
        if (tg_present_rect(window, y, rows) != 0) {
            return -1;
        }
        y += rows;
    }
    return 0;
}

int tg_poll(tg_window *window, tg_event *event)
{
    long result;
    if (!window || !event) {
        return -1;
    }
    result = tiger_syscall(TG_SYS_WINDOW_EVENT, window->handle, (long)(uintptr_t)event, (long)sizeof *event, 0);
    if (result < 0) {
        return tg_fail(result);
    }
    if (result == 0) {
        return 0;
    }
    if (event->kind == TG_EVENT_CLOSE) {
        window->close_requested = 1;
    }
    return 1;
}

int tg_wait(tg_window *window, int timeout_ms)
{
    long result;
    if (!window) {
        return -1;
    }
    if (timeout_ms < 0) {
        timeout_ms = 0;
    }
    result = tiger_syscall(TG_SYS_GUI_WAIT, window->handle, (long)timeout_ms, 0, 0);
    return result < 0 ? tg_fail(result) : 0;
}

int tg_should_close(tg_window *window)
{
    return window ? window->close_requested : 1;
}

const char *tg_key_name(int key)
{
    static const char *const letters = "ABCDEFGHIJKLMNOPQRSTUVWXYZ";
    if (key >= TG_KEY_A && key <= TG_KEY_Z) {
        static char name[2];
        name[0] = letters[key - TG_KEY_A];
        name[1] = 0;
        return name;
    }
    if (key >= TG_KEY_0 && key <= TG_KEY_9) {
        static char digit[2];
        digit[0] = (char)('0' + (key - TG_KEY_0));
        digit[1] = 0;
        return digit;
    }
    switch (key) {
    case TG_KEY_ESCAPE: return "Escape";
    case TG_KEY_TAB: return "Tab";
    case TG_KEY_ENTER: return "Enter";
    case TG_KEY_BACKSPACE: return "Backspace";
    case TG_KEY_DELETE: return "Delete";
    case TG_KEY_HOME: return "Home";
    case TG_KEY_END: return "End";
    case TG_KEY_PAGE_UP: return "PageUp";
    case TG_KEY_PAGE_DOWN: return "PageDown";
    case TG_KEY_UP: return "Up";
    case TG_KEY_DOWN: return "Down";
    case TG_KEY_LEFT: return "Left";
    case TG_KEY_RIGHT: return "Right";
    case TG_KEY_SPACE: return "Space";
    default: return "Key";
    }
}
