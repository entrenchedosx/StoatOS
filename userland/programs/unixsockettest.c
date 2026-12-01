/* AF_UNIX local socket acceptance test. */
// stoat-stack: 96
#include <errno.h>
#include <fcntl.h>
#include <poll.h>
#include <stdio.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/un.h>
#include <unistd.h>
#include "check.h"

static void check_pair(void)
{
    int sv[2] = {-1, -1};
    CHECK(socketpair(AF_UNIX, SOCK_STREAM, 0, sv) == 0);
    CHECK(sv[0] > 0 && sv[1] > 0);
    CHECK(send(sv[0], "left", 4, 0) == 4);
    char buffer[8] = {0};
    CHECK(recv(sv[1], buffer, sizeof buffer, 0) == 4 && memcmp(buffer, "left", 4) == 0);
    CHECK(send(sv[1], "right", 5, 0) == 5);
    memset(buffer, 0, sizeof buffer);
    CHECK(recv(sv[0], buffer, sizeof buffer, 0) == 5 && memcmp(buffer, "right", 5) == 0);

    struct pollfd ready = {.fd = sv[0], .events = POLLIN};
    CHECK(send(sv[1], "x", 1, 0) == 1);
    CHECK(poll(&ready, 1, 1000) == 1);
    CHECK(ready.revents & POLLIN);
    CHECK(recv(sv[0], buffer, 1, 0) == 1 && buffer[0] == 'x');

    CHECK(close(sv[0]) == 0);
    CHECK(recv(sv[1], buffer, sizeof buffer, 0) == 0);
    CHECK(close(sv[1]) == 0);
}

static void check_named(void)
{
    struct sockaddr_un address = {.sun_family = AF_UNIX};
    strcpy(address.sun_path, "/tmp/stoat-unix-test");
    unlink(address.sun_path);
    int listener = socket(AF_UNIX, SOCK_STREAM, 0);
    CHECK(listener > 0);
    CHECK(bind(listener, (struct sockaddr *)&address, sizeof address) == 0);
    CHECK(listen(listener, 4) == 0);
    int client = socket(AF_UNIX, SOCK_STREAM, 0);
    CHECK(client > 0);
    CHECK(connect(client, (struct sockaddr *)&address, sizeof address) == 0);
    int server = accept(listener, NULL, NULL);
    CHECK(server > 0);
    CHECK(send(client, "hello", 5, 0) == 5);
    char buffer[8] = {0};
    CHECK(recv(server, buffer, sizeof buffer, 0) == 5 && memcmp(buffer, "hello", 5) == 0);
    CHECK(send(server, "world", 5, 0) == 5);
    memset(buffer, 0, sizeof buffer);
    CHECK(recv(client, buffer, sizeof buffer, 0) == 5 && memcmp(buffer, "world", 5) == 0);
    CHECK(shutdown(client, SHUT_WR) == 0);
    CHECK(recv(server, buffer, sizeof buffer, 0) == 0);
    CHECK(close(server) == 0);
    CHECK(close(client) == 0);
    CHECK(close(listener) == 0);
    unlink(address.sun_path);
}

int main(void)
{
    check_pair();
    check_named();
    printf("unixsockettest PASS socketpair, named path, poll, EOF\n");
    return 0;
}
