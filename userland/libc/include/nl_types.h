#ifndef _NL_TYPES_H
#define _NL_TYPES_H

#include <tiger/cdefs.h>
__BEGIN_DECLS

typedef int nl_catd;

#define NL_SETD 1
#define NL_CAT_LOCALE 1

nl_catd catopen(const char *name, int flag);
char *catgets(nl_catd catalog, int set, int message, const char *fallback);
int catclose(nl_catd catalog);

__END_DECLS

#endif
