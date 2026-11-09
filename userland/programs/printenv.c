/* Prints the value of each environment variable named on the command line, or
 * every variable when none is named. Shows what the Terminal passed down. */
#include <stdio.h>
#include <stdlib.h>

extern char **environ;

int main(int argc, char **argv)
{
    if (argc < 2) {
        for (char **e = environ; e && *e; e++) {
            printf("%s\n", *e);
        }
        return 0;
    }
    int status = 0;
    for (int i = 1; i < argc; i++) {
        const char *value = getenv(argv[i]);
        if (value) {
            printf("%s\n", value);
        } else {
            status = 1;
        }
    }
    return status;
}
