/* Copies standard input to standard output in upper case, until end of file.
 * Used to prove that pipes and redirection move real data between processes. */
#include <ctype.h>
#include <unistd.h>

int main(void)
{
    char buffer[1000];
    ssize_t n;
    while ((n = read(0, buffer, sizeof buffer)) > 0) {
        for (ssize_t i = 0; i < n; i++) {
            buffer[i] = (char)toupper((unsigned char)buffer[i]);
        }
        for (ssize_t done = 0; done < n;) {
            ssize_t w = write(1, buffer + done, (size_t)(n - done));
            if (w < 0) {
                return 2;
            }
            done += w;
        }
    }
    return n < 0 ? 1 : 0;
}
