/*
 * TigerWin: a native userspace loader for Windows x86-64 PE32+ console images.
 *
 * TigerWin is an ordinary Ring 3 TigerOS ELF. It parses a PE image, maps its
 * sections into this process, applies base relocations, resolves imports from
 * built-in KERNEL32/NTDLL/SHELL32-compatible thunks or from other PE DLLs, and
 * transfers control to the PE entry point. The Windows code runs in the same
 * isolated process as the loader; no kernel privilege or emulated Windows
 * kernel is involved.
 *
 * This is deliberately a compatibility subsystem, not Wine and not a Windows
 * VM. The supported surface is small and honest: console handles, a subset of
 * file APIs, heap/virtual memory, UTF-16 helpers and basic module lookup. PE
 * TLS, SEH/unwinding, COM, registry and GUI APIs are rejected or reported as
 * unsupported rather than stubbed with false success.
 */

#include <errno.h>
#include <fcntl.h>
#include <stdarg.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/stat.h>
#include <time.h>
#include <unistd.h>

#define WINAPI __attribute__((ms_abi))
#define TW_PAGE 4096u
#define TW_MAX_IMAGE (512u * 1024u * 1024u)
#define TW_MAX_MODULES 32
#define TW_MAX_HANDLES 64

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
};

static struct module modules[TW_MAX_MODULES];
static int module_count;
static struct module *main_module;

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
    if (subsystem != PE_SUBSYSTEM_WINDOWS_CUI && !(characteristics & IMAGE_FILE_DLL)) {
        snprintf(why, why_len, subsystem == PE_SUBSYSTEM_WINDOWS_GUI ? "GUI subsystem is not supported yet" : "unsupported PE subsystem %u", subsystem);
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
    if ((image_base & (TW_PAGE - 1)) != 0) {
        snprintf(why, why_len, "image base is not page aligned");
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

/* --------------------------------------------------------------- modules */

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
            return NULL; /* forwarded export: not supported */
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
    static const char *const names[] = {"kernel32", "kernelbase", "ntdll", "shell32", "user32", "gdi32", "msvcrt"};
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
            return names[i];
        }
    }
    return NULL;
}

static int is_builtin(HMODULE module)
{
    return (uintptr_t)module >= 0x30000000u && (uintptr_t)module < 0x30010000u;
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
    if (!absolute) {
        if (!tw_cwd[0]) {
            if (!getcwd(tw_cwd, sizeof tw_cwd)) {
                copy_string(tw_cwd, sizeof tw_cwd, "/home/tiger");
            }
        }
        copy_string(normalized, sizeof normalized, tw_cwd);
        used = strlen(normalized);
        if (used && normalized[used - 1] != '/') {
            normalized[used++] = '/';
            normalized[used] = 0;
        }
    }
    while (*p && used + 1 < sizeof normalized) {
        char c = *p++;
        if (c == '\\') {
            c = '/';
        }
        if (c == '/' && used && normalized[used - 1] == '/') {
            continue;
        }
        if (c == '/' && !used) {
            normalized[used++] = '/';
            continue;
        }
        normalized[used++] = c;
    }
    normalized[used] = 0;
    copy_string(out, cap, normalized);
    return 0;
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
    _exit((int)code);
}

static DWORD WINAPI tw_GetCurrentProcessId(void)
{
    return (DWORD)getpid();
}

static DWORD WINAPI tw_GetCurrentThreadId(void)
{
    return (DWORD)getpid();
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
        return BUILTIN_SHELL32;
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
    void *address = export_lookup(mod, name, 0);
    if (!address) {
        tw_set_error(ERROR_PROC_NOT_FOUND);
    }
    return address;
}

static BOOL WINAPI tw_FreeLibrary(HMODULE module)
{
    (void)module;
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
    copy_string(mod->name, sizeof mod->name, name);
    copy_string(mod->path, sizeof mod->path, path);
    mod->is_main = is_main;
    if (pe_validate_sections(&pe, why, why_len) != 0) {
        free(file);
        return NULL;
    }
    if (verify_directory(&pe, pe.directory[IMAGE_DIRECTORY_ENTRY_EXPORT], pe.directory_size[IMAGE_DIRECTORY_ENTRY_EXPORT], why, why_len) != 0 ||
        verify_directory(&pe, pe.directory[IMAGE_DIRECTORY_ENTRY_IMPORT], pe.directory_size[IMAGE_DIRECTORY_ENTRY_IMPORT], why, why_len) != 0 ||
        verify_directory(&pe, pe.directory[IMAGE_DIRECTORY_ENTRY_BASERELOC], pe.directory_size[IMAGE_DIRECTORY_ENTRY_BASERELOC], why, why_len) != 0) {
        free(file);
        return NULL;
    }
    if (pe.directory[IMAGE_DIRECTORY_ENTRY_TLS] || pe.directory_size[IMAGE_DIRECTORY_ENTRY_TLS]) {
        snprintf(why, why_len, "PE TLS is not supported yet");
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
        pe_protect_sections(mod, &pe, why, why_len) != 0) {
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
    tw_build_command_line(argc, argv);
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
