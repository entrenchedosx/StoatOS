/* Cross-shared-object C++ exceptions: the library throws std::runtime_error,
 * the executable catches it through std::exception, and the library's own
 * catch/rethrow frames are interleaved with the executable's unwinder. */
// stoat-link: libcxxthrow.so
// stoat-stack: 256
#include <dlfcn.h>
#include <stdexcept>
#include <string>

#include "rt.h"

extern "C" void throw_from_library(int code);
extern "C" void catch_and_rethrow();

extern "C" int main()
{
    setvbuf(stdout, nullptr, _IONBF, 0);

    bool caught = false;
    std::string message;
    try {
        throw_from_library(9);
    } catch (const std::exception &error) {
        caught = true;
        message = error.what();
    }
    rt_check("cxx-exception-across-shared-library", caught && message == "library-9");

    bool rethrown = false;
    try {
        catch_and_rethrow();
    } catch (const std::logic_error &error) {
        rethrown = std::string(error.what()) == "library-rethrow";
    } catch (...) {
        rethrown = false;
    }
    rt_check("cxx-catch-rethrow-inside-shared-library", rethrown);

    void *handle = dlopen("libcxxthrow.so", RTLD_NOW);
    rt_check("cxx-shared-library-dlopen", handle != nullptr);
    auto throw_fn = reinterpret_cast<void (*)(int)>(dlsym(handle, "throw_from_library"));
    Dl_info symbol_info = {};
    int addressed = throw_fn && dladdr(reinterpret_cast<void *>(throw_fn), &symbol_info) && symbol_info.dli_fname &&
                    std::string(symbol_info.dli_fname).find("libcxxthrow.so") != std::string::npos;
    rt_check("cxx-dladdr-shared-object", addressed);
    bool via_dlsym = false;
    try {
        if (throw_fn) {
            throw_fn(4);
        }
    } catch (const std::runtime_error &error) {
        via_dlsym = std::string(error.what()) == "library-4";
    }
    rt_check("cxx-exception-through-dlsym", via_dlsym);
    if (handle) {
        dlclose(handle);
    }

    return rt_finish("rt-cxx-dso");
}
