// StoatOS listening-socket test: real inbound connections, readiness and
// backlog behaviour. The host fixture connects through QEMU's user-network
// port forward, so every accepted connection below crossed the guest's own
// virtio-net driver and TCP stack.
//
// The first check is the regression: an idle listener must not report POLLIN.
// The kernel used to set POLLIN for any socket in LISTEN, which made blocking
// accept() take the wrong branch and is what this test exists to prevent.
//
// stoat-stack: 256
#include <arpa/inet.h>
#include <errno.h>
#include <fcntl.h>
#include <netinet/in.h>
#include <poll.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>
#include <sys/socket.h>
#include <stoat/stoat.h>
#include <unistd.h>

#define LISTEN_PORT 8099

static int failures;

static void check(const char *name, int ok, const char *detail)
{
    if (ok) {
        printf("listentest: PASS %s%s%s\n", name, detail && *detail ? " " : "", detail ? detail : "");
    } else {
        failures++;
        printf("listentest: FAIL %s%s%s\n", name, detail && *detail ? " " : "", detail ? detail : "");
    }
}

static void marker(const char *name)
{
    printf("listentest: %s\n", name);
    fflush(stdout);
}

static int wait_connected(void)
{
    char text[512];
    for (int attempt = 0; attempt < 100; attempt++) {
        long length = stoat_syscall(STOAT_SYS_NET_INFO, (long)text, (long)(sizeof text - 1), 0, 0);
        if (length > 0) {
            text[length] = 0;
            if (strstr(text, "state=connected")) {
                return 1;
            }
        }
        usleep(100000);
    }
    return 0;
}

static int open_listener(void)
{
    int fd = socket(AF_INET, SOCK_STREAM, 0);
    if (fd < 0) {
        return -1;
    }
    int one = 1;
    setsockopt(fd, SOL_SOCKET, SO_REUSEADDR, &one, sizeof one);
    struct sockaddr_in address;
    memset(&address, 0, sizeof address);
    address.sin_family = AF_INET;
    address.sin_port = htons(LISTEN_PORT);
    address.sin_addr.s_addr = htonl(INADDR_ANY);
    if (bind(fd, (struct sockaddr *)&address, sizeof address) != 0) {
        int saved = errno;
        close(fd);
        errno = saved;
        return -1;
    }
    if (listen(fd, 4) != 0) {
        int saved = errno;
        close(fd);
        errno = saved;
        return -1;
    }
    return fd;
}

static ssize_t send_all(int fd, const char *data, size_t length)
{
    size_t sent = 0;
    while (sent < length) {
        ssize_t n = send(fd, data + sent, length - sent, 0);
        if (n < 0) {
            if (errno == EINTR) {
                continue;
            }
            return -1;
        }
        sent += (size_t)n;
    }
    return (ssize_t)sent;
}

/// Reads one newline-terminated request from `fd`; -1 means the connection
/// closed or produced nothing within the bounded wait.
static int read_line(int fd, char *out, size_t capacity)
{
    size_t used = 0;
    out[0] = 0;
    while (used + 1 < capacity) {
        struct pollfd ready = {fd, POLLIN, 0};
        if (poll(&ready, 1, 5000) <= 0) {
            return -1;
        }
        ssize_t n = recv(fd, out + used, capacity - 1 - used, 0);
        if (n <= 0) {
            return -1;
        }
        used += (size_t)n;
        out[used] = 0;
        if (memchr(out, '\n', used)) {
            return (int)used;
        }
    }
    return -1;
}

static int echo_line(int fd, const char *line)
{
    char message[128];
    snprintf(message, sizeof message, "echo:%s", line);
    return send_all(fd, message, strlen(message)) == (ssize_t)strlen(message);
}

static int accept_one(int listener, char *line, size_t capacity, char *peer, size_t peer_capacity)
{
    struct sockaddr_in address;
    socklen_t length = sizeof address;
    int connection = accept(listener, (struct sockaddr *)&address, &length);
    if (connection < 0) {
        snprintf(peer, peer_capacity, "accept errno=%d", errno);
        return -1;
    }
    unsigned char *bytes = (unsigned char *)&address.sin_addr.s_addr;
    snprintf(peer, peer_capacity, "%u.%u.%u.%u:%u", bytes[0], bytes[1], bytes[2], bytes[3],
             (unsigned)ntohs(address.sin_port));
    if (read_line(connection, line, capacity) <= 0 || !echo_line(connection, line)) {
        close(connection);
        return -1;
    }
    close(connection);
    return connection;
}

int main(void)
{
    if (wait_connected()) {
        check("interface-connected", 1, "");
    } else {
        check("interface-connected", 0, "no DHCP lease");
    }

    int listener = open_listener();
    if (listener < 0) {
        char detail[64];
        snprintf(detail, sizeof detail, "bind/listen errno=%d", errno);
        check("listener-created", 0, detail);
        printf("listentest: SUMMARY fail=%d\n", failures);
        printf("listentest: DONE\n");
        return 1;
    }
    check("listener-created", 1, "");

    // Regression: an idle listener is not readable. 300 ms is far longer than
    // a poll of an idle socket needs to answer either way, and no client is
    // connected yet, so any readiness here is false readiness.
    struct pollfd idle = {listener, POLLIN, 0};
    int idle_ready = poll(&idle, 1, 300);
    char detail[96];
    snprintf(detail, sizeof detail, "ready=%d revents=0x%x", idle_ready, (unsigned)idle.revents);
    check("idle-listener-not-readable", idle_ready == 0 && idle.revents == 0, detail);

    // A non-blocking accept with an empty queue must report EAGAIN rather than
    // inventing a connection.
    int flags = fcntl(listener, F_GETFL, 0);
    fcntl(listener, F_SETFL, flags | O_NONBLOCK);
    errno = 0;
    int early = accept(listener, 0, 0);
    int early_errno = errno;
    fcntl(listener, F_SETFL, flags & ~O_NONBLOCK);
    snprintf(detail, sizeof detail, "result=%d errno=%d", early, early_errno);
    check("nonblocking-accept-would-block", early < 0 && (early_errno == EAGAIN || early_errno == EWOULDBLOCK), detail);

    // One blocking accept, driven by a real host connection. The host waits
    // for this marker before connecting.
    marker("CONNECT-ONE");
    char line[128];
    char peer[64];
    accept_one(listener, line, sizeof line, peer, sizeof peer);
    snprintf(detail, sizeof detail, "peer=%s line=%s", peer, line);
    check("blocking-accept", strcmp(line, "hello-one\n") == 0, detail);

    // Four clients connect while this thread sleeps; all four handshakes must
    // complete before accept is called, so the queue really holds several
    // connections instead of only the one the old accept path recreated.
    marker("BATCH-READY");
    usleep(3000000);
    int batch = 0;
    unsigned payloads = 0;
    for (int i = 0; i < 4; i++) {
        struct pollfd ready = {listener, POLLIN, 0};
        if (poll(&ready, 1, 3000) <= 0) {
            break;
        }
        int connection = accept(listener, 0, 0);
        if (connection < 0) {
            break;
        }
        if (read_line(connection, line, sizeof line) > 0 && strncmp(line, "batch-", 6) == 0) {
            int index = line[6] - '0';
            if (index >= 0 && index < 4) {
                payloads |= 1u << index;
            }
            echo_line(connection, line);
        }
        close(connection);
        batch++;
    }
    snprintf(detail, sizeof detail, "accepted=%d payloads=0x%x", batch, payloads);
    check("multiple-pending-connections", batch == 4 && payloads == 0xfu, detail);

    // Backlog overflow: five clients connect during a sleep while the queue
    // holds four. Exactly four may be accepted; the excess handshake is
    // dropped, and the listener must stay usable afterwards.
    marker("OVERFLOW-READY");
    usleep(3000000);
    int overflow = 0;
    for (int i = 0; i < 8; i++) {
        struct pollfd ready = {listener, POLLIN, 0};
        if (poll(&ready, 1, 800) <= 0) {
            break;
        }
        int connection = accept(listener, 0, 0);
        if (connection < 0) {
            break;
        }
        if (read_line(connection, line, sizeof line) > 0) {
            echo_line(connection, line);
        }
        close(connection);
        overflow++;
    }
    snprintf(detail, sizeof detail, "accepted=%d", overflow);
    check("backlog-overflow-drops-excess", overflow == 4, detail);

    marker("FINAL-READY");
    accept_one(listener, line, sizeof line, peer, sizeof peer);
    snprintf(detail, sizeof detail, "peer=%s line=%s", peer, line);
    check("listener-accepts-after-overflow", strcmp(line, "final\n") == 0, detail);

    close(listener);
    printf("listentest: SUMMARY fail=%d\n", failures);
    printf("listentest: DONE\n");
    return failures == 0 ? 0 : 1;
}
