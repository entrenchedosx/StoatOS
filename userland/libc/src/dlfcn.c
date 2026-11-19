/*
 * The TigerOS ELF64 dynamic linker (docs/DYNAMIC_LINKING.md).
 *
 * It lives in the C library and runs inside the process: before `main` it
 * loads the DT_NEEDED shared objects of a dynamically linked executable and
 * relocates the executable; afterwards `dlopen` loads more objects on demand.
 * There is no PT_INTERP interpreter image - the kernel loads the executable
 * (which carries a PT_DYNAMIC segment) and `__tiger_start` calls
 * `__tiger_dl_init_main`.
 *
 * Security rules, all enforced here:
 *  - libraries come only from /lib and /usr/lib, which user processes cannot
 *    write; a request naming any other directory is refused;
 *  - path components "." and ".." are refused;
 *  - every header, segment, dynamic entry, hash chain, symbol index and
 *    relocation offset is range-checked with overflow-safe arithmetic;
 *  - an object is mapped read-write, relocated, then each segment is switched
 *    to its final protection; no mapping is ever writable and executable;
 *  - unsupported relocation types, text relocations, IFUNC and executable
 *    stacks are errors, never silently ignored.
 *
 * Symbols a library needs from the C library are taken from the executable's
 * dynamic symbol table (xtask links dynamic executables with the whole libc
 * and `--export-dynamic`); libc.so, libm.so, libdl.so and libpthread.so are
 * satisfied by the executable itself.
 */
#include "lock.h"
#include <dlfcn.h>
#include <fcntl.h>
#include <dlfcn.h>
#include <link.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/stat.h>
#include <unistd.h>

typedef struct {
    uint8_t ident[16];
    uint16_t type, machine;
    uint32_t version;
    uint64_t entry, phoff, shoff;
    uint32_t flags;
    uint16_t ehsize, phentsize, phnum, shentsize, shnum, shstrndx;
} Ehdr;
typedef struct {
    uint32_t type, flags;
    uint64_t offset, vaddr, paddr, filesz, memsz, align;
} Phdr;
typedef struct {
    uint32_t name;
    uint8_t info, other;
    uint16_t shndx;
    uint64_t value, size;
} Sym;
typedef struct {
    uint64_t offset, info;
    int64_t addend;
} Rela;
typedef struct {
    int64_t tag;
    uint64_t value;
} Dyn;
typedef struct {
    uint64_t module, offset;
} TlsIndex;


enum {
    DT_NULL = 0, DT_NEEDED = 1, DT_PLTRELSZ = 2, DT_HASH = 4, DT_STRTAB = 5, DT_SYMTAB = 6, DT_RELA = 7, DT_RELASZ = 8,
    DT_RELAENT = 9, DT_STRSZ = 10, DT_SYMENT = 11, DT_INIT = 12, DT_FINI = 13, DT_REL = 17, DT_TEXTREL = 22, DT_JMPREL = 23,
    DT_INIT_ARRAY = 25, DT_FINI_ARRAY = 26, DT_INIT_ARRAYSZ = 27, DT_FINI_ARRAYSZ = 28, DT_RELR = 36
};
enum {
    R_NONE = 0, R_64 = 1, R_COPY = 5, R_GLOB_DAT = 6, R_JUMP_SLOT = 7, R_RELATIVE = 8, R_DTPMOD64 = 16, R_DTPOFF64 = 17,
    R_TPOFF64 = 18, R_IRELATIVE = 37
};

/* Auxiliary vector tags this loader reads. */
enum {
    AT_NULL_TAG = 0, AT_PHDR_TAG = 3, AT_PHENT_TAG = 4, AT_PHNUM_TAG = 5, AT_BASE_TAG = 7, AT_ENTRY_TAG = 9,
    AT_TIGER_PRELINKED_TAG = 0x7ff00001UL, AT_TIGER_LINKER_TAG = 0x7ff00002UL
};
enum { STT_OBJECT = 1, STT_FUNC = 2, STT_TLS = 6, STT_GNU_IFUNC = 10 };

#define PAGE 4096UL
#define MAX_OBJECT_BYTES (64UL << 20)
#define MAX_SEGMENTS 8
#define MAX_DEPS 16
#define MAX_OBJECTS 48
#define MAX_PHDRS 24
#define MAX_TLS_MODULES 32
#define MAX_DEPTH 8

struct segment {
    size_t start, end; /* page-aligned offsets from the base */
    int prot;
};

struct dso {
    struct dso *next;
    char path[160];
    char *base; /* load bias; 0 for the executable */
    size_t size; /* mapped bytes, 0 for the executable */
    int refs;
    int inited;
    int is_main;
    const Sym *symtab;
    const char *strtab;
    size_t strsz, nsym;
    const uint32_t *hash;
    const Rela *rela, *jmprel;
    size_t relasz, pltrelsz;
    void (**init_array)(void);
    void (**fini_array)(void);
    size_t init_n, fini_n;
    struct dso *deps[MAX_DEPS];
    int ndeps;
    struct segment segs[MAX_SEGMENTS];
    int nsegs;
    /* The object's own program headers, kept for dl_iterate_phdr so an
     * unwinder can find PT_GNU_EH_FRAME in the executable and in every loaded
     * object. p_vaddr stays relative; dlpi_addr supplies the load bias. */
    Phdr phdrs[MAX_PHDRS];
    int nphdr;
    size_t relro_start, relro_end;
    /* PT_TLS */
    const void *tls_image;
    size_t tls_filesz, tls_memsz, tls_align;
    int tls_module;
    unsigned mark;
};

static __rlock_t dl_lock;
static struct dso main_dso = {.is_main = 1, .refs = 1, .path = "(executable)"};
static struct dso *dso_head = &main_dso;
static struct dso *dso_tail = &main_dso;
static int dso_count = 1;
static int main_ready;
static int prelinked;
static int running_as_interpreter;
/// Load bias of the executable (0 for an ET_EXEC linked at its absolute
/// addresses) and its program headers, both taken from the auxiliary vector.
static uintptr_t main_bias;
static const Phdr *main_ph;
static size_t main_phnum;
/// The interpreter's finalization routine, published in `AT_TIGER_LINKER` by
/// the interpreter itself. The executable calls it from `exit()` so library
/// destructors run even though the libraries were loaded by another image.
static void (*linker_fini)(void);
static int next_tls_module = 1;
static unsigned mark_counter;
static struct dso *tls_owner[MAX_TLS_MODULES + 1];

static __thread char last_error[200];
static __thread int error_pending;
static __thread void *tls_blocks[MAX_TLS_MODULES + 1];
static __thread unsigned char tls_block_ready[MAX_TLS_MODULES + 1];

extern const Dyn _DYNAMIC[] __attribute__((weak));

__attribute__((format(printf, 1, 2))) static int fail(const char *format, ...)
{
    va_list args;
    va_start(args, format);
    vsnprintf(last_error, sizeof last_error, format, args);
    va_end(args);
    error_pending = 1;
    return -1;
}

/* ---- path policy -------------------------------------------------------- */

static const char *const library_dirs[] = {"/lib", "/usr/lib"};

static int name_is_safe(const char *s)
{
    for (; *s; s++) {
        unsigned char c = (unsigned char)*s;
        if (c < 0x20 || c == 0x7f || c == '\\') {
            return 0;
        }
    }
    return 1;
}

/* Refuses ".", ".." and empty components of an absolute path. */
static int components_are_plain(const char *path)
{
    const char *p = path;
    while (*p == '/') {
        p++;
        const char *start = p;
        while (*p && *p != '/') {
            p++;
        }
        size_t n = (size_t)(p - start);
        if (n == 0 || (n == 1 && start[0] == '.') || (n == 2 && start[0] == '.' && start[1] == '.')) {
            return 0;
        }
    }
    return *p == '\0';
}

static int under_library_dir(const char *path)
{
    for (size_t i = 0; i < sizeof library_dirs / sizeof *library_dirs; i++) {
        size_t n = strlen(library_dirs[i]);
        if (strncmp(path, library_dirs[i], n) == 0 && path[n] == '/') {
            return 1;
        }
    }
    return 0;
}

/* Builtin libraries are provided by the executable itself. */
static int is_builtin(const char *name)
{
    static const char *const builtin[] = {"libc.so", "libm.so", "libdl.so", "libpthread.so", "librt.so", "libgcc_s.so", "libc++.so"};
    const char *base = strrchr(name, '/');
    base = base ? base + 1 : name;
    for (size_t i = 0; i < sizeof builtin / sizeof *builtin; i++) {
        if (strcmp(base, builtin[i]) == 0) {
            return 1;
        }
    }
    return 0;
}

/* ---- reading and validating an object ------------------------------------ */

static int in_range(size_t off, size_t len, size_t limit)
{
    return off <= limit && len <= limit - off;
}

static int read_full(int fd, void *buffer, size_t length, uint64_t offset)
{
    if (lseek(fd, (off_t)offset, SEEK_SET) < 0) {
        return -1;
    }
    char *out = buffer;
    while (length > 0) {
        ssize_t n = read(fd, out, length > (1u << 20) ? (1u << 20) : length);
        if (n <= 0) {
            return -1;
        }
        out += n;
        length -= (size_t)n;
    }
    return 0;
}

static const Phdr *find_phdr(const Phdr *ph, size_t n, uint32_t type)
{
    for (size_t i = 0; i < n; i++) {
        if (ph[i].type == type) {
            return &ph[i];
        }
    }
    return NULL;
}

static uint32_t elf_hash(const char *name)
{
    uint32_t h = 0;
    for (; *name; name++) {
        h = (h << 4) + (uint8_t)*name;
        uint32_t g = h & 0xf0000000u;
        if (g) {
            h ^= g >> 24;
        }
        h &= ~g;
    }
    return h;
}

/* Parses the dynamic section into `d`. `limit` is the mapped size for a
 * library (all addresses are offsets from the base) and 0 for the executable,
 * whose entries are absolute addresses already inside its own mappings. */
static int parse_dynamic(struct dso *d, const Dyn *dyn, size_t dyn_count, size_t limit, const char **needed, size_t *needed_n)
{
    uint64_t hash = 0, strtab = 0, symtab = 0, rela = 0, jmprel = 0, init_array = 0, fini_array = 0;
    uint64_t relasz = 0, pltrelsz = 0, init_sz = 0, fini_sz = 0, strsz = 0;
    int have_hash = 0, have_strtab = 0, have_symtab = 0;
    size_t need_offsets[MAX_DEPS];
    size_t n_need = 0;
    for (size_t i = 0; i < dyn_count && dyn[i].tag != DT_NULL; i++) {
        uint64_t v = dyn[i].value;
        switch (dyn[i].tag) {
        case DT_NEEDED:
            if (n_need == MAX_DEPS) {
                return fail("%s: more than %d DT_NEEDED entries", d->path, MAX_DEPS);
            }
            need_offsets[n_need++] = (size_t)v;
            break;
        case DT_HASH: hash = v; have_hash = 1; break;
        case DT_STRTAB: strtab = v; have_strtab = 1; break;
        case DT_SYMTAB: symtab = v; have_symtab = 1; break;
        case DT_STRSZ: strsz = v; break;
        case DT_RELA: rela = v; break;
        case DT_RELASZ: relasz = v; break;
        case DT_JMPREL: jmprel = v; break;
        case DT_PLTRELSZ: pltrelsz = v; break;
        case DT_INIT_ARRAY: init_array = v; break;
        case DT_INIT_ARRAYSZ: init_sz = v; break;
        case DT_FINI_ARRAY: fini_array = v; break;
        case DT_FINI_ARRAYSZ: fini_sz = v; break;
        case DT_RELAENT:
            if (v != sizeof(Rela)) {
                return fail("%s: unsupported DT_RELAENT %llu", d->path, (unsigned long long)v);
            }
            break;
        case DT_SYMENT:
            if (v != sizeof(Sym)) {
                return fail("%s: unsupported DT_SYMENT %llu", d->path, (unsigned long long)v);
            }
            break;
        case DT_REL: return fail("%s: DT_REL relocations are not supported", d->path);
        case DT_RELR: return fail("%s: DT_RELR relocations are not supported", d->path);
        case DT_TEXTREL: return fail("%s: text relocations are refused (W^X)", d->path);
        default: break;
        }
    }
    char *base = d->base;
    if (limit) {
        /* Every table must lie inside the object. */
        if ((have_strtab && !in_range(strtab, strsz, limit)) || !in_range(symtab, sizeof(Sym), limit) ||
            !in_range(rela, relasz, limit) || !in_range(jmprel, pltrelsz, limit) || !in_range(init_array, init_sz, limit) ||
            !in_range(fini_array, fini_sz, limit) || !in_range(hash, 8, limit)) {
            return fail("%s: dynamic table points outside the object", d->path);
        }
    }
    if (relasz % sizeof(Rela) || pltrelsz % sizeof(Rela) || init_sz % sizeof(void *) || fini_sz % sizeof(void *) ||
        (uintptr_t)init_array % sizeof(void *) || (uintptr_t)fini_array % sizeof(void *) || (uintptr_t)rela % 8 || (uintptr_t)jmprel % 8) {
        return fail("%s: misaligned or odd-sized dynamic table", d->path);
    }
    if (have_strtab) {
        d->strtab = base + strtab;
        d->strsz = (size_t)strsz;
        if (strsz == 0) {
            return fail("%s: empty string table", d->path);
        }
    }
    if (have_hash && have_symtab) {
        d->hash = (const uint32_t *)(base + hash);
        d->symtab = (const Sym *)(base + symtab);
        uint32_t nbucket = d->hash[0], nchain = d->hash[1];
        size_t words = (size_t)2 + nbucket + nchain;
        if (limit && (nbucket == 0 || !in_range(hash, words * 4, limit) || !in_range(symtab, (size_t)nchain * sizeof(Sym), limit))) {
            return fail("%s: corrupt symbol hash table", d->path);
        }
        d->nsym = nchain;
    } else if (limit && (have_symtab || have_hash)) {
        return fail("%s: symbol table needs DT_HASH (build with --hash-style=sysv)", d->path);
    }
    d->rela = (const Rela *)(base + rela);
    d->relasz = (size_t)relasz;
    d->jmprel = (const Rela *)(base + jmprel);
    d->pltrelsz = (size_t)pltrelsz;
    d->init_array = (void (**)(void))(base + init_array);
    d->init_n = (size_t)(init_sz / sizeof(void *));
    d->fini_array = (void (**)(void))(base + fini_array);
    d->fini_n = (size_t)(fini_sz / sizeof(void *));
    if (!d->strtab && n_need) {
        return fail("%s: DT_NEEDED without a string table", d->path);
    }
    for (size_t i = 0; i < n_need; i++) {
        if (need_offsets[i] >= d->strsz || memchr(d->strtab + need_offsets[i], 0, d->strsz - need_offsets[i]) == NULL) {
            return fail("%s: DT_NEEDED name outside the string table", d->path);
        }
        needed[i] = d->strtab + need_offsets[i];
    }
    *needed_n = n_need;
    return 0;
}

/* ---- symbol lookup ------------------------------------------------------- */

static const char *sym_name(const struct dso *d, const Sym *s)
{
    return s->name < d->strsz ? d->strtab + s->name : NULL;
}

static const Sym *find_in(const struct dso *d, const char *name, uint32_t hash)
{
    if (!d->hash || !d->symtab || !d->strtab) {
        return NULL;
    }
    uint32_t nbucket = d->hash[0];
    const uint32_t *buckets = d->hash + 2, *chains = d->hash + 2 + nbucket;
    size_t guard = d->nsym + 1;
    for (uint32_t i = buckets[hash % nbucket]; i != 0 && guard-- > 0; i = chains[i]) {
        if (i >= d->nsym) {
            return NULL;
        }
        const Sym *s = &d->symtab[i];
        const char *n = sym_name(d, s);
        unsigned bind = s->info >> 4;
        if (s->shndx == 0 || (bind != 1 && bind != 2) || (s->other & 3) == 2 || !n) {
            continue;
        }
        if (strncmp(n, name, d->strsz - s->name) == 0 && memchr(n, 0, d->strsz - s->name)) {
            return s;
        }
    }
    return NULL;
}

/* Executable first, then every loaded library in load order. */
static const Sym *lookup_global(const char *name, const struct dso **owner, const struct dso *skip)
{
    uint32_t h = elf_hash(name);
    for (const struct dso *d = dso_head; d; d = d->next) {
        if (d == skip) {
            continue;
        }
        const Sym *s = find_in(d, name, h);
        if (s) {
            *owner = d;
            return s;
        }
    }
    return NULL;
}

static const Sym *lookup_tree(const struct dso *d, const char *name, uint32_t h, const struct dso **owner, unsigned mark)
{
    struct dso *m = (struct dso *)d;
    if (m->mark == mark) {
        return NULL;
    }
    m->mark = mark;
    const Sym *s = find_in(d, name, h);
    if (s) {
        *owner = d;
        return s;
    }
    for (int i = 0; i < d->ndeps; i++) {
        s = lookup_tree(d->deps[i], name, h, owner, mark);
        if (s) {
            return s;
        }
    }
    return NULL;
}

/* ---- relocation ---------------------------------------------------------- */

static int register_tls_module(struct dso *d)
{
    if (!d->tls_memsz) {
        return 0;
    }
    if (next_tls_module > MAX_TLS_MODULES) {
        return fail("%s: too many shared objects with thread-local storage", d->path);
    }
    d->tls_module = next_tls_module;
    tls_owner[next_tls_module++] = d;
    return 0;
}

void *__tls_get_addr(TlsIndex *index)
{
    uint64_t m = index->module;
    if (m == 0 || m > MAX_TLS_MODULES || !tls_owner[m]) {
        abort();
    }
    if (!tls_block_ready[m]) {
        __rlock(&dl_lock);
        struct dso *d = tls_owner[m];
        size_t align = d->tls_align > 16 ? d->tls_align : 16;
        char *raw = malloc(d->tls_memsz + align);
        if (!raw) {
            __runlock(&dl_lock);
            abort();
        }
        char *block = (char *)(((uintptr_t)raw + align - 1) & ~(uintptr_t)(align - 1));
        memset(block, 0, d->tls_memsz);
        memcpy(block, d->tls_image, d->tls_filesz);
        tls_blocks[m] = raw;
        tls_block_ready[m] = 1;
        __runlock(&dl_lock);
        /* The aligned address is recomputed on every call from `raw`. */
    }
    size_t align = tls_owner[m]->tls_align > 16 ? tls_owner[m]->tls_align : 16;
    char *block = (char *)(((uintptr_t)tls_blocks[m] + align - 1) & ~(uintptr_t)(align - 1));
    return block + index->offset;
}

/* Resolves relocation symbol `index` of `d`. A weak undefined symbol resolves
 * to address 0. */
static int resolve(const struct dso *d, uint32_t index, const Sym **sym, const struct dso **owner, int skip_main)
{
    if (index >= d->nsym) {
        return fail("%s: relocation uses invalid symbol index %u", d->path, index);
    }
    const Sym *s = &d->symtab[index];
    const char *name = sym_name(d, s);
    if (!name || memchr(name, 0, d->strsz - s->name) == NULL) {
        return fail("%s: symbol %u has a name outside the string table", d->path, index);
    }
    if ((s->info >> 4) == 0 && s->shndx != 0) { /* local */
        *sym = s;
        *owner = d;
        return 0;
    }
    const struct dso *where = NULL;
    const Sym *found = lookup_global(name, &where, skip_main ? &main_dso : NULL);
    if (!found) {
        if ((s->info >> 4) == 2) {
            *sym = NULL;
            *owner = NULL;
            return 0;
        }
        return fail("%s: undefined symbol: %s", d->path, name);
    }
    if ((found->info & 0xf) == STT_GNU_IFUNC) {
        return fail("%s: symbol %s is an IFUNC, which is not supported", d->path, name);
    }
    *sym = found;
    *owner = where;
    return 0;
}

static int process_relocs(struct dso *d, const Rela *table, size_t bytes)
{
    size_t count = bytes / sizeof(Rela);
    for (size_t i = 0; i < count; i++) {
        uint32_t type = (uint32_t)table[i].info;
        uint32_t symindex = (uint32_t)(table[i].info >> 32);
        uint64_t offset = table[i].offset;
        if (!d->is_main && !in_range((size_t)offset, 8, d->size)) {
            return fail("%s: relocation %zu writes outside the object", d->path, i);
        }
        char *where = d->base + offset;
        uint64_t value = 0;
        const Sym *sym = NULL;
        const struct dso *owner = NULL;
        switch (type) {
        case R_NONE:
            continue;
        case R_RELATIVE:
            value = (uint64_t)(uintptr_t)d->base + (uint64_t)table[i].addend;
            break;
        case R_64:
        case R_GLOB_DAT:
        case R_JUMP_SLOT:
            if (resolve(d, symindex, &sym, &owner, 0) != 0) {
                return -1;
            }
            value = sym ? (uint64_t)(uintptr_t)owner->base + sym->value : 0;
            if (type == R_64) {
                value += (uint64_t)table[i].addend;
            }
            break;
        case R_COPY: {
            if (!d->is_main) {
                return fail("%s: R_X86_64_COPY in a shared object", d->path);
            }
            if (resolve(d, symindex, &sym, &owner, 1) != 0) {
                return -1;
            }
            if (!sym || !sym->size) {
                return fail("%s: R_X86_64_COPY of an unresolved or empty symbol", d->path);
            }
            memcpy(where, owner->base + sym->value, (size_t)sym->size);
            continue;
        }
        case R_DTPMOD64:
            if (symindex == 0) {
                owner = d;
            } else if (resolve(d, symindex, &sym, &owner, 0) != 0) {
                return -1;
            }
            if (!owner || !owner->tls_module) {
                return fail("%s: DTPMOD64 against an object without TLS", d->path);
            }
            value = (uint64_t)owner->tls_module;
            break;
        case R_DTPOFF64:
            if (symindex == 0) {
                value = (uint64_t)table[i].addend;
            } else {
                if (resolve(d, symindex, &sym, &owner, 0) != 0) {
                    return -1;
                }
                if (!sym || (sym->info & 0xf) != STT_TLS) {
                    return fail("%s: DTPOFF64 against a non-TLS symbol", d->path);
                }
                value = sym->value + (uint64_t)table[i].addend;
            }
            break;
        case R_TPOFF64:
            return fail("%s: initial-exec TLS (R_X86_64_TPOFF64) in a shared object is not supported; compile with -ftls-model=global-dynamic", d->path);
        default:
            return fail("%s: unsupported relocation type %u", d->path, type);
        }
        memcpy(where, &value, sizeof value);
    }
    return 0;
}

static int relocate(struct dso *d)
{
    if (process_relocs(d, d->rela, d->relasz) != 0) {
        return -1;
    }
    return process_relocs(d, d->jmprel, d->pltrelsz);
}

/* ---- load, init, unload --------------------------------------------------- */

static void run_init(struct dso *d)
{
    if (d->inited) {
        return;
    }
    d->inited = 1;
    for (int i = 0; i < d->ndeps; i++) {
        run_init(d->deps[i]);
    }
    for (size_t i = 0; i < d->init_n; i++) {
        if (d->init_array[i] && d->init_array[i] != (void (*)(void))(uintptr_t)-1) {
            d->init_array[i]();
        }
    }
}

static void release(struct dso *d);

static void destroy(struct dso *d)
{
    if (d->inited) {
        for (size_t i = d->fini_n; i > 0; i--) {
            if (d->fini_array[i - 1]) {
                d->fini_array[i - 1]();
            }
        }
    }
    for (struct dso **link = &dso_head; *link; link = &(*link)->next) {
        if (*link == d) {
            *link = d->next;
            if (dso_tail == d) {
                dso_tail = NULL;
                for (struct dso *p = dso_head; p; p = p->next) {
                    dso_tail = p;
                }
            }
            break;
        }
    }
    dso_count--;
    if (d->tls_module) {
        tls_owner[d->tls_module] = NULL;
    }
    int n = d->ndeps;
    struct dso *deps[MAX_DEPS];
    memcpy(deps, d->deps, sizeof deps);
    if (d->base) {
        munmap(d->base, d->size);
    }
    free((void *)d->tls_image);
    free(d);
    for (int i = 0; i < n; i++) {
        release(deps[i]);
    }
}

static void release(struct dso *d)
{
    if (--d->refs <= 0) {
        destroy(d);
    }
}

static struct dso *load_object(const char *request, int depth);

static int open_library(const char *request, char *path, size_t path_size)
{
    if (!request[0] || strlen(request) > 100 || !name_is_safe(request)) {
        return fail("invalid library name");
    }
    int fd = -1;
    if (strchr(request, '/')) {
        if (request[0] != '/') {
            return fail("%s: relative library paths are refused", request);
        }
        if (!components_are_plain(request)) {
            return fail("%s: path traversal in library name", request);
        }
        if (!under_library_dir(request)) {
            return fail("%s: libraries may only be loaded from /lib and /usr/lib", request);
        }
        snprintf(path, path_size, "%s", request);
        fd = open(path, O_RDONLY);
    } else {
        for (size_t i = 0; i < sizeof library_dirs / sizeof *library_dirs && fd < 0; i++) {
            snprintf(path, path_size, "%s/%s", library_dirs[i], request);
            fd = open(path, O_RDONLY);
        }
    }
    if (fd < 0) {
        return fail("%s: cannot open shared object file", request);
    }
    return fd;
}

static struct dso *load_object(const char *request, int depth)
{
    char path[160];
    if (depth > MAX_DEPTH) {
        fail("%s: dependency chain deeper than %d", request, MAX_DEPTH);
        return NULL;
    }
    /* An object already loaded under the same resolved path is shared. */
    int fd = open_library(request, path, sizeof path);
    if (fd < 0) {
        return NULL;
    }
    for (struct dso *d = dso_head; d; d = d->next) {
        if (!d->is_main && strcmp(d->path, path) == 0) {
            close(fd);
            d->refs++;
            return d;
        }
    }
    if (dso_count >= MAX_OBJECTS) {
        close(fd);
        fail("%s: too many loaded objects", request);
        return NULL;
    }
    struct dso *d = calloc(1, sizeof *d);
    Phdr *ph = NULL;
    if (!d) {
        close(fd);
        fail("out of memory");
        return NULL;
    }
    snprintf(d->path, sizeof d->path, "%s", path);
    d->refs = 1;

    struct stat st;
    Ehdr eh;
    if (fstat(fd, &st) != 0 || !S_ISREG(st.st_mode) || st.st_size < (off_t)sizeof eh || (uint64_t)st.st_size > MAX_OBJECT_BYTES) {
        fail("%s: not a loadable regular file", path);
        goto bad;
    }
    uint64_t file_size = (uint64_t)st.st_size;
    if (read_full(fd, &eh, sizeof eh, 0) != 0) {
        fail("%s: cannot read the ELF header", path);
        goto bad;
    }
    if (memcmp(eh.ident, "\x7f" "ELF\x02\x01\x01", 7) != 0 || eh.ident[7] != 0) {
        fail("%s: not an ELF64 little-endian object", path);
        goto bad;
    }
    if (eh.phnum > MAX_PHDRS) {
        fail("%s: more than %d program headers", path, MAX_PHDRS);
        goto bad;
    }
    if (eh.type != 3 || eh.machine != 62 || eh.version != 1 || eh.ehsize != sizeof eh || eh.phentsize != sizeof(Phdr)) {
        fail("%s: not an x86-64 shared object (ET_DYN)", path);
        goto bad;
    }
    if (eh.phnum == 0 || eh.phnum > 24 || eh.phoff > file_size || (uint64_t)eh.phnum * sizeof(Phdr) > file_size - eh.phoff) {
        fail("%s: bad program header table", path);
        goto bad;
    }
    ph = malloc((size_t)eh.phnum * sizeof(Phdr));
    if (!ph || read_full(fd, ph, (size_t)eh.phnum * sizeof(Phdr), eh.phoff) != 0) {
        fail("%s: cannot read program headers", path);
        goto bad;
    }
    memcpy(d->phdrs, ph, (size_t)eh.phnum * sizeof(Phdr));
    d->nphdr = (int)eh.phnum;

    /* Extent of the PT_LOAD segments and their final protections. */
    uint64_t lo = UINT64_MAX, hi = 0;
    const Phdr *dynamic = NULL;
    for (size_t i = 0; i < eh.phnum; i++) {
        const Phdr *p = &ph[i];
        if (p->type == PT_INTERP) {
            fail("%s: shared objects with PT_INTERP are not supported", path);
            goto bad;
        }
        if (p->type == PT_GNU_STACK && (p->flags & 1)) {
            fail("%s: executable stack requested", path);
            goto bad;
        }
        if (p->type == PT_DYNAMIC) {
            dynamic = p;
        }
        if (p->type != PT_LOAD) {
            continue;
        }
        if (p->memsz == 0) {
            continue;
        }
        if (p->filesz > p->memsz || p->offset > file_size || p->filesz > file_size - p->offset) {
            fail("%s: segment %zu exceeds the file", path, i);
            goto bad;
        }
        if ((p->flags & 4) == 0 || (p->flags & 3) == 3 || (p->flags & ~7u) != 0) {
            fail("%s: segment %zu has forbidden permissions (W^X)", path, i);
            goto bad;
        }
        if (p->vaddr > MAX_OBJECT_BYTES || p->memsz > MAX_OBJECT_BYTES || p->vaddr + p->memsz > MAX_OBJECT_BYTES) {
            fail("%s: segment %zu is outside the permitted size", path, i);
            goto bad;
        }
        if (d->nsegs == MAX_SEGMENTS) {
            fail("%s: more than %d loadable segments", path, MAX_SEGMENTS);
            goto bad;
        }
        if (p->vaddr % PAGE != p->offset % PAGE) {
            fail("%s: segment %zu is not congruent to its file offset", path, i);
            goto bad;
        }
        size_t start = (size_t)(p->vaddr & ~(PAGE - 1)), end = (size_t)((p->vaddr + p->memsz + PAGE - 1) & ~(PAGE - 1));
        for (int s = 0; s < d->nsegs; s++) {
            if (start < d->segs[s].end && d->segs[s].start < end) {
                fail("%s: segments %d and %zu overlap or share a page", path, s, i);
                goto bad;
            }
        }
        d->segs[d->nsegs++] = (struct segment){start, end, (int)(p->flags & 7u)};
        if (p->vaddr < lo) lo = p->vaddr & ~(PAGE - 1);
        if (p->vaddr + p->memsz > hi) hi = p->vaddr + p->memsz;
    }
    if (d->nsegs == 0 || !dynamic || lo != 0) {
        fail("%s: no loadable segments, no dynamic section, or does not start at address 0", path);
        goto bad;
    }
    d->size = (size_t)((hi + PAGE - 1) & ~(PAGE - 1));
    const Phdr *relro = find_phdr(ph, eh.phnum, PT_GNU_RELRO);
    if (relro) {
        if (relro->vaddr > d->size || relro->memsz > d->size - relro->vaddr) {
            fail("%s: PT_GNU_RELRO outside the object", path);
            goto bad;
        }
        d->relro_start = (size_t)(relro->vaddr & ~(PAGE - 1));
        d->relro_end = (size_t)((relro->vaddr + relro->memsz) & ~(PAGE - 1));
    }
    void *base = mmap(NULL, d->size, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
    if (base == MAP_FAILED) {
        fail("%s: cannot reserve %zu bytes of address space", path, d->size);
        goto bad;
    }
    d->base = base;
    for (size_t i = 0; i < eh.phnum; i++) {
        if (ph[i].type == PT_LOAD && ph[i].filesz && read_full(fd, d->base + ph[i].vaddr, (size_t)ph[i].filesz, ph[i].offset) != 0) {
            fail("%s: cannot read segment %zu", path, i);
            goto bad;
        }
    }
    close(fd);
    fd = -1;

    const Phdr *tls = find_phdr(ph, eh.phnum, PT_TLS);
    if (tls && running_as_interpreter) {
        /* A PT_INTERP process has one static TLS block, set up by the kernel
         * from the executable's PT_TLS. Modules loaded by the interpreter have
         * no place in it, and sharing the executable's C library TLS tables
         * across images would be wrong; refuse instead of guessing. */
        fail("%s: thread-local storage in a shared object is only supported by the in-process loader", path);
        goto bad;
    }
    if (tls) {
        if (tls->memsz > (1u << 20) || tls->filesz > tls->memsz || tls->vaddr > d->size || tls->filesz > d->size - tls->vaddr ||
            (tls->align & (tls->align - 1)) != 0 || tls->align > PAGE) {
            fail("%s: invalid PT_TLS", path);
            goto bad;
        }
        void *image = malloc(tls->filesz ? (size_t)tls->filesz : 1);
        if (!image) {
            fail("out of memory");
            goto bad;
        }
        memcpy(image, d->base + tls->vaddr, (size_t)tls->filesz);
        d->tls_image = image;
        d->tls_filesz = (size_t)tls->filesz;
        d->tls_memsz = (size_t)tls->memsz;
        d->tls_align = tls->align ? (size_t)tls->align : 1;
    }
    if (!in_range((size_t)dynamic->vaddr, (size_t)dynamic->memsz, d->size) || dynamic->memsz > 4096 * 8) {
        fail("%s: PT_DYNAMIC outside the object", path);
        goto bad;
    }
    const char *needed[MAX_DEPS];
    size_t needed_n = 0;
    if (parse_dynamic(d, (const Dyn *)(d->base + dynamic->vaddr), (size_t)(dynamic->memsz / sizeof(Dyn)), d->size, needed, &needed_n) != 0) {
        goto bad;
    }
    free(ph);
    ph = NULL;

    /* Link into the global scope before loading dependencies so that an
     * object's own definitions take precedence over theirs. */
    d->next = NULL;
    dso_tail->next = d;
    dso_tail = d;
    dso_count++;
    if (register_tls_module(d) != 0) {
        release(d);
        return NULL;
    }
    for (size_t i = 0; i < needed_n; i++) {
        if (is_builtin(needed[i])) {
            continue;
        }
        struct dso *dep = load_object(needed[i], depth + 1);
        if (!dep) {
            release(d);
            return NULL;
        }
        d->deps[d->ndeps++] = dep;
    }
    if (relocate(d) != 0) {
        release(d);
        return NULL;
    }
    /* Final protections: RELRO first becomes read-only, text read+execute. */
    for (int s = 0; s < d->nsegs; s++) {
        int prot = ((d->segs[s].prot & 4) ? PROT_READ : 0) | ((d->segs[s].prot & 2) ? PROT_WRITE : 0) | ((d->segs[s].prot & 1) ? PROT_EXEC : 0);
        if (mprotect(d->base + d->segs[s].start, d->segs[s].end - d->segs[s].start, prot) != 0) {
            fail("%s: cannot set segment protection", path);
            release(d);
            return NULL;
        }
    }
    if (d->relro_end > d->relro_start && mprotect(d->base + d->relro_start, d->relro_end - d->relro_start, PROT_READ) != 0) {
        fail("%s: cannot apply RELRO", path);
        release(d);
        return NULL;
    }
    return d;

bad:
    if (fd >= 0) {
        close(fd);
    }
    free(ph);
    if (d->base) {
        munmap(d->base, d->size);
    }
    free((void *)d->tls_image);
    free(d);
    return NULL;
}

/* ---- the executable ------------------------------------------------------ */

/* Records the executable's program headers and load bias from the auxiliary
 * vector. The kernel passes `AT_PHDR`/`AT_PHNUM` for every image, so a PIE at
 * any bias and an ET_EXEC at its link address are read the same way. */
static void note_main(const unsigned long *auxv)
{
    unsigned long phdr = 0, phnum = 0, phent = 0;
    for (const unsigned long *entry = auxv; entry && entry[0] != AT_NULL_TAG; entry += 2) {
        switch (entry[0]) {
        case AT_PHDR_TAG: phdr = entry[1]; break;
        case AT_PHNUM_TAG: phnum = entry[1]; break;
        case AT_PHENT_TAG: phent = entry[1]; break;
        case AT_TIGER_PRELINKED_TAG: prelinked = entry[1] != 0; break;
        case AT_TIGER_LINKER_TAG: linker_fini = (void (*)(void))entry[1]; break;
        default: break;
        }
    }
    if (!phdr || phnum == 0 || phnum > MAX_PHDRS || (phent && phent != sizeof(Phdr))) {
        return;
    }
    main_ph = (const Phdr *)phdr;
    main_phnum = (size_t)phnum;
    uintptr_t bias = 0;
    const Phdr *pt_phdr = find_phdr(main_ph, main_phnum, PT_PHDR);
    if (pt_phdr) {
        bias = (uintptr_t)phdr - (uintptr_t)pt_phdr->vaddr;
    } else {
        /* Without PT_PHDR, derive the bias from the first LOAD: the header
         * table is at file offset sizeof(Ehdr), which that segment maps at
         * `vaddr - offset + sizeof(Ehdr)`. */
        for (size_t i = 0; i < main_phnum; i++) {
            if (main_ph[i].type == PT_LOAD && main_ph[i].memsz) {
                bias = (uintptr_t)phdr - (uintptr_t)(main_ph[i].vaddr + sizeof(Ehdr) - main_ph[i].offset);
                break;
            }
        }
    }
    main_bias = bias;
    main_dso.base = (char *)bias;
    memcpy(main_dso.phdrs, main_ph, main_phnum * sizeof(Phdr));
    main_dso.nphdr = (int)main_phnum;
}

void __tiger_dl_init_main(const unsigned long *auxv)
{
    if (main_ready) {
        return;
    }
    main_ready = 1;
    note_main(auxv);
    struct dso *m = &main_dso;
    /* A static executable has no PT_DYNAMIC, but its program headers are
     * still the only way an unwinder can find its PT_GNU_EH_FRAME. */
    if (!_DYNAMIC) {
        return;
    }
    /* A PT_INTERP process was fully linked by its interpreter before this
     * image ran; loading DT_NEEDED again would map a second copy. */
    if (prelinked) {
        return;
    }
    size_t count = 0;
    while (_DYNAMIC[count].tag != DT_NULL && count < 256) {
        count++;
    }
    const char *needed[MAX_DEPS];
    size_t needed_n = 0;
    if (parse_dynamic(m, _DYNAMIC, count, 0, needed, &needed_n) != 0) {
        goto fatal;
    }
    /* The executable's own TLS is the static (initial-exec) block. */
    __rlock(&dl_lock);
    for (size_t i = 0; i < needed_n; i++) {
        if (is_builtin(needed[i])) {
            continue;
        }
        struct dso *dep = load_object(needed[i], 1);
        if (!dep) {
            __runlock(&dl_lock);
            goto fatal;
        }
        dep->refs++; /* pinned for the life of the process */
        m->deps[m->ndeps++] = dep;
    }
    if (relocate(m) != 0) {
        __runlock(&dl_lock);
        goto fatal;
    }
    for (int i = 0; i < m->ndeps; i++) {
        run_init(m->deps[i]);
    }
    __runlock(&dl_lock);
    return;
fatal:
    dprintf(2, "error while loading shared libraries: %s\n", last_error);
    _exit(127);
}

/* Runs the destructors of every loaded shared object, newest first. Called by
 * an executable's `exit()` (through `__tiger_dl_fini`) and by the interpreter
 * when its PT_INTERP process exits. */
void __tiger_dl_run_fini(void)
{
    __rlock(&dl_lock);
    for (struct dso *d = dso_tail; d && d != &main_dso;) {
        struct dso *prev = dso_head;
        while (prev && prev->next != d) {
            prev = prev->next;
        }
        if (d->inited) {
            d->inited = 0;
            for (size_t i = d->fini_n; i > 0; i--) {
                if (d->fini_array[i - 1]) {
                    d->fini_array[i - 1]();
                }
            }
        }
        d = prev;
    }
    __runlock(&dl_lock);
}

/* Destructors of loaded libraries, after the executable's own (start.c). In a
 * PT_INTERP process the libraries live in the interpreter's registry, so the
 * interpreter's finalization routine is called instead. */
void __tiger_dl_fini(void)
{
    if (prelinked) {
        if (linker_fini) {
            linker_fini();
        }
        return;
    }
    __tiger_dl_run_fini();
}

/* ---- the interpreter side ------------------------------------------------ */

/* Called by `ld-tigeros.so` before it transfers control to the executable.
 * Loads the executable's DT_NEEDED libraries, relocates both the executable
 * and the libraries against the executable's exported dynamic symbols, runs
 * library constructors dependencies-first, and leaves the process ready for
 * the executable's own entry point. */
int __tiger_dl_link_main(const unsigned long *auxv)
{
    running_as_interpreter = 1;
    note_main(auxv);
    if (!main_ph) {
        return fail("the kernel did not pass a program header table");
    }
    struct dso *m = &main_dso;
    const Phdr *dynamic = find_phdr(main_ph, main_phnum, PT_DYNAMIC);
    if (!dynamic || dynamic->memsz < sizeof(Dyn) || dynamic->memsz > 4096) {
        return fail("the executable has no usable PT_DYNAMIC");
    }
    size_t count = (size_t)(dynamic->memsz / sizeof(Dyn));
    const Dyn *table = (const Dyn *)(m->base + dynamic->vaddr);
    const char *needed[MAX_DEPS];
    size_t needed_n = 0;
    if (parse_dynamic(m, table, count, 0, needed, &needed_n) != 0) {
        return -1;
    }
    __rlock(&dl_lock);
    for (size_t i = 0; i < needed_n; i++) {
        if (is_builtin(needed[i])) {
            continue;
        }
        struct dso *dep = load_object(needed[i], 1);
        if (!dep) {
            __runlock(&dl_lock);
            return -1;
        }
        dep->refs++; /* pinned for the life of the process */
        m->deps[m->ndeps++] = dep;
    }
    if (relocate(m) != 0) {
        __runlock(&dl_lock);
        return -1;
    }
    for (int i = 0; i < m->ndeps; i++) {
        run_init(m->deps[i]);
    }
    __runlock(&dl_lock);
    return 0;
}

/* The loader's diagnostic text, for the interpreter's fatal-exit message. */
const char *__tiger_dl_last_error(void)
{
    return last_error;
}

/* ---- the public API --------------------------------------------------------- */

static int valid_handle(const struct dso *h)
{
    for (const struct dso *d = dso_head; d; d = d->next) {
        if (d == h) {
            return 1;
        }
    }
    return 0;
}

void *dlopen(const char *file, int mode)
{
    (void)mode; /* binding is always immediate; RTLD_LOCAL/GLOBAL both join the global scope */
    if (!file) {
        return &main_dso;
    }
    if (prelinked) {
        fail("dlopen is not available in a PT_INTERP process; link the library with DT_NEEDED");
        return NULL;
    }
    if (!_DYNAMIC) {
        fail("this executable was not linked for dynamic loading (use a dynamic link: cargo xtask cbuild --dynamic)");
        return NULL;
    }
    __rlock(&dl_lock);
    struct dso *d = load_object(file, 0);
    if (d) {
        run_init(d);
    }
    __runlock(&dl_lock);
    return d;
}

void *dlsym(void *handle, const char *name)
{
    if (!name) {
        fail("dlsym: null symbol name");
        return NULL;
    }
    __rlock(&dl_lock);
    const struct dso *owner = NULL;
    const Sym *s = NULL;
    if (handle == RTLD_NEXT) {
        __runlock(&dl_lock);
        fail("dlsym: RTLD_NEXT is not supported");
        return NULL;
    }
    if (handle == RTLD_DEFAULT || handle == &main_dso) {
        s = lookup_global(name, &owner, NULL);
    } else if (valid_handle(handle)) {
        s = lookup_tree(handle, name, elf_hash(name), &owner, ++mark_counter);
    } else {
        __runlock(&dl_lock);
        fail("dlsym: invalid handle");
        return NULL;
    }
    void *result = NULL;
    if (!s) {
        fail("undefined symbol: %s", name);
    } else if ((s->info & 0xf) == STT_TLS || (s->info & 0xf) == STT_GNU_IFUNC) {
        fail("dlsym: %s is a TLS or IFUNC symbol", name);
    } else {
        result = (void *)(owner->base + s->value);
    }
    __runlock(&dl_lock);
    return result;
}

int dlclose(void *handle)
{
    __rlock(&dl_lock);
    int result = -1;
    if (handle == &main_dso) {
        result = 0;
    } else if (!valid_handle(handle)) {
        fail("dlclose: invalid handle");
    } else if (((struct dso *)handle)->refs <= 0) {
        fail("dlclose: object is not open");
    } else {
        release(handle);
        result = 0;
    }
    __runlock(&dl_lock);
    return result;
}

int dl_iterate_phdr(int (*callback)(struct dl_phdr_info *, size_t, void *), void *data)
{
    if (!callback) {
        return 0;
    }
    /* The start-up hook records the executable's headers from the auxiliary
     * vector before any constructor or `main` runs. */
    __rlock(&dl_lock);
    int result = 0;
    for (struct dso *d = dso_head; d; d = d->next) {
        struct dl_phdr_info info;
        memset(&info, 0, sizeof info);
        info.dlpi_addr = d->is_main ? (Elf64_Addr)main_bias : (Elf64_Addr)d->base;
        info.dlpi_name = d->is_main ? "" : d->path;
        info.dlpi_phdr = (const Elf64_Phdr *)d->phdrs;
        info.dlpi_phnum = (Elf64_Half)d->nphdr;
        info.dlpi_adds = 0;
        info.dlpi_subs = 0;
        result = callback(&info, sizeof info, data);
        if (result != 0) {
            break;
        }
    }
    __runlock(&dl_lock);
    return result;
}

int dladdr(const void *address, Dl_info *info)
{
    if (!info) {
        return 0;
    }
    memset(info, 0, sizeof *info);
    uintptr_t target = (uintptr_t)address;
    __rlock(&dl_lock);
    int found = 0;
    for (struct dso *d = dso_head; d && !found; d = d->next) {
        if (!d->symtab || !d->strtab) {
            continue;
        }
        uintptr_t base = d->is_main ? main_bias : (uintptr_t)d->base;
        const Sym *best = NULL;
        for (size_t i = 1; i < d->nsym; i++) {
            const Sym *s = &d->symtab[i];
            if (s->shndx == 0 || (s->info & 0xf) == 3 || s->value == 0) {
                continue;
            }
            uintptr_t at = base + (uintptr_t)s->value;
            if (at <= target && target < at + (s->size ? (uintptr_t)s->size : 1)) {
                best = s;
                break;
            }
        }
        if (best) {
            info->dli_fname = d->is_main ? "" : d->path;
            info->dli_fbase = (void *)base;
            info->dli_sname = d->strtab + best->name;
            info->dli_saddr = (void *)(base + (uintptr_t)best->value);
            found = 1;
        }
    }
    __runlock(&dl_lock);
    return found;
}

char *dlerror(void)
{
    if (!error_pending) {
        return NULL;
    }
    error_pending = 0;
    return last_error;
}

/* Reports whether `address` lies in an object's executable segment: the
 * guest tests use it to check that no mapping is writable and executable. */
int __tiger_dl_object_count(void)
{
    return dso_count;
}
