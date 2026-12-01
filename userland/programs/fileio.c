/* File I/O through descriptors and stdio: create, write, close, reopen, read,
 * seek, stat, append, truncate, rename, unlink, directories and the working
 * directory. Everything is checked against the data the program wrote itself. */
// stoat-stack: 128
#include "check.h"
#include <dirent.h>
#include <fcntl.h>
#include <sys/stat.h>
#include <unistd.h>

#define DIR_PATH "/home/stoat/ctest"
#define FILE_PATH DIR_PATH "/fileio.txt"

static char block[100000];

static void fill(unsigned seed, size_t length)
{
    for (size_t i = 0; i < length; i++) {
        seed = seed * 1103515245u + 12345u;
        block[i] = (char)(seed >> 16);
    }
}

static long file_size(const char *path)
{
    struct stat st;
    CHECK(stat(path, &st) == 0);
    return (long)st.st_size;
}

static void basic_round_trip(void)
{
    int fd = open(FILE_PATH, O_WRONLY | O_CREAT | O_TRUNC);
    CHECK(fd >= 3);
    CHECK(write(fd, "hello, ", 7) == 7);
    CHECK(write(fd, "stoatos\n", 8) == 8);
    CHECK(close(fd) == 0);

    char text[64] = {0};
    fd = open(FILE_PATH, O_RDONLY);
    CHECK(fd >= 3);
    CHECK(read(fd, text, sizeof text) == 15);
    CHECK(strcmp(text, "hello, stoatos\n") == 0);
    CHECK(read(fd, text, sizeof text) == 0); /* end of file */
    CHECK(read(fd, text, sizeof text) == 0); /* and it stays there */

    /* lseek in all three directions. */
    CHECK(lseek(fd, 7, SEEK_SET) == 7);
    memset(text, 0, sizeof text);
    CHECK(read(fd, text, 7) == 7 && memcmp(text, "stoatos", 7) == 0);
    CHECK(lseek(fd, -1, SEEK_END) == 14);
    CHECK(read(fd, text, 1) == 1 && text[0] == '\n');
    CHECK(lseek(fd, 0, SEEK_CUR) == 15);
    CHECK(lseek(fd, -16, SEEK_END) == -1 && errno == EINVAL);
    CHECK(lseek(fd, 0, 7) == -1 && errno == EINVAL);

    struct stat st;
    CHECK(fstat(fd, &st) == 0 && S_ISREG(st.st_mode) && st.st_size == 15);
    CHECK(close(fd) == 0);
    CHECK(file_size(FILE_PATH) == 15);
}

static void write_modes(void)
{
    /* O_APPEND always writes at the end, wherever the position is. */
    int fd = open(FILE_PATH, O_WRONLY | O_APPEND);
    CHECK(fd >= 0);
    CHECK(lseek(fd, 0, SEEK_SET) == 0);
    CHECK(write(fd, "++", 2) == 2);
    CHECK(close(fd) == 0);
    CHECK(file_size(FILE_PATH) == 17);

    /* Writing past the end extends the file; the gap reads as zeros. */
    fd = open(FILE_PATH, O_RDWR);
    CHECK(fd >= 0);
    CHECK(lseek(fd, 20, SEEK_SET) == 20);
    CHECK(write(fd, "Z", 1) == 1);
    char gap[4] = {1, 1, 1, 1};
    CHECK(lseek(fd, 17, SEEK_SET) == 17);
    CHECK(read(fd, gap, 3) == 3 && gap[0] == 0 && gap[1] == 0 && gap[2] == 0);
    CHECK(close(fd) == 0);
    CHECK(file_size(FILE_PATH) == 21);

    /* O_EXCL refuses an existing file, O_TRUNC empties it. */
    CHECK_FAILS(open(FILE_PATH, O_WRONLY | O_CREAT | O_EXCL), EEXIST);
    fd = open(FILE_PATH, O_WRONLY | O_TRUNC);
    CHECK(fd >= 0 && close(fd) == 0);
    CHECK(file_size(FILE_PATH) == 0);
    fd = open(DIR_PATH "/exclusive.tmp", O_WRONLY | O_CREAT | O_EXCL);
    CHECK(fd >= 0 && close(fd) == 0);
    CHECK(unlink(DIR_PATH "/exclusive.tmp") == 0);
}

static void shared_and_independent_offsets(void)
{
    int a = open(FILE_PATH, O_RDWR);
    CHECK(a >= 0);
    CHECK(write(a, "0123456789", 10) == 10);
    CHECK(lseek(a, 0, SEEK_SET) == 0);
    int b = open(FILE_PATH, O_RDONLY); /* a second description of the same file */
    CHECK(b >= 0 && b != a);
    char x[4] = {0};
    CHECK(read(a, x, 3) == 3 && memcmp(x, "012", 3) == 0);
    CHECK(read(b, x, 3) == 3 && memcmp(x, "012", 3) == 0); /* b has its own position */
    int c = dup(a);                                        /* a duplicate shares a's position */
    CHECK(c >= 0 && c != a);
    CHECK(read(c, x, 3) == 3 && memcmp(x, "345", 3) == 0);
    CHECK(read(a, x, 3) == 3 && memcmp(x, "678", 3) == 0);
    CHECK(lseek(c, 0, SEEK_CUR) == 9);
    CHECK(close(a) == 0);
    CHECK(read(c, x, 3) == 1 && x[0] == '9'); /* closing one duplicate leaves the other usable */
    CHECK(close(c) == 0 && close(b) == 0);

    /* dup2 onto a specific number replaces what was there. */
    int d = open(FILE_PATH, O_RDONLY);
    CHECK(d >= 0);
    int target = d + 5;
    CHECK(dup2(d, target) == target);
    CHECK(read(target, x, 2) == 2 && memcmp(x, "01", 2) == 0);
    CHECK(read(d, x, 2) == 2 && memcmp(x, "23", 2) == 0);
    CHECK(dup2(d, d) == d);
    CHECK(close(d) == 0 && close(target) == 0);
}

static void large_stdio(void)
{
    fill(7, sizeof block);
    FILE *out = fopen(DIR_PATH "/large.bin", "wb");
    CHECK(out != NULL);
    CHECK(fwrite(block, 1, sizeof block, out) == sizeof block);
    CHECK(fprintf(out, "tail %d %s\n", 42, "end") == 12);
    CHECK(fclose(out) == 0);
    CHECK(file_size(DIR_PATH "/large.bin") == (long)sizeof block + 12);

    FILE *in = fopen(DIR_PATH "/large.bin", "rb");
    CHECK(in != NULL);
    static char copy[sizeof block];
    CHECK(fread(copy, 1, sizeof copy, in) == sizeof copy);
    CHECK(memcmp(copy, block, sizeof block) == 0);
    char tail[32];
    CHECK(fgets(tail, sizeof tail, in) != NULL && strcmp(tail, "tail 42 end\n") == 0);
    CHECK(fgetc(in) == EOF && feof(in) && !ferror(in));
    CHECK(ftell(in) == (long)sizeof block + 12);
    CHECK(fseek(in, 1000, SEEK_SET) == 0 && ftell(in) == 1000);
    CHECK(fgetc(in) == (unsigned char)block[1000]);
    CHECK(fseek(in, -5, SEEK_CUR) == 0 && ftell(in) == 996);
    int c = fgetc(in);
    CHECK(c == (unsigned char)block[996] && ungetc(c, in) == c && fgetc(in) == c);
    rewind(in);
    CHECK(fgetc(in) == (unsigned char)block[0]);
    CHECK(fclose(in) == 0);

    /* getline reads lines of any length. */
    FILE *lines = fopen(DIR_PATH "/lines.txt", "w");
    CHECK(lines != NULL);
    char long_line[5001];
    memset(long_line, 'L', sizeof long_line - 1);
    long_line[sizeof long_line - 1] = 0;
    CHECK(fprintf(lines, "short\n%s\nlast without newline", long_line) > 0 && fclose(lines) == 0);
    lines = fopen(DIR_PATH "/lines.txt", "r");
    CHECK(lines != NULL);
    char *text = NULL;
    size_t capacity = 0;
    CHECK(getline(&text, &capacity, lines) == 6 && strcmp(text, "short\n") == 0);
    CHECK(getline(&text, &capacity, lines) == 5001 && strncmp(text, "LLLL", 4) == 0 && text[5000] == '\n' && capacity >= 5002);
    CHECK(getline(&text, &capacity, lines) == 20 && strcmp(text, "last without newline") == 0);
    CHECK(getline(&text, &capacity, lines) == -1 && feof(lines));
    free(text);
    CHECK(fclose(lines) == 0 && remove(DIR_PATH "/lines.txt") == 0);

    /* "r+" reads then writes at the right position. */
    FILE *rw = fopen(DIR_PATH "/large.bin", "r+b");
    CHECK(rw != NULL);
    CHECK(fseek(rw, 10, SEEK_SET) == 0);
    CHECK(fputc('#', rw) == '#');
    CHECK(fseek(rw, 10, SEEK_SET) == 0 && fgetc(rw) == '#');
    CHECK(fclose(rw) == 0);

    /* "a" appends. */
    FILE *app = fopen(DIR_PATH "/large.bin", "a");
    CHECK(app != NULL && fputs("++", app) >= 0 && fclose(app) == 0);
    CHECK(file_size(DIR_PATH "/large.bin") == (long)sizeof block + 14);
    CHECK(remove(DIR_PATH "/large.bin") == 0);
}

static void stream_variants(void)
{
    /* fdopen over a pipe: formatted output on one end, line input on the other. */
    int p[2];
    CHECK(pipe(p) == 0);
    FILE *writer = fdopen(p[1], "w");
    FILE *reader = fdopen(p[0], "r");
    CHECK(writer && reader);
    CHECK(fprintf(writer, "number %d\n", 99) == 10 && fflush(writer) == 0);
    char line[32];
    CHECK(fgets(line, sizeof line, reader) && strcmp(line, "number 99\n") == 0);
    CHECK(fclose(writer) == 0);
    CHECK(fgets(line, sizeof line, reader) == NULL && feof(reader));
    CHECK(fclose(reader) == 0);

    /* freopen replaces the file behind a stream. */
    FILE *f = fopen(DIR_PATH "/first.txt", "w");
    CHECK(f && fputs("one", f) >= 0);
    f = freopen(DIR_PATH "/second.txt", "w", f);
    CHECK(f && fputs("two", f) >= 0 && fclose(f) == 0);
    CHECK(file_size(DIR_PATH "/first.txt") == 3 && file_size(DIR_PATH "/second.txt") == 3);
    CHECK(remove(DIR_PATH "/first.txt") == 0 && remove(DIR_PATH "/second.txt") == 0);

    /* A small user-supplied buffer forces many partial flushes. */
    static char tiny[16];
    f = fopen(DIR_PATH "/tiny.txt", "w");
    CHECK(f && setvbuf(f, tiny, _IOFBF, sizeof tiny) == 0);
    for (int i = 0; i < 200; i++) {
        CHECK(fprintf(f, "%03d,", i) == 4);
    }
    CHECK(fclose(f) == 0 && file_size(DIR_PATH "/tiny.txt") == 800);
    f = fopen(DIR_PATH "/tiny.txt", "r");
    CHECK(f && setvbuf(f, NULL, _IONBF, 0) == 0); /* unbuffered input reads a byte at a time */
    int a = fgetc(f), b = fgetc(f), c = fgetc(f), d = fgetc(f);
    CHECK(a == '0' && b == '0' && c == '0' && d == ',' && fclose(f) == 0);
    CHECK(remove(DIR_PATH "/tiny.txt") == 0);
}

static int compare_names(const void *a, const void *b)
{
    return strcmp(*(char *const *)a, *(char *const *)b);
}

static void directories_and_cwd(void)
{
    const char *sub = DIR_PATH "/dir";
    CHECK(mkdir(sub, 0755) == 0);
    CHECK_FAILS(mkdir(sub, 0755), EEXIST);
    const char *names[] = {"gamma", "alpha", "beta"};
    for (int i = 0; i < 3; i++) {
        char path[128];
        snprintf(path, sizeof path, "%s/%s", sub, names[i]);
        FILE *f = fopen(path, "w");
        CHECK(f && fprintf(f, "%s", names[i]) > 0 && fclose(f) == 0);
    }
    DIR *directory = opendir(sub);
    CHECK(directory != NULL);
    char *seen[8];
    int count = 0;
    for (struct dirent *e; (e = readdir(directory)) != NULL;) {
        CHECK(count < 8);
        seen[count] = strdup(e->d_name);
        CHECK(e->d_type == DT_REG);
        count++;
    }
    CHECK(count == 3);
    qsort(seen, 3, sizeof seen[0], compare_names);
    CHECK(strcmp(seen[0], "alpha") == 0 && strcmp(seen[1], "beta") == 0 && strcmp(seen[2], "gamma") == 0);
    rewinddir(directory);
    int again = 0;
    while (readdir(directory)) {
        again++;
    }
    CHECK(again == 3);
    CHECK(closedir(directory) == 0);
    for (int i = 0; i < 3; i++) {
        free(seen[i]);
    }

    CHECK_FAILS(rmdir(sub), ENOTEMPTY);
    CHECK_FAILS(unlink(sub), EISDIR);
    CHECK_FAILS(open(sub, O_WRONLY), EISDIR);
    CHECK(opendir(DIR_PATH "/fileio.txt") == NULL && errno == ENOTDIR);

    /* A relative path follows the working directory. */
    char cwd[256];
    CHECK(getcwd(cwd, sizeof cwd) != NULL && strcmp(cwd, "/home/stoat") == 0);
    CHECK(chdir(sub) == 0);
    CHECK(getcwd(cwd, sizeof cwd) != NULL && strcmp(cwd, sub) == 0);
    FILE *f = fopen("alpha", "r");
    CHECK(f != NULL);
    char word[16] = {0};
    CHECK(fgets(word, sizeof word, f) && strcmp(word, "alpha") == 0);
    CHECK(fclose(f) == 0);
    CHECK(rename("beta", "beta2") == 0);
    CHECK_FAILS(open("beta", O_RDONLY), ENOENT);
    CHECK(access("beta2", F_OK) == 0);
    CHECK_FAILS(chdir("nonexistent"), ENOENT);
    CHECK_FAILS(chdir("alpha"), ENOTDIR);
    CHECK(chdir("..") == 0);
    CHECK(getcwd(cwd, sizeof cwd) != NULL && strcmp(cwd, DIR_PATH) == 0);
    CHECK(chdir("/home/stoat") == 0);

    const char *remaining[] = {"alpha", "beta2", "gamma"};
    for (int i = 0; i < 3; i++) {
        char path[128];
        snprintf(path, sizeof path, "%s/%s", sub, remaining[i]);
        CHECK(unlink(path) == 0);
    }
    CHECK(rmdir(sub) == 0);
    CHECK_FAILS(rmdir(sub), ENOENT);
}

static void truncate_and_remove(void)
{
    CHECK(file_size(FILE_PATH) == 10);
    CHECK(truncate(FILE_PATH, 4) == 0);
    CHECK(file_size(FILE_PATH) == 4);
    CHECK(unlink(FILE_PATH) == 0);
    struct stat st;
    CHECK_FAILS(stat(FILE_PATH, &st), ENOENT);
    CHECK_FAILS(unlink(FILE_PATH), ENOENT);
}

int main(void)
{
    if (mkdir(DIR_PATH, 0755) != 0) {
        CHECK(errno == EEXIST);
    }
    basic_round_trip();
    write_modes();
    shared_and_independent_offsets();
    large_stdio();
    stream_variants();
    directories_and_cwd();
    truncate_and_remove();
    PASS("fileio");
}
