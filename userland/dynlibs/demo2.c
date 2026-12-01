/* libdemo2.so depends on libdemo.so (DT_NEEDED chain). */
// stoat-needs: libdemo.so
extern int demo_add(int, int);
extern int demo_counter;

int demo2_sum3(int a, int b, int c)
{
    return demo_add(demo_add(a, b), c);
}

int demo2_counter_via_lib(void)
{
    return demo_counter;
}
