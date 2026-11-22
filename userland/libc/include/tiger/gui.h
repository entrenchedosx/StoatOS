/*
 * TigerOS C graphical application SDK (TigerUI client API).
 *
 * This is a small, documented C binding over the same window protocol the
 * native Rust applications use (GUI v1, syscalls 16-23).  It runs entirely in
 * Ring 3: a window owns a private pixel buffer in this process, presents are
 * bounded copies validated by the kernel, and events are decoded from the
 * fixed 32-byte wire record.  No kernel pointer, compositor surface or other
 * process's memory is reachable through this header.
 *
 * A program links against the TigerOS C library (which contains this
 * implementation); no extra library is required.
 *
 *     #include <tiger/gui.h>
 *
 *     int main(void) {
 *         tg_window *w = tg_open("Hello", 420, 260);
 *         if (!w) return 1;
 *         tg_clear(w, TG_RGB(18, 24, 32));
 *         tg_text(w, 24, 40, "Hello from C", TG_RGB(245, 200, 90), 3);
 *         tg_present(w);
 *         while (!tg_should_close(w)) {
 *             tg_event ev;
 *             while (tg_poll(w, &ev)) { }
 *             tg_wait(w, 30);
 *         }
 *         tg_close(w);
 *         return 0;
 *     }
 *
 * Text uses a built-in 5x7 bitmap face (uppercase; lowercase is folded), so a
 * graphical program needs no font files.  Limits are the protocol's: client
 * areas are 64..1920 by 64..1080 pixels, and a process may own four windows.
 */
#ifndef TIGER_GUI_H
#define TIGER_GUI_H

#include <stdint.h>
#include <stddef.h>

#ifdef __cplusplus
extern "C" {
#endif

/* Raw GUI v1 system calls.  They are defined here rather than in
 * <tiger/syscall.h> because that header lists the POSIX extension calls. */
#define TG_SYS_WINDOW_CREATE 16
#define TG_SYS_WINDOW_DESTROY 17
#define TG_SYS_WINDOW_PRESENT 18
#define TG_SYS_WINDOW_EVENT 19
#define TG_SYS_WINDOW_TITLE 20
#define TG_SYS_GUI_WAIT 23
#define TG_SYS_WINDOW_CANCEL_CLOSE 39

/* Application identity stored in the window record.  APP is the stable
 * ordinary-client identity: the window manager uses the title supplied to
 * tg_open rather than calling the program "Tiger About".  No identity grants
 * any privilege. */
#define TG_KIND_APP 11
#define TG_KIND_ABOUT 4

/* Event kinds (the `kind` field). */
#define TG_EVENT_KEY 1
#define TG_EVENT_POINTER 2
#define TG_EVENT_FOCUS 3
#define TG_EVENT_RESIZE 4
#define TG_EVENT_CLOSE 5
#define TG_EVENT_POINTER_LEFT 6
#define TG_EVENT_OVERFLOW 7

/* Pointer subtypes (the `c` field of a pointer event). */
#define TG_POINTER_MOVE 0
#define TG_POINTER_DOWN 1
#define TG_POINTER_UP 2
#define TG_POINTER_SCROLL 3

/* Pointer button bits (the `d` field, and `flags` for down/up). */
#define TG_BUTTON_LEFT 1
#define TG_BUTTON_RIGHT 2
#define TG_BUTTON_MIDDLE 4

/* Modifier bits (the `b` field of a key event). */
#define TG_MOD_SHIFT 1
#define TG_MOD_CTRL 2
#define TG_MOD_ALT 4
#define TG_MOD_META 8

/* Key discriminates used by the kernel's bounded key table.  Only the names a
 * typical application needs are listed; `tg_key_name` covers the rest. */
/* These match `tiger_input::Key` in the SDK. */
#define TG_KEY_A 0
#define TG_KEY_Z 25
#define TG_KEY_0 26
#define TG_KEY_9 35
#define TG_KEY_ESCAPE 48
#define TG_KEY_TAB 49
#define TG_KEY_SPACE 51
#define TG_KEY_ENTER 52
#define TG_KEY_BACKSPACE 53
#define TG_KEY_DELETE 64
#define TG_KEY_HOME 65
#define TG_KEY_END 66
#define TG_KEY_PAGE_UP 67
#define TG_KEY_PAGE_DOWN 68
#define TG_KEY_UP 69
#define TG_KEY_DOWN 70
#define TG_KEY_LEFT 71
#define TG_KEY_RIGHT 72

/* Pack an opaque ARGB pixel. */
#define TG_RGB(r, g, b) ((uint32_t)0xFF000000u | ((uint32_t)(r) << 16) | ((uint32_t)(g) << 8) | (uint32_t)(b))
#define TG_RGBA(r, g, b, a) (((uint32_t)(a) << 24) | ((uint32_t)(r) << 16) | ((uint32_t)(g) << 8) | (uint32_t)(b))

/* One decoded input event.  Values are plain integers; unknown protocol
 * events are never returned as a partially filled record. */
typedef struct tg_event {
    uint32_t kind;
    uint32_t flags;
    int32_t a;
    int32_t b;
    int32_t c;
    int32_t d;
    uint32_t text; /* Unicode scalar for a text-producing key, else 0 */
    uint32_t reserved;
} tg_event;

typedef struct tg_window tg_window;

/* Opens a window.  Returns NULL when the request is rejected (bad size, no
 * memory, window limit) and stores the system-call error in the library's
 * last-error value.  The title is copied by the kernel. */
tg_window *tg_open(const char *title, int width, int height);

/* Destroys the window and releases this process's pixel buffer. */
void tg_close(tg_window *window);

/* Cancels a shell close request (for a dirty document dialog). */
int tg_cancel_close(tg_window *window);

int tg_width(const tg_window *window);
int tg_height(const tg_window *window);

/* Drawing.  Coordinates are client-area pixels, clipped to the window. */
void tg_clear(tg_window *window, uint32_t color);
void tg_pixel(tg_window *window, int x, int y, uint32_t color);
void tg_fill_rect(tg_window *window, int x, int y, int width, int height, uint32_t color);
void tg_frame(tg_window *window, int x, int y, int width, int height, uint32_t color);
void tg_line(tg_window *window, int x0, int y0, int x1, int y1, uint32_t color);

/* Text drawn with the built-in 5x7 face.  `scale` 1..8 multiplies every
 * pixel; `tg_text` is scale 2.  Lowercase is folded to uppercase. */
void tg_text(tg_window *window, int x, int y, const char *text, uint32_t color, int scale);
int tg_text_width(const char *text, int scale);

/* Copies the changed pixels into the window's compositor surface.  The
 * protocol bounds each transfer to 256 KiB, so this tiles a large window into
 * several presents; a partially presented frame is possible, but every call
 * is a complete, validated copy.  Returns 0 on success, -1 on error. */
int tg_present(tg_window *window);

/* Input.  `tg_poll` returns 1 when an event was written, 0 when the queue is
 * empty and -1 on error.  `tg_wait` sleeps until input or the timeout (ms). */
int tg_poll(tg_window *window, tg_event *event);
int tg_wait(tg_window *window, int timeout_ms);

/* 1 when the shell asked this window to close. */
int tg_should_close(tg_window *window);

/* The last negative system-call result, or 0. */
int tg_last_error(void);

/* A stable name for a key discriminator ("A", "Enter", ...). */
const char *tg_key_name(int key);

#ifdef __cplusplus
}
#endif

#endif /* TIGER_GUI_H */
