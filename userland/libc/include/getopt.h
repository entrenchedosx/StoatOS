#ifndef _GETOPT_H
#define _GETOPT_H

#include <stoat/cdefs.h>
__BEGIN_DECLS

/* Long options, as GNU getopt_long defines them. StoatOS has no symbolic
 * links, no locale and one user, but the option parser itself is ordinary
 * argument handling and portable programs expect it. */

struct option {
    const char *name;
    /* no_argument, required_argument or optional_argument. */
    int has_arg;
    /* When non-NULL, getopt_long stores `val` there and returns 0. */
    int *flag;
    int val;
};

#define no_argument 0
#define required_argument 1
#define optional_argument 2

extern char *optarg;
extern int optind, opterr, optopt;

int getopt_long(int argc, char *const argv[], const char *options, const struct option *long_options, int *index);
int getopt_long_only(int argc, char *const argv[], const char *options, const struct option *long_options, int *index);

__END_DECLS

#endif
