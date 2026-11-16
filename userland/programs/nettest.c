// TigerOS nettest: a guest-side end-to-end check of ICMP, DNS and HTTP.
// Everything here runs through the kernel's virtio-net driver and TCP/IP stack.
// tiger-stack: 256
#include <arpa/inet.h>
#include <errno.h>
#include <netdb.h>
#include <netinet/in.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/socket.h>
#include <sys/time.h>
#include <tiger/tiger.h>
#include <unistd.h>

static int failures;

static void result(const char *name, int ok, const char *detail)
{
    if (ok) {
        printf("nettest: PASS %s%s%s\n", name, detail && *detail ? " " : "", detail ? detail : "");
    } else {
        failures++;
        printf("nettest: FAIL %s%s%s\n", name, detail && *detail ? " " : "", detail ? detail : "");
    }
}

static unsigned short checksum(const unsigned char *data, int length)
{
    unsigned long sum = 0;
    for (int i = 0; i + 1 < length; i += 2) {
        sum += (unsigned)((data[i] << 8) | data[i + 1]);
    }
    if (length & 1) {
        sum += (unsigned)(data[length - 1] << 8);
    }
    while (sum >> 16) {
        sum = (sum & 0xffff) + (sum >> 16);
    }
    return (unsigned short)(~sum & 0xffff);
}

static int test_ping(void)
{
    struct sockaddr_in destination;
    memset(&destination, 0, sizeof destination);
    destination.sin_family = AF_INET;
    inet_pton(AF_INET, "10.0.2.2", &destination.sin_addr);
    int fd = socket(AF_INET, SOCK_DGRAM, IPPROTO_ICMP);
    if (fd < 0) {
        char detail[64];
        snprintf(detail, sizeof detail, "socket errno=%d", errno);
        result("icmp-socket", 0, detail);
        return 0;
    }
    struct timeval timeout = {2, 0};
    setsockopt(fd, SOL_SOCKET, SO_RCVTIMEO, &timeout, sizeof timeout);
    unsigned char packet[32];
    memset(packet, 0, sizeof packet);
    packet[0] = 8;
    packet[4] = 0x54;
    packet[5] = 0x01;
    packet[7] = 1;
    for (int i = 8; i < 32; i++) {
        packet[i] = (unsigned char)i;
    }
    unsigned short sum = checksum(packet, 32);
    packet[2] = (unsigned char)(sum >> 8);
    packet[3] = (unsigned char)sum;
    uint64_t started = tiger_monotonic_us();
    ssize_t sent = sendto(fd, packet, sizeof packet, 0, (struct sockaddr *)&destination, sizeof destination);
    unsigned char reply[128];
    struct {
        struct sockaddr_in from;
        unsigned char guard[16];
    } probe;
    memset(&probe, 0, sizeof probe);
    memset(probe.guard, 0xa5, sizeof probe.guard);
    /* An 8-byte source buffer still includes family, port and IPv4 address. A
     * 16-byte write would damage the canary behind it. */
    socklen_t from_length = 8;
    ssize_t received = sent > 0 ? recvfrom(fd, reply, sizeof reply, 0, (struct sockaddr *)&probe.from, &from_length) : -1;
    uint64_t elapsed = tiger_monotonic_us() - started;
    int guard_intact = 1;
    for (size_t i = 0; i < sizeof probe.guard; i++) {
        if (probe.guard[i] != 0xa5) {
            guard_intact = 0;
        }
    }
    char detail[128];
    if (received > 0 && reply[0] == 0 && guard_intact && from_length == sizeof(struct sockaddr_in)) {
        char address[INET_ADDRSTRLEN];
        inet_ntop(AF_INET, &probe.from.sin_addr, address, sizeof address);
        snprintf(detail, sizeof detail, "from=%s bytes=%zd time_us=%llu", address, received, (unsigned long long)elapsed);
        result("icmp", 1, detail);
        close(fd);
        return 1;
    }
    snprintf(detail, sizeof detail, "sent=%zd received=%zd errno=%d guard=%s addrlen=%u", sent, received, errno, guard_intact ? "intact" : "damaged", (unsigned)from_length);
    result("icmp", 0, detail);
    close(fd);
    return 0;
}

/* A read-only source-address record must be rejected before the kernel
 * consumes a datagram. The old RECVFROM2 path received first and only then
 * discovered that the record could not be written, losing the packet. */
static void test_recvfrom2_readonly_record(void)
{
    int fd = socket(AF_INET, SOCK_DGRAM, IPPROTO_ICMP);
    if (fd < 0) {
        result("recvfrom2-record-fault", 0, "socket failed");
        return;
    }
    struct timeval timeout = {2, 0};
    setsockopt(fd, SOL_SOCKET, SO_RCVTIMEO, &timeout, sizeof timeout);
    struct sockaddr_in destination;
    memset(&destination, 0, sizeof destination);
    destination.sin_family = AF_INET;
    inet_pton(AF_INET, "10.0.2.2", &destination.sin_addr);
    unsigned char packet[32];
    memset(packet, 0, sizeof packet);
    packet[0] = 8;
    packet[4] = 0x54;
    packet[5] = 0x02;
    packet[7] = 2;
    for (int i = 8; i < 32; i++) {
        packet[i] = (unsigned char)(i + 1);
    }
    unsigned short sum = checksum(packet, 32);
    packet[2] = (unsigned char)(sum >> 8);
    packet[3] = (unsigned char)sum;
    ssize_t sent = sendto(fd, packet, sizeof packet, 0, (struct sockaddr *)&destination, sizeof destination);

    struct tiger_recvfrom2 *record = mmap(0, 4096, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
    if (record == MAP_FAILED) {
        result("recvfrom2-record-fault", 0, "record mapping failed");
        close(fd);
        return;
    }
    record->capacity = sizeof(struct sockaddr_in);
    record->length = 0;
    if (mprotect(record, 4096, PROT_READ) != 0) {
        result("recvfrom2-record-fault", 0, "protecting the record failed");
        munmap(record, 4096);
        close(fd);
        return;
    }
    unsigned char reply[128];
    long status = sent > 0
        ? tiger_syscall(TIGER_SYS_RECVFROM2, fd, (long)reply, sizeof reply, (long)record)
        : -1;
    int rejected = status == -EFAULT;
    int untouched = record->length == 0;

    /* The same echo reply must still be available after the rejected call. */
    struct sockaddr_in from;
    socklen_t from_length = sizeof from;
    ssize_t received = recvfrom(fd, reply, sizeof reply, 0, (struct sockaddr *)&from, &from_length);
    int preserved = received > 0 && reply[0] == 0;
    char detail[96];
    snprintf(detail, sizeof detail, "status=%ld untouched=%s reply=%s", status, untouched ? "yes" : "no", preserved ? "yes" : "no");
    result("recvfrom2-record-fault", sent > 0 && rejected && untouched && preserved, detail);

    munmap(record, 4096);
    close(fd);
}

static void test_sockname_capacity(void)
{
    int fd = socket(AF_INET, SOCK_DGRAM, 0);
    if (fd < 0) {
        result("sockname-capacity", 0, "socket failed");
        return;
    }
    struct {
        unsigned char address[8];
        unsigned char guard[16];
    } probe;
    memset(&probe, 0, sizeof probe);
    memset(probe.guard, 0xa5, sizeof probe.guard);
    socklen_t capacity = sizeof probe.address;
    int ok = getsockname(fd, (struct sockaddr *)probe.address, &capacity) == 0;
    for (size_t i = 0; i < sizeof probe.guard; i++) {
        if (probe.guard[i] != 0xa5) {
            ok = 0;
        }
    }
    if (capacity != sizeof(struct sockaddr_in)) {
        ok = 0;
    }
    char detail[64];
    snprintf(detail, sizeof detail, "capacity=%u guard=%s", (unsigned)capacity, ok ? "intact" : "damaged");
    result("sockname-capacity", ok, detail);
    close(fd);
}

static void test_raw_recvfrom_rejects_address(void)
{
    int fd = socket(AF_INET, SOCK_DGRAM, 0);
    if (fd < 0) {
        result("recvfrom-raw-address", 0, "socket failed");
        return;
    }
    struct {
        unsigned char buffer[16];
        unsigned char address[16];
        unsigned char guard[16];
    } probe;
    memset(&probe, 0, sizeof probe);
    memset(probe.guard, 0xa5, sizeof probe.guard);
    /* The old ABI cannot know the address capacity. A non-null address must be
     * refused rather than writing 16 bytes into an unknown-sized object. */
    long status = tiger_syscall(TIGER_SYS_RECVFROM, fd, (long)probe.buffer, sizeof probe.buffer, (long)probe.address);
    int ok = status == -EINVAL;
    for (size_t i = 0; i < sizeof probe.guard; i++) {
        if (probe.guard[i] != 0xa5) {
            ok = 0;
        }
    }
    char detail[80];
    snprintf(detail, sizeof detail, "result=%ld guard=%s", status, ok ? "intact" : "damaged");
    result("recvfrom-raw-address", ok, detail);
    close(fd);
}

static int test_dns(void)
{
    /* This is the optional external check: it resolves a public name through the host's own resolver,
     * which this test does not control. Only a timeout is reported as "unavailable" (the host has no
     * working upstream, or it was slow); any other failure is a real one. Resolver correctness is
     * tested deterministically, against a local fixture, by `cargo xtask dnstest`. */
    struct hostent *host = gethostbyname("example.com");
    if (!host) {
        char detail[64];
        snprintf(detail, sizeof detail, "errno=%d", errno);
        if (errno == ETIMEDOUT) {
            printf("nettest: EXTERNAL-UNAVAILABLE dns %s (no answer from the host resolver)\n", detail);
        } else {
            result("dns", 0, detail);
        }
        return 0;
    }
    char address[INET_ADDRSTRLEN];
    inet_ntop(AF_INET, host->h_addr, address, sizeof address);
    char detail[64];
    snprintf(detail, sizeof detail, "example.com=%s", address);
    result("dns", 1, detail);
    return 1;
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

static int test_http(void)
{
    struct sockaddr_in destination;
    memset(&destination, 0, sizeof destination);
    destination.sin_family = AF_INET;
    destination.sin_port = htons(8080);
    inet_pton(AF_INET, "10.0.2.2", &destination.sin_addr);

    for (int attempt = 1; attempt <= 3; attempt++) {
        int fd = socket(AF_INET, SOCK_STREAM, IPPROTO_TCP);
        if (fd < 0) {
            break;
        }
        struct timeval timeout = {5, 0};
        setsockopt(fd, SOL_SOCKET, SO_RCVTIMEO, &timeout, sizeof timeout);
        setsockopt(fd, SOL_SOCKET, SO_SNDTIMEO, &timeout, sizeof timeout);
        if (connect(fd, (struct sockaddr *)&destination, sizeof destination) == 0) {
            const char *request = "GET / HTTP/1.1\r\nHost: 10.0.2.2:8080\r\nUser-Agent: TigerOS/0.8\r\nConnection: close\r\n\r\n";
            if (send_all(fd, request, strlen(request)) >= 0) {
                char response[4096];
                size_t received = 0;
                while (received < sizeof response - 1) {
                    ssize_t n = recv(fd, response + received, sizeof response - 1 - received, 0);
                    if (n <= 0) {
                        break;
                    }
                    received += (size_t)n;
                }
                response[received] = 0;
                int status = 0;
                if (received > 12 && strncmp(response, "HTTP/", 5) == 0) {
                    const char *space = strchr(response, ' ');
                    status = space ? atoi(space + 1) : 0;
                }
                int body_ok = strstr(response, "TigerOS network test") != NULL;
                char detail[128];
                snprintf(detail, sizeof detail, "status=%d bytes=%zu body=%s attempt=%d", status, received,
                         body_ok ? "ok" : "missing", attempt);
                result("http", status == 200 && body_ok, detail);
                close(fd);
                return status == 200 && body_ok;
            }
        }
        int saved = errno;
        close(fd);
        if (attempt == 3) {
            char detail[64];
            snprintf(detail, sizeof detail, "connect errno=%d", saved);
            result("http", 0, detail);
        } else {
            sleep(1);
        }
    }
    return 0;
}

int main(void)
{
    char text[512];
    long length = -1;
    /* DHCP completes after the desktop loop starts polling the NIC. Give it a
     * bounded window while sleeping, which lets the idle task run the stack. */
    for (int attempt = 0; attempt < 100; attempt++) {
        length = tiger_syscall(TIGER_SYS_NET_INFO, (long)text, (long)(sizeof text - 1), 0, 0);
        if (length > 0) {
            text[length] = 0;
            if (strstr(text, "state=connected")) {
                break;
            }
        }
        usleep(100000);
    }
    length = tiger_syscall(TIGER_SYS_NET_INFO, (long)text, (long)(sizeof text - 1), 0, 0);
    if (length > 0) {
        text[length] = 0;
        printf("nettest: interface %s", text);
        if (text[length - 1] != '\n') {
            printf("\n");
        }
    } else {
        printf("nettest: FAIL interface errno=%ld\n", -length);
        failures++;
    }
    test_ping();
    test_sockname_capacity();
    test_raw_recvfrom_rejects_address();
    test_recvfrom2_readonly_record();
    test_dns();
    test_http();
    printf("nettest: SUMMARY fail=%d\n", failures);
    printf("nettest: DONE\n");
    return failures == 0 ? 0 : 1;
}
