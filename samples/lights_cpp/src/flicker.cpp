// Makes the entity's point or spot light flicker like a flame: its intensity wanders around the
// value it started with, down by up to `amount` of it, changing course `speed` times a second.
// `seed` gives each light its own pattern. Same behaviour as Flicker in
// samples/lights_rust/src/lib.rs.
#include <ackee/ackee.hpp>

#include <array>
#include <cmath>
#include <cstdint>
#include <string_view>

namespace {

constexpr std::array<std::string_view, 2> light_components{"PointLight", "SpotLight"};

// A deterministic hash of `x` to [0, 1] (the same integer steps as the Rust sample).
float hash(std::uint32_t x) {
    x ^= x >> 16;
    x *= 0x7feb352du;
    x ^= x >> 15;
    x *= 0x846ca68bu;
    x ^= x >> 16;
    return static_cast<float>(x & 0xffffu) / 65535.0f;
}

// Smooth value noise over time: random values at whole steps, eased in between.
float noise(float t, std::uint32_t seed) {
    const float step = std::floor(t);
    const float fraction = t - step;
    const auto index = static_cast<std::uint32_t>(step);
    const std::uint32_t salt = seed * 0x9e3779b9u;
    const float a = hash(index ^ salt);
    const float b = hash((index + 1u) ^ salt);
    const float eased = fraction * fraction * (3.0f - 2.0f * fraction);
    return a + (b - a) * eased;
}

} // namespace

class Flicker : public ackee::Component {
    ACKEE_COMPONENT(Flicker)
public:
    ACKEE_PROPERTY(float, amount) = 0.35f;
    ACKEE_PROPERTY(float, speed) = 7.0f;
    ACKEE_PROPERTY(std::uint32_t, seed) = 1u;
    // The light's intensity when play began.
    ACKEE_PROPERTY(float, base) = 0.0f;
    // 1 for a point light, 2 for a spot light, 0 before play begins or without a light.
    ACKEE_PROPERTY(std::uint32_t, light) = 0u;

    void on_begin_play() override {
        for (std::size_t index = 0; index < light_components.size(); ++index) {
            const auto value = get_field(entity(), light_components[index], "intensity");
            if (!value) {
                continue;
            }
            if (const auto intensity = value->as<float>()) {
                base = *intensity;
                light = static_cast<std::uint32_t>(index) + 1u;
                return;
            }
        }
        ackee::log_warn("Flicker needs a point or spot light on its entity");
    }

    void on_tick(float) override {
        if (light == 0u) {
            return;
        }
        const float t = static_cast<float>(elapsed()) * speed;
        const float intensity = base * (1.0f - amount * noise(t, seed));
        set_field(entity(), light_components[light - 1u], "intensity", intensity);
    }
};
ACKEE_REGISTER(Flicker);
