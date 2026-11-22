#include "common.h"

__declspec(dllimport) int absent_value(void);

void entry(void)
{
    char buffer[32];
    char *at = ascii_append(buffer, "unexpected value=");
    at = ascii_append_int(at, absent_value());
    ascii_append(at, "\n");
    win_say_a(buffer);
    win_exit(3);
}
