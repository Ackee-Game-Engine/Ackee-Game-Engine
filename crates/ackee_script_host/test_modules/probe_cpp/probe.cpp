// C++ probe module used by ackee_script_host tests.
#include <ackee/ackee.hpp>

#include <cstdint>
#include <stdexcept>
#include <string>
#include <vector>

#if defined(PROBE_VARIANT_B)
inline constexpr bool variant_b = true;
#else
inline constexpr bool variant_b = false;
#endif

class CppProbe : public ackee::Component {
    ACKEE_COMPONENT(CppProbe)
public:
    ACKEE_PROPERTY(std::int32_t, ticks) = 0;
    ACKEE_PROPERTY(float, speed) = variant_b ? 2.0f : 1.0f;
    ACKEE_PROPERTY(bool, throw_on_tick) = false;
    ACKEE_PROPERTY(bool, saw_variant_b) = false;
    ACKEE_PROPERTY(std::int64_t, cplusplus) = 0;

    // Non-trivial members: the host must never move this object by copying bytes.
    std::string label = "a std::string long enough to live on the heap, not in the SSO buffer";
    std::vector<std::int32_t> history;

    void on_begin_play() override { transform()->translation.x += 100.0f; }

    void on_tick(float dt) override {
        ticks += 1;
        history.push_back(ticks);
        cplusplus = static_cast<std::int64_t>(ACKEE_CPLUSPLUS);
        if (label.size() < 40 || history.back() != ticks) {
            throw std::logic_error("object state corrupted");
        }
        if (throw_on_tick) {
            throw std::runtime_error("probe asked to throw");
        }
        saw_variant_b = variant_b;
        transform()->translation.y += speed * dt * (variant_b ? 10.0f : 1.0f);
    }

    void on_end_play() override {
        const ackee::Entity marker = spawn();
        set_transform(marker, ackee::Transform{{777.0f, static_cast<float>(ticks.get()), 0.0f}, {}, {1.0f, 1.0f, 1.0f}});
    }
};
ACKEE_REGISTER(CppProbe);
