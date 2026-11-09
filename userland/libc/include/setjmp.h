#ifndef _SETJMP_H
#define _SETJMP_H

#include <tiger/cdefs.h>
__BEGIN_DECLS

/* rbx, rbp, r12-r15, rsp and the resume address. Signal masks do not exist. */
typedef long jmp_buf[8];
typedef jmp_buf sigjmp_buf;

int setjmp(jmp_buf environment) __attribute__((returns_twice));
_Noreturn void longjmp(jmp_buf environment, int value);
int _setjmp(jmp_buf environment) __attribute__((returns_twice));
_Noreturn void _longjmp(jmp_buf environment, int value);
#define sigsetjmp(environment, save) setjmp(environment)
#define siglongjmp(environment, value) longjmp(environment, value)


__END_DECLS

#endif
