/*
 * TigerWin: a native userspace loader for Windows x86-64 PE32+ images.
 *
 * TigerWin is an ordinary Ring 3 TigerOS ELF. It parses a PE image, maps its
 * sections into this process, applies base relocations, resolves imports from
 * built-in KERNEL32/NTDLL/SHELL32-compatible thunks or from other PE DLLs, and
 * transfers control to the PE entry point. The Windows code runs in the same
 * isolated process as the loader; no kernel privilege or emulated Windows
 * kernel is involved.
 *
 * This is deliberately a compatibility subsystem, not Wine and not a Windows
 * VM. The supported surface is small and honest: console and GUI subsystem
 * entry points, typed handles, file/heap/virtual memory, UTF-16 helpers, PE
 * module loading with forwarding, a user registry store and a USER32/GDI32
 * window subset presented by TigerGlass. PE TLS, SEH/unwinding, the C runtime,
 * COM and broad kernel APIs are rejected or reported as unsupported rather
 * than stubbed with false success.
 */

#include <errno.h>
#include <fcntl.h>
#include <pthread.h>
#include <sched.h>
#include <stdarg.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/stat.h>
#include <time.h>
#include <tiger/gui.h>
#include <tiger/syscall.h>
#include <unistd.h>

#define WINAPI __attribute__((ms_abi))
#define TW_PAGE 4096u
#define TW_MAX_IMAGE (512u * 1024u * 1024u)
#define TW_MAX_MODULES 32
#define TW_MAX_HANDLES 64
#define TW_MAX_THREAD_HANDLES 64
#define TW_THREAD_HANDLE_BASE 0x10000u
#define TW_INFINITE 0xffffffffu
#define TW_WAIT_OBJECT_0 0u
#define TW_WAIT_TIMEOUT 258u
#define TW_WAIT_FAILED 0xffffffffu
#define TW_WINDOWS_ROOT "/home/tiger/.tigerwin/C"

typedef uint8_t u8;
typedef uint16_t u16;
typedef uint32_t u32;
typedef uint64_t u64;
typedef int32_t i32;
typedef int64_t i64;
typedef uint16_t wchar16;
typedef void *HANDLE;
typedef void *HMODULE;
typedef u32 DWORD;
typedef unsigned int UINT;
typedef int BOOL;
typedef u64 ULONG_PTR;
typedef u64 SIZE_T;
typedef void *LPVOID;
typedef const void *LPCVOID;
typedef wchar16 *LPWSTR;
typedef const wchar16 *LPCWSTR;
typedef wchar16 *LPWCH;
typedef char *LPSTR;
typedef const char *LPCSTR;
typedef DWORD *LPDWORD;
typedef u64 WPARAM;
typedef i64 LPARAM;
typedef i64 LRESULT;
typedef void *HWND;
typedef void *HDC;
typedef void *HKEY;
typedef void *HBRUSH;
typedef void *HPEN;
typedef void *HGDIOBJ;
typedef void *HINSTANCE;
typedef void *HMENU;
typedef u16 ATOM;
typedef DWORD COLORREF;

typedef struct rect {
    i32 left;
    i32 top;
    i32 right;
    i32 bottom;
} RECT;

typedef struct point {
    i32 x;
    i32 y;
} POINT;

typedef struct paint_struct {
    HDC hdc;
    BOOL fErase;
    RECT rcPaint;
    BOOL fRestore;
    BOOL fIncUpdate;
    u8 rgbReserved[32];
} PAINTSTRUCT;

typedef struct message {
    HWND hwnd;
    UINT message;
    WPARAM wParam;
    LPARAM lParam;
    DWORD time;
    POINT pt;
} MSG;

typedef LRESULT(WINAPI *WNDPROC)(HWND, UINT, WPARAM, LPARAM);

typedef struct wndclass_ex {
    UINT cbSize;
    UINT style;
    WNDPROC lpfnWndProc;
    int cbClsExtra;
    int cbWndExtra;
    HINSTANCE hInstance;
    void *hIcon;
    void *hCursor;
    HBRUSH hbrBackground;
    LPCWSTR lpszMenuName;
    LPCWSTR lpszClassName;
    void *hIconSm;
} WNDCLASSEXW;

typedef struct wndclass_a {
    UINT style;
    WNDPROC lpfnWndProc;
    int cbClsExtra;
    int cbWndExtra;
    HINSTANCE hInstance;
    void *hIcon;
    void *hCursor;
    HBRUSH hbrBackground;
    LPCSTR lpszMenuName;
    LPCSTR lpszClassName;
} WNDCLASSA;

typedef struct wndclass_ex_a {
    UINT cbSize;
    UINT style;
    WNDPROC lpfnWndProc;
    int cbClsExtra;
    int cbWndExtra;
    HINSTANCE hInstance;
    void *hIcon;
    void *hCursor;
    HBRUSH hbrBackground;
    LPCSTR lpszMenuName;
    LPCSTR lpszClassName;
    void *hIconSm;
} WNDCLASSEXA;

#define TRUE 1
#define FALSE 0
#define INVALID_HANDLE_VALUE ((HANDLE)(intptr_t)-1)
#define STD_INPUT_HANDLE ((DWORD)-10)
#define STD_OUTPUT_HANDLE ((DWORD)-11)
#define STD_ERROR_HANDLE ((DWORD)-12)
#define GENERIC_READ 0x80000000u
#define GENERIC_WRITE 0x40000000u
#define FILE_SHARE_READ 1u
#define FILE_SHARE_WRITE 2u
#define OPEN_EXISTING 3u
#define CREATE_ALWAYS 2u
#define CREATE_NEW 1u
#define OPEN_ALWAYS 4u
#define TRUNCATE_EXISTING 5u
#define FILE_ATTRIBUTE_NORMAL 0x80u
#define FILE_ATTRIBUTE_DIRECTORY 0x10u
#define HEAP_ZERO_MEMORY 8u
#define MEM_COMMIT 0x1000u
#define MEM_RESERVE 0x2000u
#define MEM_RELEASE 0x8000u
#define PAGE_NOACCESS 1u
#define PAGE_READONLY 2u
#define PAGE_READWRITE 4u
#define PAGE_EXECUTE_READ 0x20u
#define PAGE_EXECUTE_READWRITE 0x40u
#define ERROR_INVALID_FUNCTION 1u
#define ERROR_FILE_NOT_FOUND 2u
#define ERROR_ACCESS_DENIED 5u
#define ERROR_INVALID_HANDLE 6u
#define ERROR_NOT_ENOUGH_MEMORY 8u
#define ERROR_INVALID_PARAMETER 87u
#define ERROR_INSUFFICIENT_BUFFER 122u
#define ERROR_ENVVAR_NOT_FOUND 203u
#define ERROR_CALL_NOT_IMPLEMENTED 120u
#define ERROR_MOD_NOT_FOUND 126u
#define ERROR_PROC_NOT_FOUND 127u
#define DLL_PROCESS_ATTACH 1u
#define DLL_PROCESS_DETACH 0u
#define DLL_THREAD_ATTACH 2u
#define DLL_THREAD_DETACH 3u

/* USER32/GDI32 subset. Values are the Windows SDK values so an unmodified
 * MinGW/MSVC-built PE sees its own constants, messages and structures. */
#define TW_MAX_CLASSES 16
#define TW_MAX_GUI_WINDOWS 8
#define TW_MAX_MESSAGES 64
#define TW_MAX_GDI_OBJECTS 32
#define WM_NULL 0x0000u
#define WM_CREATE 0x0001u
#define WM_DESTROY 0x0002u
#define WM_MOVE 0x0003u
#define WM_SIZE 0x0005u
#define WM_ACTIVATE 0x0006u
#define WM_SETFOCUS 0x0007u
#define WM_KILLFOCUS 0x0008u
#define WM_SETTEXT 0x000cu
#define WM_GETTEXT 0x000du
#define WM_GETTEXTLENGTH 0x000eu
#define WM_PAINT 0x000fu
#define WM_CLOSE 0x0010u
#define WM_QUIT 0x0012u
#define WM_ERASEBKGND 0x0014u
#define WM_SHOWWINDOW 0x0018u
#define WM_GETMINMAXINFO 0x0024u
#define WM_NCCREATE 0x0081u
#define WM_NCDESTROY 0x0082u
#define WM_NCCALCSIZE 0x0083u
#define WM_NCHITTEST 0x0084u
#define WM_KEYDOWN 0x0100u
#define WM_KEYUP 0x0101u
#define WM_CHAR 0x0102u
#define WM_SYSKEYDOWN 0x0104u
#define WM_SYSKEYUP 0x0105u
#define WM_SYSCHAR 0x0106u
#define WM_INITDIALOG 0x0110u
#define WM_COMMAND 0x0111u
#define WM_SYSCOMMAND 0x0112u
#define WM_TIMER 0x0113u
#define WM_MOUSEMOVE 0x0200u
#define WM_LBUTTONDOWN 0x0201u
#define WM_LBUTTONUP 0x0202u
#define WM_LBUTTONDBLCLK 0x0203u
#define WM_RBUTTONDOWN 0x0204u
#define WM_RBUTTONUP 0x0205u
#define WM_RBUTTONDBLCLK 0x0206u
#define WM_MBUTTONDOWN 0x0207u
#define WM_MBUTTONUP 0x0208u
#define WM_MBUTTONDBLCLK 0x0209u
#define WM_MOUSEWHEEL 0x020au
#define WM_MOUSEHWHEEL 0x020eu
#define WM_CAPTURECHANGED 0x0215u
#define WM_USER 0x0400u
#define WS_OVERLAPPED 0x00000000u
#define WS_POPUP 0x80000000u
#define WS_CHILD 0x40000000u
#define WS_MINIMIZE 0x20000000u
#define WS_VISIBLE 0x10000000u
#define WS_DISABLED 0x08000000u
#define WS_CLIPSIBLINGS 0x04000000u
#define WS_CLIPCHILDREN 0x02000000u
#define WS_MAXIMIZE 0x01000000u
#define WS_CAPTION 0x00c00000u
#define WS_BORDER 0x00800000u
#define WS_DLGFRAME 0x00400000u
#define WS_VSCROLL 0x00200000u
#define WS_HSCROLL 0x00100000u
#define WS_SYSMENU 0x00080000u
#define WS_THICKFRAME 0x00040000u
#define WS_GROUP 0x00020000u
#define WS_TABSTOP 0x00010000u
#define WS_OVERLAPPEDWINDOW (WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_THICKFRAME | WS_MINIMIZEBOX | WS_MAXIMIZEBOX)
#define WS_MINIMIZEBOX 0x00020000u
#define WS_MAXIMIZEBOX 0x00010000u
#define CS_VREDRAW 0x0001u
#define CS_HREDRAW 0x0002u
#define CS_DBLCLKS 0x0008u
#define SW_HIDE 0
#define SW_SHOWNORMAL 1
#define SW_SHOW 5
#define COLOR_WINDOW 5
#define IDOK 1
#define IDCANCEL 2
#define MB_OK 0x00000000u
#define MB_ICONERROR 0x00000010u
#define MB_ICONWARNING 0x00000030u
#define MB_ICONINFORMATION 0x00000040u
#define VK_BACK 0x08u
#define VK_TAB 0x09u
#define VK_RETURN 0x0du
#define VK_SHIFT 0x10u
#define VK_CONTROL 0x11u
#define VK_MENU 0x12u
#define VK_PAUSE 0x13u
#define VK_CAPITAL 0x14u
#define VK_ESCAPE 0x1bu
#define VK_SPACE 0x20u
#define VK_PRIOR 0x21u
#define VK_NEXT 0x22u
#define VK_END 0x23u
#define VK_HOME 0x24u
#define VK_LEFT 0x25u
#define VK_UP 0x26u
#define VK_RIGHT 0x27u
#define VK_DOWN 0x28u
#define VK_INSERT 0x2du
#define VK_DELETE 0x2eu
#define VK_F1 0x70u
#define VK_F12 0x7bu
#define MK_LBUTTON 0x0001u
#define MK_RBUTTON 0x0002u
#define MK_SHIFT 0x0004u
#define MK_CONTROL 0x0008u
#define MK_MBUTTON 0x0010u
#define PM_NOREMOVE 0x0000u
#define PM_REMOVE 0x0001u
#define PM_NOYIELD 0x0002u
#define GWL_STYLE (-16)
#define GWL_EXSTYLE (-20)
#define GWL_WNDPROC (-4)
#define GWLP_WNDPROC (-4)
#define HWND_MESSAGE ((HWND)(intptr_t)-3)
#define HKEY_CURRENT_USER ((HANDLE)(uintptr_t)0x80000001u)
#define HKEY_LOCAL_MACHINE ((HANDLE)(uintptr_t)0x80000002u)
#define KEY_QUERY_VALUE 0x0001u
#define KEY_SET_VALUE 0x0002u
#define KEY_CREATE_SUB_KEY 0x0004u
#define KEY_ENUMERATE_SUB_KEYS 0x0008u
#define KEY_READ 0x20019u
#define KEY_WRITE 0x20006u
#define KEY_ALL_ACCESS 0x000f003fu
#define REG_SZ 1u
#define REG_EXPAND_SZ 2u
#define REG_BINARY 3u
#define REG_DWORD 4u
#define REG_CREATED_NEW_KEY 1u
#define REG_OPENED_EXISTING_KEY 2u
#define ERROR_MORE_DATA 234u
#define TW_MAX_REG_KEYS 32
#define TW_MAX_REG_VALUES 24
#define TW_MAX_REG_DATA 4096

struct tw_reg_value {
    int used;
    char name[128];
    DWORD type;
    DWORD size;
    u8 *data;
};

struct tw_reg_key {
    int used;
    char path[256];
    struct tw_reg_value values[TW_MAX_REG_VALUES];
};

static struct tw_reg_key registry_keys[TW_MAX_REG_KEYS];
static int registry_loaded;

struct tw_window_class {
    int used;
    char name[96];
    WNDPROC proc;
    UINT style;
};

struct tw_gui_window {
    int used;
    HWND hwnd;
    tg_window *tg;
    WNDPROC proc;
    char title[96];
    RECT client;
    int shown;
    int paint_pending;
    int destroy_pending;
    HBRUSH brush;
    POINT current;
};

struct tw_gdi_object {
    int used;
    DWORD color;
};

static struct tw_window_class window_classes[TW_MAX_CLASSES];
static struct tw_gui_window gui_windows[TW_MAX_GUI_WINDOWS];
static struct tw_gdi_object gdi_objects[TW_MAX_GDI_OBJECTS];
static MSG queued_messages[TW_MAX_MESSAGES];
static int queue_head;
static int queue_count;
static int quit_posted;
static int quit_code;
static DWORD gdi_text_color = 0x00ffffffu;
static int gdi_bk_mode = 1;

#define IMAGE_FILE_MACHINE_AMD64 0x8664u
#define IMAGE_FILE_DLL 0x2000u
#define IMAGE_FILE_RELOCS_STRIPPED 0x0001u
#define IMAGE_SCN_MEM_EXECUTE 0x20000000u
#define IMAGE_SCN_MEM_READ 0x40000000u
#define IMAGE_SCN_MEM_WRITE 0x80000000u
#define IMAGE_DIRECTORY_ENTRY_EXPORT 0
#define IMAGE_DIRECTORY_ENTRY_IMPORT 1
#define IMAGE_DIRECTORY_ENTRY_BASERELOC 5
#define IMAGE_DIRECTORY_ENTRY_TLS 9
#define IMAGE_REL_BASED_ABSOLUTE 0
#define IMAGE_REL_BASED_HIGHLOW 3
#define IMAGE_REL_BASED_DIR64 10
#define PE_SUBSYSTEM_WINDOWS_GUI 2
#define PE_SUBSYSTEM_WINDOWS_CUI 3
#define PE32_MAGIC 0x20b

#define TW_TEB_SIZE 4096
#define TW_PEB_SIZE 256
#define TW_TLS_MAX_CALLBACKS 16
#define TW_TLS_MAX_BYTES (16u * 1024u * 1024u)

struct module {
    char name[96];
    char path[512];
    u8 *base;
    u64 image_size;
    u64 preferred;
    u32 entry_rva;
    u32 export_rva;
    u32 export_size;
    u32 size_of_headers;
    u16 characteristics;
    int is_main;
    int loaded;
    int initialised;
    int refs;
    int tls_index;
    u8 *tls_index_location;
    u8 *tls_template;
    u64 tls_raw_size;
    u32 tls_zero_fill;
    u32 tls_align;
    void *tls_callbacks[TW_TLS_MAX_CALLBACKS];
    int tls_callback_count;
};

typedef DWORD(WINAPI *thread_start_fn)(LPVOID);

/// One Windows thread: a real TEB whose address is loaded into IA32_GS_BASE,
/// plus that thread's own TLS slot array and module template copies. `teb` is
/// allocated separately so its 64-byte alignment is explicit. The record
/// outlives the thread while a Windows HANDLE refers to it.
struct tw_thread {
    u8 *teb;
    void *tls_slots[TW_MAX_MODULES];
    u8 *tls_allocs[TW_MAX_MODULES];
    u32 tid;
    int is_main;
    volatile int finished;
    int joined;
    int exit_code;
    int refs;
    thread_start_fn start;
    LPVOID start_arg;
    pthread_t host;
    struct tw_thread *next;
};

struct thread_handle {
    int used;
    struct tw_thread *thread;
};

static struct module modules[TW_MAX_MODULES];
static int module_count;
static struct module *main_module;

/* A real architectural TEB reached through IA32_GS_BASE. Only the fields the
 * Windows loader contract and compiled GS-relative TLS code require are
 * populated; each thread's TEB is zeroed first so no process data leaks. The
 * PEB is a small process-wide alias with the image base, not a full Windows
 * process block. */
static struct tw_thread tw_main_thread;
static u8 tw_main_teb[TW_TEB_SIZE] __attribute__((aligned(64)));
static u8 tw_peb[TW_PEB_SIZE] __attribute__((aligned(16)));
static struct tw_thread *tw_live_threads;
static struct thread_handle thread_handles[TW_MAX_THREAD_HANDLES];
static pthread_mutex_t tw_threads_lock = PTHREAD_MUTEX_INITIALIZER;
static __thread struct tw_thread *tw_self;
static int tw_tls_index_used[TW_MAX_MODULES];
static int tw_teb_ready;

static u32 tw_last_error;
static HANDLE tw_stdin = (HANDLE)(intptr_t)-10;
static HANDLE tw_stdout = (HANDLE)(intptr_t)-11;
static HANDLE tw_stderr = (HANDLE)(intptr_t)-12;
static wchar16 *tw_command_line_w;
static char *tw_command_line_a;
static char tw_cwd[512];

struct open_handle {
    int used;
    int fd;
};
static struct open_handle handles[TW_MAX_HANDLES];
static u8 *virtual_allocations[TW_MAX_HANDLES];
static u64 virtual_sizes[TW_MAX_HANDLES];

static void tw_set_error(u32 error)
{
    tw_last_error = error;
}

static void *tw_alloc(size_t bytes)
{
    return calloc(1, bytes ? bytes : 1);
}

static int tw_read_file(const char *path, u8 **data, size_t *size)
{
    int fd = open(path, O_RDONLY);
    struct stat st;
    u8 *buffer;
    size_t done = 0;
    if (fd < 0) {
        return -1;
    }
    if (fstat(fd, &st) != 0 || st.st_size < 0 || (u64)st.st_size > TW_MAX_IMAGE) {
        close(fd);
        return -1;
    }
    buffer = malloc((size_t)st.st_size);
    if (!buffer && st.st_size != 0) {
        close(fd);
        return -1;
    }
    while (done < (size_t)st.st_size) {
        ssize_t n = read(fd, buffer + done, (size_t)st.st_size - done);
        if (n <= 0) {
            free(buffer);
            close(fd);
            return -1;
        }
        done += (size_t)n;
    }
    close(fd);
    *data = buffer;
    *size = done;
    return 0;
}

static u16 rd16(const u8 *p)
{
    return (u16)p[0] | ((u16)p[1] << 8);
}

static u32 rd32(const u8 *p)
{
    return (u32)p[0] | ((u32)p[1] << 8) | ((u32)p[2] << 16) | ((u32)p[3] << 24);
}

static u64 rd64(const u8 *p)
{
    return (u64)rd32(p) | ((u64)rd32(p + 4) << 32);
}

static void wr32(u8 *p, u32 v)
{
    p[0] = (u8)v;
    p[1] = (u8)(v >> 8);
    p[2] = (u8)(v >> 16);
    p[3] = (u8)(v >> 24);
}

static void wr64(u8 *p, u64 v)
{
    wr32(p, (u32)v);
    wr32(p + 4, (u32)(v >> 32));
}

static int ascii_lower(int c)
{
    return c >= 'A' && c <= 'Z' ? c + ('a' - 'A') : c;
}

static int name_equal(const char *a, const char *b)
{
    while (*a && *b) {
        if (ascii_lower((unsigned char)*a) != ascii_lower((unsigned char)*b)) {
            return 0;
        }
        a++;
        b++;
    }
    return *a == 0 && *b == 0;
}

static void copy_string(char *out, size_t cap, const char *text)
{
    size_t n = strlen(text);
    if (n >= cap) {
        n = cap - 1;
    }
    memcpy(out, text, n);
    out[n] = 0;
}

static const char *base_name(const char *path)
{
    const char *slash = strrchr(path, '/');
    const char *back = strrchr(path, '\\');
    if (back && (!slash || back > slash)) {
        return back + 1;
    }
    return slash ? slash + 1 : path;
}

static void directory_of(const char *path, char *out, size_t cap)
{
    const char *slash = strrchr(path, '/');
    const char *back = strrchr(path, '\\');
    const char *cut = slash;
    if (back && (!cut || back > cut)) {
        cut = back;
    }
    if (!cut) {
        copy_string(out, cap, ".");
        return;
    }
    size_t n = (size_t)(cut - path);
    if (n >= cap) {
        n = cap - 1;
    }
    memcpy(out, path, n);
    out[n] = 0;
}

/* ------------------------------------------------------------------ UTF-16 */

static int u16_to_u8(const wchar16 *text, char *out, size_t cap)
{
    size_t used = 0;
    if (!text) {
        if (cap) {
            out[0] = 0;
        }
        return 0;
    }
    while (*text) {
        u32 cp = *text++;
        if (cp >= 0xd800 && cp <= 0xdbff) {
            if (*text < 0xdc00 || *text > 0xdfff) {
                cp = 0xfffd;
            } else {
                cp = 0x10000 + ((cp - 0xd800) << 10) + (*text++ - 0xdc00);
            }
        } else if (cp >= 0xdc00 && cp <= 0xdfff) {
            cp = 0xfffd;
        }
        if (cp < 0x80) {
            if (used + 1 >= cap) {
                break;
            }
            out[used++] = (char)cp;
        } else if (cp < 0x800) {
            if (used + 2 >= cap) {
                break;
            }
            out[used++] = (char)(0xc0 | (cp >> 6));
            out[used++] = (char)(0x80 | (cp & 0x3f));
        } else if (cp < 0x10000) {
            if (used + 3 >= cap) {
                break;
            }
            out[used++] = (char)(0xe0 | (cp >> 12));
            out[used++] = (char)(0x80 | ((cp >> 6) & 0x3f));
            out[used++] = (char)(0x80 | (cp & 0x3f));
        } else {
            if (used + 4 >= cap) {
                break;
            }
            out[used++] = (char)(0xf0 | (cp >> 18));
            out[used++] = (char)(0x80 | ((cp >> 12) & 0x3f));
            out[used++] = (char)(0x80 | ((cp >> 6) & 0x3f));
            out[used++] = (char)(0x80 | (cp & 0x3f));
        }
    }
    if (cap) {
        out[used] = 0;
    }
    return (int)used;
}

static int utf8_next(const char **text, u32 *codepoint)
{
    const u8 *p = (const u8 *)*text;
    u32 cp;
    int extra;
    if (!*p) {
        return 0;
    }
    if (*p < 0x80) {
        cp = *p;
        extra = 0;
    } else if ((*p & 0xe0) == 0xc0) {
        cp = *p & 0x1f;
        extra = 1;
    } else if ((*p & 0xf0) == 0xe0) {
        cp = *p & 0x0f;
        extra = 2;
    } else if ((*p & 0xf8) == 0xf0) {
        cp = *p & 0x07;
        extra = 3;
    } else {
        *text += 1;
        *codepoint = 0xfffd;
        return 1;
    }
    p++;
    for (int i = 0; i < extra; i++) {
        if ((p[i] & 0xc0) != 0x80) {
            *text += 1;
            *codepoint = 0xfffd;
            return 1;
        }
        cp = (cp << 6) | (p[i] & 0x3f);
    }
    *text += (size_t)extra + 1;
    *codepoint = cp;
    return 1;
}

static u16 *u8_to_u16_alloc(const char *text)
{
    size_t cap = strlen(text) + 2;
    u16 *out = malloc(cap * sizeof(u16));
    size_t used = 0;
    if (!out) {
        return NULL;
    }
    while (*text && used + 2 < cap) {
        u32 cp = 0;
        if (!utf8_next(&text, &cp)) {
            break;
        }
        if (cp <= 0xffff) {
            out[used++] = (u16)cp;
        } else {
            cp -= 0x10000;
            out[used++] = (u16)(0xd800 + (cp >> 10));
            out[used++] = (u16)(0xdc00 + (cp & 0x3ff));
        }
    }
    out[used] = 0;
    return out;
}

/* ------------------------------------------------------------- PE parsing */

static int rva_range_ok(const struct module *mod, u32 rva, u64 length)
{
    return (u64)rva <= mod->image_size && length <= mod->image_size - rva;
}

static const char *rva_string(const struct module *mod, u32 rva)
{
    if (!rva_range_ok(mod, rva, 1)) {
        return NULL;
    }
    const char *text = (const char *)(mod->base + rva);
    size_t limit = (size_t)(mod->image_size - rva);
    for (size_t i = 0; i < limit; i++) {
        if (text[i] == 0) {
            return text;
        }
    }
    return NULL;
}

struct pe_view {
    const u8 *file;
    size_t file_size;
    u32 nt;
    u32 optional;
    u16 optional_size;
    u16 machine;
    u16 characteristics;
    u16 sections;
    u16 subsystem;
    u32 section_table;
    u64 image_base;
    u32 image_size;
    u32 size_of_headers;
    u32 entry;
    u32 directory[16];
    u32 directory_size[16];
};

static int pe_parse(const u8 *file, size_t size, struct pe_view *pe, char *why, size_t why_len)
{
    u32 nt;
    if (!file || size < 64 || file[0] != 'M' || file[1] != 'Z') {
        snprintf(why, why_len, "not a DOS/PE image");
        return -1;
    }
    nt = rd32(file + 0x3c);
    if (nt > size || size - nt < 24 || rd32(file + nt) != 0x4550) {
        snprintf(why, why_len, "missing PE signature");
        return -1;
    }
    u16 machine = rd16(file + nt + 4);
    u16 sections = rd16(file + nt + 6);
    u16 optional_size = rd16(file + nt + 20);
    u16 characteristics = rd16(file + nt + 22);
    if (machine != IMAGE_FILE_MACHINE_AMD64) {
        snprintf(why, why_len, "machine 0x%04x is not AMD64", machine);
        return -1;
    }
    if (optional_size < 112 || (u64)nt + 24 + optional_size > size) {
        snprintf(why, why_len, "optional header is truncated");
        return -1;
    }
    u32 optional = nt + 24;
    if (rd16(file + optional) != PE32_MAGIC) {
        snprintf(why, why_len, "optional header is not PE32+");
        return -1;
    }
    u32 image_size = rd32(file + optional + 56);
    u32 headers = rd32(file + optional + 60);
    u32 entry = rd32(file + optional + 16);
    u64 image_base = rd64(file + optional + 24);
    u16 subsystem = rd16(file + optional + 68);
    u32 section_table = optional + optional_size;
    if (sections == 0 || sections > 96 || image_size < headers || image_size > TW_MAX_IMAGE || headers > size) {
        snprintf(why, why_len, "invalid image or header size");
        return -1;
    }
    if ((u64)section_table + (u64)sections * 40 > size) {
        snprintf(why, why_len, "section table is truncated");
        return -1;
    }
    if (subsystem != PE_SUBSYSTEM_WINDOWS_CUI && subsystem != PE_SUBSYSTEM_WINDOWS_GUI) {
        snprintf(why, why_len, "unsupported PE subsystem %u", subsystem);
        return -1;
    }
    if ((characteristics & IMAGE_FILE_DLL) && subsystem != PE_SUBSYSTEM_WINDOWS_CUI && subsystem != PE_SUBSYSTEM_WINDOWS_GUI) {
        snprintf(why, why_len, "unsupported DLL subsystem %u", subsystem);
        return -1;
    }
    if (entry != 0 && (entry >= image_size || entry < headers)) {
        snprintf(why, why_len, "entry point is outside the image");
        return -1;
    }
    if ((image_base & (TW_PAGE - 1)) != 0 || image_base == 0 || image_base > 0x00007fffffffffffull ||
        (u64)image_size > 0x0000800000000000ull - image_base) {
        snprintf(why, why_len, "image base is not a valid user mapping");
        return -1;
    }
    for (int i = 0; i < 16; i++) {
        u32 at = optional + 112 + (u32)i * 8;
        pe->directory[i] = at + 8 <= optional + optional_size ? rd32(file + at) : 0;
        pe->directory_size[i] = at + 8 <= optional + optional_size ? rd32(file + at + 4) : 0;
    }
    if (rd32(file + optional + 108) > 16) {
        snprintf(why, why_len, "too many data directories");
        return -1;
    }
    pe->file = file;
    pe->file_size = size;
    pe->nt = nt;
    pe->optional = optional;
    pe->optional_size = optional_size;
    pe->machine = machine;
    pe->characteristics = characteristics;
    pe->sections = sections;
    pe->subsystem = subsystem;
    pe->section_table = section_table;
    pe->image_base = image_base;
    pe->image_size = image_size;
    pe->size_of_headers = headers;
    pe->entry = entry;
    return 0;
}

static int pe_validate_sections(const struct pe_view *pe, char *why, size_t why_len)
{
    u64 previous_end = pe->size_of_headers;
    for (u16 i = 0; i < pe->sections; i++) {
        const u8 *s = pe->file + pe->section_table + (u32)i * 40;
        u32 virtual_size = rd32(s + 8);
        u32 virtual_address = rd32(s + 12);
        u32 raw_size = rd32(s + 16);
        u32 raw_at = rd32(s + 20);
        u32 characteristics = rd32(s + 36);
        if (virtual_address % TW_PAGE != 0) {
            snprintf(why, why_len, "section %u is not page aligned", i + 1);
            return -1;
        }
        u64 span = virtual_size > raw_size ? virtual_size : raw_size;
        if (span > pe->image_size || virtual_address > pe->image_size - span) {
            snprintf(why, why_len, "section %u exceeds SizeOfImage", i + 1);
            return -1;
        }
        if (span && (u64)virtual_address < previous_end) {
            snprintf(why, why_len, "section %u overlaps the headers or another section", i + 1);
            return -1;
        }
        if (span) {
            previous_end = (u64)virtual_address + span;
        }
        if (raw_size) {
            if (raw_at > pe->file_size || (u64)raw_at + raw_size > pe->file_size) {
                snprintf(why, why_len, "section %u raw data is outside the file", i + 1);
                return -1;
            }
            if (raw_size > span) {
                snprintf(why, why_len, "section %u raw data is larger than its virtual span", i + 1);
                return -1;
            }
        }
        if ((characteristics & IMAGE_SCN_MEM_WRITE) && (characteristics & IMAGE_SCN_MEM_EXECUTE)) {
            snprintf(why, why_len, "section %u requests writable executable memory", i + 1);
            return -1;
        }
    }
    return 0;
}

static int verify_directory(const struct pe_view *pe, u32 rva, u32 size, char *why, size_t why_len)
{
    if (rva == 0 && size == 0) {
        return 0;
    }
    if (rva == 0 || (u64)rva + size > pe->image_size || size > pe->file_size) {
        snprintf(why, why_len, "a PE data directory is outside the image");
        return -1;
    }
    return 0;
}

static int pe_map(struct pe_view *pe, struct module *mod, u64 requested, char *why, size_t why_len)
{
    u64 image_size = (pe->image_size + TW_PAGE - 1) & ~(u64)(TW_PAGE - 1);
    u64 base = requested ? requested : pe->image_base;
    u64 preferred = base;
    if (base & (TW_PAGE - 1)) {
        snprintf(why, why_len, "requested image base is not page aligned");
        return -1;
    }
    void *mapped = mmap((void *)(uintptr_t)base, image_size, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS | MAP_FIXED, -1, 0);
    if (mapped == MAP_FAILED && base != pe->image_base) {
        base = pe->image_base;
        mapped = mmap((void *)(uintptr_t)base, image_size, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS | MAP_FIXED, -1, 0);
    }
    if (mapped == MAP_FAILED) {
        snprintf(why, why_len, "cannot map %llu bytes at 0x%llx", (unsigned long long)image_size, (unsigned long long)base);
        return -1;
    }
    if ((u64)(uintptr_t)mapped != base) {
        munmap(mapped, image_size);
        snprintf(why, why_len, "kernel placed the image at an unexpected address");
        return -1;
    }
    mod->base = mapped;
    mod->image_size = image_size;
    mod->preferred = preferred;
    mod->entry_rva = pe->entry;
    mod->size_of_headers = pe->size_of_headers;
    mod->characteristics = pe->characteristics;
    mod->export_rva = pe->directory[IMAGE_DIRECTORY_ENTRY_EXPORT];
    mod->export_size = pe->directory_size[IMAGE_DIRECTORY_ENTRY_EXPORT];
    memcpy(mod->base, pe->file, pe->size_of_headers < pe->file_size ? pe->size_of_headers : pe->file_size);
    for (u16 i = 0; i < pe->sections; i++) {
        const u8 *s = pe->file + pe->section_table + (u32)i * 40;
        u32 virtual_size = rd32(s + 8);
        u32 virtual_address = rd32(s + 12);
        u32 raw_size = rd32(s + 16);
        u32 raw_at = rd32(s + 20);
        u64 span = virtual_size > raw_size ? virtual_size : raw_size;
        if (span == 0) {
            continue;
        }
        if (raw_size) {
            memcpy(mod->base + virtual_address, pe->file + raw_at, raw_size);
        }
        if (span > raw_size) {
            memset(mod->base + virtual_address + raw_size, 0, (size_t)(span - raw_size));
        }
    }
    return 0;
}

static int pe_apply_relocations(struct module *mod, u64 delta, char *why, size_t why_len)
{
    u32 rva;
    u32 size;
    u8 *nt = mod->base;
    if (nt[0] != 'M' || nt[1] != 'Z') {
        snprintf(why, why_len, "internal image header is not valid");
        return -1;
    }
    u32 nt_off = rd32(mod->base + 0x3c);
    u32 optional = nt_off + 24;
    rva = rd32(mod->base + optional + 112 + IMAGE_DIRECTORY_ENTRY_BASERELOC * 8);
    size = rd32(mod->base + optional + 112 + IMAGE_DIRECTORY_ENTRY_BASERELOC * 8 + 4);
    if (rva == 0 || size == 0) {
        if (delta == 0) {
            return 0;
        }
        snprintf(why, why_len, "image has no base relocations and cannot move from 0x%llx to 0x%llx",
                 (unsigned long long)mod->preferred, (unsigned long long)(uintptr_t)mod->base);
        return -1;
    }
    if (rva > mod->image_size || size > mod->image_size - rva) {
        snprintf(why, why_len, "relocation directory is outside the image");
        return -1;
    }
    u32 at = 0;
    while (at + 8 <= size) {
        const u8 *block = mod->base + rva + at;
        u32 page = rd32(block);
        u32 block_size = rd32(block + 4);
        if (block_size < 8 || block_size > size - at) {
            snprintf(why, why_len, "malformed relocation block");
            return -1;
        }
        for (u32 off = 8; off + 2 <= block_size; off += 2) {
            u16 entry = rd16(block + off);
            u16 type = entry >> 12;
            u16 where = entry & 0x0fff;
            u64 target = (u64)page + where;
            if (type == IMAGE_REL_BASED_ABSOLUTE) {
                continue;
            }
            if (type == IMAGE_REL_BASED_DIR64) {
                if (target + 8 > mod->image_size) {
                    snprintf(why, why_len, "relocation points outside the image");
                    return -1;
                }
                u64 value = rd64(mod->base + target);
                wr64(mod->base + target, value + delta);
            } else if (type == IMAGE_REL_BASED_HIGHLOW) {
                if (target + 4 > mod->image_size) {
                    snprintf(why, why_len, "relocation points outside the image");
                    return -1;
                }
                u32 value = rd32(mod->base + target);
                wr32(mod->base + target, (u32)((i64)value + delta));
            } else {
                snprintf(why, why_len, "unsupported relocation type %u", type);
                return -1;
            }
        }
        at += block_size;
    }
    return 0;
}

static int pe_protect_sections(struct module *mod, const struct pe_view *pe, char *why, size_t why_len)
{
    /* Start relaxed, then give every image page the union of the permissions
     * its sections ask for. Writable+executable is rejected above. */
    for (u16 i = 0; i < pe->sections; i++) {
        const u8 *s = pe->file + pe->section_table + (u32)i * 40;
        u32 virtual_size = rd32(s + 8);
        u32 virtual_address = rd32(s + 12);
        u32 raw_size = rd32(s + 16);
        u32 characteristics = rd32(s + 36);
        u64 span = virtual_size > raw_size ? virtual_size : raw_size;
        if (span == 0) {
            continue;
        }
        u32 start = virtual_address & ~(TW_PAGE - 1);
        u32 end = (u32)((virtual_address + span + TW_PAGE - 1) & ~(TW_PAGE - 1));
        int prot = PROT_READ;
        if (characteristics & IMAGE_SCN_MEM_WRITE) {
            prot |= PROT_WRITE;
        }
        if (characteristics & IMAGE_SCN_MEM_EXECUTE) {
            prot |= PROT_EXEC;
        }
        if (prot & PROT_WRITE && prot & PROT_EXEC) {
            snprintf(why, why_len, "section requests W+X protection");
            return -1;
        }
        if (mprotect(mod->base + start, end - start, prot) != 0) {
            snprintf(why, why_len, "cannot set section protection");
            return -1;
        }
    }
    /* Headers are data, never executable. */
    u32 header_end = pe->size_of_headers < mod->image_size ? pe->size_of_headers : (u32)mod->image_size;
    if (header_end) {
        (void)mprotect(mod->base, (header_end + TW_PAGE - 1) & ~(TW_PAGE - 1), PROT_READ);
    }
    return 0;
}

/* ----------------------------------------------------------- TEB and TLS */

typedef void(WINAPI *tls_callback_fn)(void *module, DWORD reason, void *reserved);

static int tw_threads_register_module(struct module *mod);

/// Installs one thread's real GS-visible TEB. This runs on the thread itself,
/// after the kernel has switched to its own stack and native FS block, so the
/// stack fields describe that thread. IA32_GS_BASE points at the TEB, which is
/// why compiled `gs:[0x58]` TLS indexing resolves through this thread's own
/// slot array. No emulation shim rewrites instructions.
static int tw_install_teb(struct tw_thread *thread)
{
    memset(thread->teb, 0, TW_TEB_SIZE);
    u64 stack = (u64)(uintptr_t)&stack;
    wr64(thread->teb + 0x08, (stack + 0xfffu) & ~(u64)0xfffu); /* StackBase */
    wr64(thread->teb + 0x10, stack & ~(u64)0xfffu);           /* StackLimit */
    wr64(thread->teb + 0x30, (u64)(uintptr_t)thread->teb);    /* NT_TIB.Self */
    wr64(thread->teb + 0x40, (u64)getpid());                  /* ClientId.UniqueProcess */
    wr64(thread->teb + 0x48, (u64)thread->tid);               /* ClientId.UniqueThread */
    wr64(thread->teb + 0x58, (u64)(uintptr_t)thread->tls_slots); /* ThreadLocalStoragePointer */
    wr64(thread->teb + 0x60, (u64)(uintptr_t)tw_peb);         /* ProcessEnvironmentBlock */
    tw_self = thread;
    return tiger_set_gs_base(thread->teb) == 0 ? 0 : -1;
}

/// Creates the process's initial thread record and installs its TEB. Later
/// threads allocate their own record and TEB; nothing is shared except the
/// module list and the PEB.
static int tw_setup_teb(void)
{
    if (tw_teb_ready) {
        return 0;
    }
    memset(tw_peb, 0, sizeof tw_peb);
    memset(&tw_main_thread, 0, sizeof tw_main_thread);
    tw_main_thread.teb = tw_main_teb;
    tw_main_thread.is_main = 1;
    tw_main_thread.tid = (u32)tiger_syscall(TIGER_SYS_GETTID_49, 0, 0, 0, 0);
    tw_live_threads = &tw_main_thread;
    if (tw_install_teb(&tw_main_thread) != 0) {
        return -1;
    }
    tw_teb_ready = 1;
    return 0;
}

/// Parses and installs the TLS directory of `mod`. Called after relocations
/// (so VAs are final) and before section protection (so AddressOfIndex can be
/// written). The template bytes are copied from the mapped image, the zero
/// fill is zeroed, and the module index is written where compiled code expects
/// it. Returns an error instead of running with a half-initialised TLS block.
static int tls_prepare(struct module *mod, const struct pe_view *pe, char *why, size_t why_len)
{
    u32 dir_rva = pe->directory[IMAGE_DIRECTORY_ENTRY_TLS];
    u32 dir_size = pe->directory_size[IMAGE_DIRECTORY_ENTRY_TLS];
    if (!dir_rva && !dir_size) {
        return 0;
    }
    if (!dir_rva || dir_size < 40 || !rva_range_ok(mod, dir_rva, 40)) {
        snprintf(why, why_len, "malformed TLS directory");
        return -1;
    }
    const u8 *dir = mod->base + dir_rva;
    u64 start_va = rd64(dir);
    u64 end_va = rd64(dir + 8);
    u64 index_va = rd64(dir + 16);
    u64 callbacks_va = rd64(dir + 24);
    u32 zero_fill = rd32(dir + 32);
    u32 characteristics = rd32(dir + 36);
    u64 base = pe->image_base;
    u64 limit = base + pe->image_size;
    if (end_va < start_va || end_va - start_va > TW_TLS_MAX_BYTES) {
        snprintf(why, why_len, "TLS template has an invalid size");
        return -1;
    }
    u64 raw_size = end_va - start_va;
    if (start_va < base || end_va > limit || index_va < base || index_va - base > (u64)pe->image_size - 4) {
        snprintf(why, why_len, "TLS directory points outside the image");
        return -1;
    }
    if (zero_fill > TW_TLS_MAX_BYTES || raw_size + zero_fill > TW_TLS_MAX_BYTES) {
        snprintf(why, why_len, "TLS block is too large");
        return -1;
    }
    if (callbacks_va && (callbacks_va < base || callbacks_va - base > (u64)pe->image_size - 8)) {
        snprintf(why, why_len, "TLS callback array is outside the image");
        return -1;
    }
    int callback_count = 0;
    if (callbacks_va) {
        const u8 *cbs = mod->base + (u32)(callbacks_va - base);
        u64 available = ((u64)pe->image_size - (callbacks_va - base)) / 8;
        int terminated = 0;
        for (u64 i = 0; i < available; i++) {
            u64 fn = rd64(cbs + (u32)i * 8);
            if (!fn) {
                terminated = 1;
                break;
            }
            if (callback_count >= TW_TLS_MAX_CALLBACKS) {
                snprintf(why, why_len, "too many TLS callbacks");
                return -1;
            }
            if (fn < base || fn >= base + pe->image_size) {
                snprintf(why, why_len, "TLS callback points outside the image");
                return -1;
            }
            mod->tls_callbacks[callback_count++] = (void *)(uintptr_t)fn;
        }
        if (!terminated) {
            snprintf(why, why_len, "TLS callback array is not terminated");
            return -1;
        }
    }
    u32 align = 1u << ((characteristics >> 20) & 0xfu);
    if (align < 8) {
        align = 8;
    }
    if (align > TW_PAGE) {
        align = TW_PAGE;
    }
    mod->tls_template = mod->base + (u32)(start_va - base);
    mod->tls_raw_size = raw_size;
    mod->tls_zero_fill = zero_fill;
    mod->tls_align = align;
    mod->tls_index_location = mod->base + (u32)(index_va - base);
    mod->tls_callback_count = callback_count;
    if (tw_threads_register_module(mod) != 0) {
        snprintf(why, why_len, "cannot allocate TLS blocks for every thread");
        return -1;
    }
    return 0;
}

static void tw_tls_callbacks(struct module *mod, DWORD reason)
{
    for (int i = 0; i < mod->tls_callback_count; i++) {
        tls_callback_fn callback = (tls_callback_fn)mod->tls_callbacks[i];
        if (callback) {
            callback((void *)mod->base, reason, NULL);
        }
    }
}

static void tw_tls_detach_all(void)
{
    static int detached;
    if (detached) {
        return;
    }
    detached = 1;
    for (int i = module_count - 1; i >= 0; i--) {
        tw_tls_callbacks(&modules[i], DLL_PROCESS_DETACH);
    }
}

static u64 tw_thread_now_ms(void)
{
    struct timespec ts;
    if (clock_gettime(CLOCK_MONOTONIC, &ts) != 0) {
        return 0;
    }
    return (u64)ts.tv_sec * 1000u + (u64)ts.tv_nsec / 1000000u;
}

/// Allocates and initialises one module's TLS block for `thread`. The block is
/// a private copy of the module template, aligned as the image requests and
/// zero-filled where the directory says so. `tw_threads_lock` protects the
/// thread list and index table; this function itself does not lock.
static int tw_tls_alloc_one(struct tw_thread *thread, struct module *mod)
{
    int index = mod->tls_index;
    if (index < 0 || index >= TW_MAX_MODULES || thread->tls_slots[index]) {
        return -1;
    }
    u64 total = mod->tls_raw_size + mod->tls_zero_fill;
    if (total == 0) {
        total = 1;
    }
    u32 align = mod->tls_align;
    if (align < 8) {
        align = 8;
    }
    if (align > TW_PAGE) {
        align = TW_PAGE;
    }
    u8 *allocation = malloc((size_t)total + align - 1);
    if (!allocation) {
        return -1;
    }
    u8 *block = (u8 *)(((uintptr_t)allocation + align - 1) & ~(uintptr_t)(align - 1));
    memset(block, 0, (size_t)total);
    if (mod->tls_raw_size) {
        memcpy(block, mod->tls_template, (size_t)mod->tls_raw_size);
    }
    thread->tls_allocs[index] = allocation;
    thread->tls_slots[index] = block;
    return 0;
}

static void tw_tls_free_one(struct tw_thread *thread, struct module *mod)
{
    int index = mod->tls_index;
    if (index < 0 || index >= TW_MAX_MODULES) {
        return;
    }
    free(thread->tls_allocs[index]);
    thread->tls_allocs[index] = NULL;
    thread->tls_slots[index] = NULL;
}

static void tw_tls_free_thread(struct tw_thread *thread)
{
    for (int i = 0; i < TW_MAX_MODULES; i++) {
        free(thread->tls_allocs[i]);
        thread->tls_allocs[i] = NULL;
        thread->tls_slots[i] = NULL;
    }
}

/// Allocates every currently registered module's block for a new thread.
/// Caller holds `tw_threads_lock`.
static int tw_tls_alloc_thread_locked(struct tw_thread *thread)
{
    for (int i = 0; i < module_count; i++) {
        if (modules[i].tls_index >= 0 && tw_tls_alloc_one(thread, &modules[i]) != 0) {
            tw_tls_free_thread(thread);
            return -1;
        }
    }
    return 0;
}

/// Publishes a module's TLS index and creates its block in every live thread.
/// New threads get the same treatment for every module at creation, so both
/// orders leave each thread with one block per module.
static int tw_threads_register_module(struct module *mod)
{
    pthread_mutex_lock(&tw_threads_lock);
    int index = -1;
    for (int i = 0; i < TW_MAX_MODULES; i++) {
        if (!tw_tls_index_used[i]) {
            index = i;
            break;
        }
    }
    if (index < 0) {
        pthread_mutex_unlock(&tw_threads_lock);
        return -1;
    }
    mod->tls_index = index;
    wr32(mod->tls_index_location, (u32)index);
    for (struct tw_thread *thread = tw_live_threads; thread; thread = thread->next) {
        if (tw_tls_alloc_one(thread, mod) != 0) {
            for (struct tw_thread *other = tw_live_threads; other; other = other->next) {
                tw_tls_free_one(other, mod);
            }
            mod->tls_index = -1;
            pthread_mutex_unlock(&tw_threads_lock);
            return -1;
        }
    }
    tw_tls_index_used[index] = 1;
    pthread_mutex_unlock(&tw_threads_lock);
    return 0;
}

static void tw_threads_unregister_module(struct module *mod)
{
    pthread_mutex_lock(&tw_threads_lock);
    int index = mod->tls_index;
    if (index >= 0 && index < TW_MAX_MODULES) {
        for (struct tw_thread *thread = tw_live_threads; thread; thread = thread->next) {
            tw_tls_free_one(thread, mod);
        }
        tw_tls_index_used[index] = 0;
    }
    mod->tls_index = -1;
    pthread_mutex_unlock(&tw_threads_lock);
}

static void tw_tls_attach_thread(void)
{
    for (int i = 0; i < module_count; i++) {
        tw_tls_callbacks(&modules[i], DLL_THREAD_ATTACH);
    }
}

static void tw_tls_detach_thread(void)
{
    for (int i = module_count - 1; i >= 0; i--) {
        tw_tls_callbacks(&modules[i], DLL_THREAD_DETACH);
    }
}

static void tw_thread_unlink_locked(struct tw_thread *thread)
{
    struct tw_thread **link = &tw_live_threads;
    while (*link && *link != thread) {
        link = &(*link)->next;
    }
    if (*link == thread) {
        *link = thread->next;
    }
}

static void tw_thread_unref(struct tw_thread *thread)
{
    if (__atomic_sub_fetch(&thread->refs, 1, __ATOMIC_ACQ_REL) == 0) {
        free(thread->teb);
        free(thread);
    }
}

/// Removes a state that never got a running host thread and releases its
/// blocks. Used only for pthread_create failure, before any handle is returned.
static void tw_thread_abort(struct tw_thread *thread)
{
    pthread_mutex_lock(&tw_threads_lock);
    tw_thread_unlink_locked(thread);
    tw_tls_free_thread(thread);
    pthread_mutex_unlock(&tw_threads_lock);
    free(thread->teb);
    free(thread);
}

static struct tw_thread *tw_thread_new(thread_start_fn start, LPVOID argument)
{
    struct tw_thread *thread = calloc(1, sizeof *thread);
    if (!thread) {
        return NULL;
    }
    thread->teb = aligned_alloc(64, TW_TEB_SIZE);
    if (!thread->teb) {
        free(thread);
        return NULL;
    }
    thread->start = start;
    thread->start_arg = argument;
    thread->refs = 2; /* one for the running thread, one for the HANDLE */
    pthread_mutex_lock(&tw_threads_lock);
    thread->next = tw_live_threads;
    tw_live_threads = thread;
    if (tw_tls_alloc_thread_locked(thread) != 0) {
        tw_thread_unlink_locked(thread);
        pthread_mutex_unlock(&tw_threads_lock);
        free(thread->teb);
        free(thread);
        return NULL;
    }
    pthread_mutex_unlock(&tw_threads_lock);
    return thread;
}

static void *tw_thread_entry(void *argument)
{
    struct tw_thread *thread = argument;
    __atomic_store_n(&thread->tid, (u32)tiger_syscall(TIGER_SYS_GETTID_49, 0, 0, 0, 0), __ATOMIC_RELEASE);
    int code = -1;
    if (tw_install_teb(thread) == 0) {
        tw_tls_attach_thread();
        code = (int)thread->start(thread->start_arg);
        tw_tls_detach_thread();
    }
    thread->exit_code = code;
    pthread_mutex_lock(&tw_threads_lock);
    tw_thread_unlink_locked(thread);
    tw_tls_free_thread(thread);
    pthread_mutex_unlock(&tw_threads_lock);
    tiger_set_gs_base(NULL);
    __atomic_store_n(&thread->finished, 1, __ATOMIC_RELEASE);
    tw_thread_unref(thread); /* the thread's reference; the HANDLE may keep it alive */
    return (void *)(uintptr_t)(unsigned)code;
}

static int tw_thread_handle_slot(HANDLE handle)
{
    uintptr_t value = (uintptr_t)handle;
    if (value < TW_THREAD_HANDLE_BASE || value >= TW_THREAD_HANDLE_BASE + TW_MAX_THREAD_HANDLES) {
        return -1;
    }
    int slot = (int)(value - TW_THREAD_HANDLE_BASE);
    return thread_handles[slot].used ? slot : -1;
}

static struct tw_thread *tw_thread_from_handle(HANDLE handle)
{
    int slot = tw_thread_handle_slot(handle);
    return slot < 0 ? NULL : thread_handles[slot].thread;
}

static HANDLE tw_thread_handle_new(struct tw_thread *thread)
{
    for (int i = 0; i < TW_MAX_THREAD_HANDLES; i++) {
        if (!thread_handles[i].used) {
            thread_handles[i].used = 1;
            thread_handles[i].thread = thread;
            return (HANDLE)(uintptr_t)(TW_THREAD_HANDLE_BASE + i);
        }
    }
    return NULL;
}

static DWORD tw_wait_thread(struct tw_thread *thread, DWORD timeout)
{
    if (thread == tw_self) {
        return TW_WAIT_TIMEOUT;
    }
    if (timeout != TW_INFINITE) {
        u64 started = tw_thread_now_ms();
        while (!__atomic_load_n(&thread->finished, __ATOMIC_ACQUIRE)) {
            if (tw_thread_now_ms() - started >= timeout) {
                return TW_WAIT_TIMEOUT;
            }
            usleep(1000);
        }
    }
    if (!thread->joined) {
        void *result = NULL;
        if (pthread_join(thread->host, &result) != 0) {
            tw_set_error(ERROR_INVALID_PARAMETER);
            return TW_WAIT_FAILED;
        }
        thread->joined = 1;
    }
    return TW_WAIT_OBJECT_0;
}

static HANDLE WINAPI tw_CreateThread(void *attributes, SIZE_T stack_size, thread_start_fn start, LPVOID argument, DWORD flags, LPDWORD thread_id)
{
    (void)attributes;
    (void)flags;
    if (thread_id) {
        *thread_id = 0;
    }
    if (!start) {
        tw_set_error(ERROR_INVALID_PARAMETER);
        return NULL;
    }
    struct tw_thread *thread = tw_thread_new(start, argument);
    if (!thread) {
        tw_set_error(ERROR_NOT_ENOUGH_MEMORY);
        return NULL;
    }
    HANDLE handle = tw_thread_handle_new(thread);
    if (!handle) {
        tw_thread_abort(thread);
        tw_set_error(ERROR_NOT_ENOUGH_MEMORY);
        return NULL;
    }
    pthread_attr_t attr;
    pthread_attr_t *attr_ptr = NULL;
    if (stack_size > 65536) {
        size_t size = stack_size > (4u << 20) ? (4u << 20) : (size_t)stack_size;
        if (pthread_attr_init(&attr) == 0 && pthread_attr_setstacksize(&attr, size) == 0) {
            attr_ptr = &attr;
        }
    }
    int rc = pthread_create(&thread->host, attr_ptr, tw_thread_entry, thread);
    if (attr_ptr) {
        pthread_attr_destroy(&attr);
    }
    if (rc != 0) {
        int slot = tw_thread_handle_slot(handle);
        if (slot >= 0) {
            thread_handles[slot].used = 0;
            thread_handles[slot].thread = NULL;
        }
        tw_thread_abort(thread);
        tw_set_error(ERROR_NOT_ENOUGH_MEMORY);
        return NULL;
    }
    while (__atomic_load_n(&thread->tid, __ATOMIC_ACQUIRE) == 0) {
        sched_yield();
    }
    if (thread_id) {
        *thread_id = thread->tid;
    }
    return handle;
}

static DWORD WINAPI tw_WaitForSingleObject(HANDLE handle, DWORD timeout)
{
    struct tw_thread *thread = tw_thread_from_handle(handle);
    if (!thread) {
        tw_set_error(ERROR_INVALID_HANDLE);
        return TW_WAIT_FAILED;
    }
    return tw_wait_thread(thread, timeout);
}

/* --------------------------------------------------------------- modules */

static struct module *load_module_file(const char *path, u64 requested, int is_main, char *why, size_t why_len);
static int import_candidate(const char *dll, char *out, size_t cap);
static void *builtin_lookup(const char *module, const char *name, u32 ordinal);
static const char *builtin_module_name(const char *name);
static void free_module(struct module *mod);
static int forwarding_depth;

static struct module *module_by_base(HMODULE base)
{
    for (int i = 0; i < module_count; i++) {
        if ((HMODULE)modules[i].base == base) {
            return &modules[i];
        }
    }
    return NULL;
}

static struct module *module_by_name(const char *name)
{
    for (int i = 0; i < module_count; i++) {
        if (name_equal(modules[i].name, name)) {
            return &modules[i];
        }
    }
    return NULL;
}

static void *export_lookup(struct module *mod, const char *wanted, u32 ordinal)
{
    u32 export = mod->export_rva;
    u32 size = mod->export_size;
    if (!export || size < 40 || !rva_range_ok(mod, export, size)) {
        return NULL;
    }
    const u8 *dir = mod->base + export;
    u32 base = rd32(dir + 16);
    u32 functions = rd32(dir + 20);
    u32 names = rd32(dir + 24);
    u32 function_rva_table = rd32(dir + 28);
    u32 name_table = rd32(dir + 32);
    u32 ordinal_table = rd32(dir + 36);
    if (functions > 65536 || names > 65536 || !rva_range_ok(mod, function_rva_table, (u64)functions * 4) ||
        !rva_range_ok(mod, name_table, (u64)names * 4) || !rva_range_ok(mod, ordinal_table, (u64)names * 2)) {
        return NULL;
    }
    for (u32 i = 0; i < names; i++) {
        u32 name_rva = rd32(mod->base + name_table + i * 4);
        u16 ord = rd16(mod->base + ordinal_table + i * 2);
        if (ordinal != 0) {
            if ((u32)ord + base != ordinal) {
                continue;
            }
        } else {
            const char *name = rva_string(mod, name_rva);
            if (!name || !name_equal(name, wanted)) {
                continue;
            }
        }
        if ((u32)ord >= functions) {
            return NULL;
        }
        u32 rva = rd32(mod->base + function_rva_table + (u32)ord * 4);
        if (!rva_range_ok(mod, rva, 1)) {
            return NULL;
        }
        if (rva >= export && rva < export + size) {
            const char *forward = rva_string(mod, rva);
            if (!forward) {
                return NULL;
            }
            char target_module[96];
            const char *dot = strchr(forward, '.');
            if (!dot || dot == forward || !dot[1]) {
                return NULL;
            }
            size_t name_len = (size_t)(dot - forward);
            if (name_len >= sizeof target_module) {
                return NULL;
            }
            memcpy(target_module, forward, name_len);
            target_module[name_len] = 0;
            const char *target_name = dot + 1;
            const char *builtin_target = builtin_module_name(target_module);
            if (builtin_target) {
                return builtin_lookup(builtin_target, target_name, 0);
            }
            if (forwarding_depth >= 8) {
                return NULL;
            }
            forwarding_depth++;
            char target_file[1024];
            snprintf(target_file, sizeof target_file, "%s.dll", target_module);
            struct module *target = module_by_name(base_name(target_file));
            if (!target) {
                char candidate[1024];
                if (import_candidate(target_file, candidate, sizeof candidate) != 0) {
                    forwarding_depth--;
                    return NULL;
                }
                char ignore[256];
                target = load_module_file(candidate, 0, 0, ignore, sizeof ignore);
                if (!target) {
                    forwarding_depth--;
                    return NULL;
                }
            }
            void *resolved = export_lookup(target, target_name, 0);
            forwarding_depth--;
            return resolved;
        }
        return mod->base + rva;
    }
    return NULL;
}

static int module_dir(const struct module *mod, char *out, size_t cap)
{
    directory_of(mod->path, out, cap);
    return out[0] != 0;
}

static const char *builtin_module_name(const char *name)
{
    static const char *const names[] = {"kernel32", "kernelbase", "ntdll", "shell32", "user32", "gdi32", "advapi32", "msvcrt"};
    char short_name[96];
    copy_string(short_name, sizeof short_name, name);
    char *dot = strrchr(short_name, '.');
    if (dot) {
        *dot = 0;
    }
    for (size_t i = 0; i < sizeof names / sizeof names[0]; i++) {
        if (name_equal(short_name, names[i])) {
            if (name_equal(short_name, "kernelbase") || name_equal(short_name, "kernel32")) {
                return "kernel32.dll";
            }
            if (name_equal(short_name, "ntdll")) {
                return "ntdll.dll";
            }
            if (name_equal(short_name, "shell32")) {
                return "shell32.dll";
            }
            if (name_equal(short_name, "user32")) {
                return "user32.dll";
            }
            if (name_equal(short_name, "gdi32")) {
                return "gdi32.dll";
            }
            if (name_equal(short_name, "advapi32")) {
                return "advapi32.dll";
            }
            if (name_equal(short_name, "msvcrt")) {
                return "msvcrt.dll";
            }
            return names[i];
        }
    }
    return NULL;
}

static int is_builtin(HMODULE module)
{
    uintptr_t value = (uintptr_t)module;
    return value == 0x30000001u || value == 0x30000002u || value == 0x30000003u ||
           value == 0x30000004u || value == 0x30000005u || value == 0x30000006u;
}

static const char *builtin_for_handle(HMODULE module)
{
    if ((uintptr_t)module == 0x30000001u) {
        return "kernel32.dll";
    }
    if ((uintptr_t)module == 0x30000002u) {
        return "ntdll.dll";
    }
    if ((uintptr_t)module == 0x30000003u) {
        return "shell32.dll";
    }
    if ((uintptr_t)module == 0x30000004u) {
        return "user32.dll";
    }
    if ((uintptr_t)module == 0x30000005u) {
        return "gdi32.dll";
    }
    if ((uintptr_t)module == 0x30000006u) {
        return "advapi32.dll";
    }
    return NULL;
}

/* --------------------------------------------------------- Win32 thunks */

static BOOL WINAPI tw_CloseHandle(HANDLE handle);
static BOOL WINAPI tw_WriteFile(HANDLE handle, LPCVOID buffer, DWORD length, LPDWORD written, LPVOID overlapped);
static BOOL WINAPI tw_ReadFile(HANDLE handle, LPVOID buffer, DWORD length, LPDWORD read, LPVOID overlapped);
static BOOL WINAPI tw_WriteConsoleW(HANDLE handle, LPCVOID buffer, DWORD chars, LPDWORD written, LPVOID reserved);
static HANDLE WINAPI tw_CreateFileW(LPCWSTR path, DWORD access, DWORD share, LPVOID security, DWORD disposition, DWORD flags, HANDLE template_file);
static BOOL WINAPI tw_DeleteFileW(LPCWSTR path);
static BOOL WINAPI tw_CreateDirectoryW(LPCWSTR path, LPVOID security);
static DWORD WINAPI tw_GetFileAttributesW(LPCWSTR path);
static DWORD WINAPI tw_GetFileSize(HANDLE handle, LPDWORD high);
static DWORD WINAPI tw_SetFilePointer(HANDLE handle, i32 distance, LPDWORD high, DWORD method);
static BOOL WINAPI tw_GetCurrentDirectoryW(DWORD length, LPWSTR buffer);
static BOOL WINAPI tw_SetCurrentDirectoryW(LPCWSTR path);
static DWORD WINAPI tw_GetEnvironmentVariableW(LPCWSTR name, LPWSTR buffer, DWORD length);
static LPWSTR WINAPI tw_GetCommandLineW(void);
static LPSTR WINAPI tw_GetCommandLineA(void);
static LPWCH WINAPI tw_GetEnvironmentStringsW(void);
static BOOL WINAPI tw_FreeEnvironmentStringsW(LPWCH strings);

static int tw_handle_slot(HANDLE handle)
{
    uintptr_t value = (uintptr_t)handle;
    if (value >= 0x100 && value < 0x100 + TW_MAX_HANDLES) {
        int slot = (int)(value - 0x100);
        return handles[slot].used ? slot : -1;
    }
    return -1;
}

static int tw_std_fd(HANDLE handle)
{
    if (handle == tw_stdin) {
        return 0;
    }
    if (handle == tw_stdout) {
        return 1;
    }
    if (handle == tw_stderr) {
        return 2;
    }
    return -1;
}

static HANDLE tw_open_handle(int fd)
{
    for (int i = 0; i < TW_MAX_HANDLES; i++) {
        if (!handles[i].used) {
            handles[i].used = 1;
            handles[i].fd = fd;
            return (HANDLE)(uintptr_t)(0x100 + i);
        }
    }
    close(fd);
    tw_set_error(ERROR_NOT_ENOUGH_MEMORY);
    return INVALID_HANDLE_VALUE;
}

static int tw_path_to_unix(LPCWSTR wide, char *out, size_t cap)
{
    char text[1024];
    if (!wide || !u16_to_u8(wide, text, sizeof text)) {
        tw_set_error(ERROR_INVALID_PARAMETER);
        return -1;
    }
    const char *p = text;
    if (p[0] == '\\' && p[1] == '\\' && p[2] == '?' && p[3] == '\\') {
        p += 4;
    } else if (p[0] == '\\' && p[1] == '?' && p[2] == '?' && p[3] == '\\') {
        p += 4;
    }
    if (p[0] == '\\' && p[1] == '\\') {
        tw_set_error(ERROR_ACCESS_DENIED);
        return -1; /* UNC/network namespaces are outside the app sandbox. */
    }
    if (p[0] && p[1] == ':' && (p[2] == '\\' || p[2] == '/')) {
        if (ascii_lower((unsigned char)p[0]) != 'c') {
            tw_set_error(ERROR_FILE_NOT_FOUND);
            return -1;
        }
        p += 2;
    } else if (p[0] && p[1] == ':') {
        if (ascii_lower((unsigned char)p[0]) != 'c') {
            tw_set_error(ERROR_FILE_NOT_FOUND);
            return -1;
        }
        p += 2;
    }
    if (*p == 0) {
        p = "/";
    }
    char normalized[1024];
    size_t used = 0;
    int absolute = *p == '/' || *p == '\\';
    copy_string(normalized, sizeof normalized, TW_WINDOWS_ROOT);
    used = strlen(normalized);
    if (used && normalized[used - 1] != '/') {
        normalized[used++] = '/';
        normalized[used] = 0;
    }
    while (*p && used + 1 < sizeof normalized) {
        char c = *p++;
        if (c == '\\') {
            c = '/';
        }
        if (c == '/' && absolute && used && normalized[used - 1] == '/') {
            continue;
        }
        if (c == '/' && used && normalized[used - 1] == '/') {
            continue;
        }
        if (c == '.' && p[0] == '.' && (p[1] == '/' || p[1] == '\\' || p[1] == 0)) {
            tw_set_error(ERROR_ACCESS_DENIED);
            return -1; /* never let a Windows path escape its namespace */
        }
        normalized[used++] = c;
    }
    normalized[used] = 0;
    copy_string(out, cap, normalized);
    return 0;
}

static void tw_prepare_windows_root(void)
{
    mkdir("/home/tiger/.tigerwin", 0700);
    mkdir(TW_WINDOWS_ROOT, 0700);
    mkdir(TW_WINDOWS_ROOT "/tmp", 0700);
    copy_string(tw_cwd, sizeof tw_cwd, TW_WINDOWS_ROOT);
}

static void tw_unix_to_win(const char *path, char *out, size_t cap)
{
    size_t used = 0;
    if (!path || !*path) {
        copy_string(out, cap, "C:\\");
        return;
    }
    if (used + 3 < cap) {
        out[used++] = 'C';
        out[used++] = ':';
        if (path[0] != '/') {
            out[used++] = '\\';
        }
    }
    for (const char *p = path; *p && used + 1 < cap; p++) {
        out[used++] = *p == '/' ? '\\' : *p;
    }
    out[used] = 0;
}

static HANDLE WINAPI tw_GetStdHandle(DWORD which)
{
    if (which == STD_INPUT_HANDLE) {
        return tw_stdin;
    }
    if (which == STD_OUTPUT_HANDLE) {
        return tw_stdout;
    }
    if (which == STD_ERROR_HANDLE) {
        return tw_stderr;
    }
    tw_set_error(ERROR_INVALID_PARAMETER);
    return INVALID_HANDLE_VALUE;
}

static int WINAPI tw_GetLastError(void)
{
    return (int)tw_last_error;
}

static void WINAPI tw_SetLastError(DWORD error)
{
    tw_set_error(error);
}

static int tw_write_all(int fd, const void *buffer, size_t length)
{
    size_t done = 0;
    while (done < length) {
        ssize_t n = write(fd, (const u8 *)buffer + done, length - done);
        if (n <= 0) {
            return 0;
        }
        done += (size_t)n;
    }
    return 1;
}

static BOOL WINAPI tw_WriteFile(HANDLE handle, LPCVOID buffer, DWORD length, LPDWORD written, LPVOID overlapped)
{
    (void)overlapped;
    int fd = tw_std_fd(handle);
    if (fd < 0) {
        int slot = tw_handle_slot(handle);
        fd = slot >= 0 ? handles[slot].fd : -1;
    }
    if (fd < 0) {
        tw_set_error(ERROR_INVALID_HANDLE);
        return FALSE;
    }
    if (!buffer && length) {
        tw_set_error(ERROR_INVALID_PARAMETER);
        return FALSE;
    }
    size_t done = 0;
    while (done < length) {
        ssize_t n = write(fd, (const u8 *)buffer + done, length - done);
        if (n <= 0) {
            tw_set_error(ERROR_ACCESS_DENIED);
            return FALSE;
        }
        done += (size_t)n;
    }
    if (written) {
        *written = length;
    }
    return TRUE;
}

static BOOL WINAPI tw_ReadFile(HANDLE handle, LPVOID buffer, DWORD length, LPDWORD read_count, LPVOID overlapped)
{
    (void)overlapped;
    int fd = tw_std_fd(handle);
    if (fd < 0) {
        int slot = tw_handle_slot(handle);
        fd = slot >= 0 ? handles[slot].fd : -1;
    }
    if (fd < 0) {
        tw_set_error(ERROR_INVALID_HANDLE);
        return FALSE;
    }
    ssize_t n = read(fd, buffer, length);
    if (n < 0) {
        tw_set_error(ERROR_ACCESS_DENIED);
        return FALSE;
    }
    if (read_count) {
        *read_count = (DWORD)n;
    }
    return TRUE;
}

static BOOL WINAPI tw_WriteConsoleW(HANDLE handle, LPCVOID buffer, DWORD chars, LPDWORD written, LPVOID reserved)
{
    (void)reserved;
    int fd = tw_std_fd(handle);
    if (fd < 0) {
        tw_set_error(ERROR_INVALID_HANDLE);
        return FALSE;
    }
    if (!buffer && chars) {
        tw_set_error(ERROR_INVALID_PARAMETER);
        return FALSE;
    }
    const wchar16 *wide = buffer;
    char utf8[4096];
    size_t used = 0;
    for (DWORD i = 0; i < chars; i++) {
        u32 code = wide[i];
        if (code >= 0xd800 && code <= 0xdbff && i + 1 < chars) {
            u32 low = wide[i + 1];
            if (low >= 0xdc00 && low <= 0xdfff) {
                code = 0x10000 + ((code - 0xd800) << 10) + (low - 0xdc00);
                i++;
            }
        }
        char encoded[4];
        size_t n = 0;
        if (code < 0x80) {
            encoded[n++] = (char)code;
        } else if (code < 0x800) {
            encoded[n++] = (char)(0xc0 | (code >> 6));
            encoded[n++] = (char)(0x80 | (code & 0x3f));
        } else if (code < 0x10000) {
            encoded[n++] = (char)(0xe0 | (code >> 12));
            encoded[n++] = (char)(0x80 | ((code >> 6) & 0x3f));
            encoded[n++] = (char)(0x80 | (code & 0x3f));
        } else {
            encoded[n++] = (char)(0xf0 | (code >> 18));
            encoded[n++] = (char)(0x80 | ((code >> 12) & 0x3f));
            encoded[n++] = (char)(0x80 | ((code >> 6) & 0x3f));
            encoded[n++] = (char)(0x80 | (code & 0x3f));
        }
        if (used + n > sizeof utf8) {
            if (!tw_write_all(fd, utf8, used)) {
                tw_set_error(ERROR_ACCESS_DENIED);
                return FALSE;
            }
            used = 0;
        }
        memcpy(utf8 + used, encoded, n);
        used += n;
    }
    if (!tw_write_all(fd, utf8, used)) {
        tw_set_error(ERROR_ACCESS_DENIED);
        return FALSE;
    }
    if (written) {
        *written = chars;
    }
    return TRUE;
}

static HANDLE WINAPI tw_CreateFileW(LPCWSTR path, DWORD access, DWORD share, LPVOID security, DWORD disposition, DWORD flags, HANDLE template_file)
{
    (void)share;
    (void)security;
    (void)flags;
    (void)template_file;
    char unix_path[1024];
    if (tw_path_to_unix(path, unix_path, sizeof unix_path) != 0) {
        return INVALID_HANDLE_VALUE;
    }
    int open_flags;
    if ((access & GENERIC_READ) && (access & GENERIC_WRITE)) {
        open_flags = O_RDWR;
    } else if (access & GENERIC_WRITE) {
        open_flags = O_WRONLY;
    } else {
        open_flags = O_RDONLY;
    }
    switch (disposition) {
        case CREATE_NEW:
            open_flags |= O_CREAT | O_EXCL;
            break;
        case CREATE_ALWAYS:
            open_flags |= O_CREAT | O_TRUNC;
            break;
        case OPEN_ALWAYS:
            open_flags |= O_CREAT;
            break;
        case TRUNCATE_EXISTING:
            open_flags |= O_TRUNC;
            break;
        case OPEN_EXISTING:
            break;
        default:
            tw_set_error(ERROR_INVALID_PARAMETER);
            return INVALID_HANDLE_VALUE;
    }
    int fd = open(unix_path, open_flags, 0666);
    if (fd < 0) {
        tw_set_error(errno == ENOENT ? ERROR_FILE_NOT_FOUND : ERROR_ACCESS_DENIED);
        return INVALID_HANDLE_VALUE;
    }
    return tw_open_handle(fd);
}

static BOOL WINAPI tw_CloseHandle(HANDLE handle)
{
    if (handle == tw_stdin || handle == tw_stdout || handle == tw_stderr) {
        return TRUE;
    }
    struct tw_thread *thread = tw_thread_from_handle(handle);
    if (thread) {
        int thread_slot = tw_thread_handle_slot(handle);
        thread_handles[thread_slot].used = 0;
        thread_handles[thread_slot].thread = NULL;
        if (!thread->joined) {
            /* A Windows thread handle may be closed without waiting. Detach the
             * pthread so its kernel slot is reaped after the worker exits. */
            (void)pthread_detach(thread->host);
            thread->joined = 1;
        }
        tw_thread_unref(thread);
        return TRUE;
    }
    int slot = tw_handle_slot(handle);
    if (slot < 0) {
        tw_set_error(ERROR_INVALID_HANDLE);
        return FALSE;
    }
    close(handles[slot].fd);
    handles[slot].used = 0;
    handles[slot].fd = -1;
    return TRUE;
}

static BOOL WINAPI tw_DeleteFileW(LPCWSTR path)
{
    char unix_path[1024];
    if (tw_path_to_unix(path, unix_path, sizeof unix_path) != 0) {
        return FALSE;
    }
    if (unlink(unix_path) != 0) {
        tw_set_error(errno == ENOENT ? ERROR_FILE_NOT_FOUND : ERROR_ACCESS_DENIED);
        return FALSE;
    }
    return TRUE;
}

static BOOL WINAPI tw_CreateDirectoryW(LPCWSTR path, LPVOID security)
{
    (void)security;
    char unix_path[1024];
    if (tw_path_to_unix(path, unix_path, sizeof unix_path) != 0) {
        return FALSE;
    }
    if (mkdir(unix_path, 0777) != 0) {
        tw_set_error(ERROR_ACCESS_DENIED);
        return FALSE;
    }
    return TRUE;
}

static DWORD WINAPI tw_GetFileAttributesW(LPCWSTR path)
{
    char unix_path[1024];
    struct stat st;
    if (tw_path_to_unix(path, unix_path, sizeof unix_path) != 0 || stat(unix_path, &st) != 0) {
        tw_set_error(ERROR_FILE_NOT_FOUND);
        return 0xffffffffu;
    }
    return (st.st_mode & S_IFDIR) ? FILE_ATTRIBUTE_DIRECTORY : FILE_ATTRIBUTE_NORMAL;
}

static DWORD WINAPI tw_GetFileSize(HANDLE handle, LPDWORD high)
{
    int fd = tw_handle_slot(handle);
    struct stat st;
    if (fd < 0 || fstat(handles[fd].fd, &st) != 0) {
        tw_set_error(ERROR_INVALID_HANDLE);
        return 0xffffffffu;
    }
    if (high) {
        *high = (DWORD)((u64)st.st_size >> 32);
    }
    return (DWORD)st.st_size;
}

static DWORD WINAPI tw_SetFilePointer(HANDLE handle, i32 distance, LPDWORD high, DWORD method)
{
    int slot = tw_handle_slot(handle);
    if (slot < 0) {
        tw_set_error(ERROR_INVALID_HANDLE);
        return 0xffffffffu;
    }
    int whence = method == 1 ? SEEK_CUR : method == 2 ? SEEK_END : SEEK_SET;
    off_t base = high ? (off_t)(((u64)*high << 32) | (u32)distance) : (off_t)distance;
    off_t at = lseek(handles[slot].fd, base, whence);
    if (at < 0) {
        tw_set_error(ERROR_INVALID_PARAMETER);
        return 0xffffffffu;
    }
    if (high) {
        *high = (DWORD)((u64)at >> 32);
    }
    return (DWORD)at;
}

static BOOL WINAPI tw_GetCurrentDirectoryW(DWORD length, LPWSTR buffer)
{
    char unix[512];
    char win[1024];
    if (!getcwd(unix, sizeof unix)) {
        copy_string(unix, sizeof unix, tw_cwd[0] ? tw_cwd : "/home/tiger");
    }
    tw_unix_to_win(unix, win, sizeof win);
    u16 *wide = u8_to_u16_alloc(win);
    if (!wide) {
        tw_set_error(ERROR_NOT_ENOUGH_MEMORY);
        return FALSE;
    }
    size_t need = 1;
    while (wide[need - 1]) {
        need++;
    }
    if (length < need) {
        free(wide);
        tw_set_error(ERROR_INSUFFICIENT_BUFFER);
        return FALSE;
    }
    memcpy(buffer, wide, need * sizeof(u16));
    free(wide);
    return TRUE;
}

static BOOL WINAPI tw_SetCurrentDirectoryW(LPCWSTR path)
{
    char unix_path[1024];
    if (tw_path_to_unix(path, unix_path, sizeof unix_path) != 0) {
        return FALSE;
    }
    if (chdir(unix_path) != 0) {
        tw_set_error(ERROR_FILE_NOT_FOUND);
        return FALSE;
    }
    copy_string(tw_cwd, sizeof tw_cwd, unix_path);
    return TRUE;
}

static DWORD WINAPI tw_GetEnvironmentVariableW(LPCWSTR name, LPWSTR buffer, DWORD length)
{
    char key[256];
    if (!name || !u16_to_u8(name, key, sizeof key)) {
        tw_set_error(ERROR_INVALID_PARAMETER);
        return 0;
    }
    extern char **environ;
    for (char **entry = environ; entry && *entry; entry++) {
        const char *eq = strchr(*entry, '=');
        if (!eq || (size_t)(eq - *entry) != strlen(key) || strncmp(*entry, key, strlen(key)) != 0) {
            continue;
        }
        u16 *wide = u8_to_u16_alloc(eq + 1);
        if (!wide) {
            tw_set_error(ERROR_NOT_ENOUGH_MEMORY);
            return 0;
        }
        size_t need = 1;
        while (wide[need - 1]) {
            need++;
        }
        DWORD result = (DWORD)need;
        if (buffer && length >= need) {
            memcpy(buffer, wide, need * sizeof(u16));
        } else if (buffer) {
            tw_set_error(ERROR_INSUFFICIENT_BUFFER);
            result = (DWORD)need;
        }
        free(wide);
        return result;
    }
    tw_set_error(ERROR_ENVVAR_NOT_FOUND);
    return 0;
}

static LPWSTR WINAPI tw_GetCommandLineW(void)
{
    return tw_command_line_w;
}

static LPSTR WINAPI tw_GetCommandLineA(void)
{
    return tw_command_line_a;
}

static LPWCH WINAPI tw_GetEnvironmentStringsW(void)
{
    extern char **environ;
    size_t bytes = 2;
    for (char **entry = environ; entry && *entry; entry++) {
        bytes += strlen(*entry) * 2 + 2;
    }
    u16 *block = malloc(bytes * sizeof(u16));
    if (!block) {
        tw_set_error(ERROR_NOT_ENOUGH_MEMORY);
        return NULL;
    }
    size_t at = 0;
    for (char **entry = environ; entry && *entry; entry++) {
        u16 *line = u8_to_u16_alloc(*entry);
        if (!line) {
            continue;
        }
        for (size_t i = 0; line[i]; i++) {
            block[at++] = line[i];
        }
        block[at++] = 0;
        free(line);
    }
    block[at] = 0;
    return block;
}

static BOOL WINAPI tw_FreeEnvironmentStringsW(LPWCH strings)
{
    free(strings);
    return TRUE;
}

static int WINAPI tw_lstrlenA(LPCSTR text)
{
    return text ? (int)strlen(text) : 0;
}

static int WINAPI tw_lstrlenW(LPCWSTR text)
{
    int n = 0;
    if (text) {
        while (text[n]) {
            n++;
        }
    }
    return n;
}

static LPWSTR WINAPI tw_lstrcpyW(LPWSTR dest, LPCWSTR source)
{
    LPWSTR out = dest;
    while (source && *source) {
        *dest++ = *source++;
    }
    *dest = 0;
    return out;
}

static int WINAPI tw_lstrcmpiW(LPCWSTR a, LPCWSTR b)
{
    while (a && b && *a && *b) {
        int ca = ascii_lower((unsigned char)*a++);
        int cb = ascii_lower((unsigned char)*b++);
        if (ca != cb) {
            return ca - cb;
        }
    }
    return (a && *a) - (b && *b);
}

static int WINAPI tw_MultiByteToWideChar(UINT codepage, DWORD flags, LPCSTR text, int length, LPWSTR wide, int wide_length)
{
    (void)codepage;
    (void)flags;
    if (!text) {
        return 0;
    }
    if (length < 0) {
        length = (int)strlen(text);
    }
    char source[4096];
    if ((size_t)length >= sizeof source) {
        length = (int)sizeof source - 1;
    }
    memcpy(source, text, (size_t)length);
    source[length] = 0;
    u16 *converted = u8_to_u16_alloc(source);
    if (!converted) {
        tw_set_error(ERROR_NOT_ENOUGH_MEMORY);
        return 0;
    }
    int need = 0;
    while (converted[need]) {
        need++;
    }
    need++;
    if (wide && wide_length >= need) {
        memcpy(wide, converted, (size_t)need * sizeof(u16));
    }
    free(converted);
    return need;
}

static int WINAPI tw_WideCharToMultiByte(UINT codepage, DWORD flags, LPCWSTR wide, int length, LPSTR text, int text_length, LPCSTR default_char, BOOL *used_default)
{
    (void)codepage;
    (void)flags;
    (void)default_char;
    if (used_default) {
        *used_default = FALSE;
    }
    if (!wide) {
        return 0;
    }
    wchar16 source[4096];
    if (length < 0) {
        int n = 0;
        while (wide[n] && n < 4095) {
            source[n] = wide[n];
            n++;
        }
        source[n] = 0;
        length = n;
    } else {
        if ((size_t)length >= sizeof source / sizeof source[0]) {
            length = (int)(sizeof source / sizeof source[0]) - 1;
        }
        memcpy(source, wide, (size_t)length * sizeof(u16));
        source[length] = 0;
    }
    char converted[8192];
    int need = u16_to_u8(source, converted, sizeof converted) + 1;
    if (text && text_length >= need) {
        memcpy(text, converted, (size_t)need);
    }
    return need;
}

static void *WINAPI tw_HeapAlloc(HANDLE heap, DWORD flags, SIZE_T bytes)
{
    (void)heap;
    void *memory = calloc(1, (size_t)(bytes ? bytes : 1));
    if (!memory) {
        tw_set_error(ERROR_NOT_ENOUGH_MEMORY);
        return NULL;
    }
    if (!(flags & HEAP_ZERO_MEMORY)) {
        /* calloc is deliberately conservative: handing zeroed memory is still
         * a valid HeapAlloc result, and avoids leaking loader data. */
    }
    return memory;
}

static void *WINAPI tw_HeapReAlloc(HANDLE heap, DWORD flags, LPVOID memory, SIZE_T bytes)
{
    (void)heap;
    (void)flags;
    void *out = realloc(memory, (size_t)(bytes ? bytes : 1));
    if (!out) {
        tw_set_error(ERROR_NOT_ENOUGH_MEMORY);
    }
    return out;
}

static BOOL WINAPI tw_HeapFree(HANDLE heap, DWORD flags, LPVOID memory)
{
    (void)heap;
    (void)flags;
    free(memory);
    return TRUE;
}

static HANDLE WINAPI tw_GetProcessHeap(void)
{
    return (HANDLE)(uintptr_t)0x200;
}

static LPVOID WINAPI tw_VirtualAlloc(LPVOID address, SIZE_T size, DWORD allocation_type, DWORD protect)
{
    if (!size || size > TW_MAX_IMAGE) {
        tw_set_error(ERROR_INVALID_PARAMETER);
        return NULL;
    }
    if (protect == PAGE_EXECUTE_READWRITE) {
        tw_set_error(ERROR_INVALID_PARAMETER);
        return NULL;
    }
    int prot = PROT_READ | PROT_WRITE;
    if (protect == PAGE_READONLY) {
        prot = PROT_READ;
    } else if (protect == PAGE_NOACCESS) {
        prot = PROT_NONE;
    } else if (protect == PAGE_EXECUTE_READ) {
        prot = PROT_READ | PROT_EXEC;
    }
    size_t rounded = ((size_t)size + TW_PAGE - 1) & ~(size_t)(TW_PAGE - 1);
    int flags = MAP_PRIVATE | MAP_ANONYMOUS;
    if (address) {
        flags |= MAP_FIXED;
    }
    void *mapped = mmap(address, rounded, prot, flags, -1, 0);
    if (mapped == MAP_FAILED) {
        tw_set_error(ERROR_NOT_ENOUGH_MEMORY);
        return NULL;
    }
    for (int i = 0; i < TW_MAX_HANDLES; i++) {
        if (!virtual_allocations[i]) {
            virtual_allocations[i] = mapped;
            virtual_sizes[i] = rounded;
            break;
        }
    }
    (void)allocation_type;
    return mapped;
}

static BOOL WINAPI tw_VirtualFree(LPVOID address, SIZE_T size, DWORD free_type)
{
    (void)size;
    for (int i = 0; i < TW_MAX_HANDLES; i++) {
        if (virtual_allocations[i] == address) {
            if (munmap(address, virtual_sizes[i]) != 0) {
                tw_set_error(ERROR_INVALID_PARAMETER);
                return FALSE;
            }
            virtual_allocations[i] = NULL;
            virtual_sizes[i] = 0;
            return TRUE;
        }
    }
    tw_set_error(ERROR_INVALID_PARAMETER);
    (void)free_type;
    return FALSE;
}

static BOOL WINAPI tw_VirtualProtect(LPVOID address, SIZE_T size, DWORD protect, LPDWORD old)
{
    int prot = PROT_READ;
    if (protect == PAGE_READWRITE) {
        prot = PROT_READ | PROT_WRITE;
    } else if (protect == PAGE_NOACCESS) {
        prot = PROT_NONE;
    } else if (protect == PAGE_EXECUTE_READ) {
        prot = PROT_READ | PROT_EXEC;
    } else if (protect == PAGE_EXECUTE_READWRITE) {
        tw_set_error(ERROR_INVALID_PARAMETER);
        return FALSE;
    }
    if (mprotect(address, (size_t)size, prot) != 0) {
        tw_set_error(ERROR_INVALID_PARAMETER);
        return FALSE;
    }
    if (old) {
        *old = PAGE_READWRITE;
    }
    return TRUE;
}

static void WINAPI tw_ExitProcess(UINT code)
{
    tw_tls_detach_all();
    _exit((int)code);
}

static DWORD WINAPI tw_GetCurrentProcessId(void)
{
    return (DWORD)getpid();
}

static DWORD WINAPI tw_GetCurrentThreadId(void)
{
    if (tw_self) {
        return tw_self->tid;
    }
    return (DWORD)tiger_syscall(TIGER_SYS_GETTID_49, 0, 0, 0, 0);
}

static void WINAPI tw_Sleep(DWORD milliseconds)
{
    if (milliseconds) {
        usleep((useconds_t)milliseconds * 1000u);
    }
}

static u64 WINAPI tw_GetTickCount64(void)
{
    struct timespec ts;
    if (clock_gettime(CLOCK_MONOTONIC, &ts) != 0) {
        return 0;
    }
    return (u64)ts.tv_sec * 1000u + (u64)ts.tv_nsec / 1000000u;
}

static DWORD WINAPI tw_GetTickCount(void)
{
    return (DWORD)tw_GetTickCount64();
}

static BOOL WINAPI tw_QueryPerformanceCounter(i64 *value)
{
    struct timespec ts;
    if (!value || clock_gettime(CLOCK_MONOTONIC, &ts) != 0) {
        return FALSE;
    }
    *value = (i64)ts.tv_sec * 1000000000 + ts.tv_nsec;
    return TRUE;
}

static BOOL WINAPI tw_QueryPerformanceFrequency(i64 *value)
{
    if (!value) {
        return FALSE;
    }
    *value = 1000000000;
    return TRUE;
}

static void WINAPI tw_RtlZeroMemory(LPVOID memory, SIZE_T bytes)
{
    if (memory && bytes) {
        memset(memory, 0, (size_t)bytes);
    }
}

static void WINAPI tw_RtlCopyMemory(LPVOID dest, LPCVOID source, SIZE_T bytes)
{
    if (dest && source && bytes) {
        memcpy(dest, source, (size_t)bytes);
    }
}

static void WINAPI tw_RtlExitUserProcess(UINT code)
{
    _exit((int)code);
}

static struct module *load_module_file(const char *path, u64 requested, int is_main, char *why, size_t why_len);
static void *builtin_lookup(const char *module, const char *name, u32 ordinal);

#define BUILTIN_KERNEL32 ((HMODULE)(uintptr_t)0x30000001u)
#define BUILTIN_NTDLL ((HMODULE)(uintptr_t)0x30000002u)
#define BUILTIN_SHELL32 ((HMODULE)(uintptr_t)0x30000003u)
#define BUILTIN_USER32 ((HMODULE)(uintptr_t)0x30000004u)
#define BUILTIN_GDI32 ((HMODULE)(uintptr_t)0x30000005u)
#define BUILTIN_ADVAPI32 ((HMODULE)(uintptr_t)0x30000006u)

static HMODULE WINAPI tw_GetModuleHandleW(LPCWSTR name)
{
    if (!name || !name[0]) {
        return main_module ? (HMODULE)main_module->base : NULL;
    }
    char text[256];
    u16_to_u8(name, text, sizeof text);
    const char *builtin = builtin_module_name(text);
    if (builtin) {
        if (name_equal(builtin, "kernel32.dll")) {
            return BUILTIN_KERNEL32;
        }
        if (name_equal(builtin, "ntdll.dll")) {
            return BUILTIN_NTDLL;
        }
        if (name_equal(builtin, "shell32.dll")) {
            return BUILTIN_SHELL32;
        }
        if (name_equal(builtin, "user32.dll")) {
            return BUILTIN_USER32;
        }
        if (name_equal(builtin, "gdi32.dll")) {
            return BUILTIN_GDI32;
        }
        if (name_equal(builtin, "advapi32.dll")) {
            return BUILTIN_ADVAPI32;
        }
        tw_set_error(ERROR_MOD_NOT_FOUND);
        return NULL;
    }
    struct module *mod = module_by_name(base_name(text));
    if (!mod) {
        tw_set_error(ERROR_MOD_NOT_FOUND);
        return NULL;
    }
    return (HMODULE)mod->base;
}

static HMODULE WINAPI tw_GetModuleHandleA(LPCSTR name)
{
    if (!name) {
        return tw_GetModuleHandleW(NULL);
    }
    u16 *wide = u8_to_u16_alloc(name);
    if (!wide) {
        return NULL;
    }
    HMODULE result = tw_GetModuleHandleW(wide);
    free(wide);
    return result;
}

static DWORD WINAPI tw_GetModuleFileNameW(HMODULE module, LPWSTR buffer, DWORD length)
{
    struct module *mod = module ? module_by_base(module) : main_module;
    if (!mod || !buffer || !length) {
        tw_set_error(ERROR_INVALID_PARAMETER);
        return 0;
    }
    char win[1024];
    tw_unix_to_win(mod->path, win, sizeof win);
    u16 *wide = u8_to_u16_alloc(win);
    if (!wide) {
        tw_set_error(ERROR_NOT_ENOUGH_MEMORY);
        return 0;
    }
    size_t need = 1;
    while (wide[need - 1]) {
        need++;
    }
    DWORD copied = (DWORD)(need <= length ? need : length);
    memcpy(buffer, wide, (size_t)copied * sizeof(u16));
    if (copied) {
        buffer[copied - 1] = 0;
    }
    free(wide);
    return copied ? copied - 1 : 0;
}

static HMODULE WINAPI tw_LoadLibraryW(LPCWSTR name)
{
    if (!name) {
        tw_set_error(ERROR_INVALID_PARAMETER);
        return NULL;
    }
    char text[512];
    u16_to_u8(name, text, sizeof text);
    const char *builtin = builtin_module_name(text);
    if (builtin) {
        return tw_GetModuleHandleW(name);
    }
    char path[1024];
    copy_string(path, sizeof path, text);
    if (!strchr(path, '/') && !strchr(path, '\\') && main_module) {
        char directory[512];
        module_dir(main_module, directory, sizeof directory);
        char candidate[1024];
        snprintf(candidate, sizeof candidate, "%s/%s", directory, path);
        copy_string(path, sizeof path, candidate);
    }
    char why[256];
    struct module *mod = load_module_file(path, 0, 0, why, sizeof why);
    if (!mod) {
        tw_set_error(ERROR_MOD_NOT_FOUND);
        return NULL;
    }
    mod->refs++;
    return (HMODULE)mod->base;
}

static HMODULE WINAPI tw_LoadLibraryA(LPCSTR name)
{
    if (!name) {
        return NULL;
    }
    u16 *wide = u8_to_u16_alloc(name);
    if (!wide) {
        return NULL;
    }
    HMODULE result = tw_LoadLibraryW(wide);
    free(wide);
    return result;
}

static void *WINAPI tw_GetProcAddress(HMODULE module, LPCSTR name)
{
    if (!module || !name) {
        tw_set_error(ERROR_INVALID_PARAMETER);
        return NULL;
    }
    if (is_builtin(module)) {
        const char *builtin = builtin_for_handle(module);
        void *address = builtin_lookup(builtin, name, 0);
        if (!address) {
            tw_set_error(ERROR_PROC_NOT_FOUND);
        }
        return address;
    }
    struct module *mod = module_by_base(module);
    if (!mod) {
        tw_set_error(ERROR_MOD_NOT_FOUND);
        return NULL;
    }
    u32 ordinal = (uintptr_t)name < 0x10000u ? (u32)(uintptr_t)name : 0;
    void *address = export_lookup(mod, ordinal ? NULL : name, ordinal);
    if (!address) {
        tw_set_error(ERROR_PROC_NOT_FOUND);
    }
    return address;
}

static BOOL WINAPI tw_FreeLibrary(HMODULE module)
{
    if (!module) {
        tw_set_error(ERROR_INVALID_PARAMETER);
        return FALSE;
    }
    if (is_builtin(module)) {
        return TRUE;
    }
    struct module *mod = module_by_base(module);
    if (!mod || mod->is_main) {
        tw_set_error(ERROR_INVALID_HANDLE);
        return FALSE;
    }
    if (mod->refs > 1) {
        mod->refs--;
        return TRUE;
    }
    if (mod->initialised && mod->entry_rva) {
        typedef BOOL(WINAPI * dllmain_fn)(HMODULE, DWORD, LPVOID);
        dllmain_fn detach = (dllmain_fn)(void *)(mod->base + mod->entry_rva);
        detach((HMODULE)mod->base, DLL_PROCESS_DETACH, NULL);
    }
    tw_tls_callbacks(mod, DLL_PROCESS_DETACH);
    int slot = (int)(mod - modules);
    int last = module_count - 1;
    free_module(mod);
    if (slot != last) {
        modules[slot] = modules[last];
        if (main_module == &modules[last]) {
            main_module = &modules[slot];
        }
        memset(&modules[last], 0, sizeof modules[last]);
    }
    module_count--;
    return TRUE;
}

static BOOL WINAPI tw_DisableThreadLibraryCalls(HMODULE module)
{
    (void)module;
    return TRUE;
}

static void WINAPI tw_OutputDebugStringA(LPCSTR text)
{
    if (text) {
        (void)write(2, text, strlen(text));
    }
}

static void WINAPI tw_OutputDebugStringW(LPCWSTR text)
{
    char utf8[1024];
    if (text) {
        u16_to_u8(text, utf8, sizeof utf8);
        (void)write(2, utf8, strlen(utf8));
    }
}

static LPVOID WINAPI tw_LocalAlloc(DWORD flags, SIZE_T bytes)
{
    (void)flags;
    return tw_alloc((size_t)bytes);
}

static LPVOID WINAPI tw_LocalFree(LPVOID memory)
{
    free(memory);
    return NULL;
}

static LPWSTR *WINAPI tw_CommandLineToArgvW(LPCWSTR command_line, int *count)
{
    if (!command_line || !count) {
        tw_set_error(ERROR_INVALID_PARAMETER);
        return NULL;
    }
    LPWSTR *arguments = calloc(256, sizeof(LPWSTR));
    if (!arguments) {
        tw_set_error(ERROR_NOT_ENOUGH_MEMORY);
        return NULL;
    }
    int n = 0;
    const wchar16 *p = command_line;
    while (*p && n < 255) {
        while (*p == ' ' || *p == '\t') {
            p++;
        }
        if (!*p) {
            break;
        }
        int quoted = 0;
        size_t cap = 64, used = 0;
        wchar16 *word = malloc(cap * sizeof(wchar16));
        if (!word) {
            break;
        }
        while (*p) {
            if (*p == '\\' && p[1] == '"') {
                p++;
                if (used + 1 >= cap) {
                    cap *= 2;
                    wchar16 *grown = realloc(word, cap * sizeof(wchar16));
                    if (!grown) {
                        break;
                    }
                    word = grown;
                }
                word[used++] = '"';
                p++;
                continue;
            }
            if (*p == '"') {
                quoted = !quoted;
                p++;
                continue;
            }
            if (!quoted && (*p == ' ' || *p == '\t')) {
                break;
            }
            if (used + 1 >= cap) {
                cap *= 2;
                wchar16 *grown = realloc(word, cap * sizeof(wchar16));
                if (!grown) {
                    break;
                }
                word = grown;
            }
            word[used++] = *p++;
        }
        word[used] = 0;
        arguments[n++] = word;
    }
    *count = n;
    return arguments;
}

/* ------------------------------------------------------- USER32 / GDI32 */

static LRESULT WINAPI tw_DefWindowProcW(HWND hwnd, UINT message, WPARAM wparam, LPARAM lparam);

static HWND tw_hwnd_from_slot(int slot)
{
    return (HWND)(uintptr_t)(0x31000000u + (u32)slot);
}

static int tw_hwnd_slot(HWND hwnd)
{
    uintptr_t value = (uintptr_t)hwnd;
    if (value >= 0x31000000u && value < 0x31000000u + TW_MAX_GUI_WINDOWS) {
        int slot = (int)(value - 0x31000000u);
        return gui_windows[slot].used ? slot : -1;
    }
    return -1;
}

static struct tw_gui_window *tw_gui_window(HWND hwnd)
{
    int slot = tw_hwnd_slot(hwnd);
    return slot >= 0 ? &gui_windows[slot] : NULL;
}

static HDC tw_hdc_from_slot(int slot)
{
    return (HDC)(uintptr_t)(0x32000000u + (u32)slot);
}

static struct tw_gui_window *tw_hdc_window(HDC hdc)
{
    uintptr_t value = (uintptr_t)hdc;
    if (value >= 0x32000000u && value < 0x32000000u + TW_MAX_GUI_WINDOWS) {
        int slot = (int)(value - 0x32000000u);
        if (gui_windows[slot].used) {
            return &gui_windows[slot];
        }
    }
    return NULL;
}

static HBRUSH tw_brush_from_slot(int slot)
{
    return (HBRUSH)(uintptr_t)(0x33000000u + (u32)slot);
}

static int tw_brush_slot(HBRUSH brush)
{
    uintptr_t value = (uintptr_t)brush;
    if (value >= 0x33000000u && value < 0x33000000u + TW_MAX_GDI_OBJECTS) {
        int slot = (int)(value - 0x33000000u);
        return gdi_objects[slot].used ? slot : -1;
    }
    return -1;
}

static u32 tw_colorref_to_argb(DWORD color)
{
    return 0xff000000u | ((color & 0x000000ffu) << 16) | (color & 0x0000ff00u) | ((color >> 16) & 0x000000ffu);
}

static void tw_queue_message(HWND hwnd, UINT message, WPARAM wparam, LPARAM lparam)
{
    if (queue_count >= TW_MAX_MESSAGES) {
        tw_set_error(ERROR_NOT_ENOUGH_MEMORY);
        return;
    }
    MSG *msg = &queued_messages[(queue_head + queue_count) % TW_MAX_MESSAGES];
    memset(msg, 0, sizeof *msg);
    msg->hwnd = hwnd;
    msg->message = message;
    msg->wParam = wparam;
    msg->lParam = lparam;
    msg->time = (DWORD)(clock() / (CLOCKS_PER_SEC / 1000));
    queue_count++;
}

static int tw_pop_message(MSG *out, int remove)
{
    if (queue_count <= 0) {
        return 0;
    }
    MSG *msg = &queued_messages[queue_head];
    if (out) {
        *out = *msg;
    }
    if (remove) {
        queue_head = (queue_head + 1) % TW_MAX_MESSAGES;
        queue_count--;
    }
    return 1;
}

static struct tw_window_class *tw_find_class(const char *name)
{
    if (!name) {
        return NULL;
    }
    for (int i = 0; i < TW_MAX_CLASSES; i++) {
        if (window_classes[i].used && name_equal(window_classes[i].name, name)) {
            return &window_classes[i];
        }
    }
    return NULL;
}

static LRESULT tw_send_message(HWND hwnd, UINT message, WPARAM wparam, LPARAM lparam)
{
    struct tw_gui_window *window = tw_gui_window(hwnd);
    if (!window || !window->proc) {
        return 0;
    }
    LRESULT result = window->proc(hwnd, message, wparam, lparam);
    if (message == WM_PAINT && window->tg) {
        /* Present even when the window procedure painted through GetDC instead
         * of EndPaint. EndPaint also presents, so the operation is idempotent. */
        tg_present(window->tg);
    }
    return result;
}

static UINT tw_key_to_vk(int key)
{
    if (key >= TG_KEY_A && key <= TG_KEY_Z) {
        return (UINT)('A' + (key - TG_KEY_A));
    }
    if (key >= TG_KEY_0 && key <= TG_KEY_9) {
        return (UINT)('0' + (key - TG_KEY_0));
    }
    switch (key) {
        case TG_KEY_ESCAPE: return VK_ESCAPE;
        case TG_KEY_TAB: return VK_TAB;
        case TG_KEY_SPACE: return VK_SPACE;
        case TG_KEY_ENTER: return VK_RETURN;
        case TG_KEY_BACKSPACE: return VK_BACK;
        case TG_KEY_DELETE: return VK_DELETE;
        case TG_KEY_HOME: return VK_HOME;
        case TG_KEY_END: return VK_END;
        case TG_KEY_PAGE_UP: return VK_PRIOR;
        case TG_KEY_PAGE_DOWN: return VK_NEXT;
        case TG_KEY_UP: return VK_UP;
        case TG_KEY_DOWN: return VK_DOWN;
        case TG_KEY_LEFT: return VK_LEFT;
        case TG_KEY_RIGHT: return VK_RIGHT;
        default: return 0;
    }
}

static void tw_queue_pointer(struct tw_gui_window *window, const tg_event *event)
{
    LPARAM position = (LPARAM)(((u32)(u16)event->b << 16) | (u16)event->a);
    UINT key_state = 0;
    switch (event->c) {
        case TG_POINTER_MOVE:
            tw_queue_message(window->hwnd, WM_MOUSEMOVE, key_state, position);
            return;
        case TG_POINTER_DOWN:
        case TG_POINTER_UP: {
            int down = event->c == TG_POINTER_DOWN;
            if (event->d & TG_BUTTON_LEFT) {
                tw_queue_message(window->hwnd, down ? WM_LBUTTONDOWN : WM_LBUTTONUP, down ? MK_LBUTTON : 0, position);
            }
            if (event->d & TG_BUTTON_RIGHT) {
                tw_queue_message(window->hwnd, down ? WM_RBUTTONDOWN : WM_RBUTTONUP, down ? MK_RBUTTON : 0, position);
            }
            if (event->d & TG_BUTTON_MIDDLE) {
                tw_queue_message(window->hwnd, down ? WM_MBUTTONDOWN : WM_MBUTTONUP, down ? MK_MBUTTON : 0, position);
            }
            return;
        }
        case TG_POINTER_SCROLL:
            tw_queue_message(window->hwnd, WM_MOUSEWHEEL, (WPARAM)((u32)event->d << 16), position);
            return;
        default:
            return;
    }
}

static void tw_poll_window(struct tw_gui_window *window)
{
    if (!window->tg) {
        return;
    }
    tg_event event;
    while (tg_poll(window->tg, &event) > 0) {
        switch (event.kind) {
            case TG_EVENT_KEY: {
                UINT vk = tw_key_to_vk(event.a);
                if (vk) {
                    tw_queue_message(window->hwnd, WM_KEYDOWN, vk, 1);
                }
                break;
            }
            case TG_EVENT_POINTER:
                tw_queue_pointer(window, &event);
                break;
            case TG_EVENT_CLOSE:
                if (!window->destroy_pending) {
                    tw_queue_message(window->hwnd, WM_CLOSE, 0, 0);
                    window->destroy_pending = 1;
                }
                break;
            case TG_EVENT_RESIZE: {
                int width = tg_width(window->tg);
                int height = tg_height(window->tg);
                window->client.right = width;
                window->client.bottom = height;
                tw_queue_message(window->hwnd, WM_SIZE, 0, (LPARAM)(((u32)(u16)height << 16) | (u16)width));
                break;
            }
            case TG_EVENT_FOCUS:
                tw_queue_message(window->hwnd, WM_ACTIVATE, event.flags ? 1 : 0, 0);
                break;
            default:
                break;
        }
    }
    if (tg_should_close(window->tg) && !window->destroy_pending) {
        tw_queue_message(window->hwnd, WM_CLOSE, 0, 0);
        window->destroy_pending = 1;
    }
}

static void tw_queue_paint(struct tw_gui_window *window)
{
    if (window->paint_pending && window->tg) {
        window->paint_pending = 0;
        tw_queue_message(window->hwnd, WM_PAINT, 0, 0);
    }
}

static ATOM WINAPI tw_RegisterClassExW(const WNDCLASSEXW *cls)
{
    if (!cls || cls->cbSize < sizeof(WNDCLASSEXW) || !cls->lpfnWndProc || !cls->lpszClassName) {
        tw_set_error(ERROR_INVALID_PARAMETER);
        return 0;
    }
    char name[96];
    if (!u16_to_u8(cls->lpszClassName, name, sizeof name) || !name[0]) {
        tw_set_error(ERROR_INVALID_PARAMETER);
        return 0;
    }
    struct tw_window_class *existing = tw_find_class(name);
    if (existing) {
        existing->proc = cls->lpfnWndProc;
        existing->style = cls->style;
        return (ATOM)1;
    }
    for (int i = 0; i < TW_MAX_CLASSES; i++) {
        if (!window_classes[i].used) {
            window_classes[i].used = 1;
            copy_string(window_classes[i].name, sizeof window_classes[i].name, name);
            window_classes[i].proc = cls->lpfnWndProc;
            window_classes[i].style = cls->style;
            return (ATOM)(i + 1);
        }
    }
    tw_set_error(ERROR_NOT_ENOUGH_MEMORY);
    return 0;
}

static ATOM WINAPI tw_RegisterClassExA(const WNDCLASSEXA *cls)
{
    if (!cls || cls->cbSize < sizeof(WNDCLASSEXA) || !cls->lpfnWndProc || !cls->lpszClassName) {
        tw_set_error(ERROR_INVALID_PARAMETER);
        return 0;
    }
    u16 *name = u8_to_u16_alloc(cls->lpszClassName);
    if (!name) {
        tw_set_error(ERROR_NOT_ENOUGH_MEMORY);
        return 0;
    }
    WNDCLASSEXW wide;
    wide.cbSize = sizeof wide;
    wide.style = cls->style;
    wide.lpfnWndProc = cls->lpfnWndProc;
    wide.cbClsExtra = cls->cbClsExtra;
    wide.cbWndExtra = cls->cbWndExtra;
    wide.hInstance = cls->hInstance;
    wide.hIcon = cls->hIcon;
    wide.hCursor = cls->hCursor;
    wide.hbrBackground = cls->hbrBackground;
    wide.lpszMenuName = NULL;
    wide.lpszClassName = name;
    wide.hIconSm = NULL;
    ATOM atom = tw_RegisterClassExW(&wide);
    free(name);
    return atom;
}

static ATOM WINAPI tw_RegisterClassA(const WNDCLASSA *cls)
{
    if (!cls) {
        tw_set_error(ERROR_INVALID_PARAMETER);
        return 0;
    }
    WNDCLASSEXA expanded;
    expanded.cbSize = sizeof expanded;
    expanded.style = cls->style;
    expanded.lpfnWndProc = cls->lpfnWndProc;
    expanded.cbClsExtra = cls->cbClsExtra;
    expanded.cbWndExtra = cls->cbWndExtra;
    expanded.hInstance = cls->hInstance;
    expanded.hIcon = cls->hIcon;
    expanded.hCursor = cls->hCursor;
    expanded.hbrBackground = cls->hbrBackground;
    expanded.lpszMenuName = NULL;
    expanded.lpszClassName = cls->lpszClassName;
    expanded.hIconSm = NULL;
    return tw_RegisterClassExA(&expanded);
}

static HWND WINAPI tw_CreateWindowExW(DWORD ex_style, LPCWSTR class_name, LPCWSTR window_name, DWORD style, int x, int y, int width, int height, HWND parent, HMENU menu, HINSTANCE instance, LPVOID param)
{
    (void)ex_style;
    (void)style;
    (void)x;
    (void)y;
    (void)menu;
    (void)instance;
    (void)param;
    if (parent) {
        tw_set_error(ERROR_CALL_NOT_IMPLEMENTED);
        return NULL;
    }
    char class_text[96];
    char title[96];
    if (!class_name || !u16_to_u8(class_name, class_text, sizeof class_text) || !class_text[0]) {
        tw_set_error(ERROR_INVALID_PARAMETER);
        return NULL;
    }
    struct tw_window_class *cls = tw_find_class(class_text);
    if (!cls) {
        tw_set_error(1407); /* ERROR_CLASS_DOES_NOT_EXIST */
        return NULL;
    }
    u16_to_u8(window_name, title, sizeof title);
    if (width < 64 || width > 1920 || height < 64 || height > 1080) {
        tw_set_error(ERROR_INVALID_PARAMETER);
        return NULL;
    }
    int slot = -1;
    for (int i = 0; i < TW_MAX_GUI_WINDOWS; i++) {
        if (!gui_windows[i].used) {
            slot = i;
            break;
        }
    }
    if (slot < 0) {
        tw_set_error(ERROR_NOT_ENOUGH_MEMORY);
        return NULL;
    }
    tg_window *tg = tg_open(title, width, height);
    if (!tg) {
        tw_set_error(ERROR_NOT_ENOUGH_MEMORY);
        return NULL;
    }
    struct tw_gui_window *window = &gui_windows[slot];
    memset(window, 0, sizeof *window);
    window->used = 1;
    window->hwnd = tw_hwnd_from_slot(slot);
    window->tg = tg;
    window->proc = cls->proc;
    window->client.right = width;
    window->client.bottom = height;
    window->paint_pending = 1;
    copy_string(window->title, sizeof window->title, title);
    LRESULT created = tw_send_message(window->hwnd, WM_CREATE, 0, 0);
    if (created == -1) {
        tg_close(tg);
        memset(window, 0, sizeof *window);
        tw_set_error(ERROR_INVALID_PARAMETER);
        return NULL;
    }
    return window->hwnd;
}

static HWND WINAPI tw_CreateWindowExA(DWORD ex_style, LPCSTR class_name, LPCSTR window_name, DWORD style, int x, int y, int width, int height, HWND parent, HMENU menu, HINSTANCE instance, LPVOID param)
{
    if (!class_name) {
        tw_set_error(ERROR_INVALID_PARAMETER);
        return NULL;
    }
    u16 *class_wide = u8_to_u16_alloc(class_name);
    u16 *title_wide = u8_to_u16_alloc(window_name ? window_name : "");
    if (!class_wide || !title_wide) {
        free(class_wide);
        free(title_wide);
        tw_set_error(ERROR_NOT_ENOUGH_MEMORY);
        return NULL;
    }
    HWND result = tw_CreateWindowExW(ex_style, class_wide, title_wide, style, x, y, width, height, parent, menu, instance, param);
    free(class_wide);
    free(title_wide);
    return result;
}

static BOOL WINAPI tw_ShowWindow(HWND hwnd, int command)
{
    struct tw_gui_window *window = tw_gui_window(hwnd);
    if (!window) {
        return FALSE;
    }
    int previous = window->shown;
    window->shown = command != SW_HIDE;
    if (window->shown) {
        window->paint_pending = 1;
    }
    return previous;
}

static BOOL WINAPI tw_UpdateWindow(HWND hwnd)
{
    struct tw_gui_window *window = tw_gui_window(hwnd);
    if (!window) {
        return FALSE;
    }
    if (window->paint_pending) {
        window->paint_pending = 0;
        tw_send_message(hwnd, WM_PAINT, 0, 0);
    }
    if (window->tg) {
        tg_present(window->tg);
    }
    return TRUE;
}

static BOOL WINAPI tw_DestroyWindow(HWND hwnd)
{
    struct tw_gui_window *window = tw_gui_window(hwnd);
    if (!window) {
        return FALSE;
    }
    tw_send_message(hwnd, WM_DESTROY, 0, 0);
    if (window->tg) {
        tg_close(window->tg);
        window->tg = NULL;
    }
    memset(window, 0, sizeof *window);
    return TRUE;
}

static LRESULT WINAPI tw_DefWindowProcW(HWND hwnd, UINT message, WPARAM wparam, LPARAM lparam)
{
    (void)wparam;
    (void)lparam;
    switch (message) {
        case WM_CLOSE:
            tw_DestroyWindow(hwnd);
            return 0;
        case WM_DESTROY:
            return 0;
        case WM_ERASEBKGND:
            return 1;
        case WM_NCCALCSIZE:
            return 0;
        default:
            return 0;
    }
}

static void WINAPI tw_PostQuitMessage(int code)
{
    quit_posted = 1;
    quit_code = code;
}

static BOOL WINAPI tw_PostMessageW(HWND hwnd, UINT message, WPARAM wparam, LPARAM lparam)
{
    if (hwnd && !tw_gui_window(hwnd)) {
        tw_set_error(ERROR_INVALID_HANDLE);
        return FALSE;
    }
    if (message == WM_QUIT) {
        tw_PostQuitMessage((int)wparam);
        return TRUE;
    }
    tw_queue_message(hwnd, message, wparam, lparam);
    return TRUE;
}

static LRESULT WINAPI tw_SendMessageW(HWND hwnd, UINT message, WPARAM wparam, LPARAM lparam)
{
    if (!tw_gui_window(hwnd)) {
        tw_set_error(ERROR_INVALID_HANDLE);
        return 0;
    }
    return tw_send_message(hwnd, message, wparam, lparam);
}

static BOOL WINAPI tw_GetMessageW(MSG *message, HWND hwnd, UINT first, UINT last)
{
    if (!message) {
        tw_set_error(ERROR_INVALID_PARAMETER);
        return (BOOL)-1;
    }
    for (;;) {
        if (tw_pop_message(message, 1)) {
            if (hwnd && message->hwnd != hwnd) {
                continue;
            }
            if (first || last) {
                if (message->message < first || (last && message->message > last)) {
                    continue;
                }
            }
            return TRUE;
        }
        if (quit_posted) {
            memset(message, 0, sizeof *message);
            message->message = WM_QUIT;
            message->wParam = (WPARAM)quit_code;
            return FALSE;
        }
        for (int i = 0; i < TW_MAX_GUI_WINDOWS; i++) {
            if (gui_windows[i].used) {
                tw_poll_window(&gui_windows[i]);
                tw_queue_paint(&gui_windows[i]);
            }
        }
        if (queue_count) {
            continue;
        }
        tg_window *wait = NULL;
        for (int i = 0; i < TW_MAX_GUI_WINDOWS; i++) {
            if (gui_windows[i].used && gui_windows[i].tg) {
                wait = gui_windows[i].tg;
                break;
            }
        }
        if (wait) {
            tg_wait(wait, 20);
        } else {
            usleep(10000);
        }
    }
}

static BOOL WINAPI tw_PeekMessageW(MSG *message, HWND hwnd, UINT first, UINT last, UINT remove)
{
    if (!message) {
        tw_set_error(ERROR_INVALID_PARAMETER);
        return FALSE;
    }
    for (int i = 0; i < TW_MAX_GUI_WINDOWS; i++) {
        if (gui_windows[i].used) {
            tw_poll_window(&gui_windows[i]);
            tw_queue_paint(&gui_windows[i]);
        }
    }
    for (int i = 0; i < queue_count; i++) {
        MSG *candidate = &queued_messages[(queue_head + i) % TW_MAX_MESSAGES];
        if (hwnd && candidate->hwnd != hwnd) {
            continue;
        }
        if (first || last) {
            if (candidate->message < first || (last && candidate->message > last)) {
                continue;
            }
        }
        *message = *candidate;
        if (remove & PM_REMOVE) {
            if (i == 0) {
                queue_head = (queue_head + 1) % TW_MAX_MESSAGES;
                queue_count--;
            } else {
                for (int j = i; j < queue_count - 1; j++) {
                    queued_messages[(queue_head + j) % TW_MAX_MESSAGES] = queued_messages[(queue_head + j + 1) % TW_MAX_MESSAGES];
                }
                queue_count--;
            }
        }
        return TRUE;
    }
    return FALSE;
}

static BOOL WINAPI tw_TranslateMessage(const MSG *message)
{
    if (!message) {
        return FALSE;
    }
    if (message->message == WM_KEYDOWN || message->message == WM_SYSKEYDOWN) {
        UINT key = (UINT)message->wParam;
        if (key >= '0' && key <= '9') {
            tw_queue_message(message->hwnd, WM_CHAR, key, message->lParam);
            return TRUE;
        }
        if (key >= 'A' && key <= 'Z') {
            tw_queue_message(message->hwnd, WM_CHAR, key, message->lParam);
            return TRUE;
        }
        if (key == VK_SPACE || key == VK_RETURN || key == VK_BACK || key == VK_TAB) {
            tw_queue_message(message->hwnd, WM_CHAR, key, message->lParam);
            return TRUE;
        }
    }
    return TRUE;
}

static LRESULT WINAPI tw_DispatchMessageW(const MSG *message)
{
    if (!message) {
        return 0;
    }
    return tw_send_message(message->hwnd, message->message, message->wParam, message->lParam);
}

static BOOL WINAPI tw_SetWindowTextW(HWND hwnd, LPCWSTR text)
{
    struct tw_gui_window *window = tw_gui_window(hwnd);
    if (!window || !text) {
        tw_set_error(ERROR_INVALID_PARAMETER);
        return FALSE;
    }
    u16_to_u8(text, window->title, sizeof window->title);
    return TRUE;
}

static BOOL WINAPI tw_SetWindowTextA(HWND hwnd, LPCSTR text)
{
    if (!text) {
        tw_set_error(ERROR_INVALID_PARAMETER);
        return FALSE;
    }
    u16 *wide = u8_to_u16_alloc(text);
    if (!wide) {
        return FALSE;
    }
    BOOL result = tw_SetWindowTextW(hwnd, wide);
    free(wide);
    return result;
}

static BOOL WINAPI tw_GetClientRect(HWND hwnd, RECT *rect)
{
    struct tw_gui_window *window = tw_gui_window(hwnd);
    if (!window || !rect) {
        tw_set_error(ERROR_INVALID_PARAMETER);
        return FALSE;
    }
    *rect = window->client;
    return TRUE;
}

static BOOL WINAPI tw_InvalidateRect(HWND hwnd, const RECT *rect, BOOL erase)
{
    (void)rect;
    (void)erase;
    struct tw_gui_window *window = tw_gui_window(hwnd);
    if (!window) {
        tw_set_error(ERROR_INVALID_HANDLE);
        return FALSE;
    }
    window->paint_pending = 1;
    return TRUE;
}

static BOOL WINAPI tw_ValidateRect(HWND hwnd, const RECT *rect)
{
    (void)rect;
    struct tw_gui_window *window = tw_gui_window(hwnd);
    if (!window) {
        tw_set_error(ERROR_INVALID_HANDLE);
        return FALSE;
    }
    window->paint_pending = 0;
    return TRUE;
}

static HDC WINAPI tw_BeginPaint(HWND hwnd, PAINTSTRUCT *paint)
{
    struct tw_gui_window *window = tw_gui_window(hwnd);
    if (!window || !paint) {
        tw_set_error(ERROR_INVALID_PARAMETER);
        return NULL;
    }
    window->paint_pending = 0;
    memset(paint, 0, sizeof *paint);
    paint->hdc = tw_hdc_from_slot(tw_hwnd_slot(hwnd));
    paint->fErase = TRUE;
    paint->rcPaint = window->client;
    return paint->hdc;
}

static BOOL WINAPI tw_EndPaint(HWND hwnd, const PAINTSTRUCT *paint)
{
    (void)paint;
    struct tw_gui_window *window = tw_gui_window(hwnd);
    if (!window) {
        return FALSE;
    }
    if (window->tg) {
        tg_present(window->tg);
    }
    return TRUE;
}

static HDC WINAPI tw_GetDC(HWND hwnd)
{
    struct tw_gui_window *window = tw_gui_window(hwnd);
    if (!window) {
        tw_set_error(ERROR_INVALID_HANDLE);
        return NULL;
    }
    return tw_hdc_from_slot(tw_hwnd_slot(hwnd));
}

static int WINAPI tw_ReleaseDC(HWND hwnd, HDC hdc)
{
    (void)hwnd;
    (void)hdc;
    return tw_gui_window(hwnd) ? 1 : 0;
}

static HBRUSH WINAPI tw_CreateSolidBrush(COLORREF color)
{
    for (int i = 0; i < TW_MAX_GDI_OBJECTS; i++) {
        if (!gdi_objects[i].used) {
            gdi_objects[i].used = 1;
            gdi_objects[i].color = color;
            return tw_brush_from_slot(i);
        }
    }
    tw_set_error(ERROR_NOT_ENOUGH_MEMORY);
    return NULL;
}

static BOOL WINAPI tw_DeleteObject(HGDIOBJ object)
{
    int slot = tw_brush_slot((HBRUSH)object);
    if (slot >= 0) {
        gdi_objects[slot].used = 0;
        for (int i = 0; i < TW_MAX_GUI_WINDOWS; i++) {
            if (gui_windows[i].brush == (HBRUSH)object) {
                gui_windows[i].brush = NULL;
            }
        }
        return TRUE;
    }
    tw_set_error(ERROR_INVALID_HANDLE);
    return FALSE;
}

static HGDIOBJ WINAPI tw_SelectObject(HDC hdc, HGDIOBJ object)
{
    struct tw_gui_window *window = tw_hdc_window(hdc);
    if (!window) {
        tw_set_error(ERROR_INVALID_HANDLE);
        return NULL;
    }
    int slot = tw_brush_slot((HBRUSH)object);
    if (slot < 0) {
        tw_set_error(ERROR_INVALID_HANDLE);
        return NULL;
    }
    HBRUSH previous = window->brush;
    window->brush = (HBRUSH)object;
    return previous;
}

static int WINAPI tw_FillRect(HDC hdc, const RECT *rect, HBRUSH brush)
{
    struct tw_gui_window *window = tw_hdc_window(hdc);
    int slot = tw_brush_slot(brush);
    if (!window || !rect || slot < 0 || !window->tg) {
        tw_set_error(ERROR_INVALID_PARAMETER);
        return 0;
    }
    int width = rect->right - rect->left;
    int height = rect->bottom - rect->top;
    if (width > 0 && height > 0) {
        tg_fill_rect(window->tg, rect->left, rect->top, width, height, tw_colorref_to_argb(gdi_objects[slot].color));
    }
    return 1;
}

static BOOL WINAPI tw_TextOutW(HDC hdc, int x, int y, LPCWSTR text, int count)
{
    struct tw_gui_window *window = tw_hdc_window(hdc);
    if (!window || !window->tg || !text || count < -1) {
        tw_set_error(ERROR_INVALID_PARAMETER);
        return FALSE;
    }
    if (count < 0) {
        count = tw_lstrlenW(text);
    }
    wchar16 buffer[512];
    int copy = count < (int)(sizeof buffer / sizeof buffer[0]) - 1 ? count : (int)(sizeof buffer / sizeof buffer[0]) - 1;
    memcpy(buffer, text, (size_t)copy * sizeof(wchar16));
    buffer[copy] = 0;
    char utf8[512];
    u16_to_u8(buffer, utf8, sizeof utf8);
    tg_text(window->tg, x, y, utf8, tw_colorref_to_argb(gdi_text_color), 2);
    return TRUE;
}

static BOOL WINAPI tw_TextOutA(HDC hdc, int x, int y, LPCSTR text, int count)
{
    struct tw_gui_window *window = tw_hdc_window(hdc);
    if (!window || !window->tg || !text || count < -1) {
        tw_set_error(ERROR_INVALID_PARAMETER);
        return FALSE;
    }
    char buffer[512];
    if (count < 0) {
        count = tw_lstrlenA(text);
    }
    int copy = count < (int)sizeof buffer - 1 ? count : (int)sizeof buffer - 1;
    memcpy(buffer, text, (size_t)copy);
    buffer[copy] = 0;
    tg_text(window->tg, x, y, buffer, tw_colorref_to_argb(gdi_text_color), 2);
    return TRUE;
}

static BOOL WINAPI tw_Rectangle(HDC hdc, int left, int top, int right, int bottom)
{
    struct tw_gui_window *window = tw_hdc_window(hdc);
    if (!window || !window->tg) {
        tw_set_error(ERROR_INVALID_HANDLE);
        return FALSE;
    }
    int width = right - left;
    int height = bottom - top;
    if (width <= 0 || height <= 0) {
        return TRUE;
    }
    if (window->brush) {
        int slot = tw_brush_slot(window->brush);
        if (slot >= 0) {
            tg_fill_rect(window->tg, left, top, width, height, tw_colorref_to_argb(gdi_objects[slot].color));
        }
    }
    tg_frame(window->tg, left, top, width, height, tw_colorref_to_argb(gdi_text_color));
    return TRUE;
}

static BOOL WINAPI tw_MoveToEx(HDC hdc, int x, int y, POINT *previous)
{
    struct tw_gui_window *window = tw_hdc_window(hdc);
    if (!window) {
        return FALSE;
    }
    if (previous) {
        *previous = window->current;
    }
    window->current.x = x;
    window->current.y = y;
    return TRUE;
}

static BOOL WINAPI tw_LineTo(HDC hdc, int x, int y)
{
    struct tw_gui_window *window = tw_hdc_window(hdc);
    if (!window || !window->tg) {
        return FALSE;
    }
    tg_line(window->tg, window->current.x, window->current.y, x, y, tw_colorref_to_argb(gdi_text_color));
    window->current.x = x;
    window->current.y = y;
    return TRUE;
}

static DWORD WINAPI tw_SetTextColor(HDC hdc, COLORREF color)
{
    (void)hdc;
    DWORD previous = gdi_text_color;
    gdi_text_color = color;
    return previous;
}

static int WINAPI tw_SetBkMode(HDC hdc, int mode)
{
    (void)hdc;
    int previous = gdi_bk_mode;
    gdi_bk_mode = mode;
    return previous;
}

static HGDIOBJ WINAPI tw_GetStockObject(int object)
{
    (void)object;
    return NULL;
}

static int WINAPI tw_MessageBoxW(HWND owner, LPCWSTR text, LPCWSTR caption, UINT type)
{
    (void)owner;
    (void)type;
    char body[512];
    char title[96];
    u16_to_u8(text, body, sizeof body);
    u16_to_u8(caption, title, sizeof title);
    if (!title[0]) {
        copy_string(title, sizeof title, "TigerWin");
    }
    tg_window *window = tg_open(title, 420, 190);
    if (!window) {
        tw_set_error(ERROR_NOT_ENOUGH_MEMORY);
        return IDCANCEL;
    }
    tg_clear(window, TG_RGB(18, 24, 32));
    tg_frame(window, 0, 0, 420, 190, TG_RGB(90, 110, 130));
    tg_text(window, 24, 28, body, TG_RGB(232, 238, 245), 2);
    tg_fill_rect(window, 160, 126, 100, 34, TG_RGB(48, 112, 160));
    tg_text(window, 188, 138, "OK", TG_RGB(255, 255, 255), 2);
    tg_present(window);
    int result = IDOK;
    for (;;) {
        if (tg_should_close(window)) {
            result = IDCANCEL;
            break;
        }
        tg_event event;
        int done = 0;
        while (tg_poll(window, &event) > 0) {
            if (event.kind == TG_EVENT_CLOSE) {
                result = IDCANCEL;
                done = 1;
                break;
            }
            if (event.kind == TG_EVENT_KEY && (event.a == TG_KEY_ENTER || event.a == TG_KEY_ESCAPE || event.a == TG_KEY_SPACE)) {
                done = 1;
                break;
            }
            if (event.kind == TG_EVENT_POINTER && event.c == TG_POINTER_UP) {
                done = 1;
                break;
            }
        }
        if (done) {
            break;
        }
        tg_wait(window, 20);
    }
    tg_close(window);
    return result;
}

static int WINAPI tw_MessageBoxA(HWND owner, LPCSTR text, LPCSTR caption, UINT type)
{
    u16 *text_wide = u8_to_u16_alloc(text ? text : "");
    u16 *caption_wide = u8_to_u16_alloc(caption ? caption : "");
    if (!text_wide || !caption_wide) {
        free(text_wide);
        free(caption_wide);
        return IDCANCEL;
    }
    int result = tw_MessageBoxW(owner, text_wide, caption_wide, type);
    free(text_wide);
    free(caption_wide);
    return result;
}

/* ------------------------------------------------------------ registry */

#define TW_REGISTRY_FILE "/home/tiger/.tigerwin/registry.txt"

static int reg_hex_digit(char c)
{
    if (c >= '0' && c <= '9') {
        return c - '0';
    }
    if (c >= 'a' && c <= 'f') {
        return c - 'a' + 10;
    }
    if (c >= 'A' && c <= 'F') {
        return c - 'A' + 10;
    }
    return -1;
}

static int reg_load(void)
{
    if (registry_loaded) {
        return 0;
    }
    registry_loaded = 1;
    u8 *file = NULL;
    size_t bytes = 0;
    if (tw_read_file(TW_REGISTRY_FILE, &file, &bytes) != 0) {
        return 0;
    }
    char *text = (char *)file;
    size_t used = 0;
    while (used < bytes) {
        char *line = text + used;
        char *end = memchr(line, '\n', bytes - used);
        if (!end) {
            end = text + bytes;
        }
        *end = 0;
        used = (size_t)(end - text) + 1;
        if (!line[0] || line[0] == '#') {
            continue;
        }
        char *first = strchr(line, '\t');
        char *second = first ? strchr(first + 1, '\t') : NULL;
        char *third = second ? strchr(second + 1, '\t') : NULL;
        if (!first || !second || !third) {
            continue;
        }
        *first = 0;
        *second = 0;
        *third = 0;
        const char *path = line;
        const char *name = first + 1;
        DWORD type = (DWORD)strtoul(second + 1, NULL, 10);
        struct tw_reg_key *key = NULL;
        for (int i = 0; i < TW_MAX_REG_KEYS; i++) {
            if (registry_keys[i].used && name_equal(registry_keys[i].path, path)) {
                key = &registry_keys[i];
                break;
            }
        }
        if (!key) {
            for (int i = 0; i < TW_MAX_REG_KEYS; i++) {
                if (!registry_keys[i].used) {
                    key = &registry_keys[i];
                    key->used = 1;
                    copy_string(key->path, sizeof key->path, path);
                    break;
                }
            }
        }
        if (!key) {
            continue;
        }
        struct tw_reg_value *value = NULL;
        for (int i = 0; i < TW_MAX_REG_VALUES; i++) {
            if (key->values[i].used && strcmp(key->values[i].name, name) == 0) {
                value = &key->values[i];
                break;
            }
            if (!key->values[i].used && !value) {
                value = &key->values[i];
            }
        }
        if (!value) {
            continue;
        }
        const char *hex = third + 1;
        size_t hex_len = strlen(hex);
        if (hex_len % 2 || hex_len / 2 > TW_MAX_REG_DATA) {
            continue;
        }
        u8 *data = malloc(hex_len / 2 ? hex_len / 2 : 1);
        if (!data) {
            continue;
        }
        int invalid = 0;
        for (size_t i = 0; i < hex_len / 2; i++) {
            int high = reg_hex_digit(hex[i * 2]);
            int low = reg_hex_digit(hex[i * 2 + 1]);
            if (high < 0 || low < 0) {
                invalid = 1;
                break;
            }
            data[i] = (u8)((high << 4) | low);
        }
        if (invalid) {
            free(data);
            continue;
        }
        if (value->data) {
            free(value->data);
        }
        value->used = 1;
        copy_string(value->name, sizeof value->name, name);
        value->type = type;
        value->size = (DWORD)(hex_len / 2);
        value->data = data;
    }
    free(file);
    return 0;
}

static int reg_save(void)
{
    char line[TW_MAX_REG_DATA * 2 + 512];
    int fd = open(TW_REGISTRY_FILE, O_WRONLY | O_CREAT | O_TRUNC, 0600);
    if (fd < 0) {
        return -1;
    }
    int ok = 1;
    for (int i = 0; i < TW_MAX_REG_KEYS && ok; i++) {
        struct tw_reg_key *key = &registry_keys[i];
        if (!key->used) {
            continue;
        }
        for (int j = 0; j < TW_MAX_REG_VALUES && ok; j++) {
            struct tw_reg_value *value = &key->values[j];
            if (!value->used) {
                continue;
            }
            int at = snprintf(line, sizeof line, "%s\t%s\t%u\t", key->path, value->name, (unsigned)value->type);
            if (at < 0 || (size_t)at + (size_t)value->size * 2 + 1 >= sizeof line) {
                ok = 0;
                break;
            }
            static const char hex[] = "0123456789abcdef";
            for (DWORD k = 0; k < value->size; k++) {
                line[at++] = hex[value->data[k] >> 4];
                line[at++] = hex[value->data[k] & 15];
            }
            line[at++] = '\n';
            if (!tw_write_all(fd, line, (size_t)at)) {
                ok = 0;
            }
        }
    }
    close(fd);
    return ok ? 0 : -1;
}

static struct tw_reg_key *reg_key_for_handle(HKEY key)
{
    uintptr_t value = (uintptr_t)key;
    if (value >= 0x34000000u && value < 0x34000000u + TW_MAX_REG_KEYS) {
        int slot = (int)(value - 0x34000000u);
        return registry_keys[slot].used ? &registry_keys[slot] : NULL;
    }
    return NULL;
}

static int reg_is_current_user(HKEY key)
{
    uintptr_t value = (uintptr_t)key;
    return value == 0x80000001u || value == (uintptr_t)(intptr_t)(i32)0x80000001;
}

static HKEY reg_handle_for_key(struct tw_reg_key *key)
{
    int slot = (int)(key - registry_keys);
    return (HKEY)(uintptr_t)(0x34000000u + (u32)slot);
}

static int reg_canonical_path(LPCWSTR subkey, char *out, size_t cap)
{
    char text[512];
    if (!subkey || !u16_to_u8(subkey, text, sizeof text)) {
        tw_set_error(ERROR_INVALID_PARAMETER);
        return -1;
    }
    const char *p = text;
    if (strncmp(p, "HKEY_CURRENT_USER\\", 18) == 0) {
        p += 18;
    } else if (strncmp(p, "HKCU\\", 5) == 0) {
        p += 5;
    }
    while (*p == '\\') {
        p++;
    }
    if (!*p) {
        copy_string(out, cap, "HKCU");
        return 0;
    }
    snprintf(out, cap, "HKCU\\%s", p);
    return 0;
}

static struct tw_reg_key *reg_find_key(const char *path)
{
    for (int i = 0; i < TW_MAX_REG_KEYS; i++) {
        if (registry_keys[i].used && name_equal(registry_keys[i].path, path)) {
            return &registry_keys[i];
        }
    }
    return NULL;
}

static struct tw_reg_key *reg_create_key(const char *path)
{
    struct tw_reg_key *key = reg_find_key(path);
    if (key) {
        return key;
    }
    for (int i = 0; i < TW_MAX_REG_KEYS; i++) {
        if (!registry_keys[i].used) {
            registry_keys[i].used = 1;
            copy_string(registry_keys[i].path, sizeof registry_keys[i].path, path);
            return &registry_keys[i];
        }
    }
    return NULL;
}

static struct tw_reg_value *reg_find_value(struct tw_reg_key *key, const char *name)
{
    for (int i = 0; i < TW_MAX_REG_VALUES; i++) {
        if (key->values[i].used && strcmp(key->values[i].name, name) == 0) {
            return &key->values[i];
        }
    }
    return NULL;
}

static struct tw_reg_value *reg_create_value(struct tw_reg_key *key, const char *name)
{
    struct tw_reg_value *value = reg_find_value(key, name);
    if (value) {
        return value;
    }
    for (int i = 0; i < TW_MAX_REG_VALUES; i++) {
        if (!key->values[i].used) {
            key->values[i].used = 1;
            copy_string(key->values[i].name, sizeof key->values[i].name, name);
            return &key->values[i];
        }
    }
    return NULL;
}

static int reg_value_name(LPCWSTR name, char *out, size_t cap)
{
    if (!name) {
        copy_string(out, cap, "");
        return 0;
    }
    if (!u16_to_u8(name, out, cap)) {
        tw_set_error(ERROR_INVALID_PARAMETER);
        return -1;
    }
    if (strchr(out, '\t') || strchr(out, '\n')) {
        tw_set_error(ERROR_INVALID_PARAMETER);
        return -1;
    }
    return 0;
}

static int WINAPI tw_RegOpenKeyExW(HKEY root, LPCWSTR subkey, DWORD options, DWORD access, HKEY *result)
{
    (void)options;
    (void)access;
    if (!result) {
        return (int)ERROR_INVALID_PARAMETER;
    }
    if (!reg_is_current_user(root)) {
        return (int)ERROR_ACCESS_DENIED;
    }
    reg_load();
    char path[256];
    if (reg_canonical_path(subkey, path, sizeof path) != 0) {
        return (int)ERROR_INVALID_PARAMETER;
    }
    struct tw_reg_key *key = reg_find_key(path);
    if (!key) {
        return (int)ERROR_FILE_NOT_FOUND;
    }
    *result = reg_handle_for_key(key);
    return 0;
}

static int WINAPI tw_RegCreateKeyExW(HKEY root, LPCWSTR subkey, DWORD reserved, LPWSTR class_name, DWORD options, DWORD access, LPVOID security, HKEY *result, LPDWORD disposition)
{
    (void)reserved;
    (void)class_name;
    (void)options;
    (void)access;
    (void)security;
    if (!result) {
        return (int)ERROR_INVALID_PARAMETER;
    }
    if (!reg_is_current_user(root)) {
        return (int)ERROR_ACCESS_DENIED;
    }
    reg_load();
    char path[256];
    if (reg_canonical_path(subkey, path, sizeof path) != 0) {
        return (int)ERROR_INVALID_PARAMETER;
    }
    struct tw_reg_key *key = reg_find_key(path);
    int created = key == NULL;
    key = reg_create_key(path);
    if (!key) {
        return (int)ERROR_NOT_ENOUGH_MEMORY;
    }
    if (disposition) {
        *disposition = created ? REG_CREATED_NEW_KEY : REG_OPENED_EXISTING_KEY;
    }
    *result = reg_handle_for_key(key);
    if (reg_save() != 0) {
        return (int)ERROR_ACCESS_DENIED;
    }
    return 0;
}

static int WINAPI tw_RegCloseKey(HKEY key)
{
    struct tw_reg_key *entry = reg_key_for_handle(key);
    if (!entry) {
        return (int)ERROR_INVALID_HANDLE;
    }
    return 0;
}

static int WINAPI tw_RegSetValueExW(HKEY key, LPCWSTR name, DWORD reserved, DWORD type, const u8 *data, DWORD size)
{
    (void)reserved;
    if (!data || size > TW_MAX_REG_DATA || (type != REG_SZ && type != REG_EXPAND_SZ && type != REG_BINARY && type != REG_DWORD)) {
        return (int)ERROR_INVALID_PARAMETER;
    }
    if (type == REG_DWORD && size != 4) {
        return (int)ERROR_INVALID_PARAMETER;
    }
    struct tw_reg_key *entry = reg_key_for_handle(key);
    if (!entry) {
        return (int)ERROR_INVALID_HANDLE;
    }
    char value_name[128];
    if (reg_value_name(name, value_name, sizeof value_name) != 0) {
        return (int)ERROR_INVALID_PARAMETER;
    }
    struct tw_reg_value *value = reg_create_value(entry, value_name);
    if (!value) {
        return (int)ERROR_NOT_ENOUGH_MEMORY;
    }
    u8 *copy = malloc(size ? size : 1);
    if (!copy) {
        return (int)ERROR_NOT_ENOUGH_MEMORY;
    }
    memcpy(copy, data, size);
    if (value->data) {
        free(value->data);
    }
    value->data = copy;
    value->size = size;
    value->type = type;
    if (reg_save() != 0) {
        return (int)ERROR_ACCESS_DENIED;
    }
    return 0;
}

static int WINAPI tw_RegQueryValueExW(HKEY key, LPCWSTR name, LPDWORD reserved, LPDWORD type, u8 *data, LPDWORD size)
{
    (void)reserved;
    if (!size) {
        return (int)ERROR_INVALID_PARAMETER;
    }
    struct tw_reg_key *entry = reg_key_for_handle(key);
    if (!entry) {
        return (int)ERROR_INVALID_HANDLE;
    }
    char value_name[128];
    if (reg_value_name(name, value_name, sizeof value_name) != 0) {
        return (int)ERROR_INVALID_PARAMETER;
    }
    struct tw_reg_value *value = reg_find_value(entry, value_name);
    if (!value) {
        return (int)ERROR_FILE_NOT_FOUND;
    }
    if (type) {
        *type = value->type;
    }
    if (!data) {
        *size = value->size;
        return 0;
    }
    if (*size < value->size) {
        *size = value->size;
        return (int)ERROR_MORE_DATA;
    }
    memcpy(data, value->data, value->size);
    *size = value->size;
    return 0;
}

static int WINAPI tw_RegDeleteValueW(HKEY key, LPCWSTR name)
{
    struct tw_reg_key *entry = reg_key_for_handle(key);
    if (!entry) {
        return (int)ERROR_INVALID_HANDLE;
    }
    char value_name[128];
    if (reg_value_name(name, value_name, sizeof value_name) != 0) {
        return (int)ERROR_INVALID_PARAMETER;
    }
    struct tw_reg_value *value = reg_find_value(entry, value_name);
    if (!value) {
        return (int)ERROR_FILE_NOT_FOUND;
    }
    free(value->data);
    memset(value, 0, sizeof *value);
    if (reg_save() != 0) {
        return (int)ERROR_ACCESS_DENIED;
    }
    return 0;
}

struct builtin_export {
    const char *module;
    const char *name;
    void *address;
};

#define BUILTIN(module, name, function) { module, name, (void *)(function) }

static const struct builtin_export builtins[] = {
    BUILTIN("kernel32.dll", "GetStdHandle", tw_GetStdHandle),
    BUILTIN("kernel32.dll", "WriteFile", tw_WriteFile),
    BUILTIN("kernel32.dll", "WriteConsoleW", tw_WriteConsoleW),
    BUILTIN("kernel32.dll", "ReadFile", tw_ReadFile),
    BUILTIN("kernel32.dll", "CreateFileW", tw_CreateFileW),
    BUILTIN("kernel32.dll", "CloseHandle", tw_CloseHandle),
    BUILTIN("kernel32.dll", "CreateThread", tw_CreateThread),
    BUILTIN("kernel32.dll", "WaitForSingleObject", tw_WaitForSingleObject),
    BUILTIN("kernel32.dll", "GetLastError", tw_GetLastError),
    BUILTIN("kernel32.dll", "SetLastError", tw_SetLastError),
    BUILTIN("kernel32.dll", "ExitProcess", tw_ExitProcess),
    BUILTIN("kernel32.dll", "GetCommandLineW", tw_GetCommandLineW),
    BUILTIN("kernel32.dll", "GetCommandLineA", tw_GetCommandLineA),
    BUILTIN("kernel32.dll", "GetEnvironmentVariableW", tw_GetEnvironmentVariableW),
    BUILTIN("kernel32.dll", "GetEnvironmentStringsW", tw_GetEnvironmentStringsW),
    BUILTIN("kernel32.dll", "FreeEnvironmentStringsW", tw_FreeEnvironmentStringsW),
    BUILTIN("kernel32.dll", "HeapAlloc", tw_HeapAlloc),
    BUILTIN("kernel32.dll", "HeapReAlloc", tw_HeapReAlloc),
    BUILTIN("kernel32.dll", "HeapFree", tw_HeapFree),
    BUILTIN("kernel32.dll", "GetProcessHeap", tw_GetProcessHeap),
    BUILTIN("kernel32.dll", "VirtualAlloc", tw_VirtualAlloc),
    BUILTIN("kernel32.dll", "VirtualFree", tw_VirtualFree),
    BUILTIN("kernel32.dll", "VirtualProtect", tw_VirtualProtect),
    BUILTIN("kernel32.dll", "GetCurrentProcessId", tw_GetCurrentProcessId),
    BUILTIN("kernel32.dll", "GetCurrentThreadId", tw_GetCurrentThreadId),
    BUILTIN("kernel32.dll", "Sleep", tw_Sleep),
    BUILTIN("kernel32.dll", "GetTickCount", tw_GetTickCount),
    BUILTIN("kernel32.dll", "GetTickCount64", tw_GetTickCount64),
    BUILTIN("kernel32.dll", "QueryPerformanceCounter", tw_QueryPerformanceCounter),
    BUILTIN("kernel32.dll", "QueryPerformanceFrequency", tw_QueryPerformanceFrequency),
    BUILTIN("kernel32.dll", "GetCurrentDirectoryW", tw_GetCurrentDirectoryW),
    BUILTIN("kernel32.dll", "SetCurrentDirectoryW", tw_SetCurrentDirectoryW),
    BUILTIN("kernel32.dll", "DeleteFileW", tw_DeleteFileW),
    BUILTIN("kernel32.dll", "CreateDirectoryW", tw_CreateDirectoryW),
    BUILTIN("kernel32.dll", "GetFileAttributesW", tw_GetFileAttributesW),
    BUILTIN("kernel32.dll", "GetFileSize", tw_GetFileSize),
    BUILTIN("kernel32.dll", "SetFilePointer", tw_SetFilePointer),
    BUILTIN("kernel32.dll", "GetModuleHandleW", tw_GetModuleHandleW),
    BUILTIN("kernel32.dll", "GetModuleHandleA", tw_GetModuleHandleA),
    BUILTIN("kernel32.dll", "GetModuleFileNameW", tw_GetModuleFileNameW),
    BUILTIN("kernel32.dll", "LoadLibraryW", tw_LoadLibraryW),
    BUILTIN("kernel32.dll", "LoadLibraryA", tw_LoadLibraryA),
    BUILTIN("kernel32.dll", "GetProcAddress", tw_GetProcAddress),
    BUILTIN("kernel32.dll", "FreeLibrary", tw_FreeLibrary),
    BUILTIN("kernel32.dll", "DisableThreadLibraryCalls", tw_DisableThreadLibraryCalls),
    BUILTIN("kernel32.dll", "OutputDebugStringA", tw_OutputDebugStringA),
    BUILTIN("kernel32.dll", "OutputDebugStringW", tw_OutputDebugStringW),
    BUILTIN("kernel32.dll", "LocalAlloc", tw_LocalAlloc),
    BUILTIN("kernel32.dll", "LocalFree", tw_LocalFree),
    BUILTIN("kernel32.dll", "lstrlenA", tw_lstrlenA),
    BUILTIN("kernel32.dll", "lstrlenW", tw_lstrlenW),
    BUILTIN("kernel32.dll", "lstrcpyW", tw_lstrcpyW),
    BUILTIN("kernel32.dll", "lstrcmpiW", tw_lstrcmpiW),
    BUILTIN("kernel32.dll", "MultiByteToWideChar", tw_MultiByteToWideChar),
    BUILTIN("kernel32.dll", "WideCharToMultiByte", tw_WideCharToMultiByte),
    BUILTIN("ntdll.dll", "RtlZeroMemory", tw_RtlZeroMemory),
    BUILTIN("ntdll.dll", "RtlCopyMemory", tw_RtlCopyMemory),
    BUILTIN("ntdll.dll", "RtlExitUserProcess", tw_RtlExitUserProcess),
    BUILTIN("shell32.dll", "CommandLineToArgvW", tw_CommandLineToArgvW),
    BUILTIN("user32.dll", "RegisterClassExW", tw_RegisterClassExW),
    BUILTIN("user32.dll", "RegisterClassA", tw_RegisterClassA),
    BUILTIN("user32.dll", "RegisterClassExA", tw_RegisterClassExA),
    BUILTIN("user32.dll", "CreateWindowExW", tw_CreateWindowExW),
    BUILTIN("user32.dll", "CreateWindowExA", tw_CreateWindowExA),
    BUILTIN("user32.dll", "DestroyWindow", tw_DestroyWindow),
    BUILTIN("user32.dll", "DefWindowProcW", tw_DefWindowProcW),
    BUILTIN("user32.dll", "DefWindowProcA", tw_DefWindowProcW),
    BUILTIN("user32.dll", "ShowWindow", tw_ShowWindow),
    BUILTIN("user32.dll", "UpdateWindow", tw_UpdateWindow),
    BUILTIN("user32.dll", "GetMessageW", tw_GetMessageW),
    BUILTIN("user32.dll", "GetMessageA", tw_GetMessageW),
    BUILTIN("user32.dll", "PeekMessageW", tw_PeekMessageW),
    BUILTIN("user32.dll", "PeekMessageA", tw_PeekMessageW),
    BUILTIN("user32.dll", "TranslateMessage", tw_TranslateMessage),
    BUILTIN("user32.dll", "DispatchMessageW", tw_DispatchMessageW),
    BUILTIN("user32.dll", "DispatchMessageA", tw_DispatchMessageW),
    BUILTIN("user32.dll", "PostQuitMessage", tw_PostQuitMessage),
    BUILTIN("user32.dll", "PostMessageW", tw_PostMessageW),
    BUILTIN("user32.dll", "PostMessageA", tw_PostMessageW),
    BUILTIN("user32.dll", "SendMessageW", tw_SendMessageW),
    BUILTIN("user32.dll", "SendMessageA", tw_SendMessageW),
    BUILTIN("user32.dll", "SetWindowTextW", tw_SetWindowTextW),
    BUILTIN("user32.dll", "SetWindowTextA", tw_SetWindowTextA),
    BUILTIN("user32.dll", "GetClientRect", tw_GetClientRect),
    BUILTIN("user32.dll", "InvalidateRect", tw_InvalidateRect),
    BUILTIN("user32.dll", "ValidateRect", tw_ValidateRect),
    BUILTIN("user32.dll", "BeginPaint", tw_BeginPaint),
    BUILTIN("user32.dll", "EndPaint", tw_EndPaint),
    BUILTIN("user32.dll", "GetDC", tw_GetDC),
    BUILTIN("user32.dll", "ReleaseDC", tw_ReleaseDC),
    BUILTIN("user32.dll", "FillRect", tw_FillRect),
    BUILTIN("user32.dll", "MessageBoxW", tw_MessageBoxW),
    BUILTIN("user32.dll", "MessageBoxA", tw_MessageBoxA),
    BUILTIN("gdi32.dll", "BeginPaint", tw_BeginPaint),
    BUILTIN("gdi32.dll", "EndPaint", tw_EndPaint),
    BUILTIN("gdi32.dll", "GetDC", tw_GetDC),
    BUILTIN("gdi32.dll", "ReleaseDC", tw_ReleaseDC),
    BUILTIN("gdi32.dll", "TextOutW", tw_TextOutW),
    BUILTIN("gdi32.dll", "TextOutA", tw_TextOutA),
    BUILTIN("gdi32.dll", "Rectangle", tw_Rectangle),
    BUILTIN("gdi32.dll", "MoveToEx", tw_MoveToEx),
    BUILTIN("gdi32.dll", "LineTo", tw_LineTo),
    BUILTIN("gdi32.dll", "CreateSolidBrush", tw_CreateSolidBrush),
    BUILTIN("gdi32.dll", "SelectObject", tw_SelectObject),
    BUILTIN("gdi32.dll", "DeleteObject", tw_DeleteObject),
    BUILTIN("gdi32.dll", "FillRect", tw_FillRect),
    BUILTIN("gdi32.dll", "SetTextColor", tw_SetTextColor),
    BUILTIN("gdi32.dll", "SetBkMode", tw_SetBkMode),
    BUILTIN("gdi32.dll", "GetStockObject", tw_GetStockObject),
    BUILTIN("advapi32.dll", "RegOpenKeyExW", tw_RegOpenKeyExW),
    BUILTIN("advapi32.dll", "RegOpenKeyExW", tw_RegOpenKeyExW),
    BUILTIN("advapi32.dll", "RegCreateKeyExW", tw_RegCreateKeyExW),
    BUILTIN("advapi32.dll", "RegCloseKey", tw_RegCloseKey),
    BUILTIN("advapi32.dll", "RegSetValueExW", tw_RegSetValueExW),
    BUILTIN("advapi32.dll", "RegQueryValueExW", tw_RegQueryValueExW),
    BUILTIN("advapi32.dll", "RegDeleteValueW", tw_RegDeleteValueW),
};

static void *builtin_lookup(const char *module, const char *name, u32 ordinal)
{
    (void)ordinal;
    if (!module || !name) {
        return NULL;
    }
    for (size_t i = 0; i < sizeof builtins / sizeof builtins[0]; i++) {
        if (name_equal(builtins[i].module, module) && name_equal(builtins[i].name, name)) {
            return builtins[i].address;
        }
    }
    return NULL;
}

static void free_module(struct module *mod)
{
    if (mod && mod->tls_index >= 0) {
        tw_threads_unregister_module(mod);
    }
    if (mod && mod->base) {
        munmap(mod->base, mod->image_size);
    }
    if (mod) {
        memset(mod, 0, sizeof *mod);
    }
}

static int import_candidate(const char *dll, char *out, size_t cap)
{
    char directory[512];
    if (main_module) {
        module_dir(main_module, directory, sizeof directory);
    } else if (!getcwd(directory, sizeof directory)) {
        copy_string(directory, sizeof directory, "/home/tiger");
    }
    snprintf(out, cap, "%s/%s", directory, dll);
    if (access(out, R_OK) == 0) {
        return 0;
    }
    char lower[256];
    copy_string(lower, sizeof lower, dll);
    for (char *p = lower; *p; p++) {
        *p = (char)ascii_lower((unsigned char)*p);
    }
    snprintf(out, cap, "%s/%s", directory, lower);
    if (access(out, R_OK) == 0) {
        return 0;
    }
    snprintf(out, cap, "/opt/tigerwin/%s", dll);
    if (access(out, R_OK) == 0) {
        return 0;
    }
    snprintf(out, cap, "/opt/tigerwin/%s", lower);
    return access(out, R_OK) == 0 ? 0 : -1;
}

static int resolve_imports(struct module *mod, char *why, size_t why_len)
{
    const u8 *optional = mod->base + rd32(mod->base + 0x3c) + 24;
    u32 import_rva = rd32(optional + 112 + IMAGE_DIRECTORY_ENTRY_IMPORT * 8);
    u32 import_size = rd32(optional + 112 + IMAGE_DIRECTORY_ENTRY_IMPORT * 8 + 4);
    if (!import_rva) {
        return 0;
    }
    if (!rva_range_ok(mod, import_rva, import_size) || import_size < 20) {
        snprintf(why, why_len, "import directory is outside the image");
        return -1;
    }
    for (u32 index = 0; index < 4096; index++) {
        const u8 *desc = mod->base + import_rva + index * 20;
        if ((u64)import_rva + (u64)index * 20 + 20 > mod->image_size) {
            snprintf(why, why_len, "import descriptor is truncated");
            return -1;
        }
        u32 original = rd32(desc);
        u32 name_rva = rd32(desc + 12);
        u32 first_thunk = rd32(desc + 16);
        if (!name_rva && !first_thunk) {
            return 0;
        }
        const char *dll_name = rva_string(mod, name_rva);
        if (!dll_name || !first_thunk || !rva_range_ok(mod, first_thunk, 8)) {
            snprintf(why, why_len, "invalid import descriptor");
            return -1;
        }
        if (!original) {
            snprintf(why, why_len, "import descriptor for %s has no lookup table", dll_name);
            return -1;
        }
        const char *builtin = builtin_module_name(dll_name);
        struct module *dependency = NULL;
        char dependency_path[1024];
        if (!builtin) {
            if (import_candidate(dll_name, dependency_path, sizeof dependency_path) != 0) {
                snprintf(why, why_len, "missing DLL %s", dll_name);
                return -1;
            }
            dependency = module_by_name(base_name(dependency_path));
            if (!dependency) {
                dependency = load_module_file(dependency_path, 0, 0, why, why_len);
                if (!dependency) {
                    return -1;
                }
            }
            dependency->refs++;
        }
        for (u32 thunk = 0; thunk < 65536; thunk++) {
            u64 at = (u64)original + (u64)thunk * 8;
            u64 target = (u64)first_thunk + (u64)thunk * 8;
            if (!rva_range_ok(mod, (u32)at, 8) || !rva_range_ok(mod, (u32)target, 8)) {
                snprintf(why, why_len, "import thunk is outside the image");
                return -1;
            }
            u64 entry = rd64(mod->base + at);
            if (!entry) {
                break;
            }
            const char *function_name = NULL;
            u32 ordinal = 0;
            if (entry & 0x8000000000000000ull) {
                ordinal = (u32)(entry & 0xffff);
            } else {
                u32 hint_rva = (u32)entry;
                if (!rva_range_ok(mod, hint_rva, 3)) {
                    snprintf(why, why_len, "import name is outside the image");
                    return -1;
                }
                function_name = rva_string(mod, hint_rva + 2);
                if (!function_name) {
                    snprintf(why, why_len, "import name is not terminated");
                    return -1;
                }
            }
            void *address = NULL;
            if (builtin) {
                address = builtin_lookup(builtin, function_name, ordinal);
            } else if (dependency) {
                address = export_lookup(dependency, function_name, ordinal);
            }
            if (!address) {
                if (function_name) {
                    snprintf(why, why_len, "unresolved import %s!%s", dll_name, function_name);
                } else {
                    snprintf(why, why_len, "unresolved ordinal %u from %s", ordinal, dll_name);
                }
                return -1;
            }
            wr64(mod->base + target, (u64)(uintptr_t)address);
        }
    }
    snprintf(why, why_len, "import table has no terminator");
    return -1;
}

static struct module *load_module_file(const char *path, u64 requested, int is_main, char *why, size_t why_len)
{
    if (module_count >= TW_MAX_MODULES) {
        snprintf(why, why_len, "too many loaded modules");
        return NULL;
    }
    char name[96];
    copy_string(name, sizeof name, base_name(path));
    struct module *existing = module_by_name(name);
    if (existing) {
        return existing;
    }
    u8 *file = NULL;
    size_t file_size = 0;
    if (tw_read_file(path, &file, &file_size) != 0) {
        snprintf(why, why_len, "cannot read %s", path);
        return NULL;
    }
    struct pe_view pe;
    if (pe_parse(file, file_size, &pe, why, why_len) != 0) {
        free(file);
        return NULL;
    }
    struct module *mod = &modules[module_count];
    memset(mod, 0, sizeof *mod);
    mod->tls_index = -1;
    copy_string(mod->name, sizeof mod->name, name);
    copy_string(mod->path, sizeof mod->path, path);
    mod->is_main = is_main;
    if (pe_validate_sections(&pe, why, why_len) != 0) {
        free(file);
        return NULL;
    }
    if (verify_directory(&pe, pe.directory[IMAGE_DIRECTORY_ENTRY_EXPORT], pe.directory_size[IMAGE_DIRECTORY_ENTRY_EXPORT], why, why_len) != 0 ||
        verify_directory(&pe, pe.directory[IMAGE_DIRECTORY_ENTRY_IMPORT], pe.directory_size[IMAGE_DIRECTORY_ENTRY_IMPORT], why, why_len) != 0 ||
        verify_directory(&pe, pe.directory[IMAGE_DIRECTORY_ENTRY_BASERELOC], pe.directory_size[IMAGE_DIRECTORY_ENTRY_BASERELOC], why, why_len) != 0 ||
        verify_directory(&pe, pe.directory[IMAGE_DIRECTORY_ENTRY_TLS], pe.directory_size[IMAGE_DIRECTORY_ENTRY_TLS], why, why_len) != 0) {
        free(file);
        return NULL;
    }
    if ((pe.characteristics & IMAGE_FILE_DLL) && pe.entry == 0) {
        mod->entry_rva = 0;
    }
    if (pe_map(&pe, mod, requested, why, why_len) != 0) {
        free(file);
        return NULL;
    }
    mod->preferred = pe.image_base;
    module_count++;
    if (is_main) {
        main_module = mod;
    }
    i64 delta = (i64)((u64)(uintptr_t)mod->base - pe.image_base);
    if (pe_apply_relocations(mod, (u64)delta, why, why_len) != 0 || resolve_imports(mod, why, why_len) != 0 ||
        tls_prepare(mod, &pe, why, why_len) != 0 || pe_protect_sections(mod, &pe, why, why_len) != 0) {
        module_count--;
        if (main_module == mod) {
            main_module = NULL;
        }
        free_module(mod);
        free(file);
        return NULL;
    }
    free(file);
    if (pe.characteristics & IMAGE_FILE_DLL) {
        tw_tls_callbacks(mod, DLL_PROCESS_ATTACH);
        if (mod->entry_rva) {
            typedef BOOL(WINAPI * dllmain_fn)(HMODULE, DWORD, LPVOID);
            dllmain_fn init = (dllmain_fn)(void *)(mod->base + mod->entry_rva);
            if (!init((HMODULE)mod->base, DLL_PROCESS_ATTACH, NULL)) {
                snprintf(why, why_len, "DllMain failed for %s", mod->name);
                module_count--;
                free_module(mod);
                return NULL;
            }
        }
        mod->initialised = 1;
    }
    mod->loaded = 1;
    return mod;
}

static void tw_build_command_line(int argc, char **argv)
{
    size_t bytes = 8;
    for (int i = 0; i < argc; i++) {
        bytes += strlen(argv[i]) * 2 + 4;
    }
    wchar16 *wide = malloc(bytes * sizeof(wchar16));
    size_t at = 0;
    if (!wide) {
        _exit(127);
    }
    for (int i = 0; i < argc; i++) {
        if (i) {
            wide[at++] = ' ';
        }
        const char *arg = argv[i];
        int quote = argv[i][0] == 0 || strchr(argv[i], ' ') || strchr(argv[i], '\t');
        if (quote) {
            wide[at++] = '"';
        }
        for (const char *p = arg; *p; p++) {
            if (*p == '"' || *p == '\\') {
                wide[at++] = '\\';
            }
            wide[at++] = (unsigned char)*p;
        }
        if (quote) {
            wide[at++] = '"';
        }
    }
    wide[at] = 0;
    tw_command_line_w = wide;
    size_t utf8_cap = strlen(argv[0]) + 8;
    for (int i = 0; i < argc; i++) {
        utf8_cap += strlen(argv[i]) + 3;
    }
    tw_command_line_a = malloc(utf8_cap);
    if (!tw_command_line_a) {
        _exit(127);
    }
    tw_command_line_a[0] = 0;
    for (int i = 0; i < argc; i++) {
        if (i) {
            strcat(tw_command_line_a, " ");
        }
        strcat(tw_command_line_a, argv[i]);
    }
}

static int tw_run(int argc, char **argv)
{
    u64 requested = 0;
    int index = 1;
    while (index < argc && strncmp(argv[index], "--image-base=", 13) == 0) {
        requested = (u64)strtoull(argv[index] + 13, NULL, 0);
        index++;
    }
    if (index >= argc) {
        fprintf(stderr, "tigerwin: usage: tigerwin [--image-base=0xADDR] PROGRAM.exe [args...]\n");
        return 2;
    }
    const char *program = argv[index];
    int program_argc = argc - index;
    for (int i = 0; i < program_argc; i++) {
        argv[i] = argv[index + i];
    }
    argc = program_argc;
    argv[0] = (char *)program;
    if (!getcwd(tw_cwd, sizeof tw_cwd)) {
        copy_string(tw_cwd, sizeof tw_cwd, "/home/tiger");
    }
    tw_prepare_windows_root();
    tw_build_command_line(argc, argv);
    if (tw_setup_teb() != 0) {
        fprintf(stderr, "tigerwin: cannot install the GS/TEB base\n");
        return 127;
    }
    char why[512];
    struct module *main = load_module_file(program, requested, 1, why, sizeof why);
    if (!main) {
        fprintf(stderr, "tigerwin: %s: %s\n", program, why);
        return 127;
    }
    if (!main->entry_rva) {
        fprintf(stderr, "tigerwin: image has no entry point\n");
        return 127;
    }
    wr64(tw_peb + 0x10, (u64)(uintptr_t)main->base); /* PEB.ImageBaseAddress */
    tw_tls_callbacks(main, DLL_PROCESS_ATTACH);
    typedef void(WINAPI * entry_fn)(void);
    entry_fn entry = (entry_fn)(void *)(main->base + main->entry_rva);
    entry();
    fprintf(stderr, "tigerwin: image entry returned without ExitProcess\n");
    return 0;
}

int main(int argc, char **argv)
{
    return tw_run(argc, argv);
}
