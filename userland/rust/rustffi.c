/* A separately compiled C function the Rust std test calls through FFI. */
int tiger_c_add(int a, int b)
{
    return a + b;
}
