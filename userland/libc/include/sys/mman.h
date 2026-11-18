#ifndef _SYS_MMAN_H
#define _SYS_MMAN_H

#include <stddef.h>
#include <sys/types.h>
#include <tiger/cdefs.h>

__BEGIN_DECLS

#define PROT_NONE 0
#define PROT_READ 1
#define PROT_WRITE 2
#define PROT_EXEC 4

#define MAP_SHARED 1
#define MAP_PRIVATE 2
#define MAP_FIXED 0x10
#define MAP_ANONYMOUS 0x20
#define MAP_ANON MAP_ANONYMOUS
/* Portable runtime hint; TigerOS treats it as an ordinary anonymous mapping. */
#define MAP_STACK 0x20000
#define MAP_FAILED ((void *)-1)

#define MS_ASYNC 1
#define MS_INVALIDATE 2
#define MS_SYNC 4

#define MADV_NORMAL 0
#define MADV_RANDOM 1
#define MADV_SEQUENTIAL 2
#define MADV_WILLNEED 3
#define MADV_DONTNEED 4
#define MADV_FREE 8

/*
 * Anonymous mappings are lazy: an untouched page costs no physical memory and
 * is committed zero-filled on first access. MAP_PRIVATE|MAP_ANONYMOUS and
 * MAP_SHARED|MAP_ANONYMOUS are supported; a shared anonymous mapping is a real
 * shared object, though without a name only this process can reach it.
 *
 * MAP_FIXED places the mapping exactly at the requested page-aligned address.
 * It never replaces an existing mapping: an overlap fails with ENOMEM, so a
 * stray address cannot destroy the program image.
 *
 * A descriptor-backed private mapping copies the file contents at mapping
 * time, remains valid after close() and never writes back. MAP_SHARED on a
 * regular file maps its kernel page-cache frames: another process mapping the
 * same file sees writes, and read()/write() observe the cached contents.
 * msync(MS_SYNC) writes dirty pages through the filesystem. A shared-memory
 * descriptor from shm_open() maps the object's real physical pages.
 *
 * A page is never writable and executable at once (PROT_WRITE|PROT_EXEC fails
 * with EACCES), so generated code is written through a read/write mapping and
 * made executable with mprotect(PROT_READ|PROT_EXEC).
 */
/* mremap resizes a private mapping. The pages keep their frames: the data and
 * the protection survive a move without a user-space copy. Growing keeps the
 * address when the range above is free; MREMAP_MAYMOVE allows a new address.
 * MREMAP_FIXED requires the address passed as the fifth argument, which must be
 * free. A shared file or shared-memory mapping cannot be resized (EINVAL):
 * another process observes its pages. */
#define MREMAP_MAYMOVE 1
#define MREMAP_FIXED 2
void *mremap(void *old_address, size_t old_size, size_t new_size, int flags, ...);
void *mmap(void *address, size_t length, int protection, int flags, int fd, off_t offset);
void *mmap64(void *address, size_t length, int protection, int flags, int fd, off_t offset);
int munmap(void *address, size_t length);
int mprotect(void *address, size_t length, int protection);
int msync(void *address, size_t length, int flags);
/* MADV_DONTNEED releases the committed pages of a private mapping while keeping
 * the address range reserved; the next access faults in a fresh zeroed page.
 * Shared mappings are refused (their pages belong to another owner), and
 * MADV_FREE's lazy semantics are not implemented (EOPNOTSUPP). The other
 * advices are accepted as hints. */
int madvise(void *address, size_t length, int advice);

/* POSIX shared memory. Names are up to 63 characters plus a leading '/'.
 * shm_open(O_CREAT) creates an empty object; ftruncate() sets its size. The
 * object lives until shm_unlink() and the last descriptor and mapping are
 * gone. */
int shm_open(const char *name, int flags, mode_t mode);
int shm_unlink(const char *name);

__END_DECLS

#endif
