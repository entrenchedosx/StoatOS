/* <string.h> and <strings.h>. The block functions use string instructions
 * directly so the compiler cannot turn their loops back into calls to
 * themselves. */
#include <stdlib.h>
#include <string.h>

void *memcpy(void *restrict destination, const void *restrict source, size_t count)
{
    void *result = destination;
    __asm__ volatile("rep movsb" : "+D"(destination), "+S"(source), "+c"(count) : : "memory");
    return result;
}

void *memmove(void *destination, const void *source, size_t count)
{
    unsigned char *to = destination;
    const unsigned char *from = source;
    if (to == from || count == 0) {
        return destination;
    }
    if (to < from || to >= from + count) {
        return memcpy(destination, source, count);
    }
    /* Overlapping with the destination above the source: copy backwards. */
    to += count - 1;
    from += count - 1;
    __asm__ volatile("std\n\trep movsb\n\tcld" : "+D"(to), "+S"(from), "+c"(count) : : "memory");
    return destination;
}

void *memset(void *destination, int value, size_t count)
{
    void *result = destination;
    __asm__ volatile("rep stosb" : "+D"(destination), "+c"(count) : "a"(value) : "memory");
    return result;
}

int memcmp(const void *left, const void *right, size_t count)
{
    const unsigned char *a = left, *b = right;
    for (size_t i = 0; i < count; i++) {
        if (a[i] != b[i]) {
            return a[i] < b[i] ? -1 : 1;
        }
    }
    return 0;
}

void *memchr(const void *block, int value, size_t count)
{
    const unsigned char *p = block;
    for (size_t i = 0; i < count; i++) {
        if (p[i] == (unsigned char)value) {
            return (void *)(p + i);
        }
    }
    return NULL;
}

void *memrchr(const void *block, int value, size_t count)
{
    const unsigned char *p = block;
    while (count-- > 0) {
        if (p[count] == (unsigned char)value) {
            return (void *)(p + count);
        }
    }
    return NULL;
}

// The GNU extension third-party ports expect: the first occurrence of an
// arbitrary byte sequence (not just a NUL-terminated string) inside a buffer.
// An empty needle matches at the start of the haystack, as glibc and musl do.
void *memmem(const void *haystack, size_t haystack_len, const void *needle, size_t needle_len)
{
    const unsigned char *h = haystack;
    const unsigned char *n = needle;
    if (needle_len == 0) {
        return (void *)h;
    }
    if (haystack_len < needle_len) {
        return NULL;
    }
    for (size_t i = 0; i <= haystack_len - needle_len; i++) {
        if (h[i] == n[0] && memcmp(h + i, n, needle_len) == 0) {
            return (void *)(h + i);
        }
    }
    return NULL;
}

size_t strlen(const char *text)
{
    const char *p = text;
    while (*p) {
        p++;
    }
    return (size_t)(p - text);
}

size_t strnlen(const char *text, size_t limit)
{
    size_t n = 0;
    while (n < limit && text[n]) {
        n++;
    }
    return n;
}

int strcmp(const char *left, const char *right)
{
    while (*left && *left == *right) {
        left++;
        right++;
    }
    return (unsigned char)*left - (unsigned char)*right;
}

int strncmp(const char *left, const char *right, size_t count)
{
    for (size_t i = 0; i < count; i++) {
        unsigned char a = (unsigned char)left[i], b = (unsigned char)right[i];
        if (a != b) {
            return a - b;
        }
        if (a == 0) {
            break;
        }
    }
    return 0;
}

int strcoll(const char *left, const char *right)
{
    return strcmp(left, right);
}

char *strcpy(char *restrict destination, const char *restrict source)
{
    char *result = destination;
    while ((*destination++ = *source++)) {
    }
    return result;
}

char *strncpy(char *restrict destination, const char *restrict source, size_t count)
{
    size_t i = 0;
    for (; i < count && source[i]; i++) {
        destination[i] = source[i];
    }
    for (; i < count; i++) {
        destination[i] = 0;
    }
    return destination;
}

char *stpcpy(char *restrict destination, const char *restrict source)
{
    while ((*destination = *source++)) {
        destination++;
    }
    return destination;
}

size_t strlcpy(char *destination, const char *source, size_t size)
{
    size_t length = strlen(source);
    if (size > 0) {
        size_t n = length < size - 1 ? length : size - 1;
        memcpy(destination, source, n);
        destination[n] = 0;
    }
    return length;
}

size_t strlcat(char *destination, const char *source, size_t size)
{
    size_t have = strnlen(destination, size);
    if (have == size) {
        return size + strlen(source);
    }
    return have + strlcpy(destination + have, source, size - have);
}

char *strcat(char *restrict destination, const char *restrict source)
{
    strcpy(destination + strlen(destination), source);
    return destination;
}

char *strncat(char *restrict destination, const char *restrict source, size_t count)
{
    char *end = destination + strlen(destination);
    size_t i = 0;
    for (; i < count && source[i]; i++) {
        end[i] = source[i];
    }
    end[i] = 0;
    return destination;
}

char *strchr(const char *text, int value)
{
    for (;; text++) {
        if (*text == (char)value) {
            return (char *)text;
        }
        if (*text == 0) {
            return NULL;
        }
    }
}

char *strrchr(const char *text, int value)
{
    const char *found = NULL;
    for (;; text++) {
        if (*text == (char)value) {
            found = text;
        }
        if (*text == 0) {
            return (char *)found;
        }
    }
}

char *strstr(const char *haystack, const char *needle)
{
    size_t length = strlen(needle);
    if (length == 0) {
        return (char *)haystack;
    }
    for (; *haystack; haystack++) {
        if (*haystack == *needle && strncmp(haystack, needle, length) == 0) {
            return (char *)haystack;
        }
    }
    return NULL;
}

size_t strspn(const char *text, const char *accept)
{
    size_t n = 0;
    while (text[n] && strchr(accept, text[n])) {
        n++;
    }
    return n;
}

size_t strcspn(const char *text, const char *reject)
{
    size_t n = 0;
    while (text[n] && !strchr(reject, text[n])) {
        n++;
    }
    return n;
}

char *strpbrk(const char *text, const char *accept)
{
    text += strcspn(text, accept);
    return *text ? (char *)text : NULL;
}

char *strtok_r(char *restrict text, const char *restrict delimiters, char **restrict state)
{
    if (!text) {
        text = *state;
    }
    if (!text) {
        return NULL;
    }
    text += strspn(text, delimiters);
    if (*text == 0) {
        *state = NULL;
        return NULL;
    }
    char *end = text + strcspn(text, delimiters);
    if (*end) {
        *end++ = 0;
    }
    *state = *end ? end : NULL;
    return text;
}

char *strtok(char *restrict text, const char *restrict delimiters)
{
    static __thread char *state; /* each thread tokenises independently */
    return strtok_r(text, delimiters, &state);
}

char *strdup(const char *text)
{
    size_t size = strlen(text) + 1;
    char *copy = malloc(size);
    return copy ? memcpy(copy, text, size) : NULL;
}

char *strndup(const char *text, size_t limit)
{
    size_t length = strnlen(text, limit);
    char *copy = malloc(length + 1);
    if (!copy) {
        return NULL;
    }
    memcpy(copy, text, length);
    copy[length] = 0;
    return copy;
}

static int lower(int c)
{
    return c >= 'A' && c <= 'Z' ? c + ('a' - 'A') : c;
}

int strcasecmp(const char *left, const char *right)
{
    while (*left && lower((unsigned char)*left) == lower((unsigned char)*right)) {
        left++;
        right++;
    }
    return lower((unsigned char)*left) - lower((unsigned char)*right);
}

int strncasecmp(const char *left, const char *right, size_t count)
{
    for (size_t i = 0; i < count; i++) {
        int a = lower((unsigned char)left[i]), b = lower((unsigned char)right[i]);
        if (a != b) {
            return a - b;
        }
        if (a == 0) {
            break;
        }
    }
    return 0;
}

void bzero(void *destination, size_t count)
{
    memset(destination, 0, count);
}

int ffs(int value)
{
    return value ? __builtin_ctz((unsigned)value) + 1 : 0;
}
