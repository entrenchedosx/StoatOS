/* Reads one line from standard input and reports it. When standard input is the
 * console this blocks until another process delivers input to it. */
#include <stdio.h>
#include <string.h>

int main(void)
{
    char line[128];
    if (!fgets(line, sizeof line, stdin)) {
        printf("got:EOF\n");
        return 1;
    }
    line[strcspn(line, "\n")] = 0;
    printf("got:[%s]\n", line);
    return 0;
}
