/* Prints what the kernel passed: arguments, one environment variable, the
 * working directory and the ABI description. */
#include <stdio.h>
#include <stdlib.h>
#include <tiger/tiger.h>
#include <unistd.h>

int main(int argc, char **argv)
{
    printf("argc=%d\n", argc);
    for (int i = 0; i < argc; i++) {
        printf("argv[%d]=[%s]\n", i, argv[i]);
    }
    printf("argv[argc]=%s\n", argv[argc] == NULL ? "NULL" : "not-null");
    const char *value = getenv("TIGER_TEST");
    printf("TIGER_TEST=[%s]\n", value ? value : "(unset)");
    int count = 0;
    for (char **e = environ; *e; e++) {
        count++;
    }
    printf("environ=%d\n", count);
    char cwd[256];
    printf("cwd=[%s]\n", getcwd(cwd, sizeof cwd) ? cwd : "(error)");
    struct tiger_abi_info info;
    if (tiger_abi_info(&info) == 0) {
        printf("abi=%lu.%lu features=0x%lx\n", (unsigned long)info.major, (unsigned long)info.minor, (unsigned long)info.features);
    }
    return 0;
}
