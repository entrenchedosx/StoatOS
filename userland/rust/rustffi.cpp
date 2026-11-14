// The native Rust test exports tiger_rust_add; this translation unit proves a
// C++ runtime object can call it and be called back through the C ABI.
extern "C" int tiger_rust_add(int a, int b);

extern "C" int tiger_cxx_roundtrip(int a, int b)
{
    return tiger_rust_add(a, b) * 2;
}
