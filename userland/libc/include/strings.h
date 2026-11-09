#ifndef _STRINGS_H
#define _STRINGS_H

#include <tiger/cdefs.h>
__BEGIN_DECLS

#include <stddef.h>

int strcasecmp(const char *left, const char *right);
int strncasecmp(const char *left, const char *right, size_t count);
void bzero(void *destination, size_t count);
int ffs(int value);


__END_DECLS

#endif
