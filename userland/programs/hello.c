/* The smallest meaningful C program: standard output through printf. */
#include <stdio.h>

int main(int argc, char **argv)
{
    printf("Hello from C on TigerOS! argc=%d argv0=%s\n", argc, argv[0]);
    return 0;
}
