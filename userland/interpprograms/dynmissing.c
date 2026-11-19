/* Linked against libmissing.so, which the guest image does not install. The
 * interpreter must report the missing dependency and exit 127. */
// tiger-link: libmissing.so
#include <stdio.h>

extern int missing_function(void);

int main(void)
{
    printf("dynmissing: BUG the missing library resolved\n");
    return missing_function();
}
