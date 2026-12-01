// StoatOS nslookup: an A-record query through the kernel resolver.
// stoat-stack: 96
#include <arpa/inet.h>
#include <errno.h>
#include <netdb.h>
#include <stdio.h>
#include <string.h>

int main(int argc, char **argv)
{
    const char *name = argc > 1 ? argv[1] : "example.com";
    struct hostent *host = gethostbyname(name);
    if (!host) {
        fprintf(stderr, "nslookup: %s: %s\n", name, strerror(errno));
        return 1;
    }
    char address[INET_ADDRSTRLEN];
    inet_ntop(AF_INET, host->h_addr, address, sizeof address);
    printf("Server:  StoatOS resolver\n");
    printf("Name:    %s\n", host->h_name);
    printf("Address: %s\n", address);
    return 0;
}
