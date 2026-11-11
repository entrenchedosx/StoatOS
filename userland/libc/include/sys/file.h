#ifndef _SYS_FILE_H
#define _SYS_FILE_H

#include <tiger/cdefs.h>
__BEGIN_DECLS

/* POSIX advisory whole-file locking (flock) is not implemented: the kernel has
 * no record-lock state and no cross-process lock manager. The include exists so
 * software that merely includes <sys/file.h> compiles; calls would need a real
 * implementation rather than a success that locks nothing. */


__END_DECLS

#endif
