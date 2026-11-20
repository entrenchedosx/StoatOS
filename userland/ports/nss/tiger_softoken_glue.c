/* TigerOS glue for statically linking Mozilla softoken.
 *
 * NSS normally ships softoken and its FIPS wrapper as a shared library; the
 * FIPS wrapper owns these three process-wide flags. TigerOS links softoken
 * directly into the test executable and does not build or claim FIPS mode, so
 * the flags live here with their NSS initial values. No cryptographic code is
 * replaced: NSC_* still comes from Mozilla's pkcs11.c/pkcs11c.c and freebl.
 */
#include "prtypes.h"

PRBool nsf_init = PR_FALSE;
PRBool sftk_fatalError = PR_FALSE;
PRBool sftk_audit_enabled = PR_FALSE;

/* freebl's shared-library loader has nothing to unload when freebl is linked
 * into the executable; softoken calls BL_Unload during C_Finalize. */
void
BL_Unload(void)
{
}

/* FIPS audit output is owned by fipstokn.c in NSS's shared-softoken build.
 * TigerOS does not build or enable FIPS mode, so sftk_audit_enabled is false
 * and softoken's audit calls are disabled. Keep the symbol defined so the
 * non-FIPS NSC_* path links without dragging in the FIPS token wrapper. */
void
sftk_LogAuditMessage(int severity, int audit_type, const char *message)
{
    (void)severity;
    (void)audit_type;
    (void)message;
}
