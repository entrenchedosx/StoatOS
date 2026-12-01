// The part of the Itanium C++ ABI runtime that a program without exceptions or RTTI
// needs: registering destructors of static objects, one-time initialisation of
// function-local statics, and the traps for calls through a missing virtual. Everything
// else (operator new, std::string, std::vector, ...) comes from upstream libc++.
//
// There is NO unwinding: StoatOS programs for this runtime are built with
// -fno-exceptions, so `throw` does not exist and a failed allocation aborts.
#include <stddef.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>
#include <sched.h>

extern "C" {

void *__dso_handle = nullptr;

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

void lock() {
    while (__atomic_exchange_n(&exit_lock, 1, __ATOMIC_ACQUIRE)) {
        sched_yield();
    }
}
void unlock() { __atomic_store_n(&exit_lock, 0, __ATOMIC_RELEASE); }
}  // namespace

// Registers `destructor(object)` to run when the program exits, in reverse order.
int __cxa_atexit(void (*destructor)(void *), void *object, void *dso) {
    lock();
    int result = -1;
    if (exit_count < MAX_EXIT_ENTRIES) {
        exit_table[exit_count++] = {destructor, object, dso};
        result = 0;
    }
    unlock();
    return result;
}

// Runs registered destructors (all of them when `dso` is null) newest first.
void __cxa_finalize(void *dso) {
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

// Function-local statics: the guard's first byte says "initialised", the second
// "being initialised". A second thread arriving meanwhile waits (yielding).
int __cxa_guard_acquire(uint64_t *guard) {
    auto *bytes = reinterpret_cast<volatile uint8_t *>(guard);
    for (;;) {
        if (__atomic_load_n(&bytes[0], __ATOMIC_ACQUIRE)) {
            return 0;
        }
        uint8_t expected = 0;
        if (__atomic_compare_exchange_n(&bytes[1], &expected, 1, false, __ATOMIC_ACQUIRE, __ATOMIC_RELAXED)) {
            return 1;
        }
        sched_yield();
    }
}

void __cxa_guard_release(uint64_t *guard) {
    auto *bytes = reinterpret_cast<volatile uint8_t *>(guard);
    __atomic_store_n(&bytes[0], 1, __ATOMIC_RELEASE);
    __atomic_store_n(&bytes[1], 0, __ATOMIC_RELEASE);
}

void __cxa_guard_abort(uint64_t *guard) {
    auto *bytes = reinterpret_cast<volatile uint8_t *>(guard);
    __atomic_store_n(&bytes[1], 0, __ATOMIC_RELEASE);
}

void __cxa_pure_virtual() {
    static const char message[] = "pure virtual function called\n";
    extern long write(int, const void *, unsigned long);
    write(2, message, sizeof message - 1);
    abort();
}

void __cxa_deleted_virtual() {
    static const char message[] = "deleted virtual function called\n";
    extern long write(int, const void *, unsigned long);
    write(2, message, sizeof message - 1);
    abort();
}

}  // extern "C"
