/* mkstemp, mkdtemp, pread and pwrite. */
#include "internal.h"
#include <fcntl.h>
#include <stdlib.h>
#include <string.h>
#include <sys/random.h>
#include <sys/stat.h>
#include <unistd.h>

static int fill_template(char *suffix)
{
    static const char alphabet[] = "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";
    unsigned char random[6];
    if (getrandom(random, sizeof random, 0) != (ssize_t)sizeof random) {
        return -1;
    }
    for (int i = 0; i < 6; i++) {
        suffix[i] = alphabet[random[i] % (sizeof alphabet - 1)];
    }
    return 0;
}

static char *template_suffix(char *pattern)
{
    size_t n = pattern ? strlen(pattern) : 0;
    if (n < 6 || strcmp(pattern + n - 6, "XXXXXX") != 0) {
        errno = EINVAL;
        return NULL;
    }
    return pattern + n - 6;
}

int mkstemp(char *pattern)
{
    char *suffix = template_suffix(pattern);
    if (!suffix) {
        return -1;
    }
    for (int attempt = 0; attempt < 100; attempt++) {
        if (fill_template(suffix) != 0) {
            errno = EIO;
            return -1;
        }
        int fd = open(pattern, O_RDWR | O_CREAT | O_EXCL, 0600);
        if (fd >= 0 || errno != EEXIST) {
            return fd;
        }
    }
    errno = EEXIST;
    return -1;
}

/* The obsolescent name-only variant: reserve a unique name with O_EXCL, then
 * release it. The check-then-use race is inherent to mktemp; callers that can
 * use mkstemp should do so. */
char *mktemp(char *pattern)
{
    int fd = mkstemp(pattern);
    if (fd < 0) {
        if (pattern != NULL && pattern[0] != '\0') {
            pattern[0] = '\0';
        }
        return NULL;
    }
    close(fd);
    unlink(pattern);
    return pattern;
}

char *mkdtemp(char *pattern)
{
    char *suffix = template_suffix(pattern);
    if (!suffix) {
        return NULL;
    }
    for (int attempt = 0; attempt < 100; attempt++) {
        if (fill_template(suffix) != 0) {
            errno = EIO;
            return NULL;
        }
        if (mkdir(pattern, 0700) == 0) {
            return pattern;
        }
        if (errno != EEXIST) {
            return NULL;
        }
    }
    errno = EEXIST;
    return NULL;
}

/* pread/pwrite move the offset, transfer, and restore it. The kernel has no
 * positional I/O call, so they are NOT atomic with respect to another thread
 * using the same descriptor; serialise such use yourself. */
ssize_t pread(int fd, void *buffer, size_t count, off_t offset)
{
    off_t saved = lseek(fd, 0, SEEK_CUR);
    if (saved < 0 || lseek(fd, offset, SEEK_SET) < 0) {
        return -1;
    }
    ssize_t n = read(fd, buffer, count);
    int saved_errno = errno;
    lseek(fd, saved, SEEK_SET);
    errno = saved_errno;
    return n;
}

ssize_t pwrite(int fd, const void *buffer, size_t count, off_t offset)
{
    off_t saved = lseek(fd, 0, SEEK_CUR);
    if (saved < 0 || lseek(fd, offset, SEEK_SET) < 0) {
        return -1;
    }
    ssize_t n = write(fd, buffer, count);
    int saved_errno = errno;
    lseek(fd, saved, SEEK_SET);
    errno = saved_errno;
    return n;
}
