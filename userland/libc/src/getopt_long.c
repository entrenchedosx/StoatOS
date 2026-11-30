/* getopt_long: GNU-style long options on top of the short-option getopt in
 * misc.c. Long options are separate arguments ("--name", "--name=value",
 * "--name value"), so the short parser's own position within an argument is
 * undisturbed. A unique prefix matches; an exact match always wins. */

#include "internal.h"
#include <getopt.h>
#include <stdio.h>
#include <string.h>
#include <unistd.h>

static const struct option *long_match(const struct option *options, const char *name, size_t length)
{
    const struct option *prefix = NULL;
    int prefixes = 0;
    for (const struct option *option = options; option->name != NULL; option++) {
        size_t option_length = strlen(option->name);
        if (option_length == length && memcmp(option->name, name, length) == 0) {
            return option;
        }
        if (option_length > length && memcmp(option->name, name, length) == 0) {
            prefix = option;
            prefixes++;
        }
    }
    return prefixes == 1 ? prefix : NULL;
}

static int long_index(const struct option *options, const struct option *wanted)
{
    int index = 0;
    for (const struct option *option = options; option->name != NULL; option++, index++) {
        if (option == wanted) {
            return index;
        }
    }
    return -1;
}

/* Handles one long option. `name` points just past the dashes and `optind`
 * still names the argument being consumed. */
static int handle_long(int argc, char *const argv[], const char *options, const struct option *long_options, int *index,
                       const char *name)
{
    const char *equals = strchr(name, '=');
    size_t length = equals != NULL ? (size_t)(equals - name) : strlen(name);
    const struct option *option = long_match(long_options, name, length);
    if (option == NULL) {
        optopt = 0;
        if (opterr) {
            fprintf(stderr, "%s: unrecognized option '-%.*s'\n", argv[0], (int)(strlen(name) + 1), name - 1);
        }
        optind++;
        return '?';
    }
    if (index != NULL) {
        *index = long_index(long_options, option);
    }

    if (option->has_arg == no_argument) {
        if (equals != NULL) {
            if (opterr) {
                fprintf(stderr, "%s: option '--%s' doesn't allow an argument\n", argv[0], option->name);
            }
            optind++;
            return '?';
        }
        optind++;
    } else if (option->has_arg == required_argument) {
        if (equals != NULL) {
            optarg = (char *)(equals + 1);
        } else if (optind + 1 < argc) {
            optarg = argv[++optind];
        } else {
            optind++;
            optopt = option->val;
            if (opterr) {
                fprintf(stderr, "%s: option '--%s' requires an argument\n", argv[0], option->name);
            }
            return options[0] == ':' ? ':' : '?';
        }
        optind++;
    } else {
        /* optional_argument: an argument may only be attached with '='. */
        optarg = equals != NULL ? (char *)(equals + 1) : NULL;
        optind++;
    }

    if (option->flag != NULL) {
        *option->flag = option->val;
        return 0;
    }
    return option->val;
}

int getopt_long(int argc, char *const argv[], const char *options, const struct option *long_options, int *index)
{
    if (index != NULL) {
        *index = -1;
    }
    if (optind >= argc) {
        return -1;
    }
    const char *argument = argv[optind];
    if (argument[0] != '-' || argument[1] == '\0') {
        return -1;
    }
    if (argument[1] != '-') {
        return getopt(argc, argv, options);
    }
    if (argument[2] == '\0') {
        optind++;
        return -1;
    }
    return handle_long(argc, argv, options, long_options, index, argument + 2);
}

/* The `_only` variant accepts "-name" as a long option when it names one, and
 * otherwise falls back to the ordinary short-option parser. */
int getopt_long_only(int argc, char *const argv[], const char *options, const struct option *long_options, int *index)
{
    if (index != NULL) {
        *index = -1;
    }
    if (optind < argc) {
        const char *argument = argv[optind];
        if (argument[0] == '-' && argument[1] != '\0' && argument[1] != '-') {
            const char *name = argument + 1;
            const char *equals = strchr(name, '=');
            size_t length = equals != NULL ? (size_t)(equals - name) : strlen(name);
            if (long_match(long_options, name, length) != NULL) {
                return handle_long(argc, argv, options, long_options, index, name);
            }
        }
    }
    return getopt_long(argc, argv, options, long_options, index);
}
