// TigerOS ip: report the real interface state owned by the kernel.
// tiger-stack: 96
#include <stdio.h>
#include <string.h>
#include <tiger/syscall.h>

int main(int argc, char **argv)
{
    if (argc > 1 && strcmp(argv[1], "addr") != 0 && strcmp(argv[1], "route") != 0 && strcmp(argv[1], "link") != 0) {
        fprintf(stderr, "usage: ip [addr|route|link]\n");
        return 2;
    }
    char text[1024];
    long length = tiger_syscall(TIGER_SYS_NET_INFO, (long)text, (long)(sizeof text - 1), 0, 0);
    if (length < 0) {
        fprintf(stderr, "ip: network information unavailable (error %ld)\n", -length);
        return 1;
    }
    text[length] = 0;
    fputs(text, stdout);
    return 0;
}
