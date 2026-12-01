/* POSIX-style wrappers over the StoatOS system calls: descriptors, files,
 * directories, working directory, processes. */
#include "internal.h"
#include <dirent.h>
#include <fcntl.h>
#include <sched.h>
#include <spawn.h>
#include <stdio.h>
#include <stdarg.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <sys/wait.h>
#include <stoat/stoat.h>
#include <unistd.h>

#include "lock.h"

#define SYS(n, a, b, c, d) stoat_syscall((n), (long)(a), (long)(b), (long)(c), (long)(d))

/* StoatOS descriptors do not carry an inode. Keep the pathname that opened
 * each descriptor so fstat can use the same stable path identity as stat.
 * This is deliberately bounded to the ABI's descriptor limit and is only a
 * metadata aid; closing the descriptor releases its copy. */
#define TRACKED_FDS 128
static char *fd_paths[TRACKED_FDS];
static __lock_t fd_paths_lock;

static void remember_fd_path(int fd, const char *path)
{
    if (fd < 0 || fd >= TRACKED_FDS || !path) {
        return;
    }
    size_t length = strlen(path) + 1;
    char *copy = malloc(length);
    if (!copy) {
        return;
    }
    memcpy(copy, path, length);
    __lock(&fd_paths_lock);
    char *old = fd_paths[fd];
    fd_paths[fd] = copy;
    __unlock(&fd_paths_lock);
    free(old);
}

static void forget_fd_path(int fd)
{
    if (fd < 0 || fd >= TRACKED_FDS) {
        return;
    }
    __lock(&fd_paths_lock);
    char *old = fd_paths[fd];
    fd_paths[fd] = NULL;
    __unlock(&fd_paths_lock);
    free(old);
}

/* Copies the tracked path without handing the caller a pointer that close()
 * could free concurrently. Returns 1 when a path was copied. */
static int copy_fd_path(int fd, char *buffer, size_t capacity)
{
    if (fd < 0 || fd >= TRACKED_FDS || !buffer || capacity == 0) {
        return 0;
    }
    __lock(&fd_paths_lock);
    const char *path = fd_paths[fd];
    size_t length = path ? strlen(path) + 1 : 0;
    int copied = path && length <= capacity;
    if (copied) {
        memcpy(buffer, path, length);
    }
    __unlock(&fd_paths_lock);
    return copied;
}

static void duplicate_fd_path(int old, int new)
{
    if (old < 0 || old >= TRACKED_FDS || new < 0 || new >= TRACKED_FDS || old == new) {
        return;
    }
    __lock(&fd_paths_lock);
    char *copy = fd_paths[old] ? strdup(fd_paths[old]) : NULL;
    char *old_path = fd_paths[new];
    fd_paths[new] = copy;
    __unlock(&fd_paths_lock);
    free(old_path);
}

ssize_t read(int fd, void *buffer, size_t count)
{
    return __stoat_result(SYS(STOAT_SYS_READ, fd, buffer, count, 0));
}

ssize_t write(int fd, const void *buffer, size_t count)
{
    return __stoat_result(SYS(STOAT_SYS_WRITE, fd, buffer, count, 0));
}

int close(int fd)
{
    int result = (int)__stoat_result(SYS(STOAT_SYS_CLOSE, fd, 0, 0, 0));
    if (result == 0) {
        forget_fd_path(fd);
    }
    return result;
}

off_t lseek(int fd, off_t offset, int whence)
{
    return __stoat_result(SYS(STOAT_SYS_LSEEK, fd, offset, whence, 0));
}

int dup(int fd)
{
    int result = (int)__stoat_result(SYS(STOAT_SYS_DUP, fd, 0, 0, 0));
    if (result >= 0) {
        duplicate_fd_path(fd, result);
    }
    return result;
}

int dup2(int old, int new)
{
    int result = (int)__stoat_result(SYS(STOAT_SYS_DUP2, old, new, 0, 0));
    if (result >= 0) {
        duplicate_fd_path(old, new);
    }
    return result;
}

int pipe(int fds[2])
{
    return (int)__stoat_result(SYS(STOAT_SYS_PIPE, fds, 0, 0, 0));
}

int open(const char *path, int flags, ...)
{
    if (flags & O_SYNC) {
        /* There is no per-descriptor synchronous-write mode. Returning success
         * while not flushing would be a false guarantee. */
        errno = EOPNOTSUPP;
        return -1;
    }
    int result = (int)__stoat_result(SYS(STOAT_SYS_OPEN, path, strlen(path), flags, 0));
    if (result >= 0) {
        remember_fd_path(result, path);
    }
    return result;
}

int creat(const char *path, mode_t mode)
{
    (void)mode;
    return open(path, O_WRONLY | O_CREAT | O_TRUNC);
}

/* F_GETFD/F_SETFD record close-on-exec, but there is no exec for it to act on.
 * F_SETFL changes only O_APPEND and O_NONBLOCK. */
int fcntl(int fd, int command, ...)
{
    if (command == F_GETLK || command == F_SETLK || command == F_SETLKW) {
        va_list arguments;
        va_start(arguments, command);
        struct flock *lock = va_arg(arguments, struct flock *);
        va_end(arguments);
        return __record_lock(fd, command, lock);
    }
    long argument = 0;
    if (command == F_DUPFD || command == F_SETFD || command == F_SETFL) {
        va_list arguments;
        va_start(arguments, command);
        argument = va_arg(arguments, int);
        va_end(arguments);
    }
    int result = (int)__stoat_result(SYS(STOAT_SYS_FCNTL, fd, command, argument, 0));
    if (command == F_DUPFD && result >= 0) {
        duplicate_fd_path(fd, result);
    }
    return result;
}

int isatty(int fd)
{
    struct stoat_file_info info;
    if (__stoat_result(SYS(STOAT_SYS_FSTAT, fd, &info, sizeof info, 0)) < 0) {
        return 0;
    }
    if (info.kind != 2) {
        errno = ENOTTY;
        return 0;
    }
    return 1;
}

/* The StoatOS VFS has no inode numbers. SQLite keys its in-process lock
 * table by (st_dev, st_ino), so leaving both zero makes every database file
 * appear to be the same inode and serializes unrelated databases against each
 * other. A stable hash of the absolute path gives each path a distinct
 * identity for the lifetime of the VFS namespace. */
static ino_t path_inode(const char *path)
{
    unsigned long long hash = 1469598103934665603ULL;
    for (const unsigned char *p = (const unsigned char *)path; *p; p++) {
        hash ^= *p;
        hash *= 1099511628211ULL;
    }
    return (ino_t)(hash ? hash : 1);
}

static void fill_stat(struct stat *result, const struct stoat_file_info *info, const char *path)
{
    memset(result, 0, sizeof *result);
    if (path) {
        result->st_dev = 1;
        result->st_ino = path_inode(path);
    }
    result->st_size = (off_t)info->size;
    result->st_nlink = 1;
    result->st_blksize = 4096;
    result->st_blocks = (blkcnt_t)((info->size + 511) / 512);
    mode_t write_bits = info->read_only ? 0 : 0222;
    switch (info->kind) {
    case 1:
        result->st_mode = S_IFDIR | 0555 | write_bits;
        break;
    case 2:
        result->st_mode = S_IFCHR | 0620;
        break;
    case 3:
        result->st_mode = S_IFIFO | 0600;
        break;
    default:
        result->st_mode = S_IFREG | 0444 | write_bits;
        break;
    }
}

int stat(const char *path, struct stat *result)
{
    struct stoat_file_info info;
    if (__stoat_result(SYS(STOAT_SYS_STAT_25, path, strlen(path), &info, sizeof info)) < 0) {
        return -1;
    }
    fill_stat(result, &info, path);
    return 0;
}

int lstat(const char *path, struct stat *result)
{
    return stat(path, result); /* there are no symbolic links */
}

int fstat(int fd, struct stat *result)
{
    struct stoat_file_info info;
    if (__stoat_result(SYS(STOAT_SYS_FSTAT, fd, &info, sizeof info, 0)) < 0) {
        return -1;
    }
    char path[4096];
    fill_stat(result, &info, copy_fd_path(fd, path, sizeof path) ? path : NULL);
    return 0;
}

int mkdir(const char *path, mode_t mode)
{
    (void)mode;
    return (int)__stoat_result(SYS(STOAT_SYS_MKDIR_26, path, strlen(path), 0, 0));
}

mode_t umask(mode_t mask)
{
    (void)mask;
    return 022;
}

int unlink(const char *path)
{
    struct stat info;
    if (stat(path, &info) == 0 && S_ISDIR(info.st_mode)) {
        errno = EISDIR;
        return -1;
    }
    return (int)__stoat_result(SYS(STOAT_SYS_REMOVE_8, path, strlen(path), 0, 0));
}

int remove(const char *path)
{
    return (int)__stoat_result(SYS(STOAT_SYS_REMOVE_8, path, strlen(path), 0, 0));
}

int rmdir(const char *path)
{
    struct stat info;
    if (stat(path, &info) == 0 && !S_ISDIR(info.st_mode)) {
        errno = ENOTDIR;
        return -1;
    }
    return (int)__stoat_result(SYS(STOAT_SYS_REMOVE_8, path, strlen(path), 0, 0));
}

int rename(const char *old, const char *new)
{
    return (int)__stoat_result(SYS(STOAT_SYS_RENAME_37, old, strlen(old), new, strlen(new)));
}

/* Reports whether the file exists and, for W_OK, whether its file system is
 * writable. The /home and /tmp write policy is enforced by the kernel when
 * the file is opened, not predicted here. */
int access(const char *path, int mode)
{
    struct stat info;
    if (stat(path, &info) < 0) {
        return -1;
    }
    if ((mode & W_OK) && !(info.st_mode & 0222)) {
        errno = EACCES;
        return -1;
    }
    return 0;
}

int chdir(const char *path)
{
    return (int)__stoat_result(SYS(STOAT_SYS_CHDIR, path, strlen(path), 0, 0));
}

char *getcwd(char *buffer, size_t size)
{
    if (!buffer || size == 0) {
        errno = EINVAL;
        return NULL;
    }
    return __stoat_result(SYS(STOAT_SYS_GETCWD, buffer, size, 0, 0)) < 0 ? NULL : buffer;
}

int truncate(const char *path, off_t length)
{
    return (int)__stoat_result(SYS(STOAT_SYS_TRUNCATE_36, path, strlen(path), length, 0));
}

int fsync(int fd)
{
    return (int)__stoat_result(SYS(STOAT_SYS_FSYNC, fd, 0, 0, 0));
}

/* StoatOS has no separate metadata/data durability boundary yet, so fdatasync
 * deliberately uses the same complete page-cache and filesystem flush. */
int fdatasync(int fd)
{
    return fsync(fd);
}

void sync(void)
{
    SYS(STOAT_SYS_SYNC_38, 0, 0, 0, 0);
}

pid_t getpid(void)
{
    return (pid_t)SYS(STOAT_SYS_GETPID_5, 0, 0, 0, 0);
}

unsigned int sleep(unsigned int seconds)
{
    while (seconds > 0) {
        unsigned int step = seconds > 3600 ? 3600 : seconds;
        SYS(STOAT_SYS_SLEEP_3, (long)step * 1000, 0, 0, 0);
        seconds -= step;
    }
    return 0;
}

int usleep(useconds_t microseconds)
{
    long milliseconds = (long)((microseconds + 999) / 1000);
    return (int)__stoat_result(SYS(STOAT_SYS_SLEEP_3, milliseconds, 0, 0, 0));
}

int sched_yield(void)
{
    SYS(STOAT_SYS_YIELD_12, 0, 0, 0, 0);
    return 0;
}

long sysconf(int name)
{
    switch (name) {
    case _SC_NPROCESSORS_CONF:
    case _SC_NPROCESSORS_ONLN:
        return 1; /* the kernel runs on one CPU */
    case _SC_PAGESIZE:
        return 4096;
    case _SC_OPEN_MAX:
        return 128;
    case _SC_ARG_MAX:
        return 32768;
    case _SC_CLK_TCK:
        return 100;
    default:
        errno = EINVAL;
        return -1;
    }
}

pid_t fork(void)
{
    long raw = SYS(STOAT_SYS_FORK, 0, 0, 0, 0);
    if (raw < 0) {
        errno = (int)-raw;
        return -1;
    }
    return (pid_t)raw;
}

/*
 * exec replaces the calling image with `path`, keeping the PID, the open
 * descriptors (except close-on-exec ones), the working directory and the signal
 * mask. The kernel refuses the call for a multi-threaded process (EAGAIN) and
 * for a request that carries a descriptor map (EINVAL). Nothing here returns on
 * success.
 *
 * The vector is bounded here as well as in the kernel: counting all strings
 * before allocating keeps a corrupt or hostile `argv` from turning into a
 * multi-megabyte malloc that can only end in ENOMEM. A null `argv` is the empty
 * vector (POSIX allows an empty argument list; the kernel lays out argc = 0).
 */
#define EXEC_MAX_ARGS 256
#define EXEC_MAX_ENV 128
#define EXEC_MAX_BYTES 32768

static size_t exec_count_strings(char *const vector[], size_t limit, size_t *bytes)
{
    *bytes = 0;
    if (!vector) {
        return 0;
    }
    size_t count = 0;
    for (; vector[count]; count++) {
        if (count >= limit) {
            errno = E2BIG;
            return (size_t)-1;
        }
        size_t length = strlen(vector[count]);
        if (length >= EXEC_MAX_BYTES || *bytes > EXEC_MAX_BYTES - (length + 1)) {
            errno = E2BIG;
            return (size_t)-1;
        }
        *bytes += length + 1;
    }
    return count;
}
static char *pack_strings(char *const vector[], size_t count, char *out);

static int stoat_exec(const char *path, char *const argv[], char *const envp[], const char *cwd)
{
    if (!path || !*path) {
        errno = ENOENT;
        return -1;
    }
    size_t arg_bytes, env_bytes;
    size_t argc = exec_count_strings(argv, EXEC_MAX_ARGS, &arg_bytes);
    if (argc == (size_t)-1) {
        return -1;
    }
    size_t envc = exec_count_strings(envp, EXEC_MAX_ENV, &env_bytes);
    if (envc == (size_t)-1) {
        return -1;
    }
    if (arg_bytes + env_bytes > EXEC_MAX_BYTES) {
        errno = E2BIG;
        return -1;
    }
    char *blocks = malloc(arg_bytes + env_bytes + 1);
    if (!blocks) {
        errno = ENOMEM;
        return -1;
    }
    pack_strings(argv, argc, blocks);
    pack_strings(envp, envc, blocks + arg_bytes);
    struct stoat_spawn_spec spec = {
        .path = (uint64_t)path,
        .path_len = strlen(path),
        .argv = (uint64_t)blocks,
        .argv_len = arg_bytes,
        .argc = argc,
        .env = (uint64_t)(blocks + arg_bytes),
        .env_len = env_bytes,
        .envc = envc,
        .cwd = (uint64_t)cwd,
        .cwd_len = cwd ? strlen(cwd) : 0,
        .map = 0,
        .map_count = 0,
    };
    long raw = SYS(STOAT_SYS_EXECVE, &spec, sizeof spec, 0, 0);
    free(blocks);
    /* Only a failure returns at all. */
    return (int)__stoat_result(raw);
}

int execv(const char *path, char *const argv[])
{
    return stoat_exec(path, argv, environ, NULL);
}

int execve(const char *path, char *const argv[], char *const envp[])
{
    return stoat_exec(path, argv, envp ? envp : environ, NULL);
}

/* The PATH value used by a search: the supplied environment's, or this
 * process's own when no environment was supplied. */
static const char *environment_path(char *const envp[])
{
    if (envp) {
        for (char *const *entry = envp; *entry; entry++) {
            if (strncmp(*entry, "PATH=", 5) == 0) {
                return *entry + 5;
            }
        }
    }
    return getenv("PATH");
}

/* POSIX PATH search for a name without '/'. An empty element means the current
 * directory. Search failures that mean "not this entry" (ENOENT, ENOTDIR,
 * ENOEXEC) move to the next one; EACCES is remembered and reported only if
 * nothing runs; anything else is a real failure and stops the search. */
static int exec_search_path(const char *file, char *const argv[], char *const envp[])
{
    if (!file || !*file) {
        errno = ENOENT;
        return -1;
    }
    if (strchr(file, '/')) {
        return stoat_exec(file, argv, envp, NULL);
    }
    const char *path = environment_path(envp);
    if (!path) {
        path = "/bin:/home/stoat/bin";
    }
    int denied = 0, not_executable = 0;
    const char *segment = path;
    for (;;) {
        const char *end = strchr(segment, ':');
        size_t length = end ? (size_t)(end - segment) : strlen(segment);
        char candidate[512];
        int written = length == 0 ? snprintf(candidate, sizeof candidate, "%s", file)
                                  : snprintf(candidate, sizeof candidate, "%.*s/%s", (int)length, segment, file);
        if (written > 0 && (size_t)written < sizeof candidate) {
            stoat_exec(candidate, argv, envp, NULL);
            if (errno == EACCES) {
                denied = 1;
            } else if (errno == ENOEXEC) {
                not_executable = 1;
            } else if (errno != ENOENT && errno != ENOTDIR) {
                return -1;
            }
        }
        if (!end) {
            break;
        }
        segment = end + 1;
    }
    errno = denied ? EACCES : not_executable ? ENOEXEC : ENOENT;
    return -1;
}

/* There is no PATH search for execv/execve: the path is used as written, as
 * POSIX requires. A bare name is attempted relative to the working directory. */
int execvp(const char *file, char *const argv[])
{
    return exec_search_path(file, argv, environ);
}

/* GNU interface: PATH search with an explicit environment. */
int execvpe(const char *file, char *const argv[], char *const envp[])
{
    return exec_search_path(file, argv, envp);
}

/* Variadic forms. The vector is built in a bounded stack array; a caller that
 * supplies no terminating null is refused with E2BIG instead of reading past
 * the arguments. */
int execl(const char *path, const char *arg, ...)
{
    char *vector[EXEC_MAX_ARGS];
    size_t count = 0;
    vector[count++] = (char *)arg;
    va_list arguments;
    va_start(arguments, arg);
    while (vector[count - 1]) {
        if (count >= EXEC_MAX_ARGS) {
            va_end(arguments);
            errno = E2BIG;
            return -1;
        }
        vector[count++] = va_arg(arguments, char *);
    }
    va_end(arguments);
    return execv(path, vector);
}

int execlp(const char *file, const char *arg, ...)
{
    char *vector[EXEC_MAX_ARGS];
    size_t count = 0;
    vector[count++] = (char *)arg;
    va_list arguments;
    va_start(arguments, arg);
    while (vector[count - 1]) {
        if (count >= EXEC_MAX_ARGS) {
            va_end(arguments);
            errno = E2BIG;
            return -1;
        }
        vector[count++] = va_arg(arguments, char *);
    }
    va_end(arguments);
    return execvp(file, vector);
}

int execle(const char *path, const char *arg, ...)
{
    char *vector[EXEC_MAX_ARGS];
    size_t count = 0;
    vector[count++] = (char *)arg;
    va_list arguments;
    va_start(arguments, arg);
    while (vector[count - 1]) {
        if (count >= EXEC_MAX_ARGS) {
            va_end(arguments);
            errno = E2BIG;
            return -1;
        }
        vector[count++] = va_arg(arguments, char *);
    }
    char *const *environment = va_arg(arguments, char *const *);
    va_end(arguments);
    return execve(path, vector, environment);
}

int system(const char *command)
{
    (void)command;
    errno = ENOSYS; /* there is no shell to run */
    return -1;
}

/* WAIT4 (ABI 1.13): pid > 0 waits for that child, pid <= 0 for any child, and
 * WNOHANG returns 0 when none has finished. The kernel reports the POSIX wait
 * status, so WIFEXITED/WEXITSTATUS/WIFSIGNALED/WTERMSIG work as usual; a crash
 * (page fault, invalid opcode) arrives as WIFSIGNALED with the corresponding
 * signal. */
pid_t waitpid(pid_t pid, int *status, int options)
{
    if (options & ~WNOHANG) {
        errno = EINVAL;
        return -1;
    }
    int local = 0;
    long raw = SYS(STOAT_SYS_WAIT4, pid, status ? status : &local, options, 0);
    if (raw < 0) {
        errno = (int)-raw;
        return -1;
    }
    return (pid_t)raw;
}

pid_t wait(int *status)
{
    return waitpid(-1, status, 0);
}

/* ---- directories ---- */

struct __dirstream {
    int fd;
    size_t position, length;
    unsigned char buffer[8 * 272];
    struct dirent entry;
};

DIR *opendir(const char *path)
{
    int fd = open(path, O_RDONLY | O_DIRECTORY);
    if (fd < 0) {
        return NULL;
    }
    DIR *directory = malloc(sizeof *directory);
    if (!directory) {
        close(fd);
        return NULL;
    }
    directory->fd = fd;
    directory->position = directory->length = 0;
    return directory;
}

struct dirent *readdir(DIR *directory)
{
    if (directory->position >= directory->length) {
        long n = __stoat_result(SYS(STOAT_SYS_READDIR, directory->fd, directory->buffer, sizeof directory->buffer, 0));
        if (n <= 0) {
            return NULL;
        }
        directory->position = 0;
        directory->length = (size_t)n;
    }
    const struct stoat_dir_record *record = (const struct stoat_dir_record *)(directory->buffer + directory->position);
    directory->position += sizeof *record;
    struct dirent *entry = &directory->entry;
    entry->d_ino = 0;
    entry->d_off = 0;
    entry->d_reclen = sizeof *entry;
    entry->d_type = record->kind == 1 ? DT_DIR : DT_REG;
    size_t n = record->name_len < 255 ? record->name_len : 255;
    memcpy(entry->d_name, record->name, n);
    entry->d_name[n] = 0;
    return entry;
}

void rewinddir(DIR *directory)
{
    lseek(directory->fd, 0, SEEK_SET);
    directory->position = directory->length = 0;
}

int closedir(DIR *directory)
{
    int result = close(directory->fd);
    free(directory);
    return result;
}

int dirfd(DIR *directory)
{
    return directory->fd;
}

/* ---- processes ---- */

static size_t count_strings(char *const vector[], size_t *bytes)
{
    size_t count = 0;
    *bytes = 0;
    for (; vector && vector[count]; count++) {
        *bytes += strlen(vector[count]) + 1;
    }
    return count;
}

static char *pack_strings(char *const vector[], size_t count, char *out)
{
    for (size_t i = 0; i < count; i++) {
        out = stpcpy(out, vector[i]) + 1;
    }
    return out;
}

/* Shared body of SPAWNV and SANDBOX_SPAWN: one wire block, two entry points. */
static pid_t spawn_common(long number, const char *path, char *const argv[], char *const envp[], const char *cwd,
                          const struct stoat_fd_map *map, size_t map_count, const char *root)
{
    if (!envp) {
        envp = environ;
    }
    size_t arg_bytes, env_bytes;
    size_t argc = count_strings(argv, &arg_bytes), envc = count_strings(envp, &env_bytes);
    char *blocks = malloc(arg_bytes + env_bytes + 1);
    if (!blocks) {
        return -1;
    }
    pack_strings(argv, argc, blocks);
    pack_strings(envp, envc, blocks + arg_bytes);
    struct stoat_spawn_spec spec = {
        .path = (uint64_t)path,
        .path_len = strlen(path),
        .argv = (uint64_t)blocks,
        .argv_len = arg_bytes,
        .argc = argc,
        .env = (uint64_t)(blocks + arg_bytes),
        .env_len = env_bytes,
        .envc = envc,
        .cwd = (uint64_t)cwd,
        .cwd_len = cwd ? strlen(cwd) : 0,
        .map = (uint64_t)map,
        .map_count = map_count,
    };
    long raw = root ? SYS(number, &spec, sizeof spec, root, strlen(root)) : SYS(number, &spec, sizeof spec, 0, 0);
    free(blocks);
    return (pid_t)__stoat_result(raw);
}

pid_t stoat_spawnv(const char *path, char *const argv[], char *const envp[], const char *cwd, const struct stoat_fd_map *map,
                   size_t map_count)
{
    return spawn_common(STOAT_SYS_SPAWNV, path, argv, envp, cwd, map, map_count, NULL);
}

pid_t stoat_trace_spawn(const char *path, char *const argv[], char *const envp[], const char *cwd)
{
    return spawn_common(STOAT_SYS_TRACE_SPAWN, path, argv, envp, cwd, NULL, 0, NULL);
}

pid_t stoat_spawn_sandbox(const char *path, char *const argv[], char *const envp[], const char *cwd,
                          const struct stoat_fd_map *map, size_t map_count, const char *root)
{
    return spawn_common(STOAT_SYS_SANDBOX_SPAWN, path, argv, envp, cwd, map, map_count, root);
}

int posix_spawn_file_actions_init(posix_spawn_file_actions_t *actions)
{
    actions->count = 0;
    return 0;
}

int posix_spawn_file_actions_destroy(posix_spawn_file_actions_t *actions)
{
    actions->count = 0;
    return 0;
}

int posix_spawn_file_actions_adddup2(posix_spawn_file_actions_t *actions, int fd, int new_fd)
{
    if (actions->count >= 16) {
        return ENOMEM;
    }
    actions->actions[actions->count].child = new_fd;
    actions->actions[actions->count].parent = fd;
    actions->count++;
    return 0;
}

int posix_spawn_file_actions_addclose(posix_spawn_file_actions_t *actions, int fd)
{
    return posix_spawn_file_actions_adddup2(actions, -1, fd);
}

int posix_spawn(pid_t *pid, const char *path, const posix_spawn_file_actions_t *actions, const posix_spawnattr_t *attributes,
                char *const argv[], char *const envp[])
{
    (void)attributes;
    struct stoat_fd_map map[16];
    size_t count = 0;
    for (; actions && count < (size_t)actions->count; count++) {
        map[count].child = actions->actions[count].child;
        map[count].parent = actions->actions[count].parent;
    }
    pid_t child = stoat_spawnv(path, argv, envp, NULL, map, count);
    if (child < 0) {
        return errno;
    }
    if (pid) {
        *pid = child;
    }
    return 0;
}

int stoat_memory_info(struct stoat_memory_info *result)
{
    return (int)__stoat_result(SYS(STOAT_SYS_MEMORY_INFO_53, result, sizeof *result, 0, 0));
}

int stoat_abi_info(struct stoat_abi_info *result)
{
    return (int)__stoat_result(SYS(STOAT_SYS_ABI_INFO, result, sizeof *result, 0, 0));
}

uint64_t stoat_monotonic_us(void)
{
    return (uint64_t)SYS(STOAT_SYS_MONOTONIC_US_52, 0, 0, 0, 0);
}
