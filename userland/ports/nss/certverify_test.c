/*
 * X.509 certificate verification with authentic NSS 3.28.6 on StoatOS.
 *
 * A real CA -> intermediate -> localhost chain is imported into NSS's SQLite
 * certificate DB and verified with NSS's classic chain verifier
 * (NSS_DISABLE_LIBPKIX). The test also proves that the wrong hostname, an
 * expired cert, a not-yet-valid cert, an untrusted issuer, a tampered
 * signature and a missing intermediate are all rejected. Nothing here
 * re-implements certificate validation: every decision is NSS's
 * CERT_VerifyCertNow / CERT_VerifyCertName.
 */
#include <errno.h>
#include <fcntl.h>
#include <stdio.h>
#include <string.h>
#include <sys/stat.h>
#include <time.h>
#include <unistd.h>

#include "cert.h"
#include "certdb.h"
#include "nss.h"
#include "nssbase.h"
#include "pk11pub.h"
#include "prerror.h"
#include "prinit.h"
#include "sqlite3.h"
#include "secerr.h"
#include "sslerr.h"

#include "cert_fixtures.h"

static int failures;
static CERTCertDBHandle *db;

static void check(int condition, const char *what)
{
    printf("certverify: %s: %s\n", condition ? "PASS" : "FAIL", what);
    if (!condition) {
        failures++;
    }
}

static const char *error_text(void)
{
    PRErrorCode code = PR_GetError();
    static char buffer[160];
    snprintf(buffer, sizeof(buffer), "%d (%s)", (int)code, PR_ErrorToString(code, PR_LANGUAGE_I_DEFAULT));
    return buffer;
}

static void fresh_db(const char *dir, const char *config)
{
    mkdir("/home/stoat", 0755);
    mkdir(dir, 0700);
    char path[256];
    snprintf(path, sizeof(path), "%s/cert9.db", dir);
    unlink(path);
    snprintf(path, sizeof(path), "%s/key4.db", dir);
    unlink(path);
    snprintf(path, sizeof(path), "%s/pkcs11.txt", dir);
    unlink(path);
    {
        int fd = open("/home/stoat/nssdb-cert/plain.txt", O_CREAT | O_RDWR | O_TRUNC, 0600);
        int wr = fd >= 0 ? (int)write(fd, "x", 1) : -1;
        printf("certverify: pre-init plain open=%d write=%d errno=%d\n", fd, wr, errno);
        if (fd >= 0) close(fd);
        sqlite3 *pre = NULL;
        int pr = sqlite3_open("/home/stoat/nssdb-cert/pre.db", &pre);
        if (pr == SQLITE_OK) {
            char *message = NULL;
            pr = sqlite3_exec(pre, "CREATE TABLE t(x); INSERT INTO t VALUES(1);", NULL, NULL, &message);
            printf("certverify: pre-init sqlite=%d (%s)\n", pr, message ? message : sqlite3_errmsg(pre));
            sqlite3_free(message);
            sqlite3_close(pre);
        } else {
            printf("certverify: pre-init sqlite open=%d (%s)\n", pr, pre ? sqlite3_errmsg(pre) : "no handle");
        }
    }
    SECStatus rv = NSS_InitReadWrite(config);
    check(rv == SECSuccess, "NSS_InitReadWrite creates the verification DB");
    if (rv != SECSuccess) {
        printf("certverify: init error %s\n", error_text());
        return;
    }
    db = CERT_GetDefaultCertDB();
    check(db != NULL, "certificate DB handle is available");
    {
        struct stat st;
        int sr = stat("/home/stoat/nssdb-cert/cert9.db", &st);
        struct stat ds;
        int dsr = stat("/home/stoat/nssdb-cert", &ds);
        printf("certverify: cert9 stat=%d mode=%o ino=%llu accessW=%d dirStat=%d dirMode=%o dirW=%d\n", sr, (unsigned)st.st_mode,
               (unsigned long long)st.st_ino, access("/home/stoat/nssdb-cert/cert9.db", W_OK), dsr, (unsigned)ds.st_mode,
               access("/home/stoat/nssdb-cert", W_OK));
        int cert_fd = open("/home/stoat/nssdb-cert/cert9.db", O_RDONLY);
        struct stat fst;
        int frc = cert_fd >= 0 ? fstat(cert_fd, &fst) : -1;
        int dup_fd = cert_fd >= 0 ? dup(cert_fd) : -1;
        struct stat dst;
        int drc = dup_fd >= 0 ? fstat(dup_fd, &dst) : -1;
        int key_fd = open("/home/stoat/nssdb-cert/key4.db", O_RDONLY);
        struct stat kst;
        int krc = key_fd >= 0 ? fstat(key_fd, &kst) : -1;
        check(frc == 0 && fst.st_ino == st.st_ino, "fstat(cert9) reports the stat path inode");
        check(drc == 0 && dst.st_ino == fst.st_ino, "dup preserves the fstat path inode");
        check(krc == 0 && kst.st_ino != fst.st_ino, "cert9.db and key4.db have distinct fstat inodes");
        if (key_fd >= 0) close(key_fd);
        if (dup_fd >= 0) close(dup_fd);
        if (cert_fd >= 0) close(cert_fd);
        sqlite3 *direct = NULL;
        int dr = sqlite3_open("/home/stoat/nssdb-cert/cert9.db", &direct);
        if (dr == SQLITE_OK) {
            char *message = NULL;
            dr = sqlite3_exec(direct, "PRAGMA user_version=7", NULL, NULL, &message);
            printf("certverify: direct cert9 write=%d (%s)\n", dr, message ? message : sqlite3_errmsg(direct));
            sqlite3_free(message);
            sqlite3_close(direct);
        } else {
            printf("certverify: direct cert9 open=%d (%s)\n", dr, direct ? sqlite3_errmsg(direct) : "no handle");
        }
        sqlite3 *fresh = NULL;
        int fr = sqlite3_open("/home/stoat/nssdb-cert/fresh.db", &fresh);
        if (fr == SQLITE_OK) {
            char *message = NULL;
            fr = sqlite3_exec(fresh, "CREATE TABLE t(x); INSERT INTO t VALUES(1);", NULL, NULL, &message);
            printf("certverify: fresh-db create=%d (%s) readonly=%d\n", fr, message ? message : sqlite3_errmsg(fresh), sqlite3_db_readonly(fresh, "main"));
            sqlite3_free(message);
            sqlite3_close(fresh);
        } else {
            printf("certverify: fresh-db open=%d (%s)\n", fr, fresh ? sqlite3_errmsg(fresh) : "no handle");
        }
    }
    PK11SlotInfo *slot = PK11_GetInternalKeySlot();
    if (slot != NULL) {
        printf("certverify: key slot needUserInit=%d needLogin=%d\n", PK11_NeedUserInit(slot), PK11_NeedLogin(slot));
        if (PK11_NeedUserInit(slot)) {
            SECStatus pin = PK11_InitPin(slot, "", "");
            check(pin == SECSuccess, "softoken user PIN initialized for the cert DB");
            if (pin != SECSuccess) {
                printf("certverify: InitPin error %s\n", error_text());
            }
        }
        if (PK11_NeedLogin(slot)) {
            SECStatus auth = PK11_Authenticate(slot, PR_TRUE, NULL);
            check(auth == SECSuccess, "certificate DB user is authenticated");
            if (auth != SECSuccess) {
                printf("certverify: authenticate error %s\n", error_text());
            }
        }
        PK11_FreeSlot(slot);
    }
}

static CERTCertificate *import(const unsigned char *der, unsigned int len, const char *nickname, CERTCertTrust *trust)
{
    SECItem item = { siBuffer, (unsigned char *)der, len };
    CERTCertificate *cert = CERT_NewTempCertificate(db, &item, (char *)nickname, PR_FALSE, PR_TRUE);
    if (cert == NULL) {
        printf("certverify: import %s failed: %s\n", nickname, error_text());
        check(0, nickname);
        return NULL;
    }
    CERTCertTrust none = { 0, 0, 0 };
    SECStatus rv = CERT_AddTempCertToPerm(cert, (char *)nickname, trust ? trust : &none);
    if (rv != SECSuccess) {
        printf("certverify: persist %s failed: %s NSS error=%d\n", nickname, error_text(), (int)NSS_GetError());
        NSSError *stack = NSS_GetErrorStack();
        if (stack) {
            printf("certverify:   NSS stack:");
            for (int i = 0; stack[i] != 0 && i < 8; i++) {
                printf(" %d", (int)stack[i]);
            }
            printf("\n");
        }
        check(0, nickname);
        CERT_DestroyCertificate(cert);
        return NULL;
    }
    return cert;
}

static SECStatus verify(CERTCertificate *cert)
{
    return CERT_VerifyCertNow(db, cert, PR_TRUE, certUsageSSLServer, NULL);
}

static void expect_verify(CERTCertificate *cert, const char *what, PRBool good, PRErrorCode expected)
{
    SECStatus rv = verify(cert);
    if (good) {
        check(rv == SECSuccess, what);
        if (rv != SECSuccess) {
            printf("certverify:   unexpected error %s\n", error_text());
        }
        return;
    }
    PRErrorCode code = rv == SECFailure ? PR_GetError() : 0;
    int matched = rv == SECFailure && (expected == 0 || code == expected);
    check(matched, what);
    printf("certverify:   %s (expected %d, got %d)\n", rv == SECFailure ? "rejected" : "ACCEPTED", (int)expected, (int)code);
}

int main(void)
{
    time_t now = time(NULL);
    struct tm tm;
    gmtime_r(&now, &tm);
    printf("certverify: guest UTC year=%d\n", tm.tm_year + 1900);
    check(tm.tm_year + 1900 >= 2024 && tm.tm_year + 1900 < 2035, "guest clock is inside the positive chain's validity window");

    PR_Init(PR_USER_THREAD, PR_PRIORITY_NORMAL, 0);
    fresh_db("/home/stoat/nssdb-cert", "sql:/home/stoat/nssdb-cert");
    if (db == NULL) {
        printf("certverify: SUMMARY fail=%d\n", failures);
        printf("certverify: DONE\n");
        return 1;
    }

    CERTCertTrust ca_trust = {
        CERTDB_TRUSTED_CA | CERTDB_VALID_CA,
        CERTDB_TRUSTED_CA | CERTDB_VALID_CA,
        CERTDB_TRUSTED_CA | CERTDB_VALID_CA,
    };
    CERTCertificate *root = import(cert_root_der, cert_root_der_len, "StoatOS Test Root CA", NULL);
    if (root) {
        SECStatus trust_rv = CERT_ChangeCertTrust(db, root, &ca_trust);
        check(trust_rv == SECSuccess, "root CA trust can be set after import");
        if (trust_rv != SECSuccess) {
            printf("certverify: ChangeCertTrust error %s\n", error_text());
        }
    }
    CERTCertificate *intermediate = import(cert_intermediate_der, cert_intermediate_der_len,
                                           "StoatOS Test Intermediate CA", NULL);
    CERTCertificate *leaf = import(cert_leaf_der, cert_leaf_der_len, "localhost", NULL);
    CERTCertificate *expired = import(cert_expired_der, cert_expired_der_len, "expired.localhost", NULL);
    CERTCertificate *future = import(cert_future_der, cert_future_der_len, "future.localhost", NULL);
    CERTCertificate *untrusted_root = import(cert_untrusted_root_der, cert_untrusted_root_der_len,
                                             "StoatOS Untrusted Root CA", NULL);
    CERTCertificate *untrusted_leaf = import(cert_untrusted_leaf_der, cert_untrusted_leaf_der_len,
                                             "untrusted.localhost", NULL);
    CERTCertificate *tampered = import(cert_tampered_leaf_der, cert_tampered_leaf_der_len,
                                       "tampered.localhost", NULL);
    (void)untrusted_root;

    check(root != NULL && CERT_IsCACert(root, NULL), "root is a CA certificate");
    check(intermediate != NULL && CERT_IsCACert(intermediate, NULL), "intermediate is a CA certificate");
    check(leaf != NULL && !CERT_IsCACert(leaf, NULL), "server leaf is not a CA certificate");

    if (root && intermediate && leaf) {
        expect_verify(leaf, "valid CA -> intermediate -> localhost chain is accepted", PR_TRUE, 0);
        check(CERT_VerifyCertName(leaf, "localhost") == SECSuccess, "hostname localhost matches the SAN");
        SECStatus name = CERT_VerifyCertName(leaf, "wrong.example");
        check(name == SECFailure, "hostname wrong.example is rejected");
        printf("certverify:   hostname rejection error=%d (expected %d)\n", (int)PR_GetError(), SSL_ERROR_BAD_CERT_DOMAIN);
    }
    if (expired) {
        expect_verify(expired, "expired certificate is rejected", PR_FALSE, SEC_ERROR_EXPIRED_CERTIFICATE);
    }
    if (future) {
        expect_verify(future, "not-yet-valid certificate is rejected", PR_FALSE, SEC_ERROR_EXPIRED_CERTIFICATE);
    }
    if (untrusted_leaf) {
        SECStatus rv = verify(untrusted_leaf);
        PRErrorCode code = rv == SECFailure ? PR_GetError() : 0;
        check(rv == SECFailure && (code == SEC_ERROR_UNTRUSTED_ISSUER || code == SEC_ERROR_UNKNOWN_ISSUER),
              "certificate from an untrusted CA is rejected");
        printf("certverify:   untrusted rejection error=%d\n", (int)code);
    }
    if (tampered) {
        expect_verify(tampered, "certificate with a tampered signature is rejected", PR_FALSE, SEC_ERROR_BAD_SIGNATURE);
    }
    if (root) {
        CERTCertTrust trust;
        SECStatus rv = CERT_GetCertTrust(root, &trust);
        check(rv == SECSuccess && (trust.sslFlags & CERTDB_TRUSTED_CA) != 0,
              "certificate DB stores the root CA trust flags");
    }

    CERT_DestroyCertificate(root);
    CERT_DestroyCertificate(intermediate);
    CERT_DestroyCertificate(leaf);
    CERT_DestroyCertificate(expired);
    CERT_DestroyCertificate(future);
    CERT_DestroyCertificate(untrusted_root);
    CERT_DestroyCertificate(untrusted_leaf);
    CERT_DestroyCertificate(tampered);
    check(NSS_Shutdown() == SECSuccess, "first NSS shutdown succeeds");

    /* Reopen with the read-only NSS_Init and verify through persisted certs. */
    SECStatus rv = NSS_Init("sql:/home/stoat/nssdb-cert");
    check(rv == SECSuccess, "NSS_Init reopens the persisted certificate DB");
    if (rv == SECSuccess) {
        db = CERT_GetDefaultCertDB();
        CERTCertificate *persisted_root = CERT_FindCertByNickname(db, "StoatOS Test Root CA");
        CERTCertificate *persisted_leaf = CERT_FindCertByNickname(db, "localhost");
        check(persisted_root != NULL, "root CA is found by nickname after reopen");
        check(persisted_leaf != NULL, "localhost leaf is found by nickname after reopen");
        if (persisted_root) {
            CERTCertTrust trust;
            check(CERT_GetCertTrust(persisted_root, &trust) == SECSuccess &&
                      (trust.sslFlags & CERTDB_TRUSTED_CA) != 0,
                  "root CA trust flags survived the DB reopen");
        }
        if (persisted_leaf) {
            expect_verify(persisted_leaf, "persisted chain verifies after reopen", PR_TRUE, 0);
        }
        CERT_DestroyCertificate(persisted_root);
        CERT_DestroyCertificate(persisted_leaf);
        check(NSS_Shutdown() == SECSuccess, "second NSS shutdown succeeds");
    }

    /* A chain missing its intermediate must be rejected by chain building. */
    fresh_db("/home/stoat/nssdb-missing", "sql:/home/stoat/nssdb-missing");
    if (db != NULL) {
        CERTCertificate *missing_root = import(cert_root_der, cert_root_der_len,
                                               "StoatOS Test Root CA", &ca_trust);
        CERTCertificate *orphan_leaf = import(cert_leaf_der, cert_leaf_der_len, "localhost", NULL);
        if (missing_root && orphan_leaf) {
            expect_verify(orphan_leaf, "chain without its intermediate is rejected", PR_FALSE,
                          SEC_ERROR_UNKNOWN_ISSUER);
        }
        CERT_DestroyCertificate(missing_root);
        CERT_DestroyCertificate(orphan_leaf);
        check(NSS_Shutdown() == SECSuccess, "missing-chain DB shutdown succeeds");
    }

    printf("certverify: SUMMARY fail=%d\n", failures);
    printf("certverify: DONE\n");
    return failures == 0 ? 0 : 1;
}
