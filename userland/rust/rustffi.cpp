// The native Rust test exports stoat_rust_add; this translation unit proves a
// C++ runtime object can call it and be called back through the C ABI.
extern "C" int stoat_rust_add(int a, int b);

extern "C" int stoat_cxx_roundtrip(int a, int b)
{
    return stoat_rust_add(a, b) * 2;
}
