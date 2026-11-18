/* mmap, munmap and mprotect over the kernel's VMA address space (see
 * sys/mman.h for the exact semantics). */
#include "internal.h"
#include <stdarg.h>
#include <stdint.h>
#include <sys/mman.h>

#define PAGE 4096UL

void *mmap(void *address, size_t length, int protection, int flags, int fd, off_t offset)
{
    if (length == 0 || (protection & ~(PROT_READ | PROT_WRITE | PROT_EXEC)) != 0) {
        errno = EINVAL;
        return MAP_FAILED;
    }
    if ((protection & PROT_WRITE) != 0 && (protection & PROT_EXEC) != 0) {
        errno = EACCES; /* W^X */
        return MAP_FAILED;
    }
    int access = flags & (MAP_SHARED | MAP_PRIVATE);
    if (access != MAP_SHARED && access != MAP_PRIVATE) {
        errno = EINVAL;
        return MAP_FAILED;
    }
    if ((flags & MAP_FIXED) != 0 && ((uintptr_t)address == 0 || ((uintptr_t)address & (PAGE - 1)) != 0)) {
        errno = EINVAL;
        return MAP_FAILED;
    }
    if ((flags & MAP_ANONYMOUS) != 0) {
        if (fd != -1 || offset != 0) {
            errno = EINVAL;
            return MAP_FAILED;
        }
    } else if (fd < 0 || (offset & (off_t)(PAGE - 1)) != 0) {
        errno = EINVAL;
        return MAP_FAILED;
    }
    long result = tiger_syscall6(TIGER_SYS_MMAP, (long)address, (long)length, protection, flags, fd, (long)offset);
    if (result < 0) {
        errno = (int)-result;
        return MAP_FAILED;
    }
    return (void *)result;
}

/* mremap keeps the pages and only changes where they are mapped; a move needs
 * MREMAP_MAYMOVE, and MREMAP_FIXED takes the required address as a fifth
 * argument. A fixed destination must be free: the kernel refuses to unmap
 * memory that was not part of the request. */
void *mremap(void *old_address, size_t old_size, size_t new_size, int flags, ...)
{
    uintptr_t new_address = 0;
    if ((flags & MREMAP_FIXED) != 0) {
        va_list arguments;
        va_start(arguments, flags);
        new_address = va_arg(arguments, uintptr_t);
        va_end(arguments);
    }
    long result = tiger_syscall6(TIGER_SYS_MREMAP, (long)old_address, (long)old_size, (long)new_size, flags, (long)new_address, 0);
    if (result < 0) {
        errno = (int)-result;
        return MAP_FAILED;
    }
    return (void *)result;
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

int msync(void *address, size_t length, int flags)
{
    size_t rounded = (length + PAGE - 1) / PAGE * PAGE;
    return (int)__tiger_result(tiger_syscall(TIGER_SYS_MSYNC, (long)address, (long)rounded, flags, 0));
}

int madvise(void *address, size_t length, int advice)
{
    size_t rounded = (length + PAGE - 1) / PAGE * PAGE;
    return (int)__tiger_result(tiger_syscall(TIGER_SYS_MADVISE, (long)address, (long)rounded, advice, 0));
}
