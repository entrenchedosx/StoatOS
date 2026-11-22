/*
 * `cc`: the installed TigerDev driver.
 *
 * The package's compiler and SDK live under
 * /home/tiger/Applications/org.tigeros.tigerdev. TinyCC finds its runtime
 * helper next to `-B` and its headers/libraries on the explicit search paths.
 * Startup objects are the one thing it only looks for in its compile-time
 * `/usr/lib`, so for a final link this driver supplies crt1.o/crti.o itself,
 * adds libc and libtcc1 explicitly, and disables TinyCC's default startup
 * sequence. That is the same job a conventional compiler driver performs.
 *
 * Compile-only modes (-c, -E, -S) and an explicit -nostdlib are passed through
 * unchanged and never receive startup objects. The driver adds no compilation
 * logic and cannot change what the compiler does with the user's arguments.
 */
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

#define TIGERDEV_ROOT "/home/tiger/Applications/org.tigeros.tigerdev"
#define TIGERDEV_TCC TIGERDEV_ROOT "/bin/tcc"

static int compile_only(const char *arg)
{
    return strcmp(arg, "-c") == 0 || strcmp(arg, "-E") == 0 ||
           strcmp(arg, "-S") == 0 || strcmp(arg, "-nostdlib") == 0;
}

int main(int argc, char **argv)
{
    char **args;
    int n = 0;
    int i;
    int link = 1;

    /* `cc --version` is the conventional spelling; TinyCC spells it `-v` and
     * prints its real version banner. */
    if (argc == 2 && strcmp(argv[1], "--version") == 0) {
        execl(TIGERDEV_TCC, "tcc", "-v", (char *)NULL);
        perror("cc");
        return 127;
    }

    for (i = 1; i < argc; i++) {
        if (compile_only(argv[i])) {
            link = 0;
        }
    }

    args = calloc((size_t)argc + 16, sizeof(char *));
    if (!args) {
        return 127;
    }
    args[n++] = TIGERDEV_TCC;
    args[n++] = "-B";
    args[n++] = TIGERDEV_ROOT "/lib";
    args[n++] = "-I";
    args[n++] = TIGERDEV_ROOT "/include";
    args[n++] = "-I";
    args[n++] = TIGERDEV_ROOT "/lib/tcc/include";
    args[n++] = "-L";
    args[n++] = TIGERDEV_ROOT "/lib";
    if (link) {
        args[n++] = "-nostdlib";
        args[n++] = TIGERDEV_ROOT "/lib/crt1.o";
        args[n++] = TIGERDEV_ROOT "/lib/crti.o";
    }
    for (i = 1; i < argc; i++) {
        args[n++] = strcmp(argv[i], "--version") == 0 ? "-v" : argv[i];
    }
    if (link) {
        args[n++] = "-lc";
        args[n++] = "-ltcc1";
        args[n++] = TIGERDEV_ROOT "/lib/crtn.o";
    }
    args[n] = NULL;
    execv(args[0], args);
    perror("cc");
    return 127;
}
