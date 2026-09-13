// Smoke test: the SDK is usable through `import ackee;` plus the macros header.
import ackee;
#include <ackee/macros.hpp>

class Blinker : public ackee::Component {
    ACKEE_COMPONENT(Blinker)
public:
    ACKEE_PROPERTY(float, interval) = 0.5f;
    ACKEE_PROPERTY(ackee::Vec3, color) = ackee::Vec3::one();
};

int main() {
    constexpr ackee::ApiVersion host{.major = 1, .minor = 2};
    static_assert(ackee::api_version != host);
    static_assert(ackee::api_version < host);

    Blinker blinker;
    blinker.interval *= 2.0f;
    const bool ok = blinker.interval.get() == 1.0f && blinker.color.get() == ackee::Vec3::one() &&
                    Blinker::ackee_type_name[0] == 'B' && ackee::api_version.is_compatible_with_host(host);
    return ok ? 0 : 1;
}
