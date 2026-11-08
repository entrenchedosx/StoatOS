/* wc: counts lines, words and bytes of the named files, or of standard input. */
#include <ctype.h>
#include <errno.h>
#include <fcntl.h>
#include <stdio.h>
#include <string.h>
#include <unistd.h>

struct counts {
    unsigned long lines, words, bytes;
};

static int count(int fd, struct counts *c)
{
    char buffer[2048];
    ssize_t n;
    int in_word = 0;
    while ((n = read(fd, buffer, sizeof buffer)) > 0) {
        for (ssize_t i = 0; i < n; i++) {
            c->lines += buffer[i] == '\n';
            int space = isspace((unsigned char)buffer[i]);
            c->words += !space && !in_word;
            in_word = !space;
        }
        c->bytes += (unsigned long)n;
    }
    return n < 0 ? -1 : 0;
}

int main(int argc, char **argv)
{
    struct counts total = {0, 0, 0};
    int status = 0;
    if (argc < 2) {
        struct counts c = {0, 0, 0};
        if (count(0, &c) < 0) {
            fprintf(stderr, "wc: standard input: %s\n", strerror(errno));
            return 1;
        }
        printf("%7lu %7lu %7lu\n", c.lines, c.words, c.bytes);
        return 0;
    }
    for (int i = 1; i < argc; i++) {
        int fd = open(argv[i], O_RDONLY);
        struct counts c = {0, 0, 0};
        if (fd < 0 || count(fd, &c) < 0) {
            fprintf(stderr, "wc: %s: %s\n", argv[i], strerror(errno));
            status = 1;
        } else {
            printf("%7lu %7lu %7lu %s\n", c.lines, c.words, c.bytes, argv[i]);
            total.lines += c.lines;
            total.words += c.words;
            total.bytes += c.bytes;
        }
        if (fd >= 0) {
            close(fd);
        }
    }
    if (argc > 2) {
        printf("%7lu %7lu %7lu total\n", total.lines, total.words, total.bytes);
    }
    return status;
}
