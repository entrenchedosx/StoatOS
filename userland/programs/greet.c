/* An interactive program: prompts for a name on the Terminal, reads the line the
 * user types, greets them, then keeps answering until end of input (Ctrl+D).
 * It proves that standard input is the keyboard, not only a file or pipe. */
#include <stdio.h>
#include <string.h>

int main(void)
{
    char name[64];
    int greeted = 0;
    for (;;) {
        printf("What is your name? ");
        if (!fgets(name, sizeof name, stdin)) {
            printf("\nGoodbye after %d greeting(s).\n", greeted);
            return 0;
        }
        name[strcspn(name, "\r\n")] = 0;
        if (name[0] == 0) {
            printf("Please type a name.\n");
            continue;
        }
        printf("Hello, %s! Welcome to TigerOS.\n", name);
        greeted++;
        if (strcmp(name, "quit") == 0) {
            return 3;
        }
    }
}
