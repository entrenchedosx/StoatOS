/* A C++ shared object whose exception-handling runtime lives in the
 * executable: the throw, the unwind and the personality all cross the DSO
 * boundary. */
#include <stdexcept>
#include <string>

extern "C" void throw_from_library(int code)
{
    throw std::runtime_error(std::string("library-") + std::to_string(code));
}

/* The same object catches one of its own exceptions locally, then rethrows a
 * different type for the caller. */
extern "C" void catch_and_rethrow()
{
    try {
        throw 17;
    } catch (int value) {
        if (value != 17) {
            throw std::runtime_error("wrong-inner-value");
        }
        throw std::logic_error("library-rethrow");
    }
}
