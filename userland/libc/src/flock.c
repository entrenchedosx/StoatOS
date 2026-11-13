/* Advisory locks over the kernel's FILE_LOCK call (ABI 1.14): fcntl record
 * locks (F_GETLK, F_SETLK, F_SETLKW) and flock(). The kernel never blocks; the
 * blocking forms retry here with a short sleep, which costs latency but never
 * holds a lock for a dead owner (the kernel discards those). */
#include "internal.h"
#include <fcntl.h>
#include <sys/file.h>
#include <time.h>
#include <unistd.h>

struct tiger_file_lock {
    int32_t type;
    int32_t kind;
    int64_t start;
    int64_t len;
    int64_t pid;
    int64_t reserved;
};

enum { KIND_RECORD = 0, KIND_FLOCK = 1, CMD_SET = 0, CMD_GET = 1 };

static void pause_for_retry(unsigned attempt)
{
    struct timespec delay = {.tv_sec = 0, .tv_nsec = (attempt < 8 ? 2 : 10) * 1000 * 1000};
    nanosleep(&delay, NULL);
}

int __record_lock(int fd, int command, struct flock *lock)
{
    if (!lock || (lock->l_type != F_RDLCK && lock->l_type != F_WRLCK && lock->l_type != F_UNLCK)) {
        errno = EINVAL;
        return -1;
    }
    long long start = lock->l_start;
    if (lock->l_whence == SEEK_CUR) {
        off_t here = lseek(fd, 0, SEEK_CUR);
        if (here < 0) {
            return -1;
        }
        start += here;
    } else if (lock->l_whence == SEEK_END) {
        off_t size = lseek(fd, 0, SEEK_END);
        if (size < 0) {
            return -1;
        }
        start += size;
    } else if (lock->l_whence != SEEK_SET) {
        errno = EINVAL;
        return -1;
    }
    long long length = lock->l_len;
    if (length < 0) { /* a negative length locks the bytes before `start` */
        start += length;
        length = -length;
    }
    if (start < 0) {
        errno = EINVAL;
        return -1;
    }
    struct tiger_file_lock request = {.type = lock->l_type, .kind = KIND_RECORD, .start = start, .len = length};
    for (unsigned attempt = 0;; attempt++) {
        long result = tiger_syscall(TIGER_SYS_FILE_LOCK, fd, command == F_GETLK ? CMD_GET : CMD_SET, (long)&request, 0);
        if (result == -EAGAIN && command == F_SETLKW) {
            pause_for_retry(attempt);
            continue;
        }
        if (result < 0) {
            errno = (int)-result;
            return -1;
        }
        break;
    }
    if (command == F_GETLK) {
        lock->l_type = (short)request.type;
        if (request.type != F_UNLCK) {
            lock->l_whence = SEEK_SET;
            lock->l_start = (off_t)request.start;
            lock->l_len = (off_t)request.len;
            lock->l_pid = (pid_t)request.pid;
        }
    }
    return 0;
}

int flock(int fd, int operation)
{
    int type;
    switch (operation & ~LOCK_NB) {
    case LOCK_SH: type = F_RDLCK; break;
    case LOCK_EX: type = F_WRLCK; break;
    case LOCK_UN: type = F_UNLCK; break;
    default:
        errno = EINVAL;
        return -1;
    }
    struct tiger_file_lock request = {.type = type, .kind = KIND_FLOCK};
    for (unsigned attempt = 0;; attempt++) {
        long result = tiger_syscall(TIGER_SYS_FILE_LOCK, fd, CMD_SET, (long)&request, 0);
        if (result == -EAGAIN && !(operation & LOCK_NB)) {
            pause_for_retry(attempt);
            continue;
        }
        if (result < 0) {
            errno = (int)-result;
            return -1;
        }
        return 0;
    }
}
