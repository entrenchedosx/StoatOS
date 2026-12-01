/* The same program as sleeper.c with the smallest main stack the loader accepts
 * (16 KiB instead of 64 KiB), to show what the stack size contributes to the
 * memory a process costs. */
// stoat-stack: 16
#include "sleeper.c"
