/*
 * NSS SQLite certificate database on StoatOS.
 *
 * NSS_Init creates its real cert9.db/key4.db through softoken's sdb.c and the
 * SQLite amalgamation. The test closes NSS and opens the same database again,
 * proving that the certificate DB is on StoatOS's writable filesystem rather
 * than in-process state.
 */
#include <errno.h>
#include <stdio.h>
#include <string.h>
#include <sys/stat.h>
#include <unistd.h>

#include "cert.h"
#include "sqlite3.h"
#include "nss.h"
#include "pk11pub.h"
#include "prerror.h"
#include "prinit.h"

static int failures;

static void check(int condition, const char *what)
{
    printf("nssdb: %s: %s\n", condition ? "PASS" : "FAIL", what);
    if (!condition) {
        failures++;
    }
}

int main(void)
{
    const char *dir = "/home/stoat/nssdb";
    const char *config = "sql:/home/stoat/nssdb";
    int home_rc = mkdir("/home/stoat", 0755);
    int dir_rc = mkdir(dir, 0700);
    printf("nssdb: mkdir /home/stoat=%d errno=%d, nssdb=%d errno=%d\n", home_rc, errno, dir_rc, errno);
    unlink("/home/stoat/nssdb/cert9.db");
    unlink("/home/stoat/nssdb/key4.db");
    unlink("/home/stoat/nssdb/pkcs11.txt");

    sqlite3 *probe = NULL;
    int sql_rc = sqlite3_open("/home/stoat/nssdb/probe.db", &probe);
    printf("nssdb: sqlite open=%d (%s)\n", sql_rc, probe ? sqlite3_errmsg(probe) : "no handle");
    if (sql_rc == SQLITE_OK) {
        char *message = NULL;
        sql_rc = sqlite3_exec(probe, "CREATE TABLE probe(x INTEGER); INSERT INTO probe VALUES(7);", NULL, NULL, &message);
        printf("nssdb: sqlite create/insert=%d (%s)\n", sql_rc, message ? message : sqlite3_errmsg(probe));
        sqlite3_free(message);
        sqlite3_close(probe);
    }
    printf("nssdb: probe.db exists=%d\n", access("/home/stoat/nssdb/probe.db", F_OK) == 0);

    setenv("NSS_SDB_USE_CACHE", "no", 1);
    PR_Init(PR_USER_THREAD, PR_PRIORITY_NORMAL, 0);
    SECStatus rv = NSS_InitReadWrite(config);
    check(rv == SECSuccess, "NSS_InitReadWrite creates and opens the SQLite certificate DB");
    if (rv != SECSuccess) {
        PRErrorCode code = PR_GetError();
        printf("nssdb: init error=%d (%s)\n", (int)code, PR_ErrorToString(code, PR_LANGUAGE_I_DEFAULT));
        printf("nssdb: SUMMARY fail=%d\n", failures);
        printf("nssdb: DONE\n");
        return 1;
    }
    check(CERT_GetDefaultCertDB() != NULL, "NSS installs its default certificate DB handle");
    PK11SlotInfo *slot = PK11_GetInternalKeySlot();
    check(slot != NULL, "the initialized DB has an internal key slot");
    if (slot != NULL) {
        check(PK11_IsInternal(slot), "the DB key slot is the internal softoken slot");
        PK11_FreeSlot(slot);
    }
    check(access("/home/stoat/nssdb/cert9.db", F_OK) == 0, "cert9.db exists on the StoatOS filesystem");
    check(access("/home/stoat/nssdb/key4.db", F_OK) == 0, "key4.db exists on the StoatOS filesystem");
    check(NSS_Shutdown() == SECSuccess, "NSS_Shutdown closes the certificate DB");

    rv = NSS_Init(config);
    check(rv == SECSuccess, "NSS_Init reopens the existing certificate DB");
    int count = 0;
    CERTCertList *certs = PK11_ListCerts(PK11CertListAll, NULL);
    if (certs != NULL) {
        for (CERTCertListNode *node = CERT_LIST_HEAD(certs); !CERT_LIST_END(node, certs); node = CERT_LIST_NEXT(node)) {
            count++;
        }
        CERT_DestroyCertList(certs);
    }
    printf("nssdb: reopened DB certificate count=%d\n", count);
    check(NSS_Shutdown() == SECSuccess, "NSS_Shutdown after reopen succeeds");

    printf("nssdb: SUMMARY fail=%d\n", failures);
    printf("nssdb: DONE\n");
    return failures == 0 ? 0 : 1;
}
