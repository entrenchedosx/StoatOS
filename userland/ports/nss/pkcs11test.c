// Native Mozilla softoken PKCS#11 in TigerOS userspace.
//
// This calls NSS's real NSC_* entry points from lib/softoken. The module,
// sessions, mechanism dispatch, RSA verification and key objects are Mozilla's
// code; no PKCS#11 behaviour is emulated here.
#include <stdio.h>
#include <string.h>

#include "pkcs11.h"
#include "pkcs11t.h"

extern CK_RV NSC_GetFunctionList(CK_FUNCTION_LIST_PTR_PTR);

static CK_FUNCTION_LIST_PTR api;
static int failures;

static void check(const char *name, int ok, const char *detail)
{
    if (ok) {
        printf("pkcs11test: PASS %s%s%s\n", name, detail && *detail ? " " : "", detail ? detail : "");
    } else {
        failures++;
        printf("pkcs11test: FAIL %s%s%s\n", name, detail && *detail ? " " : "", detail ? detail : "");
    }
}

static int has_mechanism(CK_MECHANISM_TYPE *list, CK_ULONG count, CK_MECHANISM_TYPE wanted)
{
    for (CK_ULONG i = 0; i < count; i++) {
        if (list[i] == wanted) {
            return 1;
        }
    }
    return 0;
}

static int initialized;
static CK_SLOT_ID public_slot;
static CK_SESSION_HANDLE session;

static CK_C_INITIALIZE_ARGS initialize_args(void)
{
    CK_C_INITIALIZE_ARGS args;
    memset(&args, 0, sizeof args);
    // softoken's PKCS#11 entry point expects NSS's library-parameter string.
    // This is the same syntax NSS's own secmod layer passes: two slots, the
    // public crypto slot has no certificate/key database, and no module DB is
    // needed for a direct PKCS#11 session.
    args.LibraryParameters = (void *)"flags=noCertDB,noModDB";
    return args;
}

static void initialize_and_discover(void)
{
    CK_C_INITIALIZE_ARGS args = initialize_args();
    CK_RV rv = api->C_Initialize(&args);
    initialized = rv == CKR_OK;
    char init_detail[32];
    snprintf(init_detail, sizeof init_detail, "rv=0x%lx", (unsigned long)rv);
    check("initialize", initialized, init_detail);

    CK_INFO info;
    memset(&info, 0, sizeof info);
    rv = api->C_GetInfo(&info);
    char detail[160];
    snprintf(detail, sizeof detail, "cryptoki=%u.%u manufacturer=%s", info.cryptokiVersion.major,
             info.cryptokiVersion.minor, info.manufacturerID);
    check("get-info", rv == CKR_OK && info.cryptokiVersion.major == 2, detail);

    CK_ULONG slots = 0;
    rv = api->C_GetSlotList(CK_FALSE, NULL, &slots);
    check("slot-list-count", rv == CKR_OK && slots >= 1, "");
    if (rv != CKR_OK || slots < 1) {
        return;
    }
    CK_SLOT_ID list[8];
    CK_ULONG capacity = slots < 8 ? slots : 8;
    rv = api->C_GetSlotList(CK_FALSE, list, &capacity);
    check("slot-list", rv == CKR_OK && capacity >= 2, "");
    public_slot = list[0];

    CK_TOKEN_INFO token;
    memset(&token, 0, sizeof token);
    rv = api->C_GetTokenInfo(public_slot, &token);
    char label[33];
    memcpy(label, token.label, 32);
    label[32] = 0;
    while (strlen(label) && label[strlen(label) - 1] == ' ') {
        label[strlen(label) - 1] = 0;
    }
    snprintf(detail, sizeof detail, "label=%s sessions=%lu", label, (unsigned long)token.ulSessionCount);
    check("token-info", rv == CKR_OK && token.flags != 0, detail);

    CK_ULONG mechanisms = 0;
    rv = api->C_GetMechanismList(public_slot, NULL, &mechanisms);
    CK_MECHANISM_TYPE mechs[128];
    CK_ULONG mech_capacity = mechanisms < 128 ? mechanisms : 128;
    CK_RV listed = api->C_GetMechanismList(public_slot, mechs, &mech_capacity);
    int have_sha256 = has_mechanism(mechs, mech_capacity, CKM_SHA256);
    int have_rsa = has_mechanism(mechs, mech_capacity, CKM_RSA_PKCS);
    int have_aes = has_mechanism(mechs, mech_capacity, CKM_AES_CBC);
    int have_ecdsa = has_mechanism(mechs, mech_capacity, CKM_ECDSA);
    snprintf(detail, sizeof detail, "count=%lu sha256=%d rsa=%d aes=%d ecdsa=%d", (unsigned long)mechanisms,
             have_sha256, have_rsa, have_aes, have_ecdsa);
    check("mechanism-list", rv == CKR_OK && listed == CKR_OK && have_sha256 && have_rsa && have_aes && have_ecdsa, detail);

    rv = api->C_OpenSession(public_slot, CKF_SERIAL_SESSION, NULL, NULL, &session);
    check("open-session", rv == CKR_OK, "");
}

static void test_digest(void)
{
    CK_MECHANISM mechanism = { CKM_SHA256, NULL, 0 };
    CK_RV rv = api->C_DigestInit(session, &mechanism);
    check("digest-init", rv == CKR_OK, "");

    unsigned char digest[32];
    CK_ULONG length = sizeof digest;
    rv = api->C_Digest(session, (CK_BYTE_PTR)"abc", 3, digest, &length);
    static const unsigned char expected[32] = {
        0xba, 0x78, 0x16, 0xbf, 0x8f, 0x01, 0xcf, 0xea, 0x41, 0x41, 0x40, 0xde, 0x5d, 0xae, 0x22, 0x23,
        0xb0, 0x03, 0x61, 0xa3, 0x96, 0x17, 0x7a, 0x9c, 0xb4, 0x10, 0xff, 0x61, 0xf2, 0x00, 0x15, 0xad,
    };
    check("digest-oneshot-sha256-abc", rv == CKR_OK && length == 32 && memcmp(digest, expected, 32) == 0, "");

    rv = api->C_DigestInit(session, &mechanism);
    CK_RV u1 = api->C_DigestUpdate(session, (CK_BYTE_PTR)"a", 1);
    CK_RV u2 = api->C_DigestUpdate(session, (CK_BYTE_PTR)"bc", 2);
    length = sizeof digest;
    rv = api->C_DigestFinal(session, digest, &length);
    check("digest-streaming-sha256-abc", rv == CKR_OK && u1 == CKR_OK && u2 == CKR_OK && length == 32 &&
              memcmp(digest, expected, 32) == 0, "");

    CK_MECHANISM bad = { CKM_AES_CBC, NULL, 0 };
    rv = api->C_DigestInit(session, &bad);
    check("digest-rejects-wrong-mechanism", rv == CKR_MECHANISM_INVALID, "");
}

static void test_random(void)
{
    unsigned char first[32];
    unsigned char second[32];
    CK_RV a = api->C_GenerateRandom(session, first, sizeof first);
    CK_RV b = api->C_GenerateRandom(session, second, sizeof second);
    int nonzero = 0;
    for (size_t i = 0; i < sizeof first; i++) {
        if (first[i] || second[i]) {
            nonzero = 1;
        }
    }
    char detail[96];
    snprintf(detail, sizeof detail, "first=%02x%02x second=%02x%02x different=%s", first[0], first[1],
             second[0], second[1], memcmp(first, second, sizeof first) ? "yes" : "no");
    check("generate-random", a == CKR_OK && b == CKR_OK && nonzero && memcmp(first, second, sizeof first) != 0, detail);

    // Note: softoken 3.28.6's C_GenerateRandom is session-independent and does
    // not validate the session handle. It also dereferences a NULL output
    // buffer rather than returning CKR_ARGUMENTS_BAD. Neither is exercised as
    // a TigerOS success: invalid-mechanism and invalid-slot errors are covered
    // below, where NSS does implement the PKCS#11 contract.
}

// The same fixed RSA public key and PKCS#1 v1.5 SHA-256 DigestInfo used by the
// Phase 31 freebl test, now imported as a real PKCS#11 public-key object and
// verified by softoken's C_Verify path.
static const unsigned char modulus[256] = {
    0x9a, 0x09, 0x30, 0x60, 0x82, 0xf5, 0xbf, 0x00, 0xf6, 0x0f, 0x76, 0x64, 0x36, 0xb2, 0xae, 0x12,
    0x76, 0x4d, 0xff, 0x39, 0x97, 0xfd, 0x9c, 0xf6, 0x09, 0x5e, 0x04, 0xa6, 0x56, 0x9f, 0xdb, 0x49,
    0x6b, 0xef, 0x8e, 0xc0, 0x47, 0x03, 0xaf, 0x11, 0x4c, 0x75, 0xcf, 0x40, 0x7e, 0xa2, 0x70, 0x1f,
    0x4c, 0xbc, 0xfb, 0xa4, 0x51, 0xa2, 0x66, 0xf4, 0x8b, 0x55, 0x7a, 0x64, 0x5a, 0xd1, 0xb3, 0xcd,
    0x59, 0x10, 0xe2, 0x1b, 0xee, 0x5c, 0xfd, 0x6e, 0x49, 0x24, 0x73, 0x9b, 0xfc, 0x27, 0xcf, 0x53,
    0x56, 0x96, 0x45, 0xba, 0x77, 0x7a, 0xdb, 0xab, 0x94, 0xbe, 0x74, 0x9a, 0xe0, 0x8d, 0x4b, 0x32,
    0xcc, 0xb9, 0xc1, 0xb6, 0x57, 0x65, 0x76, 0xff, 0xd8, 0x2a, 0x32, 0x0c, 0x7a, 0xdd, 0xe9, 0x8b,
    0x9c, 0x7c, 0x44, 0xe9, 0xf1, 0xed, 0x3e, 0x1a, 0x8f, 0xc3, 0xbb, 0x41, 0xe8, 0x7c, 0xf5, 0x7b,
    0x6e, 0x68, 0xa1, 0xe7, 0x18, 0x5a, 0xdf, 0xdb, 0x2b, 0xfe, 0xbf, 0xc6, 0x08, 0x0c, 0x5d, 0xec,
    0xab, 0x61, 0x17, 0x35, 0x9f, 0x34, 0x34, 0x43, 0x84, 0x2d, 0xae, 0x3c, 0x65, 0xdc, 0x01, 0xa1,
    0xe2, 0x0f, 0xe4, 0x78, 0x11, 0x14, 0x6a, 0xa9, 0x98, 0x16, 0x8a, 0xed, 0x99, 0xb1, 0xe5, 0x37,
    0xd2, 0x32, 0xcf, 0xdf, 0x94, 0x03, 0x5f, 0xb0, 0x6c, 0x69, 0x02, 0xa7, 0x27, 0x14, 0x76, 0x13,
    0xf9, 0x0d, 0xb4, 0x5f, 0x74, 0x73, 0x5b, 0x5f, 0xde, 0x97, 0x5c, 0xcb, 0x51, 0x8d, 0x16, 0x40,
    0x68, 0x7d, 0x31, 0x22, 0x60, 0xa6, 0x8c, 0xea, 0xdd, 0xde, 0x38, 0x1b, 0x9e, 0x79, 0x06, 0x08,
    0x9b, 0xb5, 0xba, 0x12, 0xc2, 0x47, 0x6d, 0x9c, 0xf1, 0x01, 0xce, 0x47, 0x20, 0x11, 0x23, 0x3e,
    0xbd, 0x81, 0xda, 0x02, 0x64, 0xc0, 0xd5, 0x78, 0x31, 0x9a, 0x2d, 0x0b, 0x24, 0x88, 0x01, 0x7f,
};

static const unsigned char exponent[3] = { 0x01, 0x00, 0x01 };



static const unsigned char signature[256] = {
    0x05, 0x44, 0xec, 0xcd, 0xb2, 0x53, 0x0b, 0x9d, 0x94, 0x34, 0x01, 0x75, 0xbf, 0xd9, 0xa8, 0x12,
    0x9c, 0x6f, 0x3c, 0xc3, 0x3c, 0x8b, 0x68, 0x0e, 0x3d, 0xc0, 0x3d, 0xcd, 0xb3, 0x8a, 0x15, 0xe3,
    0xa9, 0xeb, 0x4d, 0x1c, 0x32, 0xf1, 0x70, 0x32, 0x2c, 0x41, 0xd3, 0x01, 0xd6, 0xa4, 0xde, 0xc3,
    0x39, 0x95, 0x28, 0x5d, 0xfd, 0x12, 0x81, 0x37, 0x9a, 0x20, 0x78, 0xe9, 0xa2, 0x18, 0x1d, 0x88,
    0xf4, 0xc7, 0x40, 0x59, 0x38, 0x87, 0x5b, 0xb5, 0x6c, 0xec, 0xd9, 0x88, 0x60, 0x28, 0xfb, 0x54,
    0x7d, 0xec, 0x00, 0x0f, 0xe9, 0x41, 0xde, 0x4a, 0xfb, 0xe8, 0xb9, 0xb0, 0x0d, 0x38, 0x56, 0x65,
    0xb6, 0xa7, 0xe1, 0x1f, 0x1b, 0xdf, 0x8b, 0x38, 0x6e, 0x86, 0x82, 0x92, 0xe3, 0x70, 0x80, 0xb7,
    0x80, 0xb3, 0x5d, 0xce, 0xaf, 0xda, 0xbd, 0xfd, 0x13, 0x68, 0x84, 0x8c, 0x16, 0x38, 0x19, 0x67,
    0x88, 0xb6, 0x1d, 0xef, 0x7b, 0x79, 0xba, 0x08, 0x50, 0xc1, 0x33, 0xb4, 0x82, 0xd8, 0xc4, 0xc3,
    0x24, 0x46, 0x62, 0x2f, 0x28, 0xb6, 0xec, 0xda, 0x10, 0x3c, 0x37, 0x18, 0x6d, 0xf1, 0xe7, 0x77,
    0x07, 0x56, 0xa0, 0x47, 0x93, 0x40, 0x66, 0x36, 0xbb, 0x0e, 0x47, 0xa6, 0x9e, 0x95, 0xa8, 0xe1,
    0x24, 0x3d, 0xde, 0xe8, 0xc2, 0x3c, 0x2b, 0x58, 0x1b, 0xdd, 0xe8, 0xf3, 0x1d, 0x21, 0x50, 0xa0,
    0x43, 0xc1, 0x7c, 0x5c, 0xca, 0xdd, 0x62, 0x28, 0x7d, 0x3b, 0x2e, 0x87, 0x41, 0x84, 0x02, 0x7b,
    0xf7, 0x48, 0x36, 0xcc, 0x77, 0xb1, 0xcc, 0x0e, 0xc7, 0xde, 0xaf, 0x2e, 0xc0, 0x04, 0xf3, 0x5f,
    0xd5, 0x23, 0x60, 0xf2, 0xe3, 0x11, 0x80, 0xbf, 0x16, 0x52, 0x1c, 0x74, 0xc6, 0x4f, 0xc4, 0xf3,
    0x04, 0xc7, 0xc2, 0xa9, 0xfb, 0xf7, 0xb6, 0x57, 0x03, 0x68, 0x4c, 0x4c, 0xee, 0x8c, 0x06, 0x3c,
};

static void test_signature(void)
{
    CK_OBJECT_CLASS object_class = CKO_PUBLIC_KEY;
    CK_KEY_TYPE key_type = CKK_RSA;
    CK_BBOOL is_false = CK_FALSE;
    CK_BBOOL is_true = CK_TRUE;
    CK_ATTRIBUTE attributes[] = {
        { CKA_CLASS, &object_class, sizeof object_class },
        { CKA_KEY_TYPE, &key_type, sizeof key_type },
        { CKA_TOKEN, &is_false, sizeof is_false },
        { CKA_VERIFY, &is_true, sizeof is_true },
        { CKA_MODULUS, (void *)modulus, sizeof modulus },
        { CKA_PUBLIC_EXPONENT, (void *)exponent, sizeof exponent },
    };
    CK_OBJECT_HANDLE key = CK_INVALID_HANDLE;
    CK_RV rv = api->C_CreateObject(session, attributes, sizeof attributes / sizeof attributes[0], &key);
    check("create-rsa-public-key-object", rv == CKR_OK && key != CK_INVALID_HANDLE, "");

    static const char message[] = "TigerOS NSS RSA vector";
    char detail[64];
    CK_MECHANISM mechanism = { CKM_SHA256_RSA_PKCS, NULL, 0 };
    rv = api->C_VerifyInit(session, &mechanism, key);
    snprintf(detail, sizeof detail, "init-rv=0x%lx", (unsigned long)rv);
    check("verify-init-sha256-rsa-pkcs", rv == CKR_OK, detail);

    rv = api->C_Verify(session, (CK_BYTE_PTR)message, sizeof message - 1, (CK_BYTE_PTR)signature, sizeof signature);
    snprintf(detail, sizeof detail, "verify-rv=0x%lx", (unsigned long)rv);
    check("verify-sha256-rsa-pkcs1", rv == CKR_OK, detail);

    unsigned char tampered[256];
    memcpy(tampered, signature, sizeof tampered);
    tampered[17] ^= 0x40;
    rv = api->C_VerifyInit(session, &mechanism, key);
    CK_RV bad = api->C_Verify(session, (CK_BYTE_PTR)message, sizeof message - 1, tampered, sizeof tampered);
    snprintf(detail, sizeof detail, "rv=0x%lx", (unsigned long)bad);
    check("verify-rejects-tampered-signature", rv == CKR_OK && bad == CKR_SIGNATURE_INVALID, detail);

    char altered[sizeof message];
    memcpy(altered, message, sizeof altered);
    altered[sizeof altered - 2] = 'R';
    rv = api->C_VerifyInit(session, &mechanism, key);
    bad = api->C_Verify(session, (CK_BYTE_PTR)altered, sizeof altered - 1, (CK_BYTE_PTR)signature, sizeof signature);
    snprintf(detail, sizeof detail, "rv=0x%lx", (unsigned long)bad);
    check("verify-rejects-altered-message", rv == CKR_OK && bad == CKR_SIGNATURE_INVALID, detail);

    rv = api->C_DestroyObject(session, key);
    check("destroy-key-object", rv == CKR_OK, "");
}

static void test_errors_and_cleanup(void)
{
    CK_SESSION_HANDLE invalid = 0;
    CK_RV rv = api->C_OpenSession((CK_SLOT_ID)0x7fffffff, CKF_SERIAL_SESSION, NULL, NULL, &invalid);
    check("open-session-rejects-invalid-slot", rv == CKR_SLOT_ID_INVALID, "");

    rv = api->C_CloseSession(session);
    check("close-session", rv == CKR_OK, "");

    CK_SESSION_INFO info;
    memset(&info, 0, sizeof info);
    rv = api->C_GetSessionInfo(session, &info);
    check("closed-session-handle-invalid", rv == CKR_SESSION_HANDLE_INVALID, "");

    rv = api->C_Finalize(NULL);
    check("finalize", rv == CKR_OK, "");
    initialized = 0;

    CK_C_INITIALIZE_ARGS args = initialize_args();
    rv = api->C_Initialize(&args);
    CK_RV again = rv == CKR_OK ? api->C_Finalize(NULL) : CKR_GENERAL_ERROR;
    check("reinitialize-and-finalize", rv == CKR_OK && again == CKR_OK, "");
}

int main(void)
{
    printf("pkcs11test: NSS 3.28.6 softoken PKCS#11 in TigerOS userspace\n");
    CK_RV rv = NSC_GetFunctionList(&api);
    check("get-function-list", rv == CKR_OK && api != NULL, "");
    if (rv != CKR_OK || api == NULL) {
        printf("pkcs11test: SUMMARY fail=%d\n", failures);
        printf("pkcs11test: DONE\n");
        return 1;
    }
    initialize_and_discover();
    if (initialized && session != 0) {
        test_digest();
        test_random();
        test_signature();
        test_errors_and_cleanup();
    }
    if (initialized) {
        api->C_Finalize(NULL);
    }
    printf("pkcs11test: SUMMARY fail=%d\n", failures);
    printf("pkcs11test: DONE\n");
    return failures == 0 ? 0 : 1;
}
