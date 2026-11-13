/* Genuine C++ runtime checks: Itanium exceptions, DWARF unwinding through
 * destructors, RTTI (dynamic_cast/typeid), the standard containers, and
 * libc++'s thread/mutex/condition_variable layer over the TigerOS pthreads
 * implementation. Built with -fexceptions -frtti against libc++abi,
 * libunwind and libc++, and executed as a guest process. */
// tiger-stack: 256
#include <condition_variable>
#include <link.h>
#include <map>
#include <memory>
#include <mutex>
#include <stdexcept>
#include <string>
#include <thread>
#include <vector>

#include "rt.h"

struct Guard {
    bool *flag;
    explicit Guard(bool *f) : flag(f) {}
    ~Guard() { *flag = true; }
};

struct Base {
    virtual ~Base() = default;
    virtual int value() const { return 1; }
};

struct Derived : Base {
    int value() const override { return 2; }
};

struct Unrelated {
    virtual ~Unrelated() = default;
};

static int throw_and_catch(int n)
{
    if (n == 0) {
        throw std::runtime_error("zero");
    }
    return n + throw_and_catch(n - 1);
}

static void nested()
{
    try {
        throw 7;
    } catch (int inner) {
        try {
            throw std::string("nested-") + std::to_string(inner);
        } catch (const std::string &text) {
            if (text == "nested-7") {
                throw;
            }
            throw 1;
        }
    }
}

// Free-standing C++ does not give `main` its hosted-language spelling.
static int phdr_objects;
static int phdr_eh_frames;
static int scan_phdrs(struct dl_phdr_info *info, size_t, void *)
{
    phdr_objects++;
    for (int i = 0; i < info->dlpi_phnum; i++) {
        if (info->dlpi_phdr[i].p_type == PT_GNU_EH_FRAME) {
            phdr_eh_frames++;
        }
    }
    return 0;
}

extern "C" int main()
{
    setvbuf(stdout, nullptr, _IONBF, 0);
    dl_iterate_phdr(scan_phdrs, nullptr);
    rt_check("cxx-dl-iterate-phdr", phdr_objects >= 1 && phdr_eh_frames >= 1);

    bool int_caught = false;
    try {
        throw 42;
    } catch (int value) {
        int_caught = value == 42;
    }
    rt_check("cxx-int-throw-catch", int_caught);

    /* A thrown std::runtime_error allocated by the C++ ABI, caught by a
     * reference to std::exception, with a working what() string. */
    bool caught = false;
    std::string message;
    try {
        throw std::runtime_error("tigeros-cxx");
    } catch (const std::exception &error) {
        caught = true;
        message = error.what();
    }
    rt_check("cxx-basic-throw-catch", caught && message == "tigeros-cxx");

    /* The exception must unwind through every frame between throw and catch. */
    bool unwound = false;
    int depth = -1;
    try {
        depth = throw_and_catch(5);
    } catch (const std::runtime_error &error) {
        unwound = std::string(error.what()) == "zero";
    }
    rt_check("cxx-stack-unwind-recursive", depth == -1 && unwound);

    /* A destructor on the unwound path runs exactly once. */
    bool destroyed = false;
    try {
        Guard guard(&destroyed);
        throw 42;
    } catch (int value) {
        if (value != 42) {
            destroyed = false;
        }
    }
    rt_check("cxx-destructor-runs-during-unwind", destroyed);

    /* Nested try/catch and a rethrow that leaves the inner handler. */
    bool nested_ok = false;
    try {
        nested();
    } catch (const std::string &text) {
        nested_ok = text == "nested-7";
    }
    rt_check("cxx-nested-try-catch-and-rethrow", nested_ok);

    /* RTTI: typeid and dynamic_cast in both directions. */
    Derived derived;
    Base *base = &derived;
    bool rtti = typeid(*base) == typeid(Derived) && typeid(Derived).name() != nullptr;
    rt_check("cxx-typeid-runtime-type", rtti);
    Derived *down = dynamic_cast<Derived *>(base);
    Unrelated *wrong = dynamic_cast<Unrelated *>(base);
    rt_check("cxx-dynamic-cast", down != nullptr && down->value() == 2 && wrong == nullptr);

    /* Standard containers and strings, including reallocation. */
    std::vector<int> numbers;
    for (int i = 0; i < 1000; i++) {
        numbers.push_back(i * 3);
    }
    std::map<std::string, int> counts;
    for (int i = 0; i < 100; i++) {
        counts[std::string("key-") + std::to_string(i % 10)]++;
    }
    auto owned = std::make_unique<Derived>();
    rt_check("cxx-std-containers", numbers.size() == 1000 && numbers[999] == 2997 && counts.size() == 10 &&
                                      counts["key-0"] == 10 && owned->value() == 2);

    /* Four threads, shared data protected by std::mutex, started together
     * through std::condition_variable. */
    std::mutex mutex;
    std::condition_variable start;
    int ready = 0;
    bool go = false;
    long counter = 0;
    std::vector<std::thread> threads;
    for (int t = 0; t < 4; t++) {
        threads.emplace_back([&] {
            {
                std::unique_lock<std::mutex> lock(mutex);
                ready++;
                start.notify_all();
                start.wait(lock, [&] { return go; });
            }
            for (int i = 0; i < 1000; i++) {
                std::lock_guard<std::mutex> lock(mutex);
                counter++;
            }
        });
    }
    {
        std::unique_lock<std::mutex> lock(mutex);
        start.wait(lock, [&] { return ready == 4; });
        go = true;
    }
    start.notify_all();
    for (auto &thread : threads) {
        thread.join();
    }
    rt_check("cxx-four-threads-mutex", counter == 4000);

    /* libc++'s thread_local support uses the ABI's thread exit hooks. */
    thread_local int tls_value = 0;
    tls_value = 11;
    std::thread tls_thread([] { tls_value = 99; });
    tls_thread.join();
    rt_check("cxx-thread-local-storage", tls_value == 11);

    return rt_finish("rt-cxx");
}
