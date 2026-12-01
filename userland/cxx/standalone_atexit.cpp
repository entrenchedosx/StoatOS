// __cxa_atexit/__cxa_finalize for the stock libc++ archive used by external
// static programs (the SpiderMonkey shell). StoatOS's normal libcxx.a uses
// userland/cxx/cxxrt.cpp; that file also defines __cxa_pure_virtual, which
// would collide with Mozilla's libpure_virtual, so this archive gets only the
// exit-registration half.
#include <stddef.h>
#include <sched.h>

extern "C" {

namespace {
struct Exit {
    void (*destructor)(void *);
    void *object;
    void *dso;
};
constexpr size_t MAX_EXIT_ENTRIES = 256;
Exit exit_table[MAX_EXIT_ENTRIES];
size_t exit_count = 0;
volatile int exit_lock = 0;

void lock()
{
    while (__atomic_exchange_n(&exit_lock, 1, __ATOMIC_ACQUIRE)) {
        sched_yield();
    }
}
void unlock()
{
    __atomic_store_n(&exit_lock, 0, __ATOMIC_RELEASE);
}
} // namespace

int __cxa_atexit(void (*destructor)(void *), void *object, void *dso)
{
    lock();
    int result = -1;
    if (exit_count < MAX_EXIT_ENTRIES) {
        exit_table[exit_count++] = {destructor, object, dso};
        result = 0;
    }
    unlock();
    return result;
}

void __cxa_finalize(void *dso)
{
    for (;;) {
        lock();
        Exit entry = {};
        bool found = false;
        for (size_t i = exit_count; i > 0; --i) {
            if (exit_table[i - 1].destructor && (dso == nullptr || exit_table[i - 1].dso == dso)) {
                entry = exit_table[i - 1];
                exit_table[i - 1].destructor = nullptr;
                found = true;
                break;
            }
        }
        unlock();
        if (!found) {
            return;
        }
        entry.destructor(entry.object);
    }
}

} // extern "C"
