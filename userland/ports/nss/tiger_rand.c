/* TigerOS platform RNG for Mozilla NSS freebl.
 *
 * NSS's DRBG (lib/freebl/drbg.c) consumes system entropy only through
 * RNG_SystemRNG(). Each supported operating system supplies that function in
 * its own platform file: unix_rand.c reads /dev/urandom, win_rand.c uses
 * RtlGenRandom, os2_rand.c uses DosQuerySysInfo. TigerOS has neither a device
 * filesystem RNG nor those APIs; its equivalent is the kernel CSPRNG behind
 * the ABI GETRANDOM call. This file is the TigerOS platform implementation of
 * the same contract. No DRBG, hash or cipher code is replaced.
 *
 * A short read is treated as failure: the DRBG must not be seeded with a
 * partially filled buffer, and the caller must see SEC_ERROR_NEED_RANDOM
 * rather than silently continuing with weaker entropy.
 */
#include <sys/random.h>

#include "seccomon.h"
#include "secrng.h"
#include "secerr.h"
#include "secport.h"

/* NSS calls this before seeding its DRBG with RNG_SystemRNG(). On systems
 * with a device RNG it mixes in host details as extra noise. TigerOS already
 * has a kernel CSPRNG seeded from the interrupt and timer pool, and the DRBG
 * still mixes fresh getrandom output on every seed and reseed, so there is no
 * additional system entropy to collect here. This deliberately contributes
 * no weak, predictable values (pid/time) to NSS's state. */
void
RNG_SystemInfoForRNG(void)
{
}

size_t
RNG_SystemRNG(void *dest, size_t maxLen)
{
    unsigned char *buffer = dest;
    size_t got = 0;

    while (got < maxLen) {
        ssize_t n = getrandom(buffer + got, maxLen - got, 0);
        if (n <= 0) {
            PORT_SetError(SEC_ERROR_NEED_RANDOM);
            return 0;
        }
        got += (size_t)n;
    }
    return got;
}
