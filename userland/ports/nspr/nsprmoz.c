/*
 * StoatOS NSPR integration application.
 *
 * This is a Mozilla portability-layer program, not a StoatOS imitation: every
 * call below is NSPR 4.35's own public API. It performs one workload that joins
 * the subsystems a browser's runtime uses at start-up:
 *
 *   1. initialise NSPR and allocate thread-private storage;
 *   2. read a configuration file with PR_Open/PR_Read/PR_GetFileInfo;
 *   3. start a worker on NSPR's thread API that writes its own file;
 *   4. wait for the worker on a condition variable with a real timeout;
 *   5. resolve and connect to a TCP server, exchange an HTTP request, and
 *      validate the bytes that come back;
 *   6. join the worker, write a report with PR_Open/PR_Write, read it back and
 *      verify it, then exit through PR_ProcessExit.
 *
 * The harness reads `nsprmoz: PASS/FAIL` lines from the serial log, so each
 * statement below is a result the guest itself produced.
 */
// stoat-stack: 384
#include <prcvar.h>
#include <prerror.h>
#include <prinit.h>
#include <prinrval.h>
#include <prlock.h>
#include <prmem.h>
#include <prnetdb.h>
#include <prio.h>
#include <prthread.h>
#include <prtime.h>
#include <stdarg.h>
#include <stdio.h>
#include <string.h>

#define CONFIG_PATH "/usr/share/stoat/nspr-mozilla.conf"
#define WORKER_PATH "/home/stoat/nspr-worker.log"
#define REPORT_PATH "/home/stoat/nspr-mozilla-report.txt"
#define GATEWAY_IP 0x0a000202u /* 10.0.2.2: QEMU's host-network alias */

static int passed, failed;

static void check(const char *name, int ok, const char *format, ...)
{
    if (ok) {
        printf("nsprmoz: PASS %s\n", name);
        passed++;
        return;
    }
    char reason[400];
    va_list arguments;
    va_start(arguments, format);
    vsnprintf(reason, sizeof reason, format, arguments);
    va_end(arguments);
    printf("nsprmoz: FAIL %s: %s\n", name, reason);
    failed++;
}

static PRLock *lock;
static PRCondVar *condition;
static int worker_state;
static int worker_bytes;
static int host_port;
static int udp_port;

/* ---- worker ------------------------------------------------------------ */

static void worker(void *argument)
{
    (void)argument;
    const char line[] = "worker: NSPR thread wrote this through PR_Write\n";
    /* No PR_SYNC: StoatOS refuses O_SYNC at open (there is no synchronous-write
     * flag; durability is fsync/msync). NSPR's other flags map directly. */
    PRFileDesc *file = PR_Open(WORKER_PATH, PR_RDWR | PR_CREATE_FILE | PR_TRUNCATE, 0600);
    int written = 0;
    if (file) {
        written = (int)PR_Write(file, line, (PRInt32)sizeof line - 1);
        PR_Close(file);
    }
    PR_Lock(lock);
    worker_bytes = written;
    worker_state = 1;
    PR_NotifyCondVar(condition);
    PR_Unlock(lock);
}

/* ---- configuration ----------------------------------------------------- */

/* Reads `key=value` lines into `*value`. Returns 1 when the key was found. */
static int config_value(const char *text, const char *key, char *value, int capacity)
{
    size_t key_length = strlen(key);
    for (const char *line = text; line && *line;) {
        if (strncmp(line, key, key_length) == 0 && line[key_length] == '=') {
            const char *start = line + key_length + 1;
            const char *end = strchr(start, '\n');
            size_t length = end ? (size_t)(end - start) : strlen(start);
            if (length >= (size_t)capacity) {
                length = (size_t)capacity - 1;
            }
            memcpy(value, start, length);
            value[length] = 0;
            return 1;
        }
        line = strchr(line, '\n');
        if (line) {
            line++;
        }
    }
    return 0;
}

static int load_config(char *host, int host_capacity)
{
    PRFileDesc *file = PR_Open(CONFIG_PATH, PR_RDONLY, 0);
    if (!file) {
        return 0;
    }
    PRFileInfo info;
    if (PR_GetFileInfo(CONFIG_PATH, &info) != PR_SUCCESS || info.size <= 0 || info.size > 4096) {
        PR_Close(file);
        return 0;
    }
    char text[4097];
    PRInt32 got = PR_Read(file, text, (PRInt32)sizeof text - 1);
    PR_Close(file);
    if (got <= 0) {
        return 0;
    }
    text[got] = 0;
    char port[16] = {0};
    char udp[16] = {0};
    if (!config_value(text, "host", host, host_capacity) || !config_value(text, "port", port, sizeof port)) {
        return 0;
    }
    host_port = atoi(port);
    if (config_value(text, "udp_port", udp, sizeof udp)) {
        udp_port = atoi(udp);
    }
    return host_port > 0;
}

/* ---- main -------------------------------------------------------------- */

int main(void)
{
    printf("nsprmoz: START version=%s\n", PR_VERSION);
    PR_Init(PR_USER_THREAD, PR_PRIORITY_NORMAL, 0);
    check("init", PR_Initialized() == PR_TRUE, "PR_Initialized() is false");

    /* 1. Thread-private storage on the runtime's own key allocator. */
    PRUintn key = 0;
    int private_ok = 0;
    if (PR_NewThreadPrivateIndex(&key, NULL) == PR_SUCCESS) {
        PR_SetThreadPrivate(key, (void *)0x1234);
        private_ok = PR_GetThreadPrivate(key) == (void *)0x1234;
    }
    check("thread-private", private_ok, "PR_NewThreadPrivateIndex/PR_SetThreadPrivate failed: error=%d", PR_GetError());

    /* 2. Configuration through NSPR's file API. */
    char host[64] = {0};
    int config_ok = load_config(host, sizeof host);
    check("config-read", config_ok, "cannot read %s: error=%d", CONFIG_PATH, PR_GetError());
    if (!config_ok) {
        printf("nsprmoz: SUMMARY pass=%d fail=%d\n", passed, failed);
        printf("nsprmoz: DONE\n");
        fflush(NULL);
        return 1;
    }
    printf("nsprmoz: config host=%s port=%d udp=%d\n", host, host_port, udp_port);

    lock = PR_NewLock();
    condition = lock ? PR_NewCondVar(lock) : NULL;
    check("sync-create", lock != NULL && condition != NULL, "PR_NewLock/PR_NewCondVar returned NULL");

    /* 3. Worker thread with its own file I/O. */
    PRThread *thread = NULL;
    if (lock && condition) {
        thread = PR_CreateThread(PR_USER_THREAD, worker, NULL, PR_PRIORITY_NORMAL, PR_GLOBAL_THREAD, PR_JOINABLE_THREAD, 0);
    }
    check("worker-start", thread != NULL, "PR_CreateThread failed: error=%d", PR_GetError());

    /* 4. A timed wait: the worker signals, and the wait must return with the
     * state it published rather than spin or time out. */
    int waited = 0;
    if (thread && lock && condition) {
        PRIntervalTime start = PR_IntervalNow();
        PR_Lock(lock);
        while (!worker_state) {
            PRStatus status = PR_WaitCondVar(condition, PR_SecondsToInterval(5));
            if (status != PR_SUCCESS) {
                break;
            }
        }
        waited = worker_state;
        PR_Unlock(lock);
        unsigned elapsed = PR_IntervalToMilliseconds(PR_IntervalNow() - start);
        check("worker-signal", waited == 1, "the worker did not signal within 5 s (%u ms)", elapsed);
        printf("nsprmoz: worker signalled after %u ms\n", elapsed);
    }
    check("worker-file", worker_bytes > 0, "the worker wrote %d bytes", worker_bytes);

    /* 5. Real TCP: resolve the configured name, connect, send, receive. */
    PRNetAddr address;
    memset(&address, 0, sizeof address);
    int numeric = PR_StringToNetAddr(host, &address) == PR_SUCCESS;
    if (numeric) {
        address.inet.port = PR_htons((PRUint16)host_port);
    } else {
        char buffer[PR_NETDB_BUF_SIZE];
        PRHostEnt entry;
        memset(&entry, 0, sizeof entry);
        PRStatus resolved = PR_FAILURE;
        for (int attempt = 0; attempt < 20; attempt++) {
            resolved = PR_GetHostByName(host, buffer, (PRIntn)sizeof buffer, &entry);
            if (resolved == PR_SUCCESS) {
                break;
            }
            PR_Sleep(PR_MillisecondsToInterval(300));
        }
        check("dns", resolved == PR_SUCCESS, "PR_GetHostByName(%s) failed: error=%d", host, PR_GetError());
        if (resolved == PR_SUCCESS) {
            check("dns-enumerate", PR_EnumerateHostEnt(0, &entry, (PRUint16)host_port, &address) > 0,
                  "PR_EnumerateHostEnt failed: error=%d", PR_GetError());
        }
    }
    check("address", PR_NetAddrFamily(&address) == PR_AF_INET && address.inet.ip != 0, "no usable IPv4 address for %s", host);

    /* A separate public-name lookup proves the resolver path itself, not only
     * the numeric-literal conversion used to reach the fixture. */
    {
        char buffer[PR_NETDB_BUF_SIZE];
        PRHostEnt entry;
        memset(&entry, 0, sizeof entry);
        PRStatus resolved = PR_FAILURE;
        for (int attempt = 0; attempt < 20; attempt++) {
            resolved = PR_GetHostByName("example.com", buffer, (PRIntn)sizeof buffer, &entry);
            if (resolved == PR_SUCCESS) {
                break;
            }
            PR_Sleep(PR_MillisecondsToInterval(300));
        }
        check("dns-public", resolved == PR_SUCCESS, "PR_GetHostByName(example.com) failed: error=%d", PR_GetError());
    }

    PRFileDesc *socket = NULL;
    for (int attempt = 0; attempt < 10 && !socket; attempt++) {
        socket = PR_NewTCPSocket();
        if (socket && PR_Connect(socket, &address, PR_SecondsToInterval(3)) == PR_SUCCESS) {
            break;
        }
        if (socket) {
            PR_Close(socket);
            socket = NULL;
        }
        PR_Sleep(PR_MillisecondsToInterval(300));
    }
    check("tcp-connect", socket != NULL, "could not connect to %s:%d: error=%d", host, host_port, PR_GetError());

    int body_ok = 0;
    int response_bytes = 0;
    if (socket) {
        char request[256];
        int request_length =
            snprintf(request, sizeof request, "GET /nspr-integration HTTP/1.1\r\nHost: %s:%d\r\nConnection: close\r\n\r\n", host, host_port);
        PRInt32 sent = PR_Send(socket, request, request_length, 0, PR_SecondsToInterval(5));
        check("tcp-send", sent == request_length, "PR_Send returned %d of %d", (int)sent, request_length);

        char response[4096];
        int length = 0;
        while (length < (int)sizeof response - 1) {
            PRInt32 got = PR_Recv(socket, response + length, (PRInt32)(sizeof response - 1 - length), 0, PR_SecondsToInterval(5));
            if (got <= 0) {
                break;
            }
            length += (int)got;
        }
        response[length] = 0;
        response_bytes = length;
        body_ok = length > 0 && strstr(response, "Mozilla NSPR on StoatOS") != NULL && strncmp(response, "HTTP/1.1 200", 12) == 0;
        check("tcp-exchange", body_ok, "received %d bytes: [%.32s]", length, response);
        check("tcp-close", PR_Close(socket) == PR_SUCCESS, "PR_Close failed");
    }

    /* 6. Join the worker and write the run report through NSPR's file API. */
    int joined = thread && PR_JoinThread(thread) == PR_SUCCESS;
    check("worker-join", joined, "PR_JoinThread failed: error=%d", PR_GetError());

    char report[512];
    int report_length = snprintf(report, sizeof report,
                                 "Mozilla NSPR %s integration run\n"
                                 "host=%s port=%d\n"
                                 "worker_bytes=%d\n"
                                 "http_status=%s\n"
                                 "response_bytes=%d\n",
                                 PR_GetVersion(), host, host_port, worker_bytes, body_ok ? "200" : "failed", response_bytes);
    PRFileDesc *out = PR_Open(REPORT_PATH, PR_RDWR | PR_CREATE_FILE | PR_TRUNCATE, 0600);
    check("report-open", out != NULL, "PR_Open(%s) failed: error=%d", REPORT_PATH, PR_GetError());
    if (out) {
        PRInt32 written = PR_Write(out, report, report_length);
        check("report-write", written == report_length, "PR_Write returned %d of %d", (int)written, report_length);
        check("report-seek", PR_Seek(out, 0, PR_SEEK_SET) == 0, "PR_Seek failed");
        char back[512] = {0};
        PRInt32 got = PR_Read(out, back, (PRInt32)sizeof back - 1);
        check("report-readback", got == report_length && memcmp(back, report, (size_t)report_length) == 0, "read back %d of %d bytes", (int)got,
              report_length);
        PR_Close(out);
    }

    printf("nsprmoz: SUMMARY pass=%d fail=%d\n", passed, failed);
    printf("nsprmoz: DONE\n");
    fflush(NULL);
    /* The documented Mozilla way to end a process that owns NSPR resources. */
    PR_ProcessExit(failed == 0 ? 0 : 1);
    return failed == 0 ? 0 : 1;
}
