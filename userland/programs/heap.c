/* The allocator: contents, coalescing, growth, mapped blocks, alignment,
 * reallocation, limits and accounting. Every block carries its own pattern, so
 * overlapping or corrupted blocks are detected. */
#include "check.h"
#include <stdint.h>
#include <stoat/stoat.h>

#define BLOCKS 600

static unsigned char pattern_byte(size_t id, size_t i)
{
    return (unsigned char)(id * 131 + i * 7 + 1);
}

static void fill_block(void *p, size_t id, size_t length)
{
    unsigned char *bytes = p;
    for (size_t i = 0; i < length; i++) {
        bytes[i] = pattern_byte(id, i);
    }
}

static int block_ok(const void *p, size_t id, size_t length)
{
    const unsigned char *bytes = p;
    for (size_t i = 0; i < length; i++) {
        if (bytes[i] != pattern_byte(id, i)) {
            return 0;
        }
    }
    return 1;
}

static void many_sizes(void)
{
    static void *blocks[BLOCKS];
    static size_t sizes[BLOCKS];
    for (size_t i = 0; i < BLOCKS; i++) {
        sizes[i] = 1 + (i * 37) % 3000;
        blocks[i] = malloc(sizes[i]);
        CHECK(blocks[i] != NULL);
        CHECK(((uintptr_t)blocks[i] & 15) == 0);
        fill_block(blocks[i], i, sizes[i]);
    }
    for (size_t i = 0; i < BLOCKS; i++) {
        CHECK(block_ok(blocks[i], i, sizes[i]));
    }
    /* Free every other block, then allocate into the holes. */
    for (size_t i = 0; i < BLOCKS; i += 2) {
        free(blocks[i]);
        blocks[i] = NULL;
    }
    for (size_t i = 0; i < BLOCKS; i += 2) {
        sizes[i] = 16 + (i * 53) % 900;
        blocks[i] = malloc(sizes[i]);
        CHECK(blocks[i] != NULL);
        fill_block(blocks[i], i + 1000, sizes[i]);
    }
    for (size_t i = 0; i < BLOCKS; i++) {
        CHECK(block_ok(blocks[i], i % 2 ? i : i + 1000, sizes[i]));
    }
    for (size_t i = 0; i < BLOCKS; i++) {
        free(blocks[(i * 7) % BLOCKS]); /* a different order from the allocation */
        blocks[(i * 7) % BLOCKS] = NULL;
    }
}

static void coalescing(void)
{
    struct stoat_heap_stats before, after;
    stoat_heap_stats(&before);
    /* A thousand small blocks, freed, must merge back into room for one large one. */
    static void *small[1000];
    for (int i = 0; i < 1000; i++) {
        small[i] = malloc(48);
        CHECK(small[i] != NULL);
    }
    for (int i = 0; i < 1000; i++) {
        free(small[i]);
    }
    void *large = malloc(40000);
    CHECK(large != NULL);
    memset(large, 0xAB, 40000);
    free(large);
    stoat_heap_stats(&after);
    CHECK(after.live_bytes == before.live_bytes);
    CHECK(after.arena_bytes <= before.arena_bytes + 128 * 1024);
}

static void calloc_and_realloc(void)
{
    unsigned char *z = calloc(1000, 7);
    CHECK(z != NULL);
    for (int i = 0; i < 7000; i++) {
        CHECK(z[i] == 0);
    }
    memset(z, 0xFF, 7000);
    free(z);
    z = calloc(1000, 7); /* reused memory must be cleared again */
    CHECK(z != NULL);
    for (int i = 0; i < 7000; i++) {
        CHECK(z[i] == 0);
    }
    free(z);

    CHECK_NULL(calloc(SIZE_MAX / 2, 3), ENOMEM);
    CHECK_NULL(malloc((size_t)1 << 40), ENOMEM);
    CHECK_NULL(malloc(SIZE_MAX), ENOMEM);
    void *zero = malloc(0);
    CHECK(zero != NULL);
    free(zero);
    free(NULL);

    /* Growth keeps the old contents, whether in place or moved. */
    size_t length = 8;
    unsigned char *p = malloc(length);
    CHECK(p != NULL);
    fill_block(p, 5, length);
    for (int step = 0; step < 14; step++) {
        size_t next = length * 2 + 3;
        unsigned char *q = realloc(p, next);
        CHECK(q != NULL);
        CHECK(block_ok(q, 5, length));
        fill_block(q, 5, next);
        p = q;
        length = next;
    }
    CHECK(length > 100000); /* crossed the threshold for a private mapping */
    while (length > 20) {   /* and shrinking keeps the prefix */
        size_t next = length / 3;
        unsigned char *q = realloc(p, next);
        CHECK(q != NULL && block_ok(q, 5, next));
        p = q;
        length = next;
    }
    CHECK(realloc(p, 0) == NULL);
    unsigned char *fresh = realloc(NULL, 100);
    CHECK(fresh != NULL);
    free(fresh);
}

static void mapped_blocks(void)
{
    struct stoat_memory_info before, during, after;
    CHECK(stoat_memory_info(&before) == 0);
    size_t big = 3 * 1024 * 1024 + 123;
    unsigned char *p = malloc(big);
    CHECK(p != NULL);
    fill_block(p, 77, big);
    CHECK(stoat_memory_info(&during) == 0);
    CHECK(during.heap_bytes >= before.heap_bytes + big);
    CHECK(during.private_frames >= before.private_frames + big / 4096);
    CHECK(block_ok(p, 77, big));
    free(p); /* a private mapping goes straight back to the kernel */
    CHECK(stoat_memory_info(&after) == 0);
    CHECK(after.heap_bytes == before.heap_bytes);
    CHECK(after.private_frames <= before.private_frames + 2); /* page tables stay */
    CHECK(malloc(20 * 1024 * 1024) == NULL && errno == ENOMEM); /* above one kernel call */
}

static void alignment(void)
{
    for (size_t alignment = 32; alignment <= 4096; alignment *= 2) {
        for (size_t size = 1; size < 400000; size = size * 5 + 3) {
            unsigned char *p = aligned_alloc(alignment, size);
            CHECK(p != NULL);
            CHECK(((uintptr_t)p & (alignment - 1)) == 0);
            fill_block(p, alignment + size, size);
            CHECK(block_ok(p, alignment + size, size));
            free(p);
        }
    }
    void *p = NULL;
    CHECK(posix_memalign(&p, 256, 1000) == 0 && ((uintptr_t)p & 255) == 0);
    free(p);
    CHECK(posix_memalign(&p, 3, 8) == EINVAL);
    CHECK_NULL(aligned_alloc(8192, 64), EINVAL);
}

static void strings(void)
{
    char *copy = strdup("duplicated string");
    CHECK(copy && strcmp(copy, "duplicated string") == 0);
    char *part = strndup("truncated here", 9);
    CHECK(part && strcmp(part, "truncated") == 0);
    CHECK(malloc_usable_size(copy) >= 18);
    free(copy);
    free(part);
}

static void arena_release(void)
{
    struct stoat_heap_stats start, peak, end;
    stoat_heap_stats(&start);
    /* Several arenas' worth of blocks of a mid size (below the mapping threshold). */
    enum { N = 60 };
    static void *held[N];
    for (int i = 0; i < N; i++) {
        held[i] = malloc(100000);
        CHECK(held[i] != NULL);
        fill_block(held[i], (size_t)i, 100000);
    }
    stoat_heap_stats(&peak);
    CHECK(peak.arena_bytes > start.arena_bytes + 3 * 1024 * 1024);
    for (int i = 0; i < N; i++) {
        CHECK(block_ok(held[i], (size_t)i, 100000));
        free(held[i]);
    }
    stoat_heap_stats(&end);
    CHECK(end.live_bytes == start.live_bytes);
    CHECK(end.arena_bytes < peak.arena_bytes); /* empty arenas were returned to the kernel */
}

int main(void)
{
    many_sizes();
    coalescing();
    calloc_and_realloc();
    mapped_blocks();
    alignment();
    strings();
    arena_release();
    struct stoat_heap_stats stats;
    stoat_heap_stats(&stats);
    CHECK(stats.live_bytes == 0);
    PASS("heap");
}
