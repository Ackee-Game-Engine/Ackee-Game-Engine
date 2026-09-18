// Smoke test: the SDK headers compile and behave in C++20, C++23 and C++26.
#include <ackee/ackee.hpp>

#include <concepts>
#include <cstdio>
#include <source_location>
#include <span>

namespace {

// Exercise the C++20 features the SDK is designed around.
template <typename T>
    requires std::equality_comparable<T>
constexpr bool all_equal(std::span<const T> values) {
    for (const T& v : values) {
        if (v != values.front()) {
            return false;
        }
    }
    return true;
}

constinit ackee::ApiVersion k_module_built_against = ackee::api_version;

} // namespace

int main() {
    // A host one minor ahead of this SDK: a module built against an older ABI must load.
    constexpr ackee::ApiVersion host{.major = 1, .minor = ACKEE_API_VERSION_MINOR + 1};
    static_assert(ackee::api_version.is_compatible_with_host(host));
    static_assert(!ackee::ApiVersion{.major = 2, .minor = 0}.is_compatible_with_host(host));
    static_assert(ackee::api_version < host);
    static_assert(ackee::api_version.packed() == ((ACKEE_API_VERSION_MAJOR << 16) | ACKEE_API_VERSION_MINOR));

    const ackee::ApiVersion versions[] = {k_module_built_against, ackee::api_version};
    if (!all_equal<ackee::ApiVersion>(versions)) {
        return 1;
    }

    const auto loc = std::source_location::current();
    std::printf("ackee SDK %s (C++ %ld) OK at %s:%u\n", ackee::sdk_version,
                static_cast<long>(ACKEE_CPLUSPLUS), loc.file_name(),
                static_cast<unsigned>(loc.line()));
    return 0;
}
