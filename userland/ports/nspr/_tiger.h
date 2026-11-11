/* TigerOS NSPR platform definitions.
 *
 * This is a native TigerOS platform layer, not a copy of NSPR's Linux header:
 * there is no dlopen, no SysV IPC, no IPv6, no process-shared synchronization
 * and no ioctl. What TigerOS does provide is declared here so NSPR's generic
 * Unix implementation and its pthread thread model are selected.
 */
#ifndef nspr_tiger_defs_h___
#define nspr_tiger_defs_h___

#include "prthread.h"

/* The generic Unix header declares fd_set objects even in poll mode. TigerOS
 * has the type but not select() itself; NSPR uses poll() through _PR_USE_POLL. */
#include <sys/select.h>

#define PR_LINKER_ARCH "tiger"
#define _PR_SI_SYSNAME "TIGEROS"
#define _PR_SI_ARCHITECTURE "x86-64"
#define PR_DLL_SUFFIX ".so"

#define _PR_VMBASE 0x30000000
#define _PR_STACK_VMBASE 0x50000000
#define _MD_DEFAULT_STACK_SIZE 65536L
#define _MD_MMAP_FLAGS MAP_PRIVATE

#undef HAVE_STACK_GROWING_UP

/* The C library has a 32-bit socklen_t and 64-bit off_t in struct stat. */
#ifndef HAVE_SOCKLEN_T
#define HAVE_SOCKLEN_T
#endif
#define _PR_HAVE_LARGE_OFF_T
/* TigerOS's struct stat carries struct timespec st_atim/st_mtim/st_ctim. */
#define _PR_STAT_HAS_ST_ATIM
#define _PR_HAVE_O_APPEND
#define HAVE_FCNTL_FILE_LOCKING

/* poll() is the readiness primitive; there is no select() wrapper to rely on. */
#ifndef _PR_POLL_AVAILABLE
#define _PR_POLL_AVAILABLE
#endif
#ifndef _PR_USE_POLL
#define _PR_USE_POLL
#endif

/* clock_gettime(CLOCK_MONOTONIC) is implemented by the kernel (ABI 1.1). */
#define _PR_HAVE_CLOCK_MONOTONIC

/* inet_ntop()/inet_pton() for IPv4 live in the C library. */
#define _PR_HAVE_INET_NTOP

/* There is no dlopen and no shared-object loader. NSPR's linking module is
 * compiled in its static-only form; PR_LoadLibrary reports the documented
 * "not implemented" error instead of pretending to load a library. */
#undef HAVE_DLL
#undef USE_DLFCN

/* Atomics: the kernel preempts, so these must be real lock-prefixed operations,
 * not single-CPU assumptions. Clang's __sync builtins generate lock xadd. */
#define _PR_HAVE_ATOMIC_OPS
#define _MD_INIT_ATOMIC()
#define _MD_ATOMIC_INCREMENT(ptr) __sync_add_and_fetch((ptr), 1)
#define _MD_ATOMIC_DECREMENT(ptr) __sync_sub_and_fetch((ptr), 1)
#define _MD_ATOMIC_ADD(ptr, value) __sync_add_and_fetch((ptr), (value))
#define _MD_ATOMIC_SET(ptr, value) __sync_lock_test_and_set((ptr), (value))

#ifdef _PR_PTHREADS
/* NSPR's platform-independent pthread data structures (the same ones its AIX
 * and HP-UX ports use). NSPR's Linux header defines these only for its
 * user-thread implementation, so a pthreads port must include this file. */
#include "_nspr_pthread.h"
extern void _MD_CleanupBeforeExit(void);
#define _MD_CLEANUP_BEFORE_EXIT _MD_CleanupBeforeExit
#endif

extern void _MD_EarlyInit(void);
#define _MD_EARLY_INIT _MD_EarlyInit
#define _MD_FINAL_INIT _PR_UnixInit

#endif /* nspr_tiger_defs_h___ */
