#include "common.h"

static const char marker[] = "relocation survived\n";
static const char *volatile markers[] = {
    marker,
    marker + 2,
};

void entry(void)
{
    win_say_a(markers[0]);
    win_say_a(markers[1]);
    win_exit(0);
}
