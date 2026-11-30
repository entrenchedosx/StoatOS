/*
 * <stdio.h>: buffered streams over file descriptors.
 *
 * A stream has one buffer that holds either bytes waiting to be written or
 * bytes read ahead, never both. Standard output is line buffered when it is a
 * character device (the console) and fully buffered when it is a file or pipe;
 * standard error is unbuffered. All streams are flushed by exit(), but not
 * when a program dies from a fault or _exit().
 *
 * Thread safety: every stream has a recursive lock that each public function
 * takes (flockfile takes it for a caller who needs several calls to be one
 * unit); the *_unlocked functions skip it. The list of open streams has its
 * own lock. The order is always list lock first, stream lock second.
 */
#include "lock.h"
#include <fcntl.h>
#include <limits.h>
#include <stdio.h>
#include <wchar.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>
#include <wchar.h>

#define FL_READ 1u
#define FL_WRITE 2u
#define FL_EOF 4u
#define FL_ERR 8u
#define FL_OWNBUF 16u
#define FL_STATIC 32u
#define FL_LINE 64u
#define FL_UNBUF 128u
#define FL_BUFSET 256u
#define FL_LASTWRITE 512u

struct _tiger_file {
    int fd;
    int orientation; /* 0 = unset, 1 = wide, -1 = byte */
    unsigned flags;
    unsigned char *buffer;
    size_t size;
    size_t rpos, rlen;
    size_t wlen;
    unsigned char unget[8]; /* LIFO pushback stack; Mozilla's BOM probe pushes three bytes */
    unsigned unget_len;
    FILE *next;
    unsigned char one; /* the buffer of an unbuffered input stream, which reads a byte at a time */
    __rlock_t lock;
};

static unsigned char stdin_buffer[512];
static unsigned char stdout_buffer[1024];
static FILE stdin_file = {.fd = 0, .flags = FL_READ | FL_STATIC | FL_BUFSET, .buffer = stdin_buffer, .size = sizeof stdin_buffer};
static FILE stdout_file = {.fd = 1, .flags = FL_WRITE | FL_STATIC, .buffer = stdout_buffer, .size = sizeof stdout_buffer};
static FILE stderr_file = {.fd = 2, .flags = FL_WRITE | FL_STATIC | FL_UNBUF | FL_BUFSET};
FILE *stdin = &stdin_file;
FILE *stdout = &stdout_file;
FILE *stderr = &stderr_file;
static FILE *open_streams;
static __lock_t streams_lock; /* guards open_streams */

int fwide(FILE *stream, int mode)
{
    if (!stream) {
        return 0;
    }
    /* The orientation is read and written by fgetwc/fputwc under the stream
     * lock; an unlocked read-modify-write here would race with them. The lock
     * is recursive, so fgetwc's own call takes it again harmlessly. */
    __rlock(&stream->lock);
    int orientation = stream->orientation;
    if (orientation == 0) {
        if (mode > 0) {
            orientation = 1;
        } else if (mode < 0) {
            orientation = -1;
        }
        stream->orientation = orientation;
    }
    __runlock(&stream->lock);
    return orientation;
}

void flockfile(FILE *f)
{
    __rlock(&f->lock);
}

int ftrylockfile(FILE *f)
{
    return __rtrylock(&f->lock);
}

void funlockfile(FILE *f)
{
    __runlock(&f->lock);
}

static int write_all(int fd, const void *data, size_t count)
{
    const unsigned char *p = data;
    while (count > 0) {
        ssize_t n = write(fd, p, count);
        if (n < 0) {
            return -1;
        }
        if (n == 0) {
            errno = EIO;
            return -1;
        }
        p += n;
        count -= (size_t)n;
    }
    return 0;
}

static int flush_write(FILE *f)
{
    if (f->wlen == 0) {
        return 0;
    }
    int result = write_all(f->fd, f->buffer, f->wlen);
    f->wlen = 0;
    if (result < 0) {
        f->flags |= FL_ERR;
        return EOF;
    }
    return 0;
}

/* Decides how a stream without a buffer yet will be buffered. */
static void choose_buffering(FILE *f)
{
    f->flags |= FL_BUFSET;
    if (f->flags & FL_UNBUF) {
        return;
    }
    if (!f->buffer) {
        f->buffer = malloc(BUFSIZ);
        if (!f->buffer) {
            f->flags |= FL_UNBUF;
            return;
        }
        f->size = BUFSIZ;
        f->flags |= FL_OWNBUF;
    }
    if (isatty(f->fd)) {
        f->flags |= FL_LINE;
    }
}

/* Drops read-ahead so the descriptor position matches the stream position. */
static void discard_read_ahead(FILE *f)
{
    if (f->rpos < f->rlen) {
        lseek(f->fd, -(off_t)(f->rlen - f->rpos), SEEK_CUR);
    }
    f->rpos = f->rlen = 0;
    f->unget_len = 0;
}

static int prepare_write(FILE *f)
{
    if (!(f->flags & FL_WRITE)) {
        errno = EBADF;
        f->flags |= FL_ERR;
        return EOF;
    }
    if (!(f->flags & FL_LASTWRITE)) {
        discard_read_ahead(f);
        f->flags |= FL_LASTWRITE;
    }
    if (!(f->flags & FL_BUFSET)) {
        choose_buffering(f);
    }
    return 0;
}

static int fill_read(FILE *f)
{
    if (!(f->flags & FL_READ)) {
        errno = EBADF;
        f->flags |= FL_ERR;
        return EOF;
    }
    if (f->flags & FL_LASTWRITE) {
        if (flush_write(f) == EOF) {
            return EOF;
        }
        f->flags &= ~FL_LASTWRITE;
    }
    if (!(f->flags & FL_BUFSET)) {
        choose_buffering(f);
    }
    if (f == stdin) {
        fflush(stdout); /* a prompt must be visible before the program waits */
    }
    unsigned char *target = f->buffer ? f->buffer : &f->one;
    size_t room = f->buffer ? f->size : 1;
    ssize_t n = read(f->fd, target, room);
    if (n < 0) {
        f->flags |= FL_ERR;
        return EOF;
    }
    if (n == 0) {
        f->flags |= FL_EOF;
        return EOF;
    }
    if (!f->buffer) {
        f->buffer = &f->one; /* unbuffered input is read a byte at a time */
        f->size = 1;
    }
    f->rpos = 0;
    f->rlen = (size_t)n;
    return 0;
}

static void mark_byte_oriented(FILE *f)
{
    if (f->orientation == 0) {
        f->orientation = -1;
    }
}

int getc_unlocked(FILE *f)
{
    mark_byte_oriented(f);
    if (f->unget_len) {
        return f->unget[--f->unget_len];
    }
    if (f->rpos >= f->rlen && fill_read(f) == EOF) {
        return EOF;
    }
    return f->buffer[f->rpos++];
}

int getchar_unlocked(void)
{
    return getc_unlocked(stdin);
}

int fgetc(FILE *f)
{
    __rlock(&f->lock);
    int c = getc_unlocked(f);
    __runlock(&f->lock);
    return c;
}

int getc(FILE *f)
{
    return fgetc(f);
}

int getchar(void)
{
    return fgetc(stdin);
}

static int ungetc_nolock(int c, FILE *f)
{
    if (c == EOF || f->unget_len == sizeof f->unget) {
        return EOF;
    }
    f->unget[f->unget_len++] = (unsigned char)c;
    f->flags &= ~FL_EOF;
    return c;
}

int ungetc(int c, FILE *f)
{
    __rlock(&f->lock);
    int result = ungetc_nolock(c, f);
    __runlock(&f->lock);
    return result;
}

wint_t ungetwc(wint_t character, FILE *stream)
{
    if (!stream || character == WEOF) {
        return WEOF;
    }
    char encoded[4];
    size_t width = wcrtomb(encoded, (wchar_t)character, NULL);
    if (width == (size_t)-1) {
        return WEOF;
    }
    __rlock(&stream->lock);
    if (fwide(stream, 1) < 0 || width > sizeof stream->unget - stream->unget_len) {
        __runlock(&stream->lock);
        return WEOF;
    }
    /* The pushback stack is LIFO, so store the continuation bytes first and
     * the lead byte last: the next byte read is the start of the character. */
    for (size_t i = width; i != 0; i--) {
        stream->unget[stream->unget_len++] = (unsigned char)encoded[i - 1];
    }
    stream->flags &= ~FL_EOF;
    __runlock(&stream->lock);
    return character;
}

char *fgets(char *buffer, int size, FILE *f)
{
    if (size <= 0) {
        return NULL;
    }
    __rlock(&f->lock);
    int i = 0;
    while (i < size - 1) {
        int c = getc_unlocked(f);
        if (c == EOF) {
            break;
        }
        buffer[i++] = (char)c;
        if (c == '\n') {
            break;
        }
    }
    __runlock(&f->lock);
    if (i == 0) {
        return NULL;
    }
    buffer[i] = 0;
    return buffer;
}

ssize_t getdelim(char **line, size_t *capacity, int delimiter, FILE *f)
{
    if (!line || !capacity) {
        errno = EINVAL;
        return -1;
    }
    size_t length = 0;
    ssize_t result = -1;
    __rlock(&f->lock);
    for (;;) {
        int c = getc_unlocked(f);
        if (c == EOF) {
            if (length == 0 || ferror(f)) {
                goto done;
            }
            break;
        }
        if (length + 2 > *capacity) {
            size_t wanted = *capacity ? *capacity * 2 : 128;
            char *grown = realloc(*line, wanted);
            if (!grown) {
                goto done;
            }
            *line = grown;
            *capacity = wanted;
        }
        (*line)[length++] = (char)c;
        if (c == delimiter) {
            break;
        }
    }
    (*line)[length] = 0;
    result = (ssize_t)length;
done:
    __runlock(&f->lock);
    return result;
}

ssize_t getline(char **line, size_t *capacity, FILE *f)
{
    return getdelim(line, capacity, '\n', f);
}

static size_t fread_nolock(void *buffer, size_t size, size_t count, FILE *f)
{
    size_t total;
    if (size == 0 || count == 0 || __builtin_mul_overflow(size, count, &total)) {
        return 0;
    }
    unsigned char *out = buffer;
    size_t done = 0;
    while (f->unget_len && done < total) {
        out[done++] = f->unget[--f->unget_len];
    }
    while (done < total) {
        if (f->rpos < f->rlen) {
            size_t n = f->rlen - f->rpos;
            if (n > total - done) {
                n = total - done;
            }
            memcpy(out + done, f->buffer + f->rpos, n);
            f->rpos += n;
            done += n;
        } else if (f->buffer && total - done >= f->size && !(f->flags & FL_LASTWRITE) && (f->flags & FL_READ)) {
            /* A large request bypasses the buffer. */
            ssize_t n = read(f->fd, out + done, total - done);
            if (n < 0) {
                f->flags |= FL_ERR;
                break;
            }
            if (n == 0) {
                f->flags |= FL_EOF;
                break;
            }
            done += (size_t)n;
        } else if (fill_read(f) == EOF) {
            break;
        }
    }
    return done / size;
}

size_t fread(void *buffer, size_t size, size_t count, FILE *f)
{
    /* Orientation is part of the stream state. Setting it before taking the
     * lock raced a concurrent fwide/fgetwc and could turn a wide stream into a
     * byte stream while another thread was decoding a character. */
    __rlock(&f->lock);
    mark_byte_oriented(f);
    size_t result = fread_nolock(buffer, size, count, f);
    __runlock(&f->lock);
    return result;
}

int putc_unlocked(int c, FILE *f)
{
    mark_byte_oriented(f);
    if (prepare_write(f) == EOF) {
        return EOF;
    }
    unsigned char byte = (unsigned char)c;
    if (f->flags & FL_UNBUF) {
        return write_all(f->fd, &byte, 1) < 0 ? (f->flags |= FL_ERR, EOF) : byte;
    }
    if (f->wlen == f->size && flush_write(f) == EOF) {
        return EOF;
    }
    f->buffer[f->wlen++] = byte;
    if (byte == '\n' && (f->flags & FL_LINE) && flush_write(f) == EOF) {
        return EOF;
    }
    return byte;
}

int putchar_unlocked(int c)
{
    return putc_unlocked(c, stdout);
}

int fputc(int c, FILE *f)
{
    __rlock(&f->lock);
    int result = putc_unlocked(c, f);
    __runlock(&f->lock);
    return result;
}

int putc(int c, FILE *f)
{
    return fputc(c, f);
}

int putchar(int c)
{
    return fputc(c, stdout);
}

static size_t fwrite_nolock(const void *buffer, size_t size, size_t count, FILE *f)
{
    size_t total;
    if (size == 0 || count == 0 || __builtin_mul_overflow(size, count, &total)) {
        return 0;
    }
    if (prepare_write(f) == EOF) {
        return 0;
    }
    const unsigned char *p = buffer;
    size_t left = total;
    if (f->flags & FL_UNBUF) {
        if (write_all(f->fd, p, left) < 0) {
            f->flags |= FL_ERR;
            return 0;
        }
        return count;
    }
    int has_newline = (f->flags & FL_LINE) && memchr(p, '\n', total) != NULL;
    while (left > 0) {
        if (f->wlen == f->size && flush_write(f) == EOF) {
            break;
        }
        if (f->wlen == 0 && left >= f->size) {
            if (write_all(f->fd, p, left) < 0) {
                f->flags |= FL_ERR;
                break;
            }
            left = 0;
            break;
        }
        size_t n = f->size - f->wlen;
        if (n > left) {
            n = left;
        }
        memcpy(f->buffer + f->wlen, p, n);
        f->wlen += n;
        p += n;
        left -= n;
    }
    if (left == 0 && has_newline) {
        flush_write(f);
    }
    return (total - left) / size;
}

size_t fwrite(const void *buffer, size_t size, size_t count, FILE *f)
{
    __rlock(&f->lock);
    mark_byte_oriented(f);
    size_t result = fwrite_nolock(buffer, size, count, f);
    __runlock(&f->lock);
    return result;
}

int fputs(const char *text, FILE *f)
{
    size_t n = strlen(text);
    return fwrite(text, 1, n, f) == n ? 0 : EOF;
}

/* The text and its newline are one unit: no other thread's output lands between them. */
int puts(const char *text)
{
    flockfile(stdout);
    int result = fputs(text, stdout) == EOF || putc_unlocked('\n', stdout) == EOF ? EOF : 0;
    funlockfile(stdout);
    return result;
}

static int fflush_nolock(FILE *f)
{
    if (f->flags & FL_LASTWRITE) {
        return flush_write(f);
    }
    discard_read_ahead(f);
    return 0;
}

/* Flushes one stream. With a timeout (the exit path) a stream whose lock is
 * held by another thread for that long is skipped, so a thread blocked in a
 * read on one stream cannot keep the process from ending. */
static int flush_stream(FILE *f, long timeout_ms)
{
    if (timeout_ms < 0) {
        __rlock(&f->lock);
    } else if (__rlock_timed(&f->lock, timeout_ms) != 0) {
        return 0;
    }
    int result = fflush_nolock(f);
    __runlock(&f->lock);
    return result;
}

static int flush_everything(long timeout_ms)
{
    int status = flush_stream(stdout, timeout_ms) == EOF ? EOF : 0;
    __lock(&streams_lock);
    for (FILE *s = open_streams; s; s = s->next) {
        if (flush_stream(s, timeout_ms) == EOF) {
            status = EOF;
        }
    }
    __unlock(&streams_lock);
    return status;
}

int fflush(FILE *f)
{
    if (!f) {
        return flush_everything(-1);
    }
    return flush_stream(f, -1);
}

void __stdio_flush_all(void)
{
    flush_everything(200);
}

static int parse_mode(const char *mode, int *flags, unsigned *stream_flags)
{
    int plus = strchr(mode, '+') != NULL;
    switch (mode[0]) {
    case 'r':
        *flags = plus ? O_RDWR : O_RDONLY;
        *stream_flags = FL_READ | (plus ? FL_WRITE : 0);
        break;
    case 'w':
        *flags = (plus ? O_RDWR : O_WRONLY) | O_CREAT | O_TRUNC;
        *stream_flags = FL_WRITE | (plus ? FL_READ : 0);
        break;
    case 'a':
        *flags = (plus ? O_RDWR : O_WRONLY) | O_CREAT | O_APPEND;
        *stream_flags = FL_WRITE | (plus ? FL_READ : 0);
        break;
    default:
        errno = EINVAL;
        return -1;
    }
    if (strchr(mode, 'x')) {
        *flags |= O_EXCL;
    }
    return 0;
}

static FILE *attach(int fd, unsigned stream_flags)
{
    FILE *f = calloc(1, sizeof *f);
    if (!f) {
        return NULL;
    }
    f->fd = fd;
    f->flags = stream_flags;
    f->unget_len = 0;
    __lock(&streams_lock);
    f->next = open_streams;
    open_streams = f;
    __unlock(&streams_lock);
    return f;
}

FILE *fopen(const char *path, const char *mode)
{
    int flags;
    unsigned stream_flags;
    if (parse_mode(mode, &flags, &stream_flags) < 0) {
        return NULL;
    }
    int fd = open(path, flags);
    if (fd < 0) {
        return NULL;
    }
    FILE *f = attach(fd, stream_flags);
    if (!f) {
        close(fd);
    }
    return f;
}

FILE *fdopen(int fd, const char *mode)
{
    int flags;
    unsigned stream_flags;
    if (parse_mode(mode, &flags, &stream_flags) < 0) {
        return NULL;
    }
    return attach(fd, stream_flags);
}

FILE *freopen(const char *path, const char *mode, FILE *f)
{
    int flags;
    unsigned stream_flags;
    if (parse_mode(mode, &flags, &stream_flags) < 0) {
        return NULL;
    }
    __rlock(&f->lock);
    fflush_nolock(f);
    int fd = open(path, flags);
    if (fd < 0) {
        __runlock(&f->lock);
        return NULL;
    }
    if (f->fd <= 2) {
        dup2(fd, f->fd); /* keep the standard descriptor numbers stable */
        close(fd);
        fd = f->fd;
    } else {
        close(f->fd);
    }
    f->fd = fd;
    f->flags = (f->flags & (FL_STATIC | FL_OWNBUF)) | stream_flags | (f->flags & FL_UNBUF) | FL_BUFSET;
    f->rpos = f->rlen = f->wlen = 0;
    f->unget_len = 0;
    f->orientation = 0;
    __runlock(&f->lock);
    return f;
}

/* The stream leaves the list before it is flushed and closed, so a concurrent
 * fflush(NULL) can no longer reach it. Lock order: list, then stream. */
int fclose(FILE *f)
{
    int listed = !(f->flags & FL_STATIC);
    if (listed) {
        __lock(&streams_lock);
    }
    __rlock(&f->lock);
    if (listed) {
        for (FILE **link = &open_streams; *link; link = &(*link)->next) {
            if (*link == f) {
                *link = f->next;
                break;
            }
        }
        __unlock(&streams_lock);
    }
    int status = fflush_nolock(f);
    if (close(f->fd) < 0) {
        status = EOF;
    }
    if (f->flags & FL_OWNBUF) {
        free(f->buffer);
    }
    __runlock(&f->lock);
    if (listed) {
        free(f);
    }
    return status;
}

static int fseek_nolock(FILE *f, long offset, int whence)
{
    if (f->flags & FL_LASTWRITE) {
        if (flush_write(f) == EOF) {
            return -1;
        }
    } else if (whence == SEEK_CUR) {
        offset -= (long)(f->rlen - f->rpos) + (long)f->unget_len;
    }
    f->rpos = f->rlen = 0;
    f->unget_len = 0;
    if (lseek(f->fd, offset, whence) < 0) {
        return -1;
    }
    f->flags &= ~FL_EOF;
    return 0;
}

int fseek(FILE *f, long offset, int whence)
{
    __rlock(&f->lock);
    int result = fseek_nolock(f, offset, whence);
    __runlock(&f->lock);
    return result;
}

long ftell(FILE *f)
{
    __rlock(&f->lock);
    long result = -1;
    off_t position = lseek(f->fd, 0, SEEK_CUR);
    if (position >= 0) {
        if (f->flags & FL_LASTWRITE) {
            position += (off_t)f->wlen;
        } else {
            position -= (off_t)(f->rlen - f->rpos) + (off_t)f->unget_len;
        }
        result = (long)position;
    }
    __runlock(&f->lock);
    return result;
}

int fseeko(FILE *f, off_t offset, int whence)
{
    return fseek(f, (long)offset, whence);
}

off_t ftello(FILE *f)
{
    return (off_t)ftell(f);
}

void rewind(FILE *f)
{
    __rlock(&f->lock);
    fseek_nolock(f, 0, SEEK_SET);
    f->flags &= ~FL_ERR;
    __runlock(&f->lock);
}

int fgetpos(FILE *f, fpos_t *position)
{
    long at = ftell(f);
    if (at < 0) {
        return -1;
    }
    *position = at;
    return 0;
}

int fsetpos(FILE *f, const fpos_t *position)
{
    return fseek(f, *position, SEEK_SET);
}

int feof(FILE *f)
{
    return (f->flags & FL_EOF) != 0;
}

int ferror(FILE *f)
{
    return (f->flags & FL_ERR) != 0;
}

void clearerr(FILE *f)
{
    __rlock(&f->lock);
    f->flags &= ~(FL_EOF | FL_ERR);
    __runlock(&f->lock);
}

int fileno(FILE *f)
{
    return f->fd;
}

static int setvbuf_nolock(FILE *f, char *buffer, int mode, size_t size)
{
    if ((f->flags & FL_BUFSET) && (f->wlen || f->rlen)) {
        return -1; /* too late: I/O has already happened */
    }
    if (f->flags & FL_OWNBUF) {
        free(f->buffer);
        f->flags &= ~FL_OWNBUF;
    }
    f->buffer = NULL;
    f->size = 0;
    f->flags = (f->flags & ~(FL_LINE | FL_UNBUF)) | FL_BUFSET;
    if (mode == _IONBF) {
        f->flags |= FL_UNBUF;
        return 0;
    }
    if (mode != _IOFBF && mode != _IOLBF) {
        return -1;
    }
    if (!buffer) {
        buffer = malloc(size ? size : BUFSIZ);
        if (!buffer) {
            f->flags |= FL_UNBUF;
            return -1;
        }
        f->flags |= FL_OWNBUF;
        size = size ? size : BUFSIZ;
    }
    f->buffer = (unsigned char *)buffer;
    f->size = size;
    if (mode == _IOLBF) {
        f->flags |= FL_LINE;
    }
    return 0;
}

int setvbuf(FILE *f, char *buffer, int mode, size_t size)
{
    __rlock(&f->lock);
    int result = setvbuf_nolock(f, buffer, mode, size);
    __runlock(&f->lock);
    return result;
}

void setbuf(FILE *f, char *buffer)
{
    setvbuf(f, buffer, buffer ? _IOFBF : _IONBF, BUFSIZ);
}

void perror(const char *prefix)
{
    if (prefix && *prefix) {
        fprintf(stderr, "%s: %s\n", prefix, strerror(errno));
    } else {
        fprintf(stderr, "%s\n", strerror(errno));
    }
}

/* ---- formatted output ---- */

static void put_stream(void *context, const char *text, size_t length)
{
    fwrite_nolock(text, 1, length, context); /* the caller (vfprintf) holds the stream's lock */
}

struct bounded {
    char *buffer;
    size_t size, length;
};

static void put_bounded(void *context, const char *text, size_t length)
{
    struct bounded *b = context;
    if (b->length < b->size) {
        size_t room = b->size - b->length;
        memcpy(b->buffer + b->length, text, length < room ? length : room);
    }
    b->length += length;
}

int vsnprintf(char *restrict buffer, size_t size, const char *restrict format, va_list arguments)
{
    struct bounded b = {buffer, size > 0 ? size - 1 : 0, 0};
    int total = __format(put_bounded, &b, format, arguments);
    if (size > 0) {
        buffer[b.length < size - 1 ? b.length : size - 1] = 0;
    }
    return total;
}

int vsprintf(char *restrict buffer, const char *restrict format, va_list arguments)
{
    return vsnprintf(buffer, (size_t)INT_MAX, format, arguments);
}

int snprintf(char *restrict buffer, size_t size, const char *restrict format, ...)
{
    va_list arguments;
    va_start(arguments, format);
    int result = vsnprintf(buffer, size, format, arguments);
    va_end(arguments);
    return result;
}

int sprintf(char *restrict buffer, const char *restrict format, ...)
{
    va_list arguments;
    va_start(arguments, format);
    int result = vsnprintf(buffer, (size_t)INT_MAX, format, arguments);
    va_end(arguments);
    return result;
}

static int vfprintf_nolock(FILE *restrict f, const char *restrict format, va_list arguments)
{
    if (!(f->flags & FL_UNBUF)) {
        return __format(put_stream, f, format, arguments);
    }
    /* An unbuffered stream gets the whole message in one write, so a line is
     * never split between several system calls. */
    char fixed[512];
    va_list copy;
    va_copy(copy, arguments);
    int length = vsnprintf(fixed, sizeof fixed, format, copy);
    va_end(copy);
    if (length < (int)sizeof fixed) {
        return fwrite_nolock(fixed, 1, (size_t)length, f) == (size_t)length ? length : -1;
    }
    char *big = malloc((size_t)length + 1);
    if (!big) {
        return -1;
    }
    vsnprintf(big, (size_t)length + 1, format, arguments);
    int result = fwrite_nolock(big, 1, (size_t)length, f) == (size_t)length ? length : -1;
    free(big);
    return result;
}

/* The whole call is one unit: another thread's output never lands inside it. */
int vfprintf(FILE *restrict f, const char *restrict format, va_list arguments)
{
    __rlock(&f->lock);
    int result = vfprintf_nolock(f, format, arguments);
    __runlock(&f->lock);
    return result;
}

int vprintf(const char *restrict format, va_list arguments)
{
    return vfprintf(stdout, format, arguments);
}

int fprintf(FILE *restrict f, const char *restrict format, ...)
{
    va_list arguments;
    va_start(arguments, format);
    int result = vfprintf(f, format, arguments);
    va_end(arguments);
    return result;
}

int printf(const char *restrict format, ...)
{
    va_list arguments;
    va_start(arguments, format);
    int result = vfprintf(stdout, format, arguments);
    va_end(arguments);
    return result;
}

int vdprintf(int fd, const char *restrict format, va_list arguments)
{
    char fixed[512];
    va_list copy;
    va_copy(copy, arguments);
    int length = vsnprintf(fixed, sizeof fixed, format, copy);
    va_end(copy);
    if (length < (int)sizeof fixed) {
        return write_all(fd, fixed, (size_t)length) < 0 ? -1 : length;
    }
    char *big = malloc((size_t)length + 1);
    if (!big) {
        return -1;
    }
    vsnprintf(big, (size_t)length + 1, format, arguments);
    int result = write_all(fd, big, (size_t)length) < 0 ? -1 : length;
    free(big);
    return result;
}

int dprintf(int fd, const char *restrict format, ...)
{
    va_list arguments;
    va_start(arguments, format);
    int result = vdprintf(fd, format, arguments);
    va_end(arguments);
    return result;
}

/* ---- formatted input ---- */

static int get_stream(void *context)
{
    return getc_unlocked(context); /* vfscanf holds the stream's lock */
}

static void unget_stream(void *context, int c)
{
    ungetc_nolock(c, context);
}

struct text_source {
    const char *position;
};

static int get_text(void *context)
{
    struct text_source *t = context;
    return *t->position ? (unsigned char)*t->position++ : EOF;
}

static void unget_text(void *context, int c)
{
    (void)c;
    ((struct text_source *)context)->position--;
}

int vfscanf(FILE *restrict f, const char *restrict format, va_list arguments)
{
    struct __scan_source source = {get_stream, unget_stream, f};
    __rlock(&f->lock);
    int result = __scan(&source, format, arguments);
    __runlock(&f->lock);
    return result;
}

int vsscanf(const char *restrict text, const char *restrict format, va_list arguments)
{
    struct text_source t = {text};
    struct __scan_source source = {get_text, unget_text, &t};
    return __scan(&source, format, arguments);
}

int vscanf(const char *restrict format, va_list arguments)
{
    return vfscanf(stdin, format, arguments);
}

int fscanf(FILE *restrict f, const char *restrict format, ...)
{
    va_list arguments;
    va_start(arguments, format);
    int result = vfscanf(f, format, arguments);
    va_end(arguments);
    return result;
}

int scanf(const char *restrict format, ...)
{
    va_list arguments;
    va_start(arguments, format);
    int result = vfscanf(stdin, format, arguments);
    va_end(arguments);
    return result;
}

int sscanf(const char *restrict text, const char *restrict format, ...)
{
    va_list arguments;
    va_start(arguments, format);
    int result = vsscanf(text, format, arguments);
    va_end(arguments);
    return result;
}
