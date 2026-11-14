#ifndef _FCNTL_H
#define _FCNTL_H

#include <tiger/cdefs.h>
__BEGIN_DECLS

#include <sys/types.h>

/* The Linux x86-64 values, which the kernel uses unchanged. */
#define O_RDONLY 0
#define O_WRONLY 1
#define O_RDWR 2
#define O_ACCMODE 3
#define O_CREAT 0100
#define O_EXCL 0200
#define O_TRUNC 01000
#define O_APPEND 02000
#define O_NONBLOCK 04000
#define O_DIRECTORY 0200000
#define O_CLOEXEC 02000000
/* Synchronous writes are not a kernel feature: open() refuses O_SYNC with
 * EOPNOTSUPP rather than accepting a flag that would not flush anything. */
#define O_SYNC 04010000
#define O_FSYNC O_SYNC
#define O_DSYNC 010000
#define O_LARGEFILE 0

/* Directory-relative operations. TigerOS resolves only AT_FDCWD; a real
 * directory descriptor is refused with ENOTSUP rather than mis-resolved. */
#define AT_FDCWD (-100)
#define AT_SYMLINK_NOFOLLOW 0x100
#define AT_REMOVEDIR 0x200

#define F_DUPFD 0
#define F_GETFD 1
#define F_SETFD 2
#define F_GETFL 3
#define F_SETFL 4
#define FD_CLOEXEC 1

/* Advisory record locks (ABI 1.14, FILE_LOCK). Owned by the open file
 * description and the process; released when the description's last descriptor
 * closes or the process ends. F_SETLKW is the non-blocking kernel call retried
 * with a short sleep. l_whence must be SEEK_SET, SEEK_CUR or SEEK_END. */
#define F_RDLCK 0
#define F_WRLCK 1
#define F_UNLCK 2
#define F_SETLK 6
#define F_SETLKW 7
#define F_GETLK 5

struct flock {
    short l_type;
    short l_whence;
    off_t l_start;
    off_t l_len;
    pid_t l_pid;
};

int open(const char *path, int flags, ...);
int open64(const char *path, int flags, ...);
int openat(int dirfd, const char *path, int flags, ...);
int openat64(int dirfd, const char *path, int flags, ...);
int creat(const char *path, mode_t mode);
int fcntl(int fd, int command, ...);


__END_DECLS

#endif
