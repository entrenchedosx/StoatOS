/* Separately compiled C functions the Rust std test calls through FFI. */
#include <dirent.h>
#include <netinet/in.h>
#include <pthread.h>
#include <signal.h>
#include <stddef.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/uio.h>
#include <time.h>

int stoat_c_add(int a, int b)
{
    return a + b;
}

/* ABI values are produced by the same C compiler and headers that build the
 * StoatOS libc. Rust compares these with size_of/offset_of! at runtime, so a
 * Rust struct that silently copies a Linux layout fails the guest test. */
size_t stoat_abi_value(int which)
{
    switch (which) {
    case 1:
        return sizeof(struct stat);
    case 2:
        return offsetof(struct stat, st_size);
    case 3:
        return offsetof(struct stat, st_atim);
    case 4:
        return sizeof(struct dirent);
    case 5:
        return offsetof(struct dirent, d_name);
    case 6:
        return sizeof(pthread_mutex_t);
    case 7:
        return sizeof(pthread_cond_t);
    case 8:
        return sizeof(struct sigaction);
    case 9:
        return sizeof(struct msghdr);
    case 10:
        return sizeof(struct sockaddr_in);
    case 11:
        return sizeof(struct timespec);
    case 12:
        return sizeof(struct iovec);
    case 13:
        return sizeof(pthread_t);
    case 14:
        return sizeof(sigset_t);
    case 15:
        return sizeof(struct sockaddr);
    default:
        return 0;
    }
}
