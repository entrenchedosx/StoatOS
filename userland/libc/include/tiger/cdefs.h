#ifndef _TIGER_CDEFS_H
#define _TIGER_CDEFS_H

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

#endif
