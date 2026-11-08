/* Writes N bytes of a deterministic pattern (byte i is 'a' + i % 26) to
 * standard output, so a reader can verify every byte of a large pipe transfer. */
#include <stdlib.h>
#include <unistd.h>

int main(int argc, char **argv)
{
    long total = argc > 1 ? atol(argv[1]) : 0;
    char buffer[1500];
    long position = 0;
    while (position < total) {
        long n = total - position < (long)sizeof buffer ? total - position : (long)sizeof buffer;
        for (long i = 0; i < n; i++) {
            buffer[i] = (char)('a' + (position + i) % 26);
        }
        for (long done = 0; done < n;) {
            ssize_t w = write(1, buffer + done, (size_t)(n - done));
            if (w < 0) {
                return 2;
            }
            done += w;
        }
        position += n;
    }
    return 0;
}
