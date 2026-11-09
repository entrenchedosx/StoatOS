// TigerOS httpget: an HTTP/1.1 client over native TCP sockets.
// tiger-stack: 256
#include <arpa/inet.h>
#include <ctype.h>
#include <errno.h>
#include <netdb.h>
#include <netinet/in.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <strings.h>
#include <sys/socket.h>
#include <sys/time.h>
#include <unistd.h>

static uint64_t fnv1a(const unsigned char *data, size_t length)
{
    uint64_t hash = 1469598103934665603ULL;
    for (size_t i = 0; i < length; i++) {
        hash ^= data[i];
        hash *= 1099511628211ULL;
    }
    return hash;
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
        if (n == 0) {
            errno = EPIPE;
            return -1;
        }
        sent += (size_t)n;
    }
    return (ssize_t)sent;
}

static int header_value(const char *headers, const char *name, char *out, size_t capacity)
{
    size_t name_length = strlen(name);
    const char *line = headers;
    while (line && *line) {
        const char *end = strstr(line, "\r\n");
        if (!end) {
            break;
        }
        if ((size_t)(end - line) > name_length && strncasecmp(line, name, name_length) == 0 && line[name_length] == ':') {
            const char *value = line + name_length + 1;
            while (*value == ' ' || *value == '\t') {
                value++;
            }
            size_t length = (size_t)(end - value);
            if (length >= capacity) {
                length = capacity - 1;
            }
            memcpy(out, value, length);
            out[length] = 0;
            return 1;
        }
        line = end + 2;
    }
    return 0;
}

int main(int argc, char **argv)
{
    if (argc < 2) {
        fprintf(stderr, "usage: httpget http://host[:port]/path [output-file]\n");
        return 2;
    }
    const char *url = argv[1];
    const char *output_path = argc > 2 ? argv[2] : NULL;
    if (strncmp(url, "http://", 7) != 0) {
        fprintf(stderr, "httpget: only http:// URLs are supported (TLS is not implemented)\n");
        return 2;
    }
    const char *authority = url + 7;
    const char *slash = strchr(authority, '/');
    size_t authority_length = slash ? (size_t)(slash - authority) : strlen(authority);
    const char *path = slash ? slash : "/";

    char host[256];
    size_t host_length = authority_length;
    unsigned port = 80;
    const char *colon = memchr(authority, ':', authority_length);
    if (colon) {
        host_length = (size_t)(colon - authority);
        port = (unsigned)atoi(colon + 1);
    }
    if (host_length == 0 || host_length >= sizeof host || port == 0 || port > 65535) {
        fprintf(stderr, "httpget: invalid URL\n");
        return 2;
    }
    memcpy(host, authority, host_length);
    host[host_length] = 0;

    struct sockaddr_in destination;
    memset(&destination, 0, sizeof destination);
    destination.sin_family = AF_INET;
    destination.sin_port = htons((uint16_t)port);
    if (inet_pton(AF_INET, host, &destination.sin_addr) != 1) {
        struct hostent *resolved = gethostbyname(host);
        if (!resolved) {
            fprintf(stderr, "httpget: %s: %s\n", host, strerror(errno));
            return 1;
        }
        memcpy(&destination.sin_addr, resolved->h_addr, 4);
    }

    int fd = socket(AF_INET, SOCK_STREAM, IPPROTO_TCP);
    if (fd < 0) {
        fprintf(stderr, "httpget: socket: %s\n", strerror(errno));
        return 1;
    }
    struct timeval timeout = {8, 0};
    setsockopt(fd, SOL_SOCKET, SO_RCVTIMEO, &timeout, sizeof timeout);
    setsockopt(fd, SOL_SOCKET, SO_SNDTIMEO, &timeout, sizeof timeout);
    if (connect(fd, (struct sockaddr *)&destination, sizeof destination) < 0) {
        fprintf(stderr, "httpget: connect %s:%u: %s\n", host, port, strerror(errno));
        close(fd);
        return 1;
    }

    char request[1024];
    int request_length;
    if (port == 80) {
        request_length = snprintf(request, sizeof request,
                                  "GET %s HTTP/1.1\r\nHost: %s\r\nUser-Agent: TigerOS/0.8\r\nAccept: */*\r\nConnection: close\r\n\r\n",
                                  path, host);
    } else {
        request_length = snprintf(request, sizeof request,
                                  "GET %s HTTP/1.1\r\nHost: %s:%u\r\nUser-Agent: TigerOS/0.8\r\nAccept: */*\r\nConnection: close\r\n\r\n",
                                  path, host, port);
    }
    if (send_all(fd, request, (size_t)request_length) < 0) {
        fprintf(stderr, "httpget: send: %s\n", strerror(errno));
        close(fd);
        return 1;
    }

    size_t capacity = 1 << 20;
    unsigned char *response = malloc(capacity + 1);
    if (!response) {
        fprintf(stderr, "httpget: out of memory\n");
        close(fd);
        return 1;
    }
    size_t received = 0;
    while (received < capacity) {
        ssize_t n = recv(fd, response + received, capacity - received, 0);
        if (n < 0) {
            if (errno == EINTR) {
                continue;
            }
            fprintf(stderr, "httpget: recv: %s\n", strerror(errno));
            free(response);
            close(fd);
            return 1;
        }
        if (n == 0) {
            break;
        }
        received += (size_t)n;
    }
    close(fd);
    response[received] = 0;

    char *header_end = strstr((char *)response, "\r\n\r\n");
    if (!header_end) {
        fprintf(stderr, "httpget: malformed HTTP response (%zu bytes)\n", received);
        free(response);
        return 1;
    }
    size_t header_length = (size_t)(header_end - (char *)response) + 4;
    int status = 0;
    if (received > 12 && strncmp((char *)response, "HTTP/", 5) == 0) {
        const char *space = memchr(response, ' ', received);
        if (space) {
            status = atoi(space + 1);
        }
    }
    char content_length_text[32];
    long content_length = -1;
    if (header_value((char *)response, "Content-Length", content_length_text, sizeof content_length_text)) {
        content_length = atol(content_length_text);
    }
    unsigned char *body = response + header_length;
    size_t body_length = received - header_length;
    if (content_length >= 0 && body_length > (size_t)content_length) {
        body_length = (size_t)content_length;
    }
    fprintf(stderr, "httpget: status=%d content-length=%ld received=%zu body=%zu fnv=%016llx\n", status, content_length,
            received, body_length, (unsigned long long)fnv1a(body, body_length));
    if (output_path) {
        FILE *out = fopen(output_path, "wb");
        if (!out) {
            fprintf(stderr, "httpget: %s: %s\n", output_path, strerror(errno));
            free(response);
            return 1;
        }
        if (fwrite(body, 1, body_length, out) != body_length || fclose(out) != 0) {
            fprintf(stderr, "httpget: write %s failed\n", output_path);
            free(response);
            return 1;
        }
    } else if (body_length) {
        if (fwrite(body, 1, body_length, stdout) != body_length) {
            free(response);
            return 1;
        }
    }
    free(response);
    return status >= 200 && status < 400 ? 0 : 1;
}
