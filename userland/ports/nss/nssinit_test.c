/*
 * Authentic NSS initialization on StoatOS.
 *
 * This runs NSS 3.28.6's own NSS_NoDB_Init, which initializes the statically
 * linked softoken through NSS's SECMOD/PKCS#11 layer, then uses the public
 * PKCS#11 wrap API for real SHA-256 and SHA-1 digests. Every check is made in
 * Ring 3 against the softoken linked into this executable.
 */
#include <stdio.h>
#include <string.h>

#include "nss.h"
#include "pk11pub.h"
#include "prinit.h"
#include "secoid.h"

static int failures;

static void check(int condition, const char *what)
{
    printf("nssinit: %s: %s\n", condition ? "PASS" : "FAIL", what);
    if (!condition) {
        failures++;
    }
}

int main(void)
{
    static const unsigned char sha256_abc[32] = {
        0xba, 0x78, 0x16, 0xbf, 0x8f, 0x01, 0xcf, 0xea,
        0x41, 0x41, 0x40, 0xde, 0x5d, 0xae, 0x22, 0x23,
        0xb0, 0x03, 0x61, 0xa3, 0x96, 0x17, 0x7a, 0x9c,
        0xb4, 0x10, 0xff, 0x61, 0xf2, 0x00, 0x15, 0xad,
    };
    static const unsigned char sha1_abc[20] = {
        0xa9, 0x99, 0x3e, 0x36, 0x47, 0x06, 0x81, 0x6a,
        0xba, 0x3e, 0x25, 0x71, 0x78, 0x50, 0xc2, 0x6c,
        0x9c, 0xd0, 0xd8, 0x9d,
    };

    printf("nssinit: NSS version %s, source %s\n", NSS_GetVersion(), "3.28.6");
    PR_Init(PR_USER_THREAD, PR_PRIORITY_NORMAL, 0);

    SECStatus rv = NSS_NoDB_Init(NULL);
    check(rv == SECSuccess, "NSS_NoDB_Init initializes NSS");
    check(strcmp(NSS_GetVersion(), "3.28.6") == 0, "NSS reports its authentic 3.28.6 version");

    PK11SlotInfo *slot = PK11_GetInternalSlot();
    check(slot != NULL, "PK11_GetInternalSlot returns softoken's internal slot");
    if (slot != NULL) {
        check(PK11_IsInternal(slot), "the internal slot is marked internal");
        const char *token = PK11_GetTokenName(slot);
        check(token != NULL && strstr(token, "NSS Generic Crypto Services") != NULL,
              "the softoken token label is NSS Generic Crypto Services");
        PK11_FreeSlot(slot);
    }

    unsigned char digest[32];
    memset(digest, 0, sizeof(digest));
    rv = PK11_HashBuf(SEC_OID_SHA256, digest, (unsigned char *)"abc", 3);
    check(rv == SECSuccess, "PK11_HashBuf SHA-256 succeeds through PKCS#11");
    check(memcmp(digest, sha256_abc, sizeof(sha256_abc)) == 0, "SHA-256(\"abc\") matches the FIPS 180-4 vector");

    unsigned char sha1[20];
    memset(sha1, 0, sizeof(sha1));
    rv = PK11_HashBuf(SEC_OID_SHA1, sha1, (unsigned char *)"abc", 3);
    check(rv == SECSuccess, "PK11_HashBuf SHA-1 succeeds through PKCS#11");
    check(memcmp(sha1, sha1_abc, sizeof(sha1_abc)) == 0, "SHA-1(\"abc\") matches the FIPS 180-4 vector");

    PK11SlotInfo *key_slot = PK11_GetInternalKeySlot();
    check(key_slot != NULL, "PK11_GetInternalKeySlot returns the softoken key slot");
    if (key_slot != NULL) {
        PK11_FreeSlot(key_slot);
    }

    check(NSS_Shutdown() == SECSuccess, "NSS_Shutdown releases the NSS/softoken stack");

    printf("nssinit: SUMMARY fail=%d\n", failures);
    printf("nssinit: DONE\n");
    return failures == 0 ? 0 : 1;
}
