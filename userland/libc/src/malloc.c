/*
 * Memory allocator.
 *
 * Address space comes from the kernel in page ranges (ALLOC) and is carved
 * into chunks with boundary tags, in the style of dlmalloc: a free neighbour is
 * merged on free(), and free chunks live in size-segregated bins. Requests of
 * 128 KiB or more get a private range that is returned to the kernel (FREE) as
 * soon as it is freed; an arena that becomes entirely free is returned too,
 * except for the last one. Thread-safe: one lock covers the whole allocator.
 * The threads of a process share one CPU, so a finer-grained scheme would add
 * code without adding parallelism.
 *
 * The kernel limits a process to a 64 MiB heap window and 16 MiB per ALLOC call,
 * so one request cannot exceed about 16 MiB.
 */
#include "lock.h"
#include <stdlib.h>
#include <string.h>
#include <stoat/stoat.h>

#define PAGE 4096UL
#define MIN_CHUNK 32UL
#define HEADER 16UL
#define PREV_INUSE 1UL
#define IS_MAPPED 2UL
#define IS_OFFSET 4UL
#define MAP_THRESHOLD (128UL * 1024)
#define ARENA_FIRST (64UL * 1024)
#define ARENA_STEP_MAX (1024UL * 1024)
// One request may cover a large working set: foremost reads a 100 MiB chunk by
// default. The kernel caps a reservation at 16 GiB of virtual space and commits
// frames lazily, so 128 MiB is a bounded, useful ceiling rather than a
// physical commitment.
#define MAX_PAGES_PER_CALL 32768UL
#define MAX_ARENAS 48
#define SMALL_LIMIT 1024UL
#define BIN_COUNT 96

typedef struct chunk chunk;
struct chunk {
    size_t prev_size; /* size of the previous chunk, valid only when it is free */
    size_t head;      /* this chunk's size | flags */
    chunk *next;      /* free chunks only */
    chunk *prev;
};

static struct {
    char *base;
    size_t bytes;
} arenas[MAX_ARENAS];
static size_t arena_count;
static size_t arena_total;
static size_t live_bytes;
static size_t next_arena = ARENA_FIRST;
static chunk bins[BIN_COUNT];
static uint64_t bin_map[2];
static int ready;
static __lock_t heap_lock; /* held by every public entry point; the static helpers below assume it */

static inline size_t chunk_size(const chunk *c)
{
    return c->head & ~15UL;
}
static inline chunk *chunk_after(chunk *c)
{
    return (chunk *)((char *)c + chunk_size(c));
}
static inline chunk *chunk_before(chunk *c)
{
    return (chunk *)((char *)c - c->prev_size);
}
static inline void *chunk_user(chunk *c)
{
    return (char *)c + HEADER;
}
static inline chunk *user_chunk(void *p)
{
    return (chunk *)((char *)p - HEADER);
}

/* A chunk's user area runs to the end of the *next* chunk's prev_size field,
 * which is why a request needs only 8 bytes of overhead. */
static size_t request_to_size(size_t request)
{
    size_t size = (request + 8 + 15) & ~15UL;
    return size < MIN_CHUNK ? MIN_CHUNK : size;
}

static int bin_of(size_t size)
{
    if (size < SMALL_LIMIT) {
        return (int)(size >> 4);
    }
    int index = 64 + (63 - __builtin_clzl(size)) - 10;
    return index < BIN_COUNT ? index : BIN_COUNT - 1;
}

static void init(void)
{
    for (int i = 0; i < BIN_COUNT; i++) {
        bins[i].next = bins[i].prev = &bins[i];
    }
    ready = 1;
}

static void bin_insert(chunk *c)
{
    int index = bin_of(chunk_size(c));
    chunk *head = &bins[index];
    c->next = head->next;
    c->prev = head;
    head->next->prev = c;
    head->next = c;
    bin_map[index >> 6] |= 1UL << (index & 63);
}

static void bin_remove(chunk *c)
{
    c->prev->next = c->next;
    c->next->prev = c->prev;
    int index = bin_of(chunk_size(c));
    if (bins[index].next == &bins[index]) {
        bin_map[index >> 6] &= ~(1UL << (index & 63));
    }
}

/* Records `c` (whose head already holds its size) as free and links it. */
static void make_free(chunk *c)
{
    size_t size = chunk_size(c);
    chunk *after = (chunk *)((char *)c + size);
    after->prev_size = size;
    after->head &= ~PREV_INUSE;
    bin_insert(c);
}

static chunk *find_fit(size_t need)
{
    for (int index = bin_of(need); index < BIN_COUNT; index++) {
        if (!(bin_map[index >> 6] & (1UL << (index & 63)))) {
            continue;
        }
        for (chunk *c = bins[index].next; c != &bins[index]; c = c->next) {
            if (chunk_size(c) >= need) {
                return c;
            }
        }
    }
    return NULL;
}

/* Takes `need` bytes from the front of the unlinked free chunk `c`. */
static void *carve(chunk *c, size_t need)
{
    size_t size = chunk_size(c);
    if (size - need >= MIN_CHUNK) {
        c->head = need | (c->head & PREV_INUSE);
        chunk *rest = (chunk *)((char *)c + need);
        rest->head = (size - need) | PREV_INUSE;
        make_free(rest);
    } else {
        chunk_after(c)->head |= PREV_INUSE;
    }
    live_bytes += chunk_size(c);
    return chunk_user(c);
}

static int grow(size_t need)
{
    size_t bytes = next_arena;
    size_t wanted = (need + 2 * HEADER + PAGE - 1) & ~(PAGE - 1);
    if (bytes < wanted) {
        bytes = wanted;
    }
    if (bytes / PAGE > MAX_PAGES_PER_CALL || arena_count == MAX_ARENAS) {
        return 0;
    }
    long base = stoat_syscall(STOAT_SYS_ALLOC_10, (long)(bytes / PAGE), 0, 0, 0);
    if (base < 0 && bytes > wanted) {
        bytes = wanted; /* the larger step was refused; try just enough */
        base = stoat_syscall(STOAT_SYS_ALLOC_10, (long)(bytes / PAGE), 0, 0, 0);
    }
    if (base < 0) {
        return 0;
    }
    arenas[arena_count].base = (char *)base;
    arenas[arena_count].bytes = bytes;
    arena_count++;
    arena_total += bytes;
    if (next_arena < ARENA_STEP_MAX) {
        next_arena *= 2;
    }
    chunk *first = (chunk *)base;
    first->head = (bytes - HEADER) | PREV_INUSE;
    chunk *fence = (chunk *)((char *)base + bytes - HEADER);
    fence->head = 0; /* size zero marks the end; "previous in use" is set by make_free */
    make_free(first);
    return 1;
}

static void *map_alloc(size_t need)
{
    size_t total = (need + PAGE - 1) & ~(PAGE - 1);
    if (total / PAGE > MAX_PAGES_PER_CALL) {
        errno = ENOMEM;
        return NULL;
    }
    long base = stoat_syscall(STOAT_SYS_ALLOC_10, (long)(total / PAGE), 0, 0, 0);
    if (base < 0) {
        errno = ENOMEM;
        return NULL;
    }
    chunk *c = (chunk *)base;
    c->prev_size = total / PAGE;
    c->head = total | IS_MAPPED | PREV_INUSE;
    live_bytes += total;
    return chunk_user(c);
}

static void *do_malloc(size_t request)
{
    if (!ready) {
        init();
    }
    if (request > (SIZE_MAX >> 2)) {
        errno = ENOMEM;
        return NULL;
    }
    size_t need = request_to_size(request);
    if (need >= MAP_THRESHOLD) {
        return map_alloc(need);
    }
    chunk *c = find_fit(need);
    if (!c) {
        if (!grow(need)) {
            errno = ENOMEM;
            return NULL;
        }
        c = find_fit(need);
        if (!c) {
            errno = ENOMEM;
            return NULL;
        }
    }
    bin_remove(c);
    return carve(c, need);
}

static int is_free_neighbour(chunk *c)
{
    return chunk_size(c) != 0 && !(chunk_after(c)->head & PREV_INUSE);
}

/* Returns a completely free arena to the kernel, unless it is the only one. */
static void release_arena(chunk *c)
{
    if (arena_count < 2) {
        return;
    }
    for (size_t i = 0; i < arena_count; i++) {
        if ((char *)c == arenas[i].base && chunk_size(c) == arenas[i].bytes - HEADER) {
            bin_remove(c);
            stoat_syscall(STOAT_SYS_FREE_15, (long)arenas[i].base, (long)(arenas[i].bytes / PAGE), 0, 0);
            arena_total -= arenas[i].bytes;
            arenas[i] = arenas[--arena_count];
            return;
        }
    }
}

static void do_free(void *p)
{
    if (!p) {
        return;
    }
    chunk *c = user_chunk(p);
    live_bytes -= chunk_size(c);
    if (c->head & IS_MAPPED) {
        char *base = (char *)c - ((c->head & IS_OFFSET) ? PAGE - HEADER : 0);
        stoat_syscall(STOAT_SYS_FREE_15, (long)base, (long)c->prev_size, 0, 0);
        return;
    }
    size_t size = chunk_size(c);
    if (!(c->head & PREV_INUSE)) {
        chunk *before = chunk_before(c);
        bin_remove(before);
        size += chunk_size(before);
        c = before;
    }
    chunk *after = (chunk *)((char *)c + size);
    if (is_free_neighbour(after)) {
        bin_remove(after);
        size += chunk_size(after);
    }
    c->head = size | (c->head & PREV_INUSE);
    make_free(c);
    release_arena(c);
}

static size_t usable(chunk *c)
{
    return (c->head & IS_MAPPED) ? chunk_size(c) - HEADER : chunk_size(c) - 8;
}

size_t malloc_usable_size(void *p)
{
    return p ? usable(user_chunk(p)) : 0;
}

void *calloc(size_t count, size_t size)
{
    size_t total;
    if (__builtin_mul_overflow(count, size, &total)) {
        errno = ENOMEM;
        return NULL;
    }
    __lock(&heap_lock);
    void *p = do_malloc(total);
    int mapped = p && (user_chunk(p)->head & IS_MAPPED);
    __unlock(&heap_lock);
    if (p && !mapped) {
        memset(p, 0, total); /* a fresh mapped range is already zero; the block is ours, so no lock is needed */
    }
    return p;
}

static void *do_realloc(void *p, size_t request)
{
    if (!p) {
        return do_malloc(request);
    }
    if (request == 0) {
        do_free(p);
        return NULL;
    }
    chunk *c = user_chunk(p);
    size_t need = request_to_size(request);
    size_t old_usable = usable(c);
    if (!(c->head & IS_MAPPED) && need < MAP_THRESHOLD) {
        size_t size = chunk_size(c);
        chunk *after = chunk_after(c);
        /* Merge the free chunk that follows when that is what makes it fit. */
        if (need > size && is_free_neighbour(after) && size + chunk_size(after) >= need) {
            bin_remove(after);
            live_bytes += chunk_size(after);
            size += chunk_size(after);
            c->head = size | (c->head & PREV_INUSE);
            chunk_after(c)->head |= PREV_INUSE;
        }
        if (need <= size) {
            if (size - need >= MIN_CHUNK) {
                /* Give the unneeded tail back as a free chunk. */
                size_t rest_size = size - need;
                live_bytes -= rest_size;
                c->head = need | (c->head & PREV_INUSE);
                chunk *rest = (chunk *)((char *)c + need);
                chunk *beyond = (chunk *)((char *)rest + rest_size);
                if (is_free_neighbour(beyond)) {
                    bin_remove(beyond);
                    rest_size += chunk_size(beyond);
                }
                rest->head = rest_size | PREV_INUSE;
                make_free(rest);
            }
            return p;
        }
    }
    void *moved = do_malloc(request);
    if (!moved) {
        return NULL;
    }
    memcpy(moved, p, old_usable < request ? old_usable : request);
    do_free(p);
    return moved;
}

/* A mapped range whose user pointer is page aligned: the header sits at the
 * end of the first page, and IS_OFFSET tells free() where the mapping begins. */
static void *map_alloc_aligned(size_t size)
{
    size_t total = (size + HEADER + PAGE + PAGE - 1) & ~(PAGE - 1);
    if (total / PAGE > MAX_PAGES_PER_CALL) {
        errno = ENOMEM;
        return NULL;
    }
    long base = stoat_syscall(STOAT_SYS_ALLOC_10, (long)(total / PAGE), 0, 0, 0);
    if (base < 0) {
        errno = ENOMEM;
        return NULL;
    }
    chunk *c = (chunk *)(base + (long)PAGE - (long)HEADER);
    c->prev_size = total / PAGE;
    c->head = (total - PAGE + HEADER) | IS_MAPPED | IS_OFFSET | PREV_INUSE;
    live_bytes += chunk_size(c); /* free() subtracts the chunk size, not the mapping size */
    return chunk_user(c);
}

static void *aligned(size_t alignment, size_t size)
{
    if (alignment <= 16) {
        return do_malloc(size);
    }
    if ((alignment & (alignment - 1)) || alignment > PAGE || size > (SIZE_MAX >> 2)) {
        errno = EINVAL;
        return NULL;
    }
    if (request_to_size(size) + 2 * alignment >= MAP_THRESHOLD) {
        return map_alloc_aligned(size);
    }
    /* Over-allocate, then give the unused front back as a free chunk. The front
     * must itself be a valid chunk, hence at least MIN_CHUNK bytes. */
    char *raw = do_malloc(size + 2 * alignment);
    if (!raw) {
        return NULL;
    }
    uintptr_t address = ((uintptr_t)raw + MIN_CHUNK + alignment - 1) & ~(alignment - 1);
    chunk *whole = user_chunk(raw);
    size_t front = address - (uintptr_t)raw;
    size_t total = chunk_size(whole);
    chunk *aligned_chunk = (chunk *)((char *)whole + front);
    aligned_chunk->head = (total - front) | PREV_INUSE;
    whole->head = front | (whole->head & PREV_INUSE);
    do_free(chunk_user(whole)); /* subtracts `front` from the live count */
    return chunk_user(aligned_chunk);
}

void *malloc(size_t request)
{
    __lock(&heap_lock);
    void *p = do_malloc(request);
    __unlock(&heap_lock);
    return p;
}

void free(void *p)
{
    __lock(&heap_lock);
    do_free(p);
    __unlock(&heap_lock);
}

void *realloc(void *p, size_t request)
{
    __lock(&heap_lock);
    void *result = do_realloc(p, request);
    __unlock(&heap_lock);
    return result;
}

void *aligned_alloc(size_t alignment, size_t size)
{
    __lock(&heap_lock);
    void *p = aligned(alignment, size);
    __unlock(&heap_lock);
    return p;
}

int posix_memalign(void **result, size_t alignment, size_t size)
{
    if (alignment < sizeof(void *) || (alignment & (alignment - 1))) {
        return EINVAL;
    }
    int saved = errno;
    errno = 0;
    void *p = aligned_alloc(alignment, size);
    if (!p) {
        int failure = errno ? errno : ENOMEM;
        errno = saved; /* posix_memalign reports through its return value only */
        return failure;
    }
    errno = saved;
    *result = p;
    return 0;
}

/* Obsolete but widely used by portable allocators (Mozilla's mozalloc calls
 * it). Unlike C11 aligned_alloc, the size does not have to be a multiple of
 * the alignment, so this goes through posix_memalign.
 *
 * Weak: a static runtime may carry its own strong memalign when its feature
 * probe did not see this symbol (Mozilla's memory/build/Fallback.cpp does when
 * HAVE_MEMALIGN is absent). Both implementations call posix_memalign, so
 * letting the strong definition win cannot change behaviour, and it avoids a
 * duplicate-symbol link failure. */
__attribute__((weak)) void *memalign(size_t alignment, size_t size)
{
    void *p = NULL;
    int error = posix_memalign(&p, alignment, size);
    if (error != 0) {
        errno = error;
        return NULL;
    }
    return p;
}

void stoat_heap_stats(struct stoat_heap_stats *result)
{
    __lock(&heap_lock);
    result->arena_bytes = arena_total;
    result->live_bytes = live_bytes;
    result->arenas = arena_count;
    __unlock(&heap_lock);
}
