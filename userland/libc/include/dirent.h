#ifndef _DIRENT_H
#define _DIRENT_H

#include <stoat/cdefs.h>
__BEGIN_DECLS

#include <sys/types.h>

#define DT_UNKNOWN 0
#define DT_DIR 4
#define DT_REG 8

struct dirent {
    ino_t d_ino;
    off_t d_off;
    unsigned short d_reclen;
    unsigned char d_type;
    char d_name[256];
};

typedef struct __dirstream DIR;

/* "." and ".." are not listed; entries come in name order. */
DIR *opendir(const char *path);
struct dirent *readdir(DIR *directory);
void rewinddir(DIR *directory);
int closedir(DIR *directory);
int dirfd(DIR *directory);


__END_DECLS

#endif
