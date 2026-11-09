/* mmap, munmap and mprotect over the kernel's page allocator (see sys/mman.h for the
 * exact, limited semantics). */
#include "internal.h"
#include <sys/mman.h>

#define PAGE 4096UL

void *mmap(void *address, size_t length, int protection, int flags, int fd, off_t offset)
{
    (void)address; /* hint only; the kernel chooses */
    if (length == 0 || (protection & ~(PROT_READ | PROT_WRITE | PROT_EXEC)) != 0) {
        errno = EINVAL;
        return MAP_FAILED;
    }
    if ((flags & MAP_FIXED) != 0 || (flags & MAP_ANONYMOUS) == 0 || (flags & MAP_PRIVATE) == 0 || (flags & MAP_SHARED) != 0 || fd != -1 ||
        offset != 0) {
        errno = ENOSYS; /* file-backed, shared and fixed-address mappings do not exist */
        return MAP_FAILED;
    }
    if ((protection & PROT_WRITE) != 0 && (protection & PROT_EXEC) != 0) {
        errno = EACCES; /* W^X */
        return MAP_FAILED;
    }
    size_t pages = (length + PAGE - 1) / PAGE;
    if (pages == 0 || pages > 4096) {
        errno = ENOMEM;
        return MAP_FAILED;
    }
    long base = tiger_syscall(TIGER_SYS_ALLOC_10, (long)pages, 0, 0, 0);
    if (base < 0) {
        errno = ENOMEM;
        return MAP_FAILED;
    }
    if (protection != (PROT_READ | PROT_WRITE)) {
        long result = tiger_syscall(TIGER_SYS_MPROTECT, base, (long)(pages * PAGE), protection, 0);
        if (result < 0) {
            tiger_syscall(TIGER_SYS_MUNMAP, base, (long)(pages * PAGE), 0, 0);
            errno = (int)-result;
            return MAP_FAILED;
        }
    }
    return (void *)base;
}

int munmap(void *address, size_t length)
{
    size_t rounded = (length + PAGE - 1) / PAGE * PAGE;
    return (int)__tiger_result(tiger_syscall(TIGER_SYS_MUNMAP, (long)address, (long)rounded, 0, 0));
}

int mprotect(void *address, size_t length, int protection)
{
    size_t rounded = (length + PAGE - 1) / PAGE * PAGE;
    return (int)__tiger_result(tiger_syscall(TIGER_SYS_MPROTECT, (long)address, (long)rounded, protection, 0));
}
