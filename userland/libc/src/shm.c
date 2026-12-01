/* POSIX shared memory: names create kernel objects, ftruncate sets the size,
 * and mmap(MAP_SHARED) maps the object's physical pages into any process that
 * opens the same name. A descriptor may be closed after mapping; the object
 * lives until its last mapping and descriptor are gone. */
#include "internal.h"
#include <fcntl.h>
#include <string.h>
#include <sys/mman.h>
#include <unistd.h>

int shm_open(const char *name, int flags, mode_t mode)
{
    (void)mode;
    if (!name) {
        errno = EINVAL;
        return -1;
    }
    size_t length = strlen(name);
    /* The object starts at size zero; ftruncate() gives it its size, which is
     * the portable POSIX sequence. */
    long result = stoat_syscall(STOAT_SYS_SHM_OPEN, (long)name, (long)length, flags, 0);
    return (int)__stoat_result(result);
}

int shm_unlink(const char *name)
{
    if (!name) {
        errno = EINVAL;
        return -1;
    }
    return (int)__stoat_result(stoat_syscall(STOAT_SYS_SHM_UNLINK, (long)name, (long)strlen(name), 0, 0));
}

int ftruncate(int fd, off_t length)
{
    if (length < 0) {
        errno = EINVAL;
        return -1;
    }
    return (int)__stoat_result(stoat_syscall(STOAT_SYS_SHM_TRUNCATE, fd, (long)length, 0, 0));
}
