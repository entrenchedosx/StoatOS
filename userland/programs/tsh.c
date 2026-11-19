/*
 * tsh: the TigerOS script interpreter.
 *
 * A deliberately small shell language, not a Bash clone: blank lines and
 * comments, `echo`, `true`/`false`/`:`, and `exit [status]`. It is a real
 * interpreter of files, which is what shebang execution needs: the kernel
 * starts it with the script path as the first argument and the script is read
 * and executed here. `-x` traces each executed line to stderr.
 *
 * Unsupported commands are reported on stderr and set the status to 127, like a
 * shell that could not find the command. There is no variable expansion,
 * pipeline or redirection: none of that is claimed.
 */
// tiger-stack: 64
#include <errno.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

static int trace;

/* Executes one line. Returns 1 when the script must stop (exit). */
static int execute(char *line, int *status)
{
    char *arguments[16];
    int count = 0;
    char *state = NULL;
    for (char *token = strtok_r(line, " \t", &state); token && count < 16; token = strtok_r(NULL, " \t", &state)) {
        arguments[count++] = token;
    }
    if (count == 0) {
        return 0;
    }
    if (trace) {
        fprintf(stderr, "+");
        for (int i = 0; i < count; i++) {
            fprintf(stderr, " %s", arguments[i]);
        }
        fprintf(stderr, "\n");
    }
    if (strcmp(arguments[0], "echo") == 0) {
        for (int i = 1; i < count; i++) {
            printf("%s%s", i > 1 ? " " : "", arguments[i]);
        }
        printf("\n");
        fflush(stdout);
        *status = 0;
        return 0;
    }
    if (strcmp(arguments[0], "true") == 0 || strcmp(arguments[0], ":") == 0) {
        *status = 0;
        return 0;
    }
    if (strcmp(arguments[0], "false") == 0) {
        *status = 1;
        return 0;
    }
    if (strcmp(arguments[0], "exit") == 0) {
        *status = count > 1 ? atoi(arguments[1]) & 0xff : 0;
        return 1;
    }
    fprintf(stderr, "tsh: %s: command not found\n", arguments[0]);
    *status = 127;
    return 0;
}

int main(int argc, char **argv, char **envp)
{
    (void)envp;
    int index = 1;
    while (index < argc && argv[index][0] == '-' && argv[index][1] != 0) {
        if (strcmp(argv[index], "-x") == 0) {
            trace = 1;
        } else {
            fprintf(stderr, "tsh: unknown option %s\n", argv[index]);
            return 2;
        }
        index++;
    }
    if (index >= argc) {
        fprintf(stderr, "tsh: no script given\n");
        return 2;
    }
    const char *script = argv[index];
    FILE *file = fopen(script, "r");
    if (!file) {
        fprintf(stderr, "tsh: %s: %s\n", script, strerror(errno));
        return 127;
    }
    char line[512];
    int status = 0;
    while (fgets(line, sizeof line, file)) {
        char *text = line;
        while (*text == ' ' || *text == '\t') {
            text++;
        }
        if (*text == '#' || *text == '\n' || *text == '\r' || *text == 0) {
            continue;
        }
        size_t length = strlen(text);
        if (length && text[length - 1] == '\n') {
            text[--length] = 0;
        }
        if (length && text[length - 1] == '\r') {
            text[--length] = 0;
        }
        if (execute(text, &status)) {
            break;
        }
    }
    fclose(file);
    return status;
}
