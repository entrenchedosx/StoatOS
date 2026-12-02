#ifndef STOATOS_PWD_H
#define STOATOS_PWD_H

#include <sys/types.h>

struct passwd {
    char *pw_name;
    char *pw_passwd;
    uid_t pw_uid;
    gid_t pw_gid;
    char *pw_gecos;
    char *pw_dir;
    char *pw_shell;
};

struct passwd *getpwnam(const char *name);
struct passwd *getpwuid(uid_t uid);
/* StoatOS has no editable passwd file, but the fixed account view is
 * enumerable in the usual way. getpwent returns each entry once per
 * setpwent/endpwent cycle. */
void setpwent(void);
void endpwent(void);
struct passwd *getpwent(void);

#endif
