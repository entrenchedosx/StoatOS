/*
 * stoat-pcap - offline packet capture inspection for StoatOS.
 *
 * Reads classic pcap files (the format written by tcpdump, Wireshark,
 * dumpcap and most capture tools) and summarises Ethernet, IPv4, TCP, UDP,
 * ICMP, DNS, HTTP and TLS ClientHello metadata. It never opens a network
 * device: a capture is analysed as an ordinary file, so it needs no
 * privileges beyond reading that file.
 *
 * The wire formats are documented by the IETF (pcap, IPv4, TCP, UDP, DNS)
 * and the TLS 1.2/1.3 ClientHello layout by RFC 8446 and RFC 6066. This is an
 * independent implementation written for StoatOS; tcpdump/libpcap and
 * Wireshark are credited as the tools that define everyday pcap practice, not
 * as sources copied here.
 *
 * Copyright (c) 2026 StoatOS contributors. MIT licensed; see LICENSE.
 */

#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#define MAX_PACKET (256 * 1024)
#define MAX_PACKETS 1000000

static int verbose;
static unsigned errors;

static uint16_t be16(const unsigned char *p)
{
    return (uint16_t)((p[0] << 8) | p[1]);
}

static uint32_t be32(const unsigned char *p)
{
    return ((uint32_t)p[0] << 24) | ((uint32_t)p[1] << 16) | ((uint32_t)p[2] << 8) | p[3];
}

static uint16_t le16(const unsigned char *p)
{
    return (uint16_t)((p[1] << 8) | p[0]);
}

static uint32_t le32(const unsigned char *p)
{
    return ((uint32_t)p[3] << 24) | ((uint32_t)p[2] << 16) | ((uint32_t)p[1] << 8) | p[0];
}

static uint32_t get32(const unsigned char *p, int swap)
{
    return swap ? le32(p) : be32(p);
}

static uint16_t get16(const unsigned char *p, int swap)
{
    return swap ? le16(p) : be16(p);
}

static void usage(FILE *out)
{
    fputs("Usage: stoat-pcap [-v] [-c COUNT] FILE...\n"
          "\n"
          "Inspect classic pcap captures without opening a network device.\n"
          "\n"
          "  -v          include link addresses, TTL, IP id and TCP sequence\n"
          "  -c COUNT    stop after COUNT packets\n"
          "  --version   print the version and exit\n"
          "  -h, --help  print this help\n"
          "\n"
          "Exit status: 0 clean, 1 unreadable or unsupported file, 2 malformed\n"
          "or truncated capture.\n",
          out);
}

static void format_ipv4(char *out, size_t size, const unsigned char *p)
{
    snprintf(out, size, "%u.%u.%u.%u", p[0], p[1], p[2], p[3]);
}

static const char *ip_protocol(unsigned protocol)
{
    switch (protocol) {
    case 1: return "ICMP";
    case 6: return "TCP";
    case 17: return "UDP";
    case 47: return "GRE";
    case 50: return "ESP";
    case 51: return "AH";
    case 58: return "ICMPv6";
    case 89: return "OSPF";
    default: return "IP";
    }
}

static void tcp_flags(char out[9], unsigned flags)
{
    /* Keep the ordering stable and skip NS/ECE/CWR noise unless present. */
    unsigned n = 0;
    if (flags & 0x01) out[n++] = 'F';
    if (flags & 0x02) out[n++] = 'S';
    if (flags & 0x04) out[n++] = 'R';
    if (flags & 0x08) out[n++] = 'P';
    if (flags & 0x10) out[n++] = 'A';
    if (flags & 0x20) out[n++] = 'U';
    if (flags & 0x40) out[n++] = 'E';
    if (flags & 0x80) out[n++] = 'C';
    out[n] = '\0';
}

/* Reads a DNS name as a sequence of length-prefixed labels. Returns the number
 * of bytes consumed, or 0 on a malformed or compressed name. Compression
 * pointers are rejected rather than followed: a capture is untrusted input and
 * a pointer loop must not hang the analyser. */
static size_t dns_name(char *out, size_t size, const unsigned char *p, size_t available)
{
    size_t used = 0, written = 0;
    unsigned labels = 0;
    while (used < available && labels++ < 128) {
        unsigned length = p[used++];
        if (length == 0) {
            out[written] = '\0';
            return used;
        }
        if ((length & 0xc0) != 0 || length > 63 || used + length > available || written + length + 2 >= size)
            return 0;
        if (written)
            out[written++] = '.';
        memcpy(out + written, p + used, length);
        written += length;
        used += length;
    }
    return 0;
}

static const char *dns_type(unsigned type)
{
    switch (type) {
    case 1: return "A";
    case 2: return "NS";
    case 5: return "CNAME";
    case 6: return "SOA";
    case 12: return "PTR";
    case 15: return "MX";
    case 16: return "TXT";
    case 28: return "AAAA";
    case 33: return "SRV";
    case 65: return "HTTPS";
    default: return "?";
    }
}

static void inspect_dns(const unsigned char *p, size_t length, int swap)
{
    if (length < 12)
        return;
    unsigned flags = get16(p + 2, swap);
    unsigned questions = get16(p + 4, swap);
    unsigned answers = get16(p + 6, swap);
    if ((flags & 0x8000) == 0) {
        if (questions < 1)
            return;
        char name[256];
        size_t used = dns_name(name, sizeof(name), p + 12, length - 12);
        if (!used) {
            printf("  DNS malformed query name\n");
            errors++;
            return;
        }
        size_t at = 12 + used;
        unsigned type = at + 4 <= length ? get16(p + at, swap) : 0;
        printf("  DNS query %s %s\n", name, dns_type(type));
    } else {
        printf("  DNS response rcode=%u answers=%u\n", flags & 0x0f, answers);
    }
}

static void inspect_http(const unsigned char *p, size_t length)
{
    static const char *methods[] = { "GET", "POST", "HEAD", "PUT", "DELETE", "OPTIONS", "PATCH", "TRACE" };
    for (size_t m = 0; m < sizeof(methods) / sizeof(methods[0]); m++) {
        size_t n = strlen(methods[m]);
        if (length <= n + 1 || memcmp(p, methods[m], n) != 0 || p[n] != ' ')
            continue;
        size_t end = n + 1;
        while (end < length && p[end] != ' ' && p[end] != '\r' && p[end] != '\n')
            end++;
        char target[192];
        size_t target_length = end - (n + 1);
        if (target_length >= sizeof(target))
            target_length = sizeof(target) - 1;
        memcpy(target, p + n + 1, target_length);
        target[target_length] = '\0';
        char host[128] = "";
        for (size_t at = end; at + 6 < length; at++) {
            if ((at == n + 1 || p[at - 1] == '\n') && (p[at] == 'H' || p[at] == 'h') && memcmp(p + at + 1, "ost:", 4) == 0) {
                size_t value = at + 5;
                while (value < length && (p[value] == ' ' || p[value] == '\t'))
                    value++;
                size_t stop = value;
                while (stop < length && p[stop] != '\r' && p[stop] != '\n' && stop - value + 1 < sizeof(host))
                    stop++;
                memcpy(host, p + value, stop - value);
                host[stop - value] = '\0';
                break;
            }
        }
        if (host[0])
            printf("  HTTP %s %s host=%s\n", methods[m], target, host);
        else
            printf("  HTTP %s %s\n", methods[m], target);
        return;
    }
}

/* Finds the server_name extension in a TLS ClientHello. The handshake is
 * bounded by the record and the declared handshake length; every length is
 * validated against the remaining bytes. */
static int tls_sni(char *out, size_t size, const unsigned char *p, size_t length)
{
    if (length < 9 || p[0] != 0x16 || p[1] != 0x03)
        return 0;
    size_t record = be16(p + 3);
    if (record > length - 5)
        record = length - 5;
    const unsigned char *h = p + 5;
    if (record < 4 || h[0] != 0x01)
        return 0;
    size_t handshake = ((size_t)h[1] << 16) | ((size_t)h[2] << 8) | h[3];
    if (handshake > record - 4)
        return 0;
    h += 4;
    size_t left = handshake;
    if (left < 34)
        return 0;
    h += 34; /* client version and random */
    left -= 34;
    if (left < 1 || h[0] > left - 1)
        return 0;
    h += 1 + h[0];
    left -= 1 + h[0];
    if (left < 2)
        return 0;
    size_t suites = be16(h);
    if (suites > left - 2)
        return 0;
    h += 2 + suites;
    left -= 2 + suites;
    if (left < 1 || h[0] > left - 1)
        return 0;
    h += 1 + h[0];
    left -= 1 + h[0];
    if (left < 2)
        return 0;
    size_t extensions = be16(h);
    if (extensions > left - 2)
        return 0;
    h += 2;
    left = extensions;
    while (left >= 4) {
        unsigned type = be16(h);
        size_t extension = be16(h + 2);
        h += 4;
        left -= 4;
        if (extension > left)
            return 0;
        if (type == 0x0000 && extension >= 5) {
            size_t list = be16(h);
            if (list > extension - 2 || list < 3)
                return 0;
            unsigned name_type = h[2];
            size_t name = be16(h + 3);
            if (name_type != 0 || name == 0 || name > list - 3 || name >= size)
                return 0;
            memcpy(out, h + 5, name);
            out[name] = '\0';
            return 1;
        }
        h += extension;
        left -= extension;
    }
    return 0;
}

static void inspect_tcp(const unsigned char *p, size_t length, int swap)
{
    if (length < 20)
        return;
    unsigned source = get16(p, swap), destination = get16(p + 2, swap);
    unsigned header = (p[12] >> 4) * 4u;
    char flags[9];
    tcp_flags(flags, p[13]);
    if (header < 20 || header > length)
        return;
    size_t payload = length - header;
    printf("  TCP %u > %u flags=%s len=%zu\n", source, destination, flags, payload);
    if (verbose)
        printf("  tcp seq=%u ack=%u window=%u\n", get32(p + 4, swap), get32(p + 8, swap), get16(p + 14, swap));
    if (payload == 0)
        return;
    const unsigned char *body = p + header;
    if (destination == 80 || destination == 8080 || destination == 8000 || source == 80)
        inspect_http(body, payload);
    char sni[256];
    if (tls_sni(sni, sizeof(sni), body, payload))
        printf("  TLS ClientHello SNI=%s\n", sni);
}

static void inspect_udp(const unsigned char *p, size_t length, int swap)
{
    if (length < 8)
        return;
    unsigned source = get16(p, swap), destination = get16(p + 2, swap);
    size_t declared = get16(p + 4, swap);
    if (declared >= 8 && declared <= length)
        length = declared;
    printf("  UDP %u > %u len=%zu\n", source, destination, length - 8);
    if (source == 53 || destination == 53)
        inspect_dns(p + 8, length - 8, swap);
}

static unsigned checksum(const unsigned char *p, size_t length)
{
    uint32_t sum = 0;
    for (size_t i = 0; i + 1 < length; i += 2)
        sum += be16(p + i);
    if (length & 1)
        sum += (uint32_t)p[length - 1] << 8;
    while (sum >> 16)
        sum = (sum & 0xffff) + (sum >> 16);
    return (unsigned)(~sum & 0xffff);
}

static void inspect_ipv4(const unsigned char *p, size_t length, int swap)
{
    if (length < 20 || (p[0] >> 4) != 4)
        return;
    unsigned header = (p[0] & 0x0f) * 4u;
    size_t total = get16(p + 2, swap);
    unsigned protocol = p[9];
    if (header < 20 || header > length || total < header)
        return;
    if (total > length) {
        printf("  malformed: IPv4 length %zu exceeds captured bytes %zu\n", total, length);
        errors++;
        return;
    }
    unsigned valid = checksum(p, header);
    char source[16], destination[16];
    format_ipv4(source, sizeof(source), p + 12);
    format_ipv4(destination, sizeof(destination), p + 16);
    printf("IPv4 %s > %s %s ttl=%u len=%zu", source, destination, ip_protocol(protocol), p[8], total);
    if (valid)
        printf(" BAD-CHECKSUM");
    printf("\n");
    if (verbose)
        printf("  ip id=%u header=%u\n", get16(p + 4, swap), header);
    if (valid)
        errors++;
    const unsigned char *body = p + header;
    size_t body_length = total - header;
    if (protocol == 6)
        inspect_tcp(body, body_length, 0);
    else if (protocol == 17)
        inspect_udp(body, body_length, 0);
    else if (protocol == 1 && body_length >= 2)
        printf("ICMP type=%u code=%u\n", body[0], body[1]);
}

static void inspect_frame(const unsigned char *p, size_t length, unsigned linktype)
{
    if (linktype == 101) {
        inspect_ipv4(p, length, 0);
        return;
    }
    if (length < 14)
        return;
    unsigned ethertype = be16(p + 12);
    size_t offset = 14;
    while ((ethertype == 0x8100 || ethertype == 0x88a8) && length >= offset + 4) {
        ethertype = be16(p + offset + 2);
        offset += 4;
    }
    if (verbose)
        printf("  frame %02x:%02x:%02x:%02x:%02x:%02x > %02x:%02x:%02x:%02x:%02x:%02x type=0x%04x\n",
               p[0], p[1], p[2], p[3], p[4], p[5], p[6], p[7], p[8], p[9], p[10], p[11], ethertype);
    if (ethertype == 0x0800)
        inspect_ipv4(p + offset, length - offset, 0);
    else if (ethertype == 0x86dd && length >= offset + 40)
        printf("IPv6 next=%u len=%zu\n", p[offset + 6], length - offset);
}

static int inspect(const char *path, unsigned limit)
{
    FILE *file = fopen(path, "rb");
    if (!file) {
        fprintf(stderr, "stoat-pcap: %s: cannot open\n", path);
        return 1;
    }
    unsigned char header[24];
    if (fread(header, 1, sizeof(header), file) != sizeof(header)) {
        fprintf(stderr, "stoat-pcap: %s: shorter than a pcap header\n", path);
        fclose(file);
        return 1;
    }
    uint32_t magic = be32(header);
    int swap, nanos = 0;
    if (magic == 0xa1b2c3d4u || magic == 0xa1b23c4du) {
        swap = 0;
        nanos = magic == 0xa1b23c4du;
    } else if (magic == 0xd4c3b2a1u || magic == 0x4d3cb2a1u) {
        swap = 1;
        nanos = magic == 0x4d3cb2a1u;
    } else {
        fprintf(stderr, "stoat-pcap: %s: not a classic pcap file (magic 0x%08x)\n", path, magic);
        fclose(file);
        return 1;
    }
    unsigned linktype = get32(header + 20, swap);
    unsigned snaplen = get32(header + 16, swap);
    const char *link = linktype == 1 ? "Ethernet" : linktype == 101 ? "raw IPv4" : "unsupported";
    printf("%s: %s, snaplen %u, %s\n", path, link, snaplen, nanos ? "nanosecond" : "microsecond");
    if (linktype != 1 && linktype != 101) {
        fprintf(stderr, "stoat-pcap: %s: unsupported link type %u\n", path, linktype);
        fclose(file);
        return 1;
    }
    unsigned char *packet = malloc(MAX_PACKET);
    if (!packet) {
        fclose(file);
        return 1;
    }
    unsigned count = 0;
    uint64_t first_seconds = 0;
    int have_first = 0;
    while (limit == 0 || count < limit) {
        unsigned char record[16];
        size_t got = fread(record, 1, sizeof(record), file);
        if (got == 0)
            break;
        if (got != sizeof(record)) {
            printf("%s: malformed: truncated packet header after %u packets\n", path, count);
            errors++;
            break;
        }
        uint32_t seconds = get32(record, swap);
        uint32_t fraction = get32(record + 4, swap);
        uint32_t captured = get32(record + 8, swap);
        uint32_t original = get32(record + 12, swap);
        if (captured > MAX_PACKET) {
            printf("%s: malformed: packet %u claims %u bytes\n", path, count + 1, captured);
            errors++;
            break;
        }
        if (fread(packet, 1, captured, file) != captured) {
            printf("%s: malformed: packet %u is shorter than its header says\n", path, count + 1);
            errors++;
            break;
        }
        count++;
        if (!have_first) {
            first_seconds = seconds;
            have_first = 1;
        }
        double offset = (double)(seconds - (uint32_t)first_seconds) + (double)fraction / (nanos ? 1000000000.0 : 1000000.0);
        printf("%u %.6f captured=%u original=%u%s\n", count, offset, captured, original,
               captured < original ? " TRUNCATED" : "");
        if (captured < original) {
            printf("  capture truncated: %u of %u bytes\n", captured, original);
            errors++;
        }
        inspect_frame(packet, captured, linktype);
    }
    if (count == 0)
        printf("%s: no packets\n", path);
    free(packet);
    fclose(file);
    return errors ? 2 : 0;
}

int main(int argc, char **argv)
{
    unsigned limit = 0;
    int seen_file = 0;
    int status = 0;
    for (int i = 1; i < argc; i++) {
        if (!strcmp(argv[i], "-h") || !strcmp(argv[i], "--help")) {
            usage(stdout);
            return 0;
        }
        if (!strcmp(argv[i], "--version")) {
            puts("stoat-pcap 1.0.0");
            return 0;
        }
        if (!strcmp(argv[i], "-v")) {
            verbose = 1;
            continue;
        }
        if (!strcmp(argv[i], "-c")) {
            if (i + 1 >= argc || !(limit = (unsigned)strtoul(argv[++i], NULL, 10))) {
                fputs("stoat-pcap: -c needs a positive packet count\n", stderr);
                return 1;
            }
            continue;
        }
        if (argv[i][0] == '-') {
            fprintf(stderr, "stoat-pcap: unknown option %s\n", argv[i]);
            usage(stderr);
            return 1;
        }
        seen_file = 1;
        int result = inspect(argv[i], limit);
        if (result > status)
            status = result;
    }
    if (!seen_file) {
        usage(stderr);
        return 1;
    }
    return status;
}
