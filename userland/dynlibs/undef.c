/* libundef.so references a symbol nothing defines: dlopen must fail cleanly. */
extern int this_symbol_does_not_exist(int);
int undef_call(int x)
{
    return this_symbol_does_not_exist(x);
}
