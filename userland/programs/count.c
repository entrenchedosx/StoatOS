/* Counts the bytes and lines of standard input and verifies the pattern that
 * `gen` produces; prints "bytes=N lines=M pattern=ok|bad". */
#include <stdio.h>
#include <unistd.h>

int main(void)
{
    char buffer[2000];
    long bytes = 0, lines = 0;
    int pattern_ok = 1;
    ssize_t n;
    while ((n = read(0, buffer, sizeof buffer)) > 0) {
        for (ssize_t i = 0; i < n; i++) {
            if (buffer[i] == '\n') {
                lines++;
            }
            if (buffer[i] != (char)('a' + (bytes + i) % 26) && buffer[i] != '\n') {
                pattern_ok = 0;
            }
        }
        bytes += n;
    }
    printf("bytes=%ld lines=%ld pattern=%s\n", bytes, lines, pattern_ok ? "ok" : "bad");
    return n < 0 ? 1 : 0;
}
