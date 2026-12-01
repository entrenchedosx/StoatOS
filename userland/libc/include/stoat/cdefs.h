#ifndef _STOAT_CDEFS_H
#define _STOAT_CDEFS_H

/* Lets the C headers be included from C++: C linkage, and `restrict` spelt as the
 * extension C++ compilers accept. */
#ifdef __cplusplus
#define __BEGIN_DECLS extern "C" {
#define __END_DECLS }
#ifndef restrict
#define restrict __restrict
#endif
#else
#define __BEGIN_DECLS
#define __END_DECLS
#endif

/* TinyCC 0.9.27 does not implement the C11 _Noreturn keyword. The declaration
 * without it is still correct; only the "does not return" diagnostic is lost. */
#if defined(__TINYC__) && !defined(_Noreturn)
#define _Noreturn
#endif

#endif
