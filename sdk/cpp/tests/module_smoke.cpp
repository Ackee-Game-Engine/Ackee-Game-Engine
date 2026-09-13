// Smoke test: the SDK is usable through `import ackee;`.
import ackee;

int main() {
    constexpr ackee::ApiVersion host{.major = 1, .minor = 2};
    static_assert(ackee::api_version != host);
    static_assert(ackee::api_version < host);
    return ackee::api_version.is_compatible_with_host(host) ? 0 : 1;
}
