/* strerror, the "C" locale and getopt. Signal calls live in signal.c. */
#include "internal.h"
#include <libgen.h>
#include <locale.h>
#include <stdarg.h>
#include <stdio.h>
#include <stdlib.h>
#include <grp.h>
#include <pwd.h>
#include <string.h>
#include <sys/time.h>
#include <unistd.h>
#include <utime.h>

char *strerror(int number)
{
    static __thread char unknown[32];
    switch (number) {
    case 0: return "Success";
    case EPERM: return "Operation not permitted";
    case ENOENT: return "No such file or directory";
    case ESRCH: return "No such process";
    case EINTR: return "Interrupted system call";
    case EIO: return "Input/output error";
    case ENXIO: return "No such device or address";
    case E2BIG: return "Argument list too long";
    case ENOEXEC: return "Exec format error";
    case EBADF: return "Bad file descriptor";
    case ECHILD: return "No child processes";
    case EAGAIN: return "Resource temporarily unavailable";
    case ENOMEM: return "Cannot allocate memory";
    case EACCES: return "Permission denied";
    case EFAULT: return "Bad address";
    case EBUSY: return "Device or resource busy";
    case EEXIST: return "File exists";
    case EXDEV: return "Invalid cross-device link";
    case ENODEV: return "No such device";
    case ENOTDIR: return "Not a directory";
    case EISDIR: return "Is a directory";
    case EINVAL: return "Invalid argument";
    case ENFILE: return "Too many open files in system";
    case EMFILE: return "Too many open files";
    case ENOTTY: return "Inappropriate ioctl for device";
    case EFBIG: return "File too large";
    case ENOSPC: return "No space left on device";
    case ESPIPE: return "Illegal seek";
    case EROFS: return "Read-only file system";
    case EMLINK: return "Too many links";
    case EPIPE: return "Broken pipe";
    case EDOM: return "Numerical argument out of domain";
    case ERANGE: return "Numerical result out of range";
    case EDEADLK: return "Resource deadlock avoided";
    case EOVERFLOW: return "Value too large for defined data type";
    case ENAMETOOLONG: return "File name too long";
    case ENOSYS: return "Function not implemented";
    case ENOTEMPTY: return "Directory not empty";
    case EILSEQ: return "Invalid or incomplete multibyte or wide character";
    case EOPNOTSUPP: return "Operation not supported";
    case ETIMEDOUT: return "Connection timed out";
    default:
        snprintf(unknown, sizeof unknown, "Unknown error %d", number);
        return unknown;
    }
}

int strerror_r(int number, char *buffer, size_t size)
{
    const char *text = strerror(number);
    if (strlen(text) >= size) {
        if (size > 0) {
            strlcpy(buffer, text, size);
        }
        return ERANGE;
    }
    strcpy(buffer, text);
    return 0;
}

ssize_t readlink(const char *path, char *buffer, size_t size)
{
    (void)path;
    (void)buffer;
    (void)size;
    errno = EINVAL;
    return -1;
}

int fchmod(int fd, mode_t mode)
{
    (void)fd;
    (void)mode;
    errno = ENOSYS;
    return -1;
}

int chmod(const char *path, mode_t mode)
{
    (void)path;
    (void)mode;
    errno = ENOSYS;
    return -1;
}

int chown(const char *path, uid_t owner, gid_t group)
{
    (void)path;
    (void)owner;
    (void)group;
    errno = ENOSYS;
    return -1;
}

int lchown(const char *path, uid_t owner, gid_t group)
{
    return chown(path, owner, group);
}

int symlink(const char *target, const char *path)
{
    (void)target;
    (void)path;
    errno = ENOSYS;
    return -1;
}

/* StoatOS has a fixed account view rather than an editable passwd file. */
static struct passwd root_passwd = {
    (char *)"root", (char *)"", 0, 0, (char *)"StoatOS", (char *)"/home", (char *)"/bin/sh",
};
static struct passwd stoat_passwd = {
    (char *)"stoat", (char *)"", 1000, 1000, (char *)"StoatOS user", (char *)"/home/stoat", (char *)"/bin/stoat-terminal",
};
static struct passwd *const accounts[] = { &root_passwd, &stoat_passwd };
static unsigned account_cursor;

struct passwd *getpwnam(const char *name)
{
    for (unsigned i = 0; i < sizeof(accounts) / sizeof(accounts[0]); i++) {
        if (name && strcmp(name, accounts[i]->pw_name) == 0) {
            return accounts[i];
        }
    }
    errno = ENOENT;
    return NULL;
}

struct passwd *getpwuid(uid_t uid)
{
    for (unsigned i = 0; i < sizeof(accounts) / sizeof(accounts[0]); i++) {
        if (accounts[i]->pw_uid == uid) {
            return accounts[i];
        }
    }
    errno = ENOENT;
    return NULL;
}

void setpwent(void)
{
    account_cursor = 0;
}

void endpwent(void)
{
    account_cursor = 0;
}

struct passwd *getpwent(void)
{
    if (account_cursor >= sizeof(accounts) / sizeof(accounts[0])) {
        return NULL;
    }
    return accounts[account_cursor++];
}

/* StoatOS has a single implicit user and no group database. */
struct group *getgrnam(const char *name)
{
    (void)name;
    errno = ENOENT;
    return NULL;
}

struct group *getgrgid(gid_t gid)
{
    (void)gid;
    errno = ENOENT;
    return NULL;
}

int utime(const char *path, const struct utimbuf *times)
{
    if (!times) {
        return utimes(path, NULL);
    }
    struct timeval values[2] = {
        { times->actime, 0 },
        { times->modtime, 0 },
    };
    return utimes(path, values);
}

int utimes(const char *path, const struct timeval times[2])
{
    (void)path;
    (void)times;
    errno = ENOSYS;
    return -1;
}

int fchown(int fd, uid_t owner, gid_t group)
{
    (void)fd;
    (void)owner;
    (void)group;
    errno = ENOSYS;
    return -1;
}

char *setlocale(int category, const char *locale)
{
    (void)category;
    if (!locale || !*locale || strcmp(locale, "C") == 0 || strcmp(locale, "POSIX") == 0) {
        return "C";
    }
    return NULL;
}

char *optarg;
int optind = 1, opterr = 1, optopt;

int getopt(int argc, char *const argv[], const char *options)
{
    static int position = 1;
    if (optind >= argc || argv[optind][0] != '-' || argv[optind][1] == 0) {
        return -1;
    }
    if (strcmp(argv[optind], "--") == 0) {
        optind++;
        return -1;
    }
    int c = argv[optind][position];
    const char *spec = strchr(options, c);
    if (c == ':' || !spec) {
        optopt = c;
        if (opterr) {
            fprintf(stderr, "%s: invalid option -- '%c'\n", argv[0], c);
        }
        if (!argv[optind][++position]) {
            optind++;
            position = 1;
        }
        return '?';
    }
    if (spec[1] == ':') {
        if (argv[optind][position + 1]) {
            optarg = &argv[optind][position + 1];
        } else if (optind + 1 < argc) {
            optarg = argv[++optind];
        } else {
            optopt = c;
            optind++;
            position = 1;
            if (opterr) {
                fprintf(stderr, "%s: option requires an argument -- '%c'\n", argv[0], c);
            }
            return options[0] == ':' ? ':' : '?';
        }
        optind++;
        position = 1;
    } else if (!argv[optind][++position]) {
        optind++;
        position = 1;
    }
    return c;
}

/* Rust std's Linux PAL supplies a Linux-number syscall shim. Keep the generic
 * StoatOS-number implementation weak so the stronger shim can override it. */
__attribute__((weak)) long syscall(long number, ...)
{
    va_list arguments;
    va_start(arguments, number);
    long a = va_arg(arguments, long);
    long b = va_arg(arguments, long);
    long c = va_arg(arguments, long);
    long d = va_arg(arguments, long);
    long e = va_arg(arguments, long);
    long f = va_arg(arguments, long);
    va_end(arguments);
    long result = stoat_syscall6(number, a, b, c, d, e, f);
    if (result < 0) {
        errno = (int)-result;
        return -1;
    }
    return result;
}

char *basename(char *path)
{
    if (!path || !*path) {
        return (char *)".";
    }
    char *end = path + strlen(path);
    while (end > path && end[-1] == '/') {
        end--;
    }
    if (end == path) {
        return (char *)"/";
    }
    char *last = NULL;
    for (char *p = path; p < end; p++) {
        if (*p == '/') {
            last = p;
        }
    }
    *end = '\0';
    return last ? last + 1 : path;
}

char *dirname(char *path)
{
    if (!path || !*path) {
        return (char *)".";
    }
    char *end = path + strlen(path);
    while (end > path && end[-1] == '/') {
        end--;
    }
    if (end == path) {
        return (char *)"/";
    }
    *end = '\0';
    char *last = NULL;
    for (char *p = path; p < end; p++) {
        if (*p == '/') {
            last = p;
        }
    }
    if (!last) {
        return (char *)".";
    }
    while (last > path && last[-1] == '/') {
        last--;
    }
    if (last == path) {
        return (char *)"/";
    }
    *last = '\0';
    return path;
}
