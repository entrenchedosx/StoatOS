/*
 * A real NSS TLS client on TigerOS.
 *
 * The certificate is verified by NSS against a test CA imported into NSS's
 * SQLite trust database. The TCP socket is NSPR's, the TLS protocol and
 * certificate checks are NSS's libssl, and the application data crosses that
 * encrypted channel. This is not a TigerOS TLS implementation.
 */
#include <fcntl.h>
#include <stdio.h>
#include <string.h>
#include <sys/stat.h>
#include <tiger/syscall.h>
#include <tiger/tiger.h>
#include <unistd.h>

#include "cert.h"
#include "certdb.h"
#include "keyhi.h"
#include "nss.h"
#include "nssbase.h"
#include "pk11pub.h"
#include "prerror.h"
#include "prinit.h"
#include "prio.h"
#include "prnetdb.h"
#include "secitem.h"
#include "secerr.h"
#include "ssl.h"
#include "sslerr.h"
#include "sslproto.h"

#define TLS_PORT 8443
#define GATEWAY_IP 0x0a000202u
#define CA_PATH "/etc/ssl/certs/tiger-test-ca.der"
#define FUTURE_CA_PATH "/etc/ssl/certs/tiger-test-future-ca.der"

static int failures;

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

static int strong_entropy(void)
{
    struct random_report report;
    memset(&report, 0, sizeof report);
    long status = tiger_syscall(TIGER_SYS_RANDOM_INFO, (long)&report, sizeof report, 0, 0);
    printf("nsstls: entropy ready=%llu strong=%llu quality_bits=%llu rdrand_words=%llu\n",
           report.ready, report.strong, report.quality_bits, report.rdrand_words);
    return status == 0 && report.ready == 1 && report.strong == 1;
}

static void check(int condition, const char *what)
{
    printf("nsstls: %s: %s\n", condition ? "PASS" : "FAIL", what);
    if (!condition) {
        failures++;
    }
}

static const char *error_text(void)
{
    PRErrorCode code = PR_GetError();
    static char buffer[192];
    snprintf(buffer, sizeof buffer, "%d (%s)", (int)code,
             PR_ErrorToString(code, PR_LANGUAGE_I_DEFAULT));
    return buffer;
}

static int expect_tls_rejection(int port, const char *what, PRErrorCode expected)
{
    PRFileDesc *socket = PR_NewTCPSocket();
    if (!socket) {
        printf("nsstls: %s: PR_NewTCPSocket failed: %s\n", what, error_text());
        check(0, what);
        return 0;
    }
    PRNetAddr address;
    PR_InitializeNetAddr(PR_IpAddrAny, (PRUint16)port, &address);
    address.inet.ip = PR_htonl(GATEWAY_IP);
    if (PR_Connect(socket, &address, PR_SecondsToInterval(10)) != PR_SUCCESS) {
        printf("nsstls: %s: TCP connect failed: %s\n", what, error_text());
        PR_Close(socket);
        check(0, what);
        return 0;
    }
    PRFileDesc *tls = SSL_ImportFD(NULL, socket);
    if (!tls || SSL_ResetHandshake(tls, PR_FALSE) != SECSuccess ||
        SSL_SetURL(tls, "tiger.test") != SECSuccess) {
        printf("nsstls: %s: SSL setup failed: %s\n", what, error_text());
        if (tls) {
            PR_Close(tls);
        } else {
            PR_Close(socket);
        }
        check(0, what);
        return 0;
    }
    SECStatus rv = SSL_ForceHandshake(tls);
    PRErrorCode code = PR_GetError();
    int rejected = rv == SECFailure && (expected == 0 || code == expected);
    printf("nsstls: %s: %s (expected %d, got %d, %s)\n", what,
           rv == SECFailure ? "rejected" : "ACCEPTED", (int)expected, (int)code,
           PR_ErrorToString(code, PR_LANGUAGE_I_DEFAULT));
    check(rejected, what);
    PR_Close(tls);
    SSL_ClearSessionCache();
    return rejected;
}

static int send_all(PRFileDesc *fd, const char *data, int length)
{
    int sent = 0;
    while (sent < length) {
        PRInt32 n = PR_Send(fd, data + sent, length - sent, 0, PR_SecondsToInterval(10));
        if (n <= 0) {
            printf("nsstls: encrypted write failed after %d/%d bytes: %s\n", sent, length, error_text());
            return 0;
        }
        sent += (int)n;
    }
    return 1;
}

static int header_value(const char *headers, const char *name, int *value)
{
    int name_len = (int)strlen(name);
    for (const char *line = headers; *line;) {
        const char *end = strstr(line, "\r\n");
        int line_len = end ? (int)(end - line) : (int)strlen(line);
        if (line_len > name_len + 1) {
            int equal = 1;
            for (int i = 0; i < name_len; i++) {
                char a = line[i];
                char b = name[i];
                if (a >= 'A' && a <= 'Z') a = (char)(a - 'A' + 'a');
                if (b >= 'A' && b <= 'Z') b = (char)(b - 'A' + 'a');
                if (a != b) {
                    equal = 0;
                    break;
                }
            }
            if (equal && line[name_len] == ':') {
                const char *number = line + name_len + 1;
                while (number < line + line_len && (*number == ' ' || *number == '\t')) number++;
                int parsed = 0;
                while (number < line + line_len && *number >= '0' && *number <= '9') {
                    parsed = parsed * 10 + (*number - '0');
                    number++;
                }
                if (number > line + name_len + 1) {
                    *value = parsed;
                    return 1;
                }
            }
        }
        if (!end) break;
        line = end + 2;
    }
    return 0;
}

/* Reads one HTTP/1.1 response with Content-Length framing. The read loop
 * deliberately accepts partial PR_Recv results; a closed connection before
 * the declared body length is a truncation, not a successful response. */
static int recv_http(PRFileDesc *fd, char *response, int capacity, int *status, int *body_offset, int *body_length)
{
    int used = 0;
    int header_end = -1;
    while (used < capacity - 1) {
        PRInt32 n = PR_Recv(fd, response + used, capacity - 1 - used, 0, PR_SecondsToInterval(10));
        if (n <= 0) {
            printf("nsstls: encrypted read ended after %d bytes: %s\n", used, error_text());
            break;
        }
        used += (int)n;
        response[used] = 0;
        char *marker = strstr(response, "\r\n\r\n");
        if (marker) {
            header_end = (int)(marker - response) + 4;
            break;
        }
    }
    if (header_end < 0) {
        return 0;
    }
    *status = 0;
    if (sscanf(response, "HTTP/1.%*d %d", status) != 1 || *status < 100 || *status > 599) {
        return 0;
    }
    int content_length = -1;
    if (!header_value(response, "Content-Length", &content_length) || content_length < 0) {
        return 0;
    }
    char *body = response + header_end;
    int have = used - header_end;
    while (have < content_length && used < capacity - 1) {
        PRInt32 n = PR_Recv(fd, response + used, capacity - 1 - used, 0, PR_SecondsToInterval(10));
        if (n <= 0) {
            printf("nsstls: HTTP body truncated after %d/%d bytes: %s\n", have, content_length, error_text());
            return 0;
        }
        used += (int)n;
        have += (int)n;
    }
    response[used] = 0;
    *body_offset = header_end;
    *body_length = have;
    (void)body;
    return have == content_length;
}

static int read_file(const char *path, unsigned char *buffer, int capacity)
{
    int fd = open(path, O_RDONLY);
    if (fd < 0) {
        return -1;
    }
    int length = (int)read(fd, buffer, (size_t)capacity);
    close(fd);
    return length;
}

static CERTCertificate *import_ca(CERTCertDBHandle *db, const char *path, const char *nickname)
{
    unsigned char der[4096];
    int length = read_file(path, der, sizeof der);
    char what[192];
    snprintf(what, sizeof what, "%s certificate is installed in the image", nickname);
    check(length > 0, what);
    if (length <= 0) {
        return NULL;
    }
    SECItem item = { siBuffer, der, (unsigned int)length };
    CERTCertificate *cert = CERT_NewTempCertificate(db, &item, (char *)nickname, PR_FALSE, PR_TRUE);
    if (!cert) {
        printf("nsstls: CA parse failed: %s\n", error_text());
        snprintf(what, sizeof what, "%s parses with NSS", nickname);
        check(0, what);
        return NULL;
    }
    CERTCertTrust trust = {
        CERTDB_TRUSTED_CA | CERTDB_VALID_CA,
        CERTDB_TRUSTED_CA | CERTDB_VALID_CA,
        CERTDB_TRUSTED_CA | CERTDB_VALID_CA,
    };
    SECStatus rv = CERT_AddTempCertToPerm(cert, (char *)nickname, &trust);
    snprintf(what, sizeof what, "%s is persisted with explicit trust flags", nickname);
    check(rv == SECSuccess, what);
    if (rv != SECSuccess) {
        printf("nsstls: CA import failed: %s\n", error_text());
        CERT_DestroyCertificate(cert);
        return NULL;
    }
    return cert;
}

/* Accepts a genuine TLS handshake with the valid certificate, sends a request,
 * and then observes the peer close before any HTTP response. A positive result
 * here would turn transport truncation into a false empty success. */
static int expect_http_truncation(int port, const char *what)
{
    PRFileDesc *socket = PR_NewTCPSocket();
    if (!socket) {
        printf("nsstls: %s: PR_NewTCPSocket failed: %s\n", what, error_text());
        check(0, what);
        return 0;
    }
    PRNetAddr address;
    PR_InitializeNetAddr(PR_IpAddrAny, (PRUint16)port, &address);
    address.inet.ip = PR_htonl(GATEWAY_IP);
    if (PR_Connect(socket, &address, PR_SecondsToInterval(10)) != PR_SUCCESS) {
        printf("nsstls: %s: TCP connect failed: %s\n", what, error_text());
        PR_Close(socket);
        check(0, what);
        return 0;
    }
    PRFileDesc *tls = SSL_ImportFD(NULL, socket);
    if (!tls || SSL_ResetHandshake(tls, PR_FALSE) != SECSuccess ||
        SSL_SetURL(tls, "tiger.test") != SECSuccess) {
        printf("nsstls: %s: SSL setup failed: %s\n", what, error_text());
        if (tls) {
            PR_Close(tls);
        } else {
            PR_Close(socket);
        }
        check(0, what);
        return 0;
    }
    SECStatus handshake = SSL_ForceHandshake(tls);
    check(handshake == SECSuccess, "the abrupt-close fixture completes a verified handshake");
    if (handshake != SECSuccess) {
        printf("nsstls: abrupt-close handshake failed: %s\n", error_text());
        PR_Close(tls);
        SSL_ClearSessionCache();
        return 0;
    }
    static const char request[] =
        "GET / HTTP/1.1\r\nHost: tiger.test\r\nConnection: close\r\n\r\n";
    int sent = send_all(tls, request, (int)sizeof request - 1);
    check(sent, "the truncated request is written before the peer closes");
    char response[1024];
    int status = 0;
    int body_offset = 0;
    int body_length = 0;
    int complete = recv_http(tls, response, sizeof response, &status, &body_offset, &body_length);
    check(!complete, "an abrupt close before HTTP headers is not a complete response");
    check(PR_Close(tls) == PR_SUCCESS, "the truncated TLS descriptor is closed cleanly");
    SSL_ClearSessionCache();
    return sent && !complete;
}

static const char *version_name(PRUint16 version)
{
    switch (version) {
    case SSL_LIBRARY_VERSION_TLS_1_0:
        return "TLS 1.0";
    case SSL_LIBRARY_VERSION_TLS_1_1:
        return "TLS 1.1";
    case SSL_LIBRARY_VERSION_TLS_1_2:
        return "TLS 1.2";
#ifdef SSL_LIBRARY_VERSION_TLS_1_3
    case SSL_LIBRARY_VERSION_TLS_1_3:
        return "TLS 1.3";
#endif
    default:
        return "unknown";
    }
}

int main(void)
{
    // A jitter-only boot is not an acceptable seed for a secure TLS claim.
    // This is a fail-closed prerequisite, not a diagnostic that can be ignored.
    if (!strong_entropy()) {
        check(0, "TLS requires a strong hardware-seeded kernel CSPRNG");
        printf("nsstls: TLS not attempted without strong entropy; use TIGEROS_QEMU_CPU=max\n");
        printf("nsstls: SUMMARY fail=%d\n", failures);
        printf("nsstls: DONE\n");
        return 1;
    }
    PR_Init(PR_USER_THREAD, PR_PRIORITY_NORMAL, 0);
    mkdir("/home/tiger", 0755);
    mkdir("/home/tiger/nssdb-tls", 0700);
    unlink("/home/tiger/nssdb-tls/cert9.db");
    unlink("/home/tiger/nssdb-tls/key4.db");
    unlink("/home/tiger/nssdb-tls/pkcs11.txt");
    unlink("/home/tiger/nssdb-tls/plain.txt");

    SECStatus rv = NSS_InitReadWrite("sql:/home/tiger/nssdb-tls");
    check(rv == SECSuccess, "NSS_InitReadWrite creates the TLS certificate DB");
    if (rv != SECSuccess) {
        printf("nsstls: init failed: %s\n", error_text());
        printf("nsstls: SUMMARY fail=%d\n", failures);
        printf("nsstls: DONE\n");
        return 1;
    }
    CERTCertDBHandle *db = CERT_GetDefaultCertDB();
    check(db != NULL, "NSS certificate DB is available to libssl");
    if (!db) {
        NSS_Shutdown();
        printf("nsstls: SUMMARY fail=%d\n", failures);
        printf("nsstls: DONE\n");
        return 1;
    }

    PK11SlotInfo *slot = PK11_GetInternalKeySlot();
    if (slot) {
        if (PK11_NeedUserInit(slot)) {
            check(PK11_InitPin(slot, "", "") == SECSuccess, "softoken PIN initialized");
        }
        if (PK11_NeedLogin(slot)) {
            check(PK11_Authenticate(slot, PR_TRUE, NULL) == SECSuccess, "softoken user authenticated");
        }
        PK11_FreeSlot(slot);
    }

    CERTCertificate *ca = import_ca(db, CA_PATH, "Tiger TLS Test CA");
    CERTCertificate *future_ca = import_ca(db, FUTURE_CA_PATH, "Tiger TLS Test Future CA");
    if (!ca || !future_ca) {
        CERT_DestroyCertificate(ca);
        CERT_DestroyCertificate(future_ca);
        NSS_Shutdown();
        printf("nsstls: SUMMARY fail=%d\n", failures);
        printf("nsstls: DONE\n");
        return 1;
    }

    PRFileDesc *socket = PR_NewTCPSocket();
    check(socket != NULL, "NSPR TCP socket created");
    if (!socket) {
        CERT_DestroyCertificate(ca);
        CERT_DestroyCertificate(future_ca);
        NSS_Shutdown();
        printf("nsstls: SUMMARY fail=%d\n", failures);
        printf("nsstls: DONE\n");
        return 1;
    }
    PRNetAddr address;
    PR_InitializeNetAddr(PR_IpAddrAny, TLS_PORT, &address);
    address.inet.ip = PR_htonl(GATEWAY_IP);
    PRStatus connected = PR_Connect(socket, &address, PR_SecondsToInterval(10));
    check(connected == PR_SUCCESS, "NSPR TCP connection to the TLS fixture succeeds");
    if (connected != PR_SUCCESS) {
        printf("nsstls: connect failed: %s\n", error_text());
        PR_Close(socket);
        CERT_DestroyCertificate(ca);
        CERT_DestroyCertificate(future_ca);
        NSS_Shutdown();
        printf("nsstls: SUMMARY fail=%d\n", failures);
        printf("nsstls: DONE\n");
        return 1;
    }

    PRFileDesc *tls = SSL_ImportFD(NULL, socket);
    check(tls != NULL, "NSS SSL_ImportFD wraps the live NSPR TCP socket");
    if (!tls) {
        printf("nsstls: SSL_ImportFD failed: %s\n", error_text());
        PR_Close(socket);
        CERT_DestroyCertificate(ca);
        CERT_DestroyCertificate(future_ca);
        NSS_Shutdown();
        printf("nsstls: SUMMARY fail=%d\n", failures);
        printf("nsstls: DONE\n");
        return 1;
    }
    check(SSL_ResetHandshake(tls, PR_FALSE) == SECSuccess, "NSS client handshake is initialized");
    check(SSL_SetURL(tls, "tiger.test") == SECSuccess, "expected server hostname is configured");
    SECStatus handshake = SSL_ForceHandshake(tls);
    check(handshake == SECSuccess, "NSS TLS handshake completes with a verified server certificate");
    if (handshake != SECSuccess) {
        printf("nsstls: handshake failed: %s\n", error_text());
        PR_Close(tls);
        CERT_DestroyCertificate(ca);
        CERT_DestroyCertificate(future_ca);
        NSS_Shutdown();
        printf("nsstls: SUMMARY fail=%d\n", failures);
        printf("nsstls: DONE\n");
        return 1;
    }

    SSLChannelInfo info;
    memset(&info, 0, sizeof info);
    if (SSL_GetChannelInfo(tls, &info, sizeof info) == SECSuccess) {
        SSLCipherSuiteInfo suite;
        memset(&suite, 0, sizeof suite);
        const char *cipher = "unknown";
        if (SSL_GetCipherSuiteInfo(info.cipherSuite, &suite, sizeof suite) == SECSuccess) {
            cipher = suite.cipherSuiteName;
        }
        printf("nsstls: negotiated version=%s (0x%04x) cipher=%s (0x%04x) key_bits=%u\n",
               version_name(info.protocolVersion), (unsigned)info.protocolVersion, cipher,
               (unsigned)info.cipherSuite, (unsigned)info.authKeyBits);
        check(info.protocolVersion >= SSL_LIBRARY_VERSION_TLS_1_2,
              "negotiated protocol is TLS 1.2 or newer");
    } else {
        check(0, "negotiated channel information is available");
    }

    static const char request[] =
        "GET / HTTP/1.1\r\nHost: tiger.test\r\nConnection: close\r\n\r\n";
    check(send_all(tls, request, (int)sizeof request - 1),
          "encrypted HTTP request is written completely through partial sends");

    char response[8192];
    int status = 0;
    int body_offset = 0;
    int body_length = 0;
    int complete = recv_http(tls, response, sizeof response, &status, &body_offset, &body_length);
    check(complete && status == 200, "HTTP/1.1 response is fully framed over the NSS TLS channel");
    check(complete && body_length > 0 && strstr(response + body_offset, "Tiger fixture") != NULL,
          "application body was decrypted correctly");
    printf("nsstls: response status=%d body_bytes=%d total_bytes=%d\n", status, body_length,
           body_offset + body_length);

    check(PR_Close(tls) == PR_SUCCESS, "TLS descriptor is closed cleanly");
    // The client session cache holds a reference to the peer chain; release it
    // before asking NSS to shut down its certificate database.
    SSL_ClearSessionCache();

    // The same client and trust store must reject each invalid server fixture.
    // Each attempt opens a fresh TCP connection and TLS layer; a rejected
    // handshake never reaches the HTTP request below. Repeating the attempts
    // exercises descriptor/session cleanup before the final NSS_Shutdown.
    for (int attempt = 0; attempt < 2; attempt++) {
        expect_tls_rejection(8444, "expired server certificate is rejected", SEC_ERROR_EXPIRED_CERTIFICATE);
        expect_tls_rejection(8445, "wrong-hostname server certificate is rejected", SSL_ERROR_BAD_CERT_DOMAIN);
        expect_tls_rejection(8446, "untrusted server certificate is rejected", SEC_ERROR_UNKNOWN_ISSUER);
        expect_tls_rejection(8448, "not-yet-valid server certificate is rejected", SEC_ERROR_EXPIRED_CERTIFICATE);
        expect_tls_rejection(8447, "interrupted handshake is rejected without application data", 0);
    }

    check(expect_http_truncation(8449, "a post-handshake abrupt close is rejected as truncated"),
          "an abrupt close is never reported as a complete HTTP response");

    CERT_DestroyCertificate(ca);
    CERT_DestroyCertificate(future_ca);
    SECStatus shutdown = NSS_Shutdown();
    if (shutdown != SECSuccess) {
        printf("nsstls: shutdown failed: PR=%s NSS=%d\n", error_text(), (int)NSS_GetError());
        NSSError *stack = NSS_GetErrorStack();
        if (stack) {
            printf("nsstls:   NSS stack:");
            for (int i = 0; stack[i] != 0 && i < 8; i++) {
                printf(" %d", (int)stack[i]);
            }
            printf("\n");
        }
    }
    check(shutdown == SECSuccess, "NSS shuts down after the TLS exchange");

    printf("nsstls: SUMMARY fail=%d\n", failures);
    printf("nsstls: DONE\n");
    return failures == 0 ? 0 : 1;
}
