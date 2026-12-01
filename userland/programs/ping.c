// StoatOS ping: a real ICMP echo through the kernel's socket interface.
// stoat-stack: 96
#include <arpa/inet.h>
#include <errno.h>
#include <netdb.h>
#include <netinet/in.h>
#include <stdio.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/time.h>
#include <stoat/stoat.h>
#include <unistd.h>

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

int main(int argc, char **argv)
{
    const char *target = argc > 1 ? argv[1] : "10.0.2.2";
    struct sockaddr_in destination;
    memset(&destination, 0, sizeof destination);
    destination.sin_family = AF_INET;
    if (inet_pton(AF_INET, target, &destination.sin_addr) != 1) {
        struct hostent *host = gethostbyname(target);
        if (!host) {
            fprintf(stderr, "ping: %s: cannot resolve\n", target);
            return 1;
        }
        memcpy(&destination.sin_addr, host->h_addr, 4);
    }
    int fd = socket(AF_INET, SOCK_DGRAM, IPPROTO_ICMP);
    if (fd < 0) {
        fprintf(stderr, "ping: socket: %s\n", strerror(errno));
        return 1;
    }
    struct timeval timeout = {3, 0};
    setsockopt(fd, SOL_SOCKET, SO_RCVTIMEO, &timeout, sizeof timeout);

    unsigned char packet[64];
    memset(packet, 0, sizeof packet);
    int length = 32;
    packet[0] = 8; /* echo request */
    unsigned short ident = (unsigned short)(getpid() & 0xffff);
    packet[4] = (unsigned char)(ident >> 8);
    packet[5] = (unsigned char)ident;
    packet[6] = 0;
    packet[7] = 1;
    for (int i = 8; i < length; i++) {
        packet[i] = (unsigned char)i;
    }
    unsigned short sum = checksum(packet, length);
    packet[2] = (unsigned char)(sum >> 8);
    packet[3] = (unsigned char)sum;

    int replies = 0;
    for (int sequence = 1; sequence <= 3; sequence++) {
        packet[7] = (unsigned char)sequence;
        sum = checksum(packet, length);
        packet[2] = (unsigned char)(sum >> 8);
        packet[3] = (unsigned char)sum;
        uint64_t started = stoat_monotonic_us();
        ssize_t sent = sendto(fd, packet, (size_t)length, 0, (struct sockaddr *)&destination, sizeof destination);
        if (sent < 0) {
            fprintf(stderr, "ping: send: %s\n", strerror(errno));
            break;
        }
        unsigned char reply[128];
        struct sockaddr_in from;
        socklen_t from_length = sizeof from;
        ssize_t received = recvfrom(fd, reply, sizeof reply, 0, (struct sockaddr *)&from, &from_length);
        if (received < 0) {
            printf("Request timeout for icmp_seq=%d\n", sequence);
            continue;
        }
        uint64_t elapsed = stoat_monotonic_us() - started;
        char address[INET_ADDRSTRLEN];
        inet_ntop(AF_INET, &from.sin_addr, address, sizeof address);
        /* smoltcp hands the ICMP message (without the IPv4 header) to the
         * socket: type 0 is an echo reply. */
        int reply_type = received > 0 ? reply[0] : -1;
        printf("%zd bytes from %s: icmp_seq=%d time=%lu.%03lu ms%s\n", received, address, sequence,
               (unsigned long)(elapsed / 1000), (unsigned long)(elapsed % 1000),
               reply_type == 0 ? "" : " (unexpected type)");
        if (reply_type == 0) {
            replies++;
        }
    }
    close(fd);
    printf("--- %s ping statistics: %d transmitted, %d received\n", target, 3, replies);
    return replies > 0 ? 0 : 1;
}
