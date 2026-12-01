#ifndef _UNISTD_H
#define _UNISTD_H

#include <stoat/cdefs.h>
__BEGIN_DECLS

#include <stddef.h>
#include <sys/types.h>

#define STDIN_FILENO 0
#define STDOUT_FILENO 1
#define STDERR_FILENO 2
#define SEEK_SET 0
#define SEEK_CUR 1
#define SEEK_END 2
#define F_OK 0
#define X_OK 1
#define W_OK 2
#define R_OK 4
#define _SC_ARG_MAX 0
#define _SC_CLK_TCK 2
#define _SC_OPEN_MAX 4
#define _SC_PAGESIZE 30
#define _SC_PAGE_SIZE _SC_PAGESIZE
#define _SC_NPROCESSORS_CONF 83
#define _SC_NPROCESSORS_ONLN 84

extern char **environ;

ssize_t read(int fd, void *buffer, size_t count);
ssize_t write(int fd, const void *buffer, size_t count);
int close(int fd);
off_t lseek(int fd, off_t offset, int whence);
int dup(int fd);
int dup2(int old_fd, int new_fd);
int pipe(int fds[2]);
int isatty(int fd);
int unlink(const char *path);
int rmdir(const char *path);
int access(const char *path, int mode);
int chdir(const char *path);
char *getcwd(char *buffer, size_t size);
int truncate(const char *path, off_t length);
/* ftruncate() changes the size of a shared-memory descriptor (ABI 1.6);
 * regular-file descriptors report EINVAL rather than pretending. */
int ftruncate(int fd, off_t length);
int ftruncate64(int fd, off_t length);
int fsync(int fd);
/* StoatOS has no symbolic links: readlink reports EINVAL. fchmod/fchown
 * report ENOSYS until the kernel exposes descriptor-based ownership. */
ssize_t readlink(const char *path, char *buffer, size_t size);
int fchmod(int fd, mode_t mode);
int fchown(int fd, uid_t owner, gid_t group);
int chown(const char *path, uid_t owner, gid_t group);
int lchown(const char *path, uid_t owner, gid_t group);
int symlink(const char *target, const char *path);
/* Raw StoatOS syscall, up to six arguments. Returns -1 and sets errno on a
 * negative kernel result, like the conventional Unix entry point. */
long syscall(long number, ...);
ssize_t pread(int fd, void *buffer, size_t count, off_t offset);
ssize_t pread64(int fd, void *buffer, size_t count, off_t offset);
ssize_t pwrite(int fd, const void *buffer, size_t count, off_t offset);
int fdatasync(int fd);
void sync(void);
pid_t getpid(void);
uid_t getuid(void);
uid_t geteuid(void);
gid_t getgid(void);
gid_t getegid(void);
int getpagesize(void);
int gethostname(char *name, size_t size);
unsigned int sleep(unsigned int seconds);
int usleep(useconds_t microseconds);
_Noreturn void _exit(int status);
long sysconf(int name);

/* fork() creates a COW child of a single-threaded process. exec* replaces the
 * calling image in place and does not return on success. The kernel refuses
 * exec for a process with more than one live thread (EAGAIN). */
pid_t fork(void);
int execv(const char *path, char *const argv[]);
int execve(const char *path, char *const argv[], char *const envp[]);
int execvp(const char *file, char *const argv[]);
int execvpe(const char *file, char *const argv[], char *const envp[]);
int execl(const char *path, const char *arg, ...);
int execlp(const char *file, const char *arg, ...);
int execle(const char *path, const char *arg, ...);

int getopt(int argc, char *const argv[], const char *options);
extern char *optarg;
extern int optind, opterr, optopt;


__END_DECLS

#endif
