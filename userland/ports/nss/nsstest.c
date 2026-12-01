// Native Mozilla NSS 3.28.6 cryptography in StoatOS.
//
// Every call below goes to NSS's own implementations: SHA-256/384/512 from
// lib/freebl/sha512.c, HMAC from hmacct.c, AES from rijndael.c, and the NSS
// DRBG from drbg.c fed by RNG_SystemRNG (the StoatOS getrandom branch).
// Expected values are NIST FIPS 180-4, RFC 4231 and NIST SP 800-38A vectors.
//
// stoat-stack: 512
#include <stdio.h>
#include <string.h>
#include <sys/random.h>
#include <time.h>
#include <stoat/syscall.h>
#include <stoat/stoat.h>
#include <unistd.h>

#include "blapi.h"
#include "blapit.h"
#include "hasht.h"
#include "alghmac.h"
#include "secerr.h"

extern const SECHashObject SECRawHashObjects[];

static int failures;

static void check(const char *name, int ok, const char *detail)
{
    if (ok) {
        printf("nsstest: PASS %s%s%s\n", name, detail && *detail ? " " : "", detail ? detail : "");
    } else {
        failures++;
        printf("nsstest: FAIL %s%s%s\n", name, detail && *detail ? " " : "", detail ? detail : "");
    }
}

static int hex_value(char c)
{
    if (c >= '0' && c <= '9') {
        return c - '0';
    }
    if (c >= 'a' && c <= 'f') {
        return c - 'a' + 10;
    }
    if (c >= 'A' && c <= 'F') {
        return c - 'A' + 10;
    }
    return -1;
}

static int from_hex(const char *hex, unsigned char *out, size_t capacity, size_t *length)
{
    size_t used = 0;
    while (hex[0] && hex[1]) {
        int high = hex_value(hex[0]);
        int low = hex_value(hex[1]);
        if (high < 0 || low < 0 || used >= capacity) {
            return 0;
        }
        out[used++] = (unsigned char)((high << 4) | low);
        hex += 2;
    }
    *length = used;
    return 1;
}

static const char *to_hex(const unsigned char *bytes, size_t length, char *out)
{
    static const char digits[] = "0123456789abcdef";
    for (size_t i = 0; i < length; i++) {
        out[i * 2] = digits[bytes[i] >> 4];
        out[i * 2 + 1] = digits[bytes[i] & 15];
    }
    out[length * 2] = 0;
    return out;
}

static void compare(const char *name, const unsigned char *actual, size_t length, const char *expected_hex)
{
    unsigned char expected[128];
    size_t expected_length = 0;
    char printed[260];
    int decoded = from_hex(expected_hex, expected, sizeof expected, &expected_length);
    int ok = decoded && expected_length == length && memcmp(actual, expected, length) == 0;
    check(name, ok, to_hex(actual, length, printed));
}

// SHA-256 with the input split in two updates. A one-shot helper would not
// exercise the streaming state NSS keeps between blocks.
static void sha256_of(const unsigned char *data, size_t length, unsigned char out[32], unsigned int *out_length)
{
    SHA256Context *cx = SHA256_NewContext();
    *out_length = 0;
    if (cx == NULL) {
        return;
    }
    SHA256_Begin(cx);
    size_t half = length / 2;
    SHA256_Update(cx, data, (unsigned int)half);
    SHA256_Update(cx, data + half, (unsigned int)(length - half));
    SHA256_End(cx, out, out_length, 32);
    SHA256_DestroyContext(cx, PR_TRUE);
}

static void sha384_of(const unsigned char *data, size_t length, unsigned char out[48], unsigned int *out_length)
{
    SHA384Context *cx = SHA384_NewContext();
    *out_length = 0;
    if (cx == NULL) {
        return;
    }
    SHA384_Begin(cx);
    SHA384_Update(cx, data, (unsigned int)length);
    SHA384_End(cx, out, out_length, 48);
    SHA384_DestroyContext(cx, PR_TRUE);
}

static void sha512_of(const unsigned char *data, size_t length, unsigned char out[64], unsigned int *out_length)
{
    SHA512Context *cx = SHA512_NewContext();
    *out_length = 0;
    if (cx == NULL) {
        return;
    }
    SHA512_Begin(cx);
    SHA512_Update(cx, data, (unsigned int)length);
    SHA512_End(cx, out, out_length, 64);
    SHA512_DestroyContext(cx, PR_TRUE);
}

static int hmac_sha256(const unsigned char *key, unsigned int key_length, const unsigned char *data, unsigned int data_length,
                       unsigned char out[32], unsigned int *out_length)
{
    HMACContext *cx = HMAC_Create(&SECRawHashObjects[HASH_AlgSHA256], key, key_length, PR_FALSE);
    *out_length = 0;
    if (cx == NULL) {
        return 0;
    }
    HMAC_Begin(cx);
    HMAC_Update(cx, data, data_length);
    int ok = HMAC_Finish(cx, out, out_length, 32) == SECSuccess;
    HMAC_Destroy(cx, PR_TRUE);
    return ok;
}

static int aes_cbc(int decrypt, const unsigned char *key, unsigned int key_length, const unsigned char *iv,
                   const unsigned char *input, unsigned int input_length, unsigned char *output, unsigned int *output_length)
{
    AESContext *cx = AES_AllocateContext();
    *output_length = 0;
    if (cx == NULL) {
        return 0;
    }
    if (AES_InitContext(cx, key, key_length, iv, NSS_AES_CBC, decrypt ? 0 : 1, 16) != SECSuccess) {
        AES_DestroyContext(cx, PR_TRUE);
        return 0;
    }
    SECStatus status = decrypt
        ? AES_Decrypt(cx, output, output_length, input_length, input, input_length)
        : AES_Encrypt(cx, output, output_length, input_length, input, input_length);
    AES_DestroyContext(cx, PR_TRUE);
    return status == SECSuccess;
}

static void test_hashes(void)
{
    unsigned char digest[64];
    unsigned int length = 0;

    sha256_of((const unsigned char *)"", 0, digest, &length);
    check("sha256-empty-length", length == 32, "");
    compare("sha256-empty", digest, length, "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855");

    sha256_of((const unsigned char *)"abc", 3, digest, &length);
    compare("sha256-abc", digest, length, "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");

    const char *multi = "abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq";
    sha256_of((const unsigned char *)multi, strlen(multi), digest, &length);
    compare("sha256-multiblock", digest, length, "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1");

    sha384_of((const unsigned char *)"abc", 3, digest, &length);
    check("sha384-length", length == 48, "");
    compare("sha384-abc", digest, length,
            "cb00753f45a35e8bb5a03d699ac65007272c32ab0eded1631a8b605a43ff5bed8086072ba1e7cc2358baeca134c825a7");

    sha384_of((const unsigned char *)"", 0, digest, &length);
    compare("sha384-empty", digest, length,
            "38b060a751ac96384cd9327eb1b1e36a21fdb71114be07434c0cc7bf63f6e1da274edebfe76f65fbd51ad2f14898b95b");

    sha512_of((const unsigned char *)"abc", 3, digest, &length);
    check("sha512-length", length == 64, "");
    compare("sha512-abc", digest, length,
            "ddaf35a193617abacc417349ae20413112e6fa4e89a97ea20a9eeee64b55d39a2192992a274fc1a836ba3c23a3feebbd454d4423643ce80e2a9ac94fa54ca49f");

    sha512_of((const unsigned char *)"", 0, digest, &length);
    compare("sha512-empty", digest, length,
            "cf83e1357eefb8bdf1542850d66d8007d620e4050b5715dc83f4a921d36ce9ce47d0d13c5d85f2b0ff8318d2877eec2f63b931bd47417a81a538327af927da3e");

    // A context must survive being reused after DestroyContext, and a fresh
    // one must produce the same answer (no process-global hash state leaks
    // between contexts).
    sha256_of((const unsigned char *)"abc", 3, digest, &length);
    compare("sha256-repeatable", digest, length, "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
}

static void test_hmac(void)
{
    unsigned char digest[32];
    unsigned int length = 0;

    // RFC 4231 test case 1.
    unsigned char key1[20];
    memset(key1, 0x0b, sizeof key1);
    int ok = hmac_sha256(key1, sizeof key1, (const unsigned char *)"Hi There", 8, digest, &length);
    check("hmac-create", ok && length == 32, "");
    compare("hmac-sha256-rfc4231-1", digest, length, "b0344c61d8db38535ca8afceaf0bf12b881dc200c9833da726e9376c2e32cff7");

    // RFC 4231 test case 2.
    ok = hmac_sha256((const unsigned char *)"Jefe", 4, (const unsigned char *)"what do ya want for nothing?", 28, digest, &length);
    compare("hmac-sha256-rfc4231-2", digest, length, "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843");

    // RFC 4231 test case 3: 50 bytes of 0xdd as both key and data.
    unsigned char key3[20];
    unsigned char data3[50];
    memset(key3, 0xaa, sizeof key3);
    memset(data3, 0xdd, sizeof data3);
    hmac_sha256(key3, sizeof key3, data3, sizeof data3, digest, &length);
    compare("hmac-sha256-rfc4231-3", digest, length, "773ea91e36800e46854db8ebd09181a72959098b3ef8c122d9635514ced565fe");
}

static void test_aes(void)
{
    unsigned char key128[16];
    unsigned char key256[32];
    unsigned char iv[16];
    unsigned char plain[32];
    unsigned char cipher[32];
    unsigned char recovered[32];
    size_t length = 0;

    from_hex("2b7e151628aed2a6abf7158809cf4f3c", key128, sizeof key128, &length);
    from_hex("000102030405060708090a0b0c0d0e0f", iv, sizeof iv, &length);
    from_hex("6bc1bee22e409f96e93d7e117393172a", plain, sizeof plain, &length);
    unsigned int out_length = 0;
    int ok = aes_cbc(0, key128, 16, iv, plain, 16, cipher, &out_length);
    check("aes-128-cbc-init-and-encrypt", ok && out_length == 16, "");
    compare("aes-128-cbc-f2.1", cipher, out_length, "7649abac8119b246cee98e9b12e9197d");

    // Two blocks: the chaining between them must match SP 800-38A F.2.2.
    from_hex("6bc1bee22e409f96e93d7e117393172aae2d8a571e03ac9c9eb76fac45af8e51", plain, sizeof plain, &length);
    ok = aes_cbc(0, key128, 16, iv, plain, 32, cipher, &out_length);
    check("aes-128-cbc-multiblock", ok && out_length == 32, "");
    compare("aes-128-cbc-f2.2", cipher, out_length,
            "7649abac8119b246cee98e9b12e9197d5086cb9b507219ee95db113a917678b2");

    // Decryption must return the original plaintext through the same NSS
    // implementation, with the IV reset by AES_InitContext.
    ok = aes_cbc(1, key128, 16, iv, cipher, 32, recovered, &out_length);
    check("aes-128-cbc-decrypt", ok && out_length == 32 && memcmp(recovered, plain, 32) == 0, "");

    from_hex("603deb1015ca71be2b73aef0857d77811f352c073b6108d72d9810a30914dff4", key256, sizeof key256, &length);
    from_hex("6bc1bee22e409f96e93d7e117393172a", plain, sizeof plain, &length);
    ok = aes_cbc(0, key256, 32, iv, plain, 16, cipher, &out_length);
    check("aes-256-cbc-f2.5-init", ok && out_length == 16, "");
    compare("aes-256-cbc-f2.5", cipher, out_length, "f58c4c04d6e5f1ba779eabfb5f7bfbd6");

    // Eight bytes is below RIJNDAEL_MIN_KEYSIZE; NSS must refuse the context
    // rather than run AES with a too-short key. (20 bytes is legal in NSS,
    // which accepts 16..32-byte keys in four-byte steps.)
    AESContext *bad = AES_AllocateContext();
    SECStatus refused = bad ? AES_InitContext(bad, key128, 8, iv, NSS_AES_CBC, 1, 16) : SECFailure;
    check("aes-rejects-invalid-key-length", refused == SECFailure, bad ? "" : "no context");
    if (bad) {
        AES_DestroyContext(bad, PR_TRUE);
    }
}

// RSA PKCS#1 v1.5 verification through NSS's own RSA/mpi implementation. The
// key is a fixed local test key; the signature covers the DER DigestInfo for
// SHA-256("StoatOS NSS RSA vector") and was produced once with OpenSSL.
static void test_rsa(void)
{
    static const char *modulus_hex =
        "9a09306082f5bf00f60f766436b2ae12764dff3997fd9cf6095e04a6569fdb496bef8ec04703af114c75cf407ea2701f4cbcfba451a266f48b557a645ad1b3cd"
        "5910e21bee5cfd6e4924739bfc27cf53569645ba777adbab94be749ae08d4b32ccb9c1b6576576ffd82a320c7adde98b9c7c44e9f1ed3e1a8fc3bb41e87cf57b6e"
        "68a1e7185adfdb2bfebfc6080c5decab6117359f343443842dae3c65dc01a1e20fe47811146aa998168aed99b1e537d232cfdf94035fb06c6902a727147613f9"
        "0db45f74735b5fde975ccb518d1640687d312260a68ceaddde381b9e7906089bb5ba12c2476d9cf101ce472011233ebd81da0264c0d578319a2d0b2488017f";
    static const char *signature_hex =
        "0544eccdb2530b9d94340175bfd9a8129c6f3cc33c8b680e3dc03dcdb38a15e3a9eb4d1c32f170322c41d301d6a4dec33995285dfd1281379a2078e9a2181d88"
        "f4c7405938875bb56cecd9886028fb547dec000fe941de4afbe8b9b00d385665b6a7e11f1bdf8b386e868292e37080b780b35dceafdabdfd1368848c16381967"
        "88b61def7b79ba0850c133b482d8c4c32446622f28b6ecda103c37186df1e7770756a04793406636bb0e47a69e95a8e1243ddee8c23c2b581bdde8f31d2150"
        "a043c17c5ccadd62287d3b2e874184027bf74836cc77b1cc0ec7deaf2ec004f35fd52360f2e31180bf16521c74c64fc4f304c7c2a9fbf7b65703684c4cee8c063c";
    static const char *digestinfo_hex =
        "3031300d060960864801650304020105000420e819b4ca85b97ca240c52c7f3082a46ec645ef235857a2bc5b8b108ab69071e2";
    unsigned char modulus[256];
    unsigned char signature[256];
    unsigned char digestinfo[64];
    unsigned char exponent[3];
    size_t length = 0;
    from_hex(modulus_hex, modulus, sizeof modulus, &length);
    from_hex(signature_hex, signature, sizeof signature, &length);
    from_hex(digestinfo_hex, digestinfo, sizeof digestinfo, &length);
    unsigned int digestinfo_length = (unsigned int)length;
    from_hex("010001", exponent, sizeof exponent, &length);

    RSAPublicKey key;
    memset(&key, 0, sizeof key);
    key.modulus.data = modulus;
    key.modulus.len = sizeof modulus;
    key.modulus.type = siBuffer;
    key.publicExponent.data = exponent;
    key.publicExponent.len = sizeof exponent;
    key.publicExponent.type = siBuffer;

    SECStatus status = RSA_CheckSign(&key, signature, sizeof signature, digestinfo, digestinfo_length);
    check("rsa-pkcs1-v1.5-sha256-verify", status == SECSuccess, status == SECSuccess ? "" : "signature rejected");

    signature[17] ^= 0x40;
    status = RSA_CheckSign(&key, signature, sizeof signature, digestinfo, digestinfo_length);
    check("rsa-rejects-tampered-signature", status == SECFailure, status == SECFailure ? "" : "tampered signature accepted");
    signature[17] ^= 0x40;

    digestinfo[digestinfo_length - 1] ^= 0x01;
    status = RSA_CheckSign(&key, signature, sizeof signature, digestinfo, digestinfo_length);
    check("rsa-rejects-wrong-digest", status == SECFailure, status == SECFailure ? "" : "wrong digest accepted");
    digestinfo[digestinfo_length - 1] ^= 0x01;

    status = RSA_CheckSign(&key, signature, sizeof signature - 1, digestinfo, digestinfo_length);
    check("rsa-rejects-truncated-signature", status == SECFailure, status == SECFailure ? "" : "truncated signature accepted");
}

// The platform primitives NSS depends on: secure bytes and calendar time.
// This does not pretend to prove entropy quality; it reports the kernel's own
// assessment so a weak (jitter-only) boot is visible instead of silent.
struct random_report {
    unsigned long long ready;
    unsigned long long strong;
    unsigned long long quality_bits;
    unsigned long long reserved;
    unsigned long long rdrand_words;
    unsigned long long jitter_samples;
    unsigned long long requests;
    unsigned long long bytes;
};

static void test_platform(void)
{
    unsigned char first[32];
    unsigned char second[32];
    ssize_t a = getrandom(first, sizeof first, 0);
    ssize_t b = getrandom(second, sizeof second, 0);
    check("platform-getrandom", a == (ssize_t)sizeof first && b == (ssize_t)sizeof second && memcmp(first, second, sizeof first) != 0, "");

    struct random_report report;
    memset(&report, 0, sizeof report);
    // RANDOM_INFO requires the exact 64-byte record length; a mismatched
    // length is EINVAL rather than a partially filled report.
    long status = stoat_syscall(STOAT_SYS_RANDOM_INFO, (long)&report, sizeof report, 0, 0);
    char detail[160];
    snprintf(detail, sizeof detail, "ready=%llu strength=%s quality_bits=%llu rdrand_words=%llu",
             report.ready, report.strong ? "strong" : "weak", report.quality_bits, report.rdrand_words);
    check("kernel-entropy-report-ready", status == 0 && report.ready == 1, detail);

    time_t now = time(NULL);
    struct tm calendar;
    int have_calendar = gmtime_r(&now, &calendar) != NULL;
    snprintf(detail, sizeof detail, "unix=%lld utc=%04d-%02d-%02dT%02d:%02d:%02dZ",
             (long long)now, calendar.tm_year + 1900, calendar.tm_mon + 1, calendar.tm_mday,
             calendar.tm_hour, calendar.tm_min, calendar.tm_sec);
    // A wall clock before 2020 or after 2100 cannot validate real certificate
    // lifetimes; the RTC must have produced a plausible date at boot.
    check("platform-wall-clock-plausible", have_calendar && now > 1577836800 && now < 4102444800, detail);
}

static void test_random(void)
{
    check("rng-init", RNG_RNGInit() == SECSuccess, "");
    unsigned char first[32];
    unsigned char second[32];
    SECStatus a = RNG_GenerateGlobalRandomBytes(first, sizeof first);
    SECStatus b = RNG_GenerateGlobalRandomBytes(second, sizeof second);
    int nonzero = 0;
    for (size_t i = 0; i < sizeof first; i++) {
        if (first[i] != 0 || second[i] != 0) {
            nonzero = 1;
        }
    }
    char detail[96];
    snprintf(detail, sizeof detail, "first=%02x%02x second=%02x%02x different=%s",
             first[0], first[1], second[0], second[1], memcmp(first, second, sizeof first) ? "yes" : "no");
    check("rng-generates-bytes", a == SECSuccess && b == SECSuccess && nonzero, detail);
    check("rng-consecutive-output-differs", memcmp(first, second, sizeof first) != 0, "");
}

int main(void)
{
    printf("nsstest: NSS %s freebl in StoatOS userspace\n",
           "3.28.6");
    test_hashes();
    test_hmac();
    test_aes();
    test_rsa();
    test_random();
    test_platform();
    printf("nsstest: SUMMARY fail=%d\n", failures);
    printf("nsstest: DONE\n");
    return failures == 0 ? 0 : 1;
}
