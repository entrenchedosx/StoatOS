// C++ on StoatOS, built against the real upstream libc++ (headers and library
// sources of LLVM 22.1.8): constructors of statics, destructors at exit, function-local
// statics, virtual dispatch, new/delete, std::string, std::vector, std::unordered_map,
// std::map, std::sort, std::unique_ptr, std::shared_ptr, std::function, lambdas,
// std::optional, std::variant, std::atomic and std::mutex.
// Compiled without exceptions or RTTI.
#include <algorithm>
#include <array>
#include <atomic>
#include <functional>
#include <map>
#include <memory>
#include <mutex>
#include <numeric>
#include <optional>
#include <string>
#include <string_view>
#include <unordered_map>
#include <variant>
#include <vector>

#include <stdio.h>

namespace {

int failures = 0;
#define CHECK(condition)                                                              \
    do {                                                                              \
        if (!(condition)) {                                                           \
            printf("cxxrt FAIL line %d: %s\n", __LINE__, #condition);                 \
            failures++;                                                               \
        }                                                                             \
    } while (0)

// Order of static construction: globals are constructed before main, in order.
int log_buffer[8];
int log_count = 0;
struct Tracer {
    explicit Tracer(int id) { log_buffer[log_count++] = id; }
};
Tracer first(1);
Tracer second(2);

struct Counted {
    static inline int alive = 0;
    Counted() { ++alive; }
    Counted(const Counted &) { ++alive; }
    ~Counted() { --alive; }
};

struct Shape {
    virtual ~Shape() = default;
    virtual int area() const = 0;
};
struct Square : Shape {
    int side;
    explicit Square(int s) : side(s) {}
    int area() const override { return side * side; }
};
struct Rect : Shape {
    int w, h;
    Rect(int a, int b) : w(a), h(b) {}
    int area() const override { return w * h; }
};

int local_static_calls = 0;
int expensive() {
    static int value = (++local_static_calls, 41 + 1);
    return value;
}

// Destructor of a static runs at exit: it prints a line the test runner looks for.
struct ExitReporter {
    ~ExitReporter() { printf("cxxrt destructor ran at exit\n"); }
};
ExitReporter reporter;

}  // namespace

extern "C" int main() {
    // Constructors of statics ran, in order, before main.
    CHECK(log_count == 2 && log_buffer[0] == 1 && log_buffer[1] == 2);

    // Local statics initialise once.
    CHECK(expensive() == 42 && expensive() == 42 && local_static_calls == 1);

    // Virtual dispatch and ownership.
    std::vector<std::unique_ptr<Shape>> shapes;
    shapes.push_back(std::make_unique<Square>(3));
    shapes.push_back(std::make_unique<Rect>(2, 5));
    int total = 0;
    for (const auto &shape : shapes) {
        total += shape->area();
    }
    CHECK(total == 19);

    // Containers and algorithms.
    std::vector<int> numbers;
    for (int i = 0; i < 1000; ++i) {
        numbers.push_back((i * 7919) % 1009);
    }
    std::sort(numbers.begin(), numbers.end());
    CHECK(std::is_sorted(numbers.begin(), numbers.end()));
    CHECK(std::accumulate(numbers.begin(), numbers.end(), 0L) > 0);
    CHECK(std::binary_search(numbers.begin(), numbers.end(), numbers[500]));

    std::string text = "stoat";
    text += "os ";
    text.append(std::to_string(2026));
    CHECK(text == "stoatos 2026" && text.find("os") == 5);
    std::string_view view = text;
    CHECK(view.substr(0, 5) == "stoat");

    std::unordered_map<std::string, int> table;
    for (int i = 0; i < 200; ++i) {
        table["key" + std::to_string(i)] = i;
    }
    CHECK(table.size() == 200 && table["key123"] == 123);

    std::map<int, std::string> ordered{{3, "c"}, {1, "a"}, {2, "b"}};
    CHECK(ordered.begin()->second == "a" && ordered.rbegin()->second == "c");

    // Smart pointers: reference counts use atomics.
    {
        auto shared = std::make_shared<Counted>();
        auto copy = shared;
        CHECK(Counted::alive == 1 && shared.use_count() == 2);
        copy.reset();
        CHECK(shared.use_count() == 1);
    }
    CHECK(Counted::alive == 0);

    // Callables.
    int captured = 10;
    std::function<int(int)> add = [&](int x) { return x + captured; };
    CHECK(add(5) == 15);

    std::optional<int> maybe;
    CHECK(!maybe.has_value());
    maybe = 7;
    CHECK(*maybe == 7);
    std::variant<int, std::string> either = std::string("v");
    CHECK(std::holds_alternative<std::string>(either));

    std::atomic<int> counter{0};
    counter.fetch_add(5);
    CHECK(counter.load() == 5);
    std::mutex mutex;
    {
        std::lock_guard<std::mutex> hold(mutex);
        counter++;
    }
    CHECK(counter == 6);

    std::array<int, 4> fixed{4, 3, 2, 1};
    std::sort(fixed.begin(), fixed.end());
    CHECK(fixed[0] == 1);

    // Allocation churn: nothing leaks or corrupts.
    for (int round = 0; round < 50; ++round) {
        std::vector<std::string> churn;
        for (int i = 0; i < 100; ++i) {
            churn.emplace_back(static_cast<size_t>(i % 40), 'x');
        }
        CHECK(churn.size() == 100);
    }

    if (failures == 0) {
        printf("cxxrt PASS libc++ containers, strings, smart pointers, virtual dispatch and static init\n");
    }
    return failures == 0 ? 0 : 1;
}
