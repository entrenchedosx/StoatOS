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
#define MAP_FAILED ((void *)-1)

#define MS_ASYNC 1
#define MS_INVALIDATE 2
#define MS_SYNC 4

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
void *mmap(void *address, size_t length, int protection, int flags, int fd, off_t offset);
int munmap(void *address, size_t length);
int mprotect(void *address, size_t length, int protection);
int msync(void *address, size_t length, int flags);

/* POSIX shared memory. Names are up to 63 characters plus a leading '/'.
 * shm_open(O_CREAT) creates an empty object; ftruncate() sets its size. The
 * object lives until shm_unlink() and the last descriptor and mapping are
 * gone. */
int shm_open(const char *name, int flags, mode_t mode);
int shm_unlink(const char *name);

__END_DECLS

#endif
