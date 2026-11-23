/* TigerOS platform definition for the one XPCOM debug-runtime symbol that the
 * string slice references.
 *
 * `nsDebug.h` declares `NS_ABORT_OOM` when `MOZILLA_INTERNAL_API` is defined and
 * its implementation lives in `xpcom/base/nsDebugImpl.cpp`, which links the
 * whole XPCOM application runtime (XRE, the exception handler, the profiler and
 * the crash reporter). This slice has no XPCOM runtime yet, so that translation
 * unit cannot be part of it.
 *
 * Mozilla's own standalone definition in `nsDebug.h` is
 * `inline void NS_ABORT_OOM(size_t) { MOZ_CRASH(); }`. This file supplies the
 * same contract for the slice: an out-of-memory abort is fatal and never
 * returns. It is a platform hook for an incomplete runtime, not a replacement
 * for XPCOM's diagnostics, and `docs/FIREFOX_REQUIREMENTS.md` records that
 * nsDebugImpl is still absent.
 */
#include <stddef.h>

#include "mozilla/Assertions.h"

void NS_ABORT_OOM(size_t aSize)
{
    (void)aSize;
    MOZ_CRASH("OOM");
}
