#include "common.h"

__declspec(dllimport) int forward_sum(int a, int b);

void entry(void)
{
    char buffer[64];
    char *at = ascii_append(buffer, "forward sum=");
    at = ascii_append_int(at, forward_sum(20, 22));
    ascii_append(at, "\n");
    win_say_a(buffer);
    win_exit(0);
}
