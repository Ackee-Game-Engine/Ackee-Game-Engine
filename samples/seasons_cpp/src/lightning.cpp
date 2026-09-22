// What Isla does when a bolt comes down close by: eyes wide and brows up for a moment.
// Same behaviour as Lightning in samples/seasons_rust/src/lib.rs.
//
// ABI 1.15: weather_events, and set_morph_weight from the characters half.
#include "seasons.hpp"

#include <cmath>

class Lightning : public ackee::Component {
    ACKEE_COMPONENT(Lightning)
public:
    /// How close a strike has to be to be worth flinching at, in metres.
    ACKEE_PROPERTY(float, near) = 300.0f;
    /// Seconds a flinch takes to fade.
    ACKEE_PROPERTY(float, hold) = 0.9f;
    /// How much of one is left, 0 to 1.
    ACKEE_PROPERTY(float, flinch) = 0.0f;
    /// Near strikes since the scene opened.
    ACKEE_PROPERTY(std::uint32_t, strikes) = 0;

    void on_tick(float dt) override {
        const ackee::Vec3 here = get_transform().translation;
        // The event's own `distance` is from the camera, which is where the thunder is heard
        // from; what she flinches at is how close it came to her.
        for (const ackee::WeatherEvent& event : weather_events()) {
            if (event.kind != ackee::WeatherEventKind::Lightning) {
                continue;
            }
            const float dx = event.position.x - here.x;
            const float dy = event.position.y - here.y;
            const float dz = event.position.z - here.z;
            if (std::sqrt(dx * dx + dy * dy + dz * dz) <= near) {
                flinch = 1.0f;
                strikes = strikes + 1u;
                set_global("strikes", static_cast<double>(strikes.get()));
            }
        }

        if (flinch > 0.0f) {
            const float faded = flinch - dt / (hold > 0.01f ? hold.get() : 0.01f);
            flinch = faded > 0.0f ? faded : 0.0f;
        }
        // Held on the manual layer over whatever the graph is doing, so the walk goes on under it.
        // Three of the fifty-two ARKit shapes are all she is baked with, and these are them.
        set_morph_weight(entity(), "eyeWideLeft", flinch.get());
        set_morph_weight(entity(), "eyeWideRight", flinch.get());
        set_morph_weight(entity(), "browInnerUp", flinch * 0.8f);
        set_global("flinch", static_cast<double>(flinch.get()));
    }
};
ACKEE_REGISTER(Lightning);
