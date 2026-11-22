#include "common.h"

__declspec(dllimport) int helper_add(int a, int b);
__declspec(dllimport) const char *helper_name(void);

void entry(void)
{
    char buffer[128];
    char *at = ascii_append(buffer, "dll sum=");
    at = ascii_append_int(at, helper_add(20, 22));
    at = ascii_append(at, " name=");
    at = ascii_append(at, helper_name());
    ascii_append(at, "\n");
    win_say_a(buffer);
    win_exit(0);
}
