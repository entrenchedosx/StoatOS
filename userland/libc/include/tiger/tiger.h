/*
 * TigerOS-specific services that have no POSIX equivalent.
 */
#ifndef TIGER_TIGER_H
#define TIGER_TIGER_H

#include <tiger/cdefs.h>
__BEGIN_DECLS

#include <stddef.h>
#include <stdint.h>
#include <sys/types.h>
#include <tiger/syscall.h>

/* Spawns `path` with the given NULL-terminated argument and environment
 * vectors. `map` holds `map_count` (child, parent) descriptor pairs; descriptors
 * 0, 1 and 2 that the map does not mention are inherited. `cwd` may be NULL to
 * inherit the working directory. Returns the child's pid, or -1 with errno. */
pid_t tiger_spawnv(const char *path, char *const argv[], char *const envp[], const char *cwd, const struct tiger_fd_map *map,
                   size_t map_count);

/* Starts a child stopped for the calling process (ABI 1.20). The child has
 * executed no instruction; the caller is the only process permitted to inspect
 * it and must use TIGER_SYS_TRACE_* in <tiger/debug.h>. Returns the child's pid,
 * or -1 with errno. There is no attach to an unrelated process. */
pid_t tiger_trace_spawn(const char *path, char *const argv[], char *const envp[], const char *cwd);

/* Spawns `path` as a kernel-restricted content process (ABI 1.13). The child
 * may read and write only inside `root` (an absolute directory below /home or
 * /tmp), may read a small /sys allowlist, holds no launcher capabilities, cannot
 * spawn, exec or signal another process, and has a committed-memory and thread
 * quota. Returns the child's pid, or -1 with errno. */
pid_t tiger_spawn_sandbox(const char *path, char *const argv[], char *const envp[], const char *cwd,
                          const struct tiger_fd_map *map, size_t map_count, const char *root);

/* Committed memory of this process (MEMORY_INFO in docs/ABI.md). */
struct tiger_memory_info {
    uint64_t heap_bytes, private_frames, allocations, heap_limit_bytes;
};
int tiger_memory_info(struct tiger_memory_info *result);

/* The kernel's ABI description (ABI_INFO). */
int tiger_abi_info(struct tiger_abi_info *result);

/* Monotonic microseconds since boot. */
uint64_t tiger_monotonic_us(void);

/* Statistics of this library's allocator. */
struct tiger_heap_stats {
    size_t arena_bytes; /* address space obtained from the kernel */
    size_t live_bytes;  /* bytes handed out and not yet freed */
    size_t arenas;
};
void tiger_heap_stats(struct tiger_heap_stats *result);


__END_DECLS

#endif
