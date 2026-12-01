#include "common.h"

void entry(void)
{
    win_say_a("crash before fault\n");
    *(volatile int *)0 = 1;
    win_exit(1);
}
